use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use osu_api::{ApiError, RestoreCapacity, RestoreRequest};
use osu_formats::{LAZER_VERSION, LazerScore, Mods, ReplayHeader};
use osu_scans_core::files::write_private_atomic;
use osu_scans_core::maps::{MapCatalog, MapInfo, MapStatus};
use osu_scans_core::missing::{MissingMaps, MissingSet};
use osu_scans_core::{Folders, ScannedReplay, pp, scan_folders};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::session::Session;
use crate::timeline::{Profile, SavedTimeline};
use crate::{pipeline, setup};

const PAGE: usize = 100;

#[derive(Deserialize)]
struct Played {
    beatmap_id: u32,
    count: u32,
    beatmap: Option<Beatmap>,
    beatmapset: Option<Set>,
}

#[derive(Deserialize)]
struct Beatmap {
    id: u32,
    beatmapset_id: u32,
    mode: String,
    status: MapStatus,
    version: String,
}

#[derive(Deserialize)]
struct Set {
    artist: String,
    title: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Map {
    set: u32,
    title: String,
    version: String,
    status: MapStatus,
    count: u32,
}

impl Map {
    fn eligible(&self) -> bool {
        self.status.gives_pp() || self.status == MapStatus::Loved
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    maps: BTreeMap<u32, Map>,
    next: u32,
    complete: bool,
    #[serde(default)]
    previous_page: Vec<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Score {
    pub id: u64,
    user_id: u32,
    pub beatmap_id: u32,
    ruleset_id: u8,
    passed: bool,
    legacy_score_id: Option<u64>,
    legacy_total_score: Option<u32>,
    total_score: u32,
    build_id: Option<u64>,
    pub ended_at: String,
    pub pp: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accuracy: Option<f64>,
    pub rank: String,
    pub max_combo: u16,
    mods: Vec<Value>,
    statistics: BTreeMap<String, u32>,
    #[serde(default)]
    maximum_statistics: BTreeMap<String, u32>,
}

#[derive(Serialize, Deserialize)]
struct Scores {
    scores: Vec<Score>,
    #[serde(default)]
    count: u32,
}

impl Score {
    pub fn mods(&self) -> String {
        let raw: String = self
            .mods
            .iter()
            .filter_map(|m| m.get("acronym")?.as_str())
            .filter(|&name| name != "CL" || self.build_id.is_some())
            .collect();
        if self.build_id.is_some() && self.legacy_total_score.unwrap_or_default() == 0 {
            return raw;
        }
        Mods::from_acronyms(&raw).map(Mods::acronyms).unwrap_or(raw)
    }

    pub fn hit_count(&self, name: &str) -> u32 {
        self.statistics.get(name).copied().unwrap_or_default()
    }

    pub fn accuracy_percent(&self) -> Option<f64> {
        if let Some(value) = self.accuracy.filter(|n| (0.0..=1.0).contains(n)) {
            return Some(value * 100.0);
        }
        if self.build_id.is_some() && self.legacy_total_score.unwrap_or_default() == 0 {
            let info = LazerScore::from_json(&serde_json::to_vec(self).ok()?)?;
            let [great, ok, meh, miss] =
                ["great", "ok", "meh", "miss"].map(|key| self.hit_count(key));
            let judged = u64::from(great) + u64::from(ok) + u64::from(meh) + u64::from(miss);
            if judged != u64::from(info.most.objects)
                || info.slider_tail_hits > info.most.slider_tails
                || info.large_tick_hits > info.most.large_ticks
                || info.small_tick_hits > info.most.small_ticks
            {
                return None;
            }
            return info.accuracy(great, ok, meh);
        }
        let [great, ok, meh, miss] =
            ["great", "ok", "meh", "miss"].map(|k| f64::from(self.hit_count(k)));
        let total = great + ok + meh + miss;
        if total == 0.0 {
            return None;
        }
        Some((300.0 * great + 100.0 * ok + 50.0 * meh) / (3.0 * total))
    }

    pub fn points(&self) -> u32 {
        self.legacy_total_score
            .filter(|s| *s > 0)
            .unwrap_or(self.total_score)
    }

    fn classic_id(&self) -> Option<i64> {
        let id = i64::try_from(self.legacy_score_id?).ok()?;
        (id > 0
            && self.ruleset_id == 0
            && self.passed
            && self
                .legacy_total_score
                .is_some_and(|p| p > 0 && p <= i32::MAX as u32)
            && self.mods.iter().all(|m| {
                m["acronym"].is_string()
                    && (m["acronym"] == "CL"
                        || m["settings"].is_null()
                        || m["settings"].as_object().is_some_and(|v| v.is_empty()))
            }))
        .then_some(id)
    }

    fn import(
        &self,
        login: &Session,
        map: PathBuf,
        mut header: ReplayHeader,
    ) -> Option<crate::import::Candidate> {
        let legacy_id = self.classic_id()?;
        if self.user_id != login.osu_id || header.is_lazer() || header.max_combo == 0 {
            return None;
        }
        header.player_name.clone_from(&login.username);
        header.count_geki = self.hit_count("perfect").try_into().ok()?;
        header.count_katu = self.hit_count("good").try_into().ok()?;
        Some(crate::import::Candidate {
            map,
            score: osu_formats::scores::ClassicScore { header, legacy_id },
        })
    }

    fn header(&self, md5: &str) -> Option<ReplayHeader> {
        let lazer = self.build_id.is_some() && self.legacy_total_score.unwrap_or_default() == 0;
        let mut info = LazerScore::from_json(&serde_json::to_vec(self).ok()?)?;
        info.online_id = self.id.try_into().ok()?;
        if lazer && !info.is_ranked() {
            return None;
        }
        let acronyms: String = info
            .mods
            .iter()
            .map(|m| m.acronym.as_str())
            .filter_map(|name| match name {
                "CL" => None,
                "TC" | "BL" | "MU" | "AL" | "AC" | "NS" | "SG" if lazer => None,
                "DC" if lazer => Some("HT"),
                other => Some(other),
            })
            .collect();
        let mods = Mods::from_acronyms(&acronyms)?;
        if !mods.is_ranked_in_standard() {
            return None;
        }
        let hits = |name| u16::try_from(*self.statistics.get(name).unwrap_or(&0)).ok();
        let time = self.ended_at.parse::<jiff::Timestamp>().ok()?.as_second();
        Some(ReplayHeader {
            mode: 0,
            version: if lazer { LAZER_VERSION } else { 0 },
            beatmap_md5: md5.to_owned(),
            player_name: String::new(),
            replay_md5: String::new(),
            count_300: hits("great")?,
            count_100: hits("ok")?,
            count_50: hits("meh")?,
            count_miss: hits("miss")?,
            count_katu: 0,
            count_geki: 0,
            max_combo: self.max_combo,
            perfect: false,
            mods,
            score: self.points(),
            timestamp_ticks: ReplayHeader::ticks_at(time),
            lazer: lazer.then(|| Box::new(info)),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum SearchIssue {
    Service,
    Connection,
    Limit,
    Login,
    Invalid,
    Storage,
    MapsOnly,
}

#[derive(Default, Deserialize, Serialize)]
pub struct SearchState {
    pub maps_only: bool,
    pub issue: Option<SearchIssue>,
}

pub struct Archive {
    folder: PathBuf,
    owner: u32,
    index: Index,
    answers: BTreeMap<u32, Scores>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Progress {
    Maps(usize),
    Scores {
        done: usize,
        total: usize,
        found: usize,
    },
}

pub trait RestoreSource {
    fn player_id(&self) -> u32;
    fn capacity(&mut self) -> Result<RestoreCapacity, ApiError>;
    fn fetch(&mut self, request: RestoreRequest) -> Result<Vec<u8>, ApiError>;
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(
            serde_json::from_slice(&bytes).context("Cannot read saved Restore data")?,
        )),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

impl Archive {
    pub fn saved(root: &Path, owner: u32) -> bool {
        let folder = root.join("restore").join("osu").join(owner.to_string());
        folder.join("index.json").is_file() || folder.join("search.json").is_file()
    }

    pub fn open(root: &Path, owner: u32) -> Result<Self> {
        ensure!(owner > 0, "Sign in to restore plays");
        let folder = root.join("restore").join("osu").join(owner.to_string());
        let index: Index = read(&folder.join("index.json"))?.unwrap_or_default();
        let mut answers = BTreeMap::new();
        for (&id, map) in &index.maps {
            if map.eligible()
                && let Some(data) = read::<Scores>(&folder.join(format!("{id}.json")))?
            {
                ensure!(
                    data.scores
                        .iter()
                        .all(|s| s.user_id == owner && s.beatmap_id == id),
                    "Wrong owner or beatmap in saved scores"
                );
                answers.insert(id, data);
            }
        }
        Ok(Self {
            folder,
            owner,
            index,
            answers,
        })
    }

    fn done(&self, id: u32, map: &Map) -> bool {
        self.answers.get(&id).is_some_and(|s| s.count == map.count)
    }

    pub fn last_search(&self) -> Result<SearchState> {
        Ok(read(&self.folder.join("search.json"))?.unwrap_or_default())
    }

    pub fn remember_search(&self, state: &SearchState) -> Result<()> {
        let path = self.folder.join("search.json");
        if state.maps_only || state.issue.is_some() {
            fs::create_dir_all(&self.folder)?;
            write_private_atomic(&path, &serde_json::to_vec(state)?)?;
        } else if path.is_file() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    pub fn progress(&self) -> Progress {
        if !self.index.complete {
            return Progress::Maps(self.index.next as usize);
        }
        let mut total = 0;
        let mut done = 0;
        for (&id, map) in &self.index.maps {
            if map.eligible() {
                total += 1;
                done += usize::from(self.done(id, map));
            }
        }
        Progress::Scores {
            done,
            total,
            found: self.answers.values().map(|s| s.scores.len()).sum(),
        }
    }

    pub fn prepare(
        &mut self,
        source: &mut impl RestoreSource,
        refresh: bool,
        mut notice: impl FnMut(Progress),
    ) -> Result<Option<RestoreCapacity>> {
        ensure!(
            source.player_id() == self.owner,
            "Sign in with the same account"
        );
        fs::create_dir_all(&self.folder)?;
        if refresh && self.index.complete {
            self.index.next = 0;
            self.index.previous_page.clear();
            self.index.complete = false;
        }
        notice(self.progress());
        while !self.index.complete {
            let page: Vec<Played> =
                serde_json::from_slice(&source.fetch(RestoreRequest::Maps(self.index.next))?)?;
            let n = page.len();
            ensure!(n <= PAGE, "Unexpected Most Played page size");
            let ids: Vec<_> = page.iter().map(|row| row.beatmap_id).collect();
            ensure!(
                n < PAGE || ids != self.index.previous_page,
                "Most Played returned the same page twice"
            );
            self.index.previous_page = ids;
            for row in page {
                let Some(map) = row.beatmap else { continue };
                if map.mode != "osu"
                    || map.id == 0
                    || map.beatmapset_id == 0
                    || row.beatmap_id != map.id
                {
                    continue;
                }
                let title = row
                    .beatmapset
                    .map(|s| format!("{} - {}", s.artist, s.title))
                    .unwrap_or_else(|| format!("Beatmap set {}", map.beatmapset_id));
                self.index.maps.insert(
                    map.id,
                    Map {
                        set: map.beatmapset_id,
                        title,
                        version: map.version,
                        status: map.status,
                        count: row.count,
                    },
                );
            }
            self.index.next = self
                .index
                .next
                .checked_add(n as u32)
                .context("Most Played offset overflow")?;
            self.index.complete = n < PAGE;
            write_private_atomic(
                &self.folder.join("index.json"),
                &serde_json::to_vec(&self.index)?,
            )?;
            notice(self.progress());
        }
        if matches!(self.progress(),Progress::Scores { done,total,.. } if done < total) {
            return Ok(Some(source.capacity()?));
        }
        Ok(None)
    }

    pub fn recover(
        &mut self,
        source: &mut impl RestoreSource,
        notice: impl FnMut(Progress),
    ) -> Result<()> {
        self.recover_with(source, notice, |_, _, _, _, _| {})
    }

    pub fn recover_with(
        &mut self,
        source: &mut impl RestoreSource,
        mut notice: impl FnMut(Progress),
        mut saved: impl FnMut(&Score, &str, &str, u32, MapStatus),
    ) -> Result<()> {
        ensure!(
            source.player_id() == self.owner,
            "Sign in with the same account"
        );
        let Progress::Scores {
            mut done,
            total,
            mut found,
        } = self.progress()
        else {
            anyhow::bail!("Check Most Played before restoring scores");
        };
        notice(Progress::Scores { done, total, found });
        for (&id, map) in &self.index.maps {
            if !map.eligible() || self.done(id, map) {
                continue;
            }
            let mut answer: Scores =
                serde_json::from_slice(&source.fetch(RestoreRequest::Scores(id))?)?;
            ensure!(
                answer
                    .scores
                    .iter()
                    .all(|s| s.user_id == self.owner && s.beatmap_id == id && s.ruleset_id == 0),
                "Wrong owner or beatmap in score response"
            );
            let mut seen = HashSet::new();
            if let Some(old) = self.answers.get(&id) {
                answer.scores.extend(old.scores.iter().cloned())
            }
            answer
                .scores
                .retain(|s| s.passed && s.id != 0 && seen.insert(s.id));
            answer.count = map.count;
            write_private_atomic(
                &self.folder.join(format!("{id}.json")),
                &serde_json::to_vec(&answer)?,
            )?;
            let previous = self.answers.get(&id);
            for score in &answer.scores {
                if !previous.is_some_and(|old| old.scores.iter().any(|entry| entry.id == score.id))
                {
                    saved(score, &map.title, &map.version, map.set, map.status);
                }
            }
            found += answer.scores.len();
            if let Some(old) = self.answers.insert(id, answer) {
                found -= old.scores.len();
            }
            done += 1;
            notice(Progress::Scores { done, total, found });
        }
        Ok(())
    }

    pub fn map_details(&self, id: u32) -> Option<(u32, MapStatus)> {
        self.index.maps.get(&id).map(|map| (map.set, map.status))
    }

    pub fn scores(&self) -> Vec<(&Score, &str, &str)> {
        let mut rows = Vec::new();
        for (id, data) in &self.answers {
            let map = &self.index.maps[id];
            for score in &data.scores {
                rows.push((score, map.title.as_str(), map.version.as_str()));
            }
        }
        rows.sort_by(|a, b| b.0.ended_at.cmp(&a.0.ended_at).then(b.0.id.cmp(&a.0.id)));
        rows
    }

    fn missing(&self, mut missing: MissingMaps, installed: &HashSet<u32>) -> MissingMaps {
        let mut sets: BTreeMap<u32, MissingSet> =
            missing.sets.drain(..).map(|s| (s.set_id, s)).collect();
        for (&id, map) in &self.index.maps {
            if installed.contains(&id) {
                continue;
            }
            missing.titles.insert(map.set, map.title.clone());
            let set = sets.entry(map.set).or_insert_with(|| MissingSet {
                set_id: map.set,
                beatmap_ids: Vec::new(),
                md5s: Vec::new(),
                plays: 0,
            });
            set.beatmap_ids.push(id);
            if set.md5s.is_empty() {
                set.plays += map.count as usize;
            }
        }
        missing.sets = sets.into_values().collect();
        missing
            .sets
            .sort_by_key(|s| (std::cmp::Reverse(s.plays), s.set_id));
        missing
    }
}

#[derive(Serialize, Deserialize)]
pub struct Review {
    pub missing: MissingMaps,
    pub timeline: Option<SavedTimeline>,
    pub matched: usize,
    pub added: usize,
    #[serde(skip)]
    pub local_pages: HashSet<String>,
    #[serde(skip)]
    pub rated_pages: HashSet<String>,
    #[serde(skip)]
    pub imports: Vec<crate::import::Candidate>,
    pub local_pp: HashMap<String, f64>,
}

#[derive(Serialize, Deserialize)]
pub struct Snapshot {
    owner: u32,
    stable: Option<PathBuf>,
    lazer: Option<PathBuf>,
    pub time: i64,
    pub stage: Progress,
    pub search: SearchState,
    pub estimate: String,
    pub review: Review,
    games: Vec<(Score, Map)>,
    candidates: HashMap<i64, (PathBuf, String)>,
}

impl Snapshot {
    pub fn scores(&self) -> impl Iterator<Item = (&Score, &str, &str, Option<(u32, MapStatus)>)> {
        self.games.iter().map(|(s, m)| {
            (
                s,
                m.title.as_str(),
                m.version.as_str(),
                Some((m.set, m.status)),
            )
        })
    }

    pub fn load(
        root: &Path,
        login: &Session,
        stable: Option<&Path>,
        lazer: Option<&Path>,
    ) -> Result<Option<Self>> {
        let folder = root
            .join("restore")
            .join("osu")
            .join(login.osu_id.to_string());
        let Some(mut view) = read::<Self>(&folder.join("last-review-v1.json"))? else {
            return Ok(None);
        };
        if view.owner != login.osu_id
            || view.stable.as_deref() != stable
            || view.lazer.as_deref() != lazer
        {
            return Ok(None);
        }
        ensure!(
            view.games
                .iter()
                .all(|(score, _)| score.user_id == login.osu_id
                    && score.ruleset_id == 0
                    && score.passed),
            "Saved results belong to a different player or mode"
        );
        view.review.imports = view
            .games
            .iter()
            .filter_map(|(s, _)| {
                let (path, md5) = view.candidates.get(&s.classic_id()?)?;
                if ![stable, lazer]
                    .into_iter()
                    .flatten()
                    .any(|base| !base.as_os_str().is_empty() && path.starts_with(base))
                    || path
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir))
                {
                    return None;
                }
                s.import(login, path.clone(), s.header(md5)?)
            })
            .collect();
        Ok(Some(view))
    }
}

impl Archive {
    pub fn save_snapshot(
        &self,
        stable: Option<&Path>,
        lazer: Option<&Path>,
        review: &Review,
        search: SearchState,
        estimate: &str,
    ) -> Result<()> {
        #[derive(Serialize)]
        struct Saved<'a> {
            owner: u32,
            stable: Option<&'a Path>,
            lazer: Option<&'a Path>,
            time: i64,
            stage: Progress,
            search: SearchState,
            estimate: &'a str,
            review: &'a Review,
            games: Vec<(&'a Score, &'a Map)>,
            candidates: HashMap<i64, (&'a Path, &'a str)>,
        }
        let games = self
            .scores()
            .into_iter()
            .filter(|(s, _, _)| !review.local_pages.contains(&s.id.to_string()))
            .map(|(s, _, _)| (s, &self.index.maps[&s.beatmap_id]))
            .collect();
        let candidates = review
            .imports
            .iter()
            .map(|c| {
                (
                    c.score.legacy_id,
                    (c.map.as_path(), c.score.header.beatmap_md5.as_str()),
                )
            })
            .collect();
        let snapshot = Saved {
            owner: self.owner,
            stable,
            lazer,
            time: pipeline::unix_now(),
            stage: self.progress(),
            search,
            estimate,
            review,
            games,
            candidates,
        };
        fs::create_dir_all(&self.folder)?;
        write_private_atomic(
            &self.folder.join("last-review-v1.json"),
            &serde_json::to_vec(&snapshot)?,
        )?;
        Ok(())
    }

    pub fn review(
        &self,
        login: &Session,
        stable: Option<&Path>,
        lazer: Option<&Path>,
    ) -> Result<Review> {
        self.review_with(login, stable, lazer, &|_, _, _| {})
    }

    pub fn review_with(
        &self,
        login: &Session,
        stable: Option<&Path>,
        lazer: Option<&Path>,
        report: &(dyn Fn(&'static str, usize, usize) + Sync),
    ) -> Result<Review> {
        ensure!(self.owner == login.osu_id, "Sign in with the same account");
        let songs = stable
            .map(|dir| setup::songs_dir(dir, &setup::read_user_config(dir)))
            .transpose()?;
        let root = stable.or(lazer).unwrap_or(Path::new(""));
        let osu = stable
            .zip(songs.as_deref())
            .filter(|(dir, songs)| songs.is_dir() && dir.join("Data/r").is_dir());
        let mut scan = scan_folders(
            Folders {
                osu,
                lazer,
                player_id: Some(self.owner),
            },
            std::slice::from_ref(&login.username),
            &|stage, done, total| {
                let name = match stage {
                    osu_scans_core::Stage::Songs => "Reading maps",
                    osu_scans_core::Stage::Replays => "Reading replays",
                };
                report(name, done, total);
            },
        )?;
        if osu.is_none()
            && let Some(songs) = songs.as_deref().filter(|dir| dir.is_dir())
        {
            scan.beatmaps
                .extend(osu_scans_core::installed_maps(root, songs)?);
        }
        report("Matching saved scores", 0, 0);
        let mut catalog = setup::maps_file()
            .and_then(|path| MapCatalog::load(&path).ok())
            .unwrap_or_default();
        let table = crate::map_table::table_file()
            .as_deref()
            .and_then(crate::map_table::load);
        if let Some(table) = &table {
            let hashes = scan
                .beatmaps
                .keys()
                .map(String::as_str)
                .chain(scan.replays.iter().map(|r| r.header.beatmap_md5.as_str()));
            catalog = catalog.with_fallback(&MapCatalog::from_table(table, hashes));
        }
        if let Some(stable) = stable {
            catalog = catalog.with_fallback(&pipeline::local_maps(stable, &mut |_| {}));
        }
        let replay_versions: HashSet<_> = scan
            .replays
            .iter()
            .map(|r| r.header.beatmap_md5.as_str())
            .collect();
        let mut by_id = HashMap::new();
        let mut installed = HashSet::new();
        let mut ambiguous = HashSet::new();
        for (hash, map) in &scan.beatmaps {
            let Some(id) = catalog
                .get(hash)
                .and_then(|m| m.beatmap_id)
                .or(map.metadata.beatmap_id)
            else {
                continue;
            };
            installed.insert(id);
            if let Some(info) = self.index.maps.get(&id) {
                if by_id.insert(id, (hash, map)).is_some() {
                    ambiguous.insert(id);
                }
                if !replay_versions.contains(hash.as_str())
                    && catalog.get(hash).is_none_or(|m| {
                        m.status == MapStatus::Unknown && m.checked_at.is_none() && !m.outdated
                    })
                {
                    catalog.insert(
                        hash.clone(),
                        MapInfo {
                            beatmap_id: Some(id),
                            beatmapset_id: Some(info.set),
                            status: info.status,
                            ..MapInfo::unknown()
                        },
                    );
                }
            }
        }
        let local = songs
            .as_deref()
            .map(|dir| osu_scans_core::missing::missing_sets(&scan.replays, &catalog, root, dir))
            .unwrap_or_default();
        let mut missing = self.missing(local, &installed);
        if let Some(table) = &table {
            missing.name(|id| {
                table
                    .set(id)
                    .filter(|s| !s.title.is_empty())
                    .map(|s| s.title.clone())
            });
            missing.mark_download_disabled(|id| table.set(id).is_some_and(|s| s.download_disabled));
        }
        let mut local_pages = HashSet::new();
        let mut rated_pages = HashSet::new();
        let replays = &mut scan.replays;
        let pages: HashSet<_> = replays
            .iter()
            .filter_map(|r| r.score_page.clone())
            .collect();
        let mut candidates = HashMap::<PlayKey, Vec<i64>>::new();
        for local in replays.iter().filter(|r| r.score_page.is_none()) {
            candidates
                .entry(play_key(&local.header))
                .or_default()
                .push(local.header.unix_time());
        }
        let mut incoming = Vec::new();
        let mut occurrences = HashMap::<PlayKey, usize>::new();
        let local_len = replays.len();
        for (score, _, _) in self.scores() {
            if pages.contains(&score.id.to_string())
                || score
                    .legacy_score_id
                    .is_some_and(|id| pages.contains(&format!("osu/{id}")))
            {
                local_pages.insert(score.id.to_string());
                continue;
            }
            if ambiguous.contains(&score.beatmap_id) {
                continue;
            }
            let Some(&(hash, map)) = by_id.get(&score.beatmap_id) else {
                continue;
            };
            let Some(header) = score.header(hash) else {
                continue;
            };
            let key = play_key(&header);
            *occurrences.entry(key.clone()).or_default() += 1;
            incoming.push((score, hash, map, header, key));
        }
        incoming.sort_by_key(|(_, _, _, header, key)| {
            !candidates
                .get(key)
                .is_some_and(|times| times.contains(&header.unix_time()))
        });
        for (score, hash, map, header, key) in incoming {
            if let Some(times) = candidates.get_mut(&key)
                && take_match(times, header.unix_time(), occurrences[&key] == 1)
            {
                local_pages.insert(score.id.to_string());
                continue;
            }
            replays.push(ScannedReplay {
                file_name: format!("restore/{}/{hash}/{}", self.owner, score.id),
                score_page: Some(score.id.to_string()),
                header,
                beatmap: Some(map.clone()),
                pp: None,
            });
        }
        let mut timeline = None;
        if !self.answers.is_empty() && !replays.is_empty() {
            pp::fill_with(root, replays, &|done, total| {
                report("Calculating pp", done, total)
            });
            rated_pages = replays[local_len..]
                .iter()
                .filter(|r| r.pp.is_some())
                .filter_map(|r| r.score_page.clone())
                .collect();
            let path = self.folder.join("ratings.json");
            let mut rated = crate::cache::load_rated(&path);
            timeline = crate::timeline::history(
                root,
                replays,
                Profile::default(),
                &catalog,
                &crate::formulas::Losu,
                pipeline::unix_now(),
                &mut rated,
                &mut |done, total| report("Rebuilding milestones", done, total),
            );
            write_private_atomic(&path, &serde_json::to_vec(&rated)?)?;
            if let Some(history) = &mut timeline {
                history.partial = true;
            }
        }
        let local_pp = replays[local_len..]
            .iter()
            .filter_map(|r| Some((r.score_page.clone()?, r.pp?)))
            .collect();
        let scores: HashMap<_, _> = self
            .scores()
            .into_iter()
            .map(|(s, _, _)| (s.id.to_string(), s))
            .collect();
        let imports = replays[local_len..]
            .iter()
            .filter_map(|r| {
                let score = scores.get(r.score_page.as_ref()?)?;
                let map = r.beatmap.as_ref()?;
                let hash = &r.header.beatmap_md5;
                if r.header.is_lazer()
                    || r.pp.is_none()
                    || r.header.max_combo == 0
                    || catalog.get(hash).is_some_and(|m| m.outdated)
                    || map
                        .metadata
                        .beatmap_id
                        .is_some_and(|id| id != 0 && id != score.beatmap_id)
                    || map
                        .metadata
                        .beatmapset_id
                        .is_some_and(|id| id != 0 && id != self.index.maps[&score.beatmap_id].set)
                {
                    return None;
                }
                score.import(login, root.join(&map.path), r.header.clone())
            })
            .collect();
        Ok(Review {
            imports,
            local_pp,
            missing,
            timeline,
            matched: local_pages.len(),
            added: rated_pages.len(),
            local_pages,
            rated_pages,
        })
    }
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
struct PlayKey {
    hash: String,
    score: u32,
    combo: u16,
    mods: u32,
    hits: [u16; 4],
    lazer: Option<(String, u32, u32, u32)>,
}

fn play_key(header: &ReplayHeader) -> PlayKey {
    PlayKey {
        hash: header.beatmap_md5.clone(),
        score: header.score,
        combo: header.max_combo,
        mods: header.mods.bits(),
        hits: [
            header.count_300,
            header.count_100,
            header.count_50,
            header.count_miss,
        ],
        lazer: header.lazer.as_ref().map(|info| {
            (
                info.acronyms(),
                info.large_tick_hits,
                info.small_tick_hits,
                info.slider_tail_hits,
            )
        }),
    }
}

fn take_match(times: &mut Vec<i64>, online: i64, unique_online: bool) -> bool {
    let candidate = times.iter().position(|&time| time == online).or_else(|| {
        if !unique_online {
            return None;
        }
        let mut near = times
            .iter()
            .enumerate()
            .filter(|(_, time)| time.abs_diff(online) <= 10);
        if let Some((index, _)) = near.next() {
            return near.next().is_none().then_some(index);
        }
        (times.len() == 1 && times[0].div_euclid(86_400) == online.div_euclid(86_400)).then_some(0)
    });
    let Some(index) = candidate else { return false };
    times.swap_remove(index);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Source<F>(u32, F);

    impl<F: FnMut(RestoreRequest) -> Result<Vec<u8>, ApiError>> RestoreSource for Source<F> {
        fn player_id(&self) -> u32 {
            self.0
        }
        fn capacity(&mut self) -> Result<RestoreCapacity, ApiError> {
            Ok(RestoreCapacity {
                players: 2,
                per_minute: 45,
                remaining_today: 3200,
            })
        }
        fn fetch(&mut self, request: RestoreRequest) -> Result<Vec<u8>, ApiError> {
            (self.1)(request)
        }
    }

    impl Archive {
        fn sync(
            &mut self,
            refresh: bool,
            fetch: impl FnMut(RestoreRequest) -> Result<Vec<u8>, ApiError>,
            mut notice: impl FnMut(Progress),
        ) -> Result<()> {
            let mut source = Source(self.owner, fetch);
            if self.prepare(&mut source, refresh, &mut notice)?.is_some() {
                self.recover(&mut source, notice)?;
            }
            Ok(())
        }
    }

    #[test]
    fn checking_the_index_never_starts_the_score_search() {
        let dir = tempfile::tempdir().unwrap();
        let mut archive = Archive::open(dir.path(), 1).unwrap();
        let mut index = Source(1, |request| {
            assert_eq!(request, RestoreRequest::Maps(0));
            Ok(serde_json::to_vec(&[map(10, "ranked", 9), map(11, "graveyard", 16)]).unwrap())
        });
        assert!(archive.recover(&mut index, |_| {}).is_err());
        assert_eq!(
            archive
                .prepare(&mut index, false, |_| {})
                .unwrap()
                .unwrap()
                .players,
            2
        );
        let mut again = Archive::open(dir.path(), 1).unwrap();
        assert_eq!(
            again.progress(),
            Progress::Scores {
                done: 0,
                total: 1,
                found: 0
            }
        );
        let mut other = Source(2, |_| panic!());
        assert!(again.prepare(&mut other, false, |_| {}).is_err());
        assert!(again.recover(&mut other, |_| {}).is_err());
        let mut results = Source(1, |request| {
            assert_eq!(request, RestoreRequest::Scores(10));
            Ok(scores(1))
        });
        again.recover(&mut results, |_| {}).unwrap();
        assert_eq!(
            again.progress(),
            Progress::Scores {
                done: 1,
                total: 1,
                found: 1
            }
        );
        assert!(again.prepare(&mut index, false, |_| {}).unwrap().is_none());
    }

    fn map(id: u32, status: &str, count: u32) -> Value {
        json!({"beatmap_id":id,"count":count,"beatmap":{"id":id,"beatmapset_id":id/10,"status":status,"mode":"osu","version":"Hard"},"beatmapset":{"artist":"Test","title":"Synthetic"}})
    }

    fn scores(owner: u32) -> Vec<u8> {
        let row = json!({"id":2000,"legacy_score_id":1357,"user_id":owner,"beatmap_id":10,"ruleset_id":0,"passed":true,"legacy_total_score":1234,"total_score":1000000,"ended_at":"2021-01-01T00:00:00Z","pp":12.5,"rank":"X","max_combo":8,"mods":[{"acronym":"CL"}],"statistics":{"great":7}});
        serde_json::to_vec(&json!({"scores":[row,row]})).unwrap()
    }

    fn login() -> Session {
        Session {
            osu_id: 1,
            username: "Synthetic".into(),
            token: String::new(),
            server: String::new(),
        }
    }

    #[test]
    fn restore_pairs_missing_ids_once_and_preserves_distinct_attempts() {
        let mut times = vec![43_200];
        assert!(take_match(&mut times, 43_200 - 459, true));
        assert!(!take_match(&mut times, 43_200 - 459, true));
        assert!(take_match(&mut vec![86_399], 86_401, true));
        assert!(!take_match(&mut vec![43_200], 43_200 + 86_400, true));
        assert!(!take_match(&mut vec![42, 45], 44, true));
        assert!(!take_match(&mut vec![42], 44, false));
        let mut attempts = vec![42, 91];
        assert!(take_match(&mut attempts, 43, true));
        assert_eq!(attempts, [91]);
        assert!(take_match(&mut attempts, 91, false));
        let original = serde_json::from_slice::<Scores>(&scores(1)).unwrap().scores[0]
            .header("map")
            .unwrap();
        let mut different = original.clone();
        different.count_300 -= 1;
        different.count_100 += 1;
        assert_ne!(play_key(&original), play_key(&different));
    }

    #[test]
    fn standard_ranking_applies_before_converting_to_legacy_bits() {
        let mut play = serde_json::from_slice::<Scores>(&scores(1))
            .unwrap()
            .scores
            .remove(0);
        assert!(play.header("hash").is_some());
        play.build_id = Some(123);
        play.legacy_total_score = None;
        play.legacy_score_id = None;
        for acronym in
            "EZ NF HT DC HR SD PF DT NC HD TC FL BL AC SO AL SG MU NS TD".split_whitespace()
        {
            play.mods = vec![json!({"acronym":acronym})];
            let header = play.header("hash").unwrap_or_else(|| panic!("{acronym}"));
            assert!(header.lazer.as_ref().unwrap().has(acronym));
        }
        for acronym in
            "ST AT CN RX AP TP DA CL RD MR TR WG SI GR DF WU WD BR AD MG RP AS FR BU SY DP BM SV2"
                .split_whitespace()
        {
            play.mods = vec![json!({"acronym":acronym})];
            assert!(play.header("hash").is_none(), "{acronym}");
        }
        play.mods = vec![
            json!({"acronym":"TC"}),
            json!({"acronym":"DT","settings":{"speed_change":1.5}}),
        ];
        assert!(play.header("hash").is_some());
        play.mods
            .push(json!({"acronym":"DA","settings":{"approach_rate":10}}));
        assert!(play.header("hash").is_none());
    }

    #[test]
    fn restored_lazer_mods_do_not_lose_mirror_or_score_v2_to_legacy_flags() {
        let mut play = serde_json::from_slice::<Scores>(&scores(1))
            .unwrap()
            .scores
            .remove(0);
        play.build_id = Some(123);
        play.legacy_total_score = Some(0);
        play.mods = vec![json!({"acronym":"MR"})];
        assert_eq!(play.mods(), "MR");
        play.mods = vec![json!({"acronym":"DA"}), json!({"acronym":"SV2"})];
        assert_eq!(play.mods(), "DASV2");
    }

    #[test]
    fn saved_lazer_accuracy_uses_maxima_and_ticks_even_for_unranked_mods() {
        let mut play = serde_json::from_slice::<Scores>(&scores(1))
            .unwrap()
            .scores
            .remove(0);
        play.build_id = Some(123);
        play.legacy_total_score = Some(0);
        play.mods = vec![json!({"acronym":"DA","settings":{"circle_size":6}})];
        play.accuracy = None;
        play.statistics = [
            ("great", 80),
            ("ok", 10),
            ("meh", 3),
            ("miss", 7),
            ("slider_tail_hit", 18),
            ("large_tick_hit", 6),
            ("small_tick_hit", 1),
            ("large_bonus", 32),
        ]
        .map(|(k, n)| (k.to_owned(), n))
        .into();
        assert_eq!(play.accuracy_percent(), None);
        play.maximum_statistics = [
            ("great", 100),
            ("slider_tail_hit", 20),
            ("large_tick_hit", 8),
            ("small_tick_hit", 2),
        ]
        .map(|(k, n)| (k.to_owned(), n))
        .into();
        assert!((play.accuracy_percent().unwrap() - 28040.0 / 33260.0 * 100.0).abs() < 1e-8);
        play.statistics.insert("miss".into(), 6);
        assert_eq!(play.accuracy_percent(), None);
        play.accuracy = Some(0.94);
        assert_eq!(play.accuracy_percent(), Some(94.0));
    }

    #[test]
    fn lazer_uses_slider_statistics_and_skips_custom_rates_when_recalculating() {
        let mut play = serde_json::from_slice::<Scores>(&scores(1))
            .unwrap()
            .scores
            .remove(0);
        play.build_id = Some(123);
        play.legacy_total_score = None;
        play.mods = vec![json!({"acronym":"HD"})];
        play.statistics.insert("large_tick_hit".into(), 12);
        play.statistics.insert("slider_tail_hit".into(), 7);
        let header = play.header("hash").unwrap();
        assert!(header.is_lazer());
        let info = header.lazer.unwrap();
        assert_eq!((info.large_tick_hits, info.slider_tail_hits), (12, 7));
        play.mods = vec![json!({"acronym":"DT","settings":{"speed_change":1.2}})];
        assert!(play.header("hash").is_none());
    }

    #[test]
    fn pause_and_restart_keep_empty_answers_and_maps_with_only_failed_plays() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Archive::open(dir.path(), 1).unwrap();
        let mut archive = open();
        let index = vec![
            map(10, "ranked", 9),
            map(11, "loved", 7),
            map(20, "graveyard", 2),
            map(30, "approved", 8),
            map(30, "approved", 8),
        ];
        let result = archive.sync(
            false,
            |request| match request {
                RestoreRequest::Maps(0) => Ok(serde_json::to_vec(&index).unwrap()),
                RestoreRequest::Scores(10) => Ok(scores(1)),
                RestoreRequest::Scores(11) => Ok(br#"{"scores":[]}"#.to_vec()),
                RestoreRequest::Scores(30) => Err(ApiError::Cancelled),
                _ => panic!(),
            },
            |_| {},
        );
        assert!(result.is_err());
        let mut archive = open();
        assert_eq!(
            archive.progress(),
            Progress::Scores {
                done: 2,
                total: 3,
                found: 1
            }
        );
        archive
            .sync(
                false,
                |request| {
                    assert_eq!(request, RestoreRequest::Scores(30));
                    Ok(br#"{"scores":[]}"#.to_vec())
                },
                |_| {},
            )
            .unwrap();
        let mut cached = open();
        cached.sync(false, |_| panic!(), |_| {}).unwrap();
        assert_eq!(cached.scores().len(), 1);
        assert_eq!(
            cached.progress(),
            Progress::Scores {
                done: 3,
                total: 3,
                found: 1
            }
        );
        let review = cached.review(&login(), None, None).unwrap();
        assert_eq!(review.missing.sets.len(), 3);
        assert_eq!(review.missing.sets[0].plays, 16);
        assert_eq!(review.missing.sets[0].beatmap_ids, [10, 11]);
        let merged = osu_scans_core::missing::merge_found(&review.missing, &MapCatalog::default());
        assert_eq!(merged.sets[0].beatmap_ids, [10, 11]);
        assert!(review.timeline.is_none());
        assert_eq!(
            Archive::open(dir.path(), 2).unwrap().progress(),
            Progress::Maps(0)
        );
        assert!(
            cached
                .review(
                    &Session {
                        osu_id: 2,
                        ..login()
                    },
                    None,
                    None
                )
                .is_err()
        );
    }

    #[test]
    fn a_fresh_install_can_recalculate_from_an_installed_map_without_any_replay() {
        let dir = tempfile::tempdir().unwrap();
        let mut archive = Archive::open(dir.path(), 1).unwrap();
        let mut calls = Vec::new();
        for count in [1, 1, 2] {
            archive
                .sync(
                    true,
                    |request| {
                        calls.push(request);
                        match request {
                            RestoreRequest::Maps(0) => {
                                Ok(serde_json::to_vec(&[map(10, "ranked", count)]).unwrap())
                            }
                            RestoreRequest::Scores(10) => Ok(scores(1)),
                            _ => panic!(),
                        }
                    },
                    |_| {},
                )
                .unwrap();
        }
        assert_eq!(calls.len(), 5);
        assert!(archive.scores()[0].0.mods().is_empty());
        let songs = dir.path().join("Songs");
        fs::create_dir(&songs).unwrap();
        let data = include_str!("../tests/fixtures/sample.osu").replace(
            "[Difficulty]",
            "[Metadata]\nTitle:Sample\nVersion:Hard\nBeatmapID:10\nBeatmapSetID:1\n\n[Difficulty]",
        );
        let lazer = dir.path().join("lazer");
        let files = lazer.join("files/a/aa");
        fs::create_dir_all(&files).unwrap();
        fs::write(files.join("a".repeat(64)), &data).unwrap();
        let in_lazer = archive.review(&login(), None, Some(&lazer)).unwrap();
        assert!(in_lazer.missing.sets.is_empty());
        assert_eq!(in_lazer.added, 1);
        fs::write(songs.join("sample.osu"), data).unwrap();
        let review = archive.review(&login(), Some(dir.path()), None).unwrap();
        assert!(review.missing.sets.is_empty());
        assert_eq!(review.added, 1);
        assert_eq!(review.imports.len(), 1);
        assert!(review.local_pp.contains_key("2000"));
        archive
            .save_snapshot(Some(dir.path()), None, &review, Default::default(), "")
            .unwrap();
        let hidden = dir.path().join("hidden-songs");
        fs::rename(&songs, &hidden).unwrap();
        let last = super::Snapshot::load(dir.path(), &login(), Some(dir.path()), None)
            .unwrap()
            .unwrap();
        assert_eq!(last.review.imports.len(), 1);
        assert_eq!(last.review.timeline, review.timeline);
        assert_eq!(last.review.missing, review.missing);
        assert_eq!(last.scores().count(), 1);
        assert!(
            super::Snapshot::load(dir.path(), &login(), None, Some(dir.path()))
                .unwrap()
                .is_none()
        );
        fs::rename(hidden, &songs).unwrap();
        let both = archive
            .review(&login(), Some(dir.path()), Some(&lazer))
            .unwrap();
        assert!(both.missing.sets.is_empty());
        assert_eq!(both.added, 1);
        let timeline = review.timeline.unwrap();
        assert!(timeline.partial);
        assert!(timeline.points.iter().any(|point| point.kept > 0.0));
        assert!(!dir.path().join("Data").exists());
    }

    #[test]
    fn only_a_valid_answer_for_the_owner_completes_a_difficulty() {
        let dir = tempfile::tempdir().unwrap();
        let mut archive = Archive::open(dir.path(), 1).unwrap();
        for bad in [scores(2), b"{}".to_vec()] {
            assert!(
                archive
                    .sync(
                        false,
                        |request| match request {
                            RestoreRequest::Maps(0) =>
                                Ok(serde_json::to_vec(&[map(10, "ranked", 1)]).unwrap()),
                            RestoreRequest::Scores(10) => Ok(bad.clone()),
                            _ => panic!(),
                        },
                        |_| {}
                    )
                    .is_err()
            );
            assert_eq!(
                archive.progress(),
                Progress::Scores {
                    done: 0,
                    total: 1,
                    found: 0
                }
            );
            assert!(archive.scores().is_empty());
        }
    }

    #[test]
    fn a_refresh_reports_page_offsets_even_when_all_maps_are_cached() {
        let dir = tempfile::tempdir().unwrap();
        let mut archive = Archive::open(dir.path(), 1).unwrap();
        let entries: Vec<_> = (10..211).map(|id| map(id, "graveyard", 1)).collect();
        for refresh in [false, true] {
            let mut offsets = Vec::new();
            archive
                .sync(
                    refresh,
                    |request| {
                        let RestoreRequest::Maps(offset) = request else {
                            panic!()
                        };
                        let from = offset as usize;
                        Ok(
                            serde_json::to_vec(&entries[from..(from + 100).min(entries.len())])
                                .unwrap(),
                        )
                    },
                    |progress| {
                        if let Progress::Maps(count) = progress {
                            offsets.push(count);
                        }
                    },
                )
                .unwrap();
            assert_eq!(offsets, [0, 100, 200]);
        }
    }

    #[test]
    fn repeated_index_pages_stop_the_run_before_any_score_request() {
        let dir = tempfile::tempdir().unwrap();
        let mut archive = Archive::open(dir.path(), 1).unwrap();
        let page: Vec<_> = (10..110).map(|id| map(id, "ranked", 1)).collect();
        let mut calls = 0;
        let error = archive
            .sync(
                false,
                |request| {
                    calls += 1;
                    assert!(matches!(request, RestoreRequest::Maps(0 | 100)));
                    Ok(serde_json::to_vec(&page).unwrap())
                },
                |_| {},
            )
            .unwrap_err();
        assert_eq!(calls, 2);
        assert!(error.to_string().contains("same page twice"));
        assert_eq!(archive.progress(), Progress::Maps(100));
    }

    #[test]
    fn a_page_boundary_survives_restart_and_unlisted_maps_never_trigger_scores() {
        let dir = tempfile::tempdir().unwrap();
        let open = || Archive::open(dir.path(), 1).unwrap();
        let mut first = open();
        let maps: Vec<_> = (10..110).map(|id| map(id, "graveyard", 1)).collect();
        assert!(
            first
                .sync(
                    false,
                    |request| match request {
                        RestoreRequest::Maps(0) => Ok(serde_json::to_vec(&maps).unwrap()),
                        RestoreRequest::Maps(100) => Err(ApiError::BusyToday),
                        _ => panic!(),
                    },
                    |_| {}
                )
                .is_err()
        );
        let mut again = open();
        again
            .sync(
                false,
                |request| {
                    assert_eq!(request, RestoreRequest::Maps(100));
                    Ok(b"[]".to_vec())
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(
            again.progress(),
            Progress::Scores {
                done: 0,
                total: 0,
                found: 0
            }
        );
    }
}
