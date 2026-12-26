use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use osu_formats::OsuDb;

use crate::ScannedReplay;
use crate::files::write_atomic;
use crate::pp::reference_mod_bits;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MapStatus {
    Ranked,
    Approved,
    Qualified,
    Loved,
    Pending,
    Wip,
    Graveyard,
    #[serde(other)]
    Unknown,
}

const NOT_CHECKED: u8 = 0;
const NOT_SUBMITTED: u8 = 1;

pub const RECHECK_AFTER: i64 = 7 * 24 * 60 * 60;

impl MapStatus {
    pub const fn gives_pp(self) -> bool {
        matches!(self, Self::Ranked | Self::Approved)
    }

    pub const fn can_change(self) -> bool {
        matches!(
            self,
            Self::Pending | Self::Qualified | Self::Wip | Self::Graveyard
        )
    }

    pub const fn from_osu_db(status: u8) -> Self {
        match status {
            2 => Self::Graveyard,
            4 => Self::Ranked,
            5 => Self::Approved,
            6 => Self::Qualified,
            7 => Self::Loved,
            _ => Self::Unknown,
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "ranked" => Self::Ranked,
            "approved" => Self::Approved,
            "qualified" => Self::Qualified,
            "loved" => Self::Loved,
            "pending" => Self::Pending,
            "wip" => Self::Wip,
            "graveyard" => Self::Graveyard,
            _ => Self::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct MapInfo {
    pub beatmap_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beatmapset_id: Option<u32>,
    pub status: MapStatus,
    pub ranked_at: Option<i64>,
    #[serde(default)]
    pub outdated: bool,
    #[serde(default)]
    pub checked_at: Option<i64>,
}

#[derive(Deserialize)]
struct CatalogFile {
    maps: HashMap<String, MapInfo>,
}

#[derive(Serialize)]
struct SavedCatalog<'a> {
    version: u32,
    maps: &'a HashMap<String, MapInfo>,
}

impl MapInfo {
    pub const fn unknown() -> Self {
        Self {
            beatmap_id: None,
            beatmapset_id: None,
            status: MapStatus::Unknown,
            ranked_at: None,
            outdated: false,
            checked_at: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapCatalog {
    maps: HashMap<String, MapInfo>,
    uploaded: HashMap<String, bool>,
}

#[derive(Debug, Error)]
pub enum CatalogError {
    #[error("cannot read map catalog {}", .path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("map catalog {} is not valid", .path.display())]
    Format {
        path: PathBuf,
        source: serde_json::Error,
    },
}

impl MapCatalog {
    pub fn load(path: &Path) -> Result<Self, CatalogError> {
        let data = fs::read(path).map_err(|source| CatalogError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let file: CatalogFile =
            serde_json::from_slice(&data).map_err(|source| CatalogError::Format {
                path: path.to_path_buf(),
                source,
            })?;
        Ok(Self {
            maps: file.maps,
            uploaded: HashMap::new(),
        })
    }

    pub fn save(&self, path: &Path) -> Result<(), CatalogError> {
        let io = |source| CatalogError::Io {
            path: path.to_path_buf(),
            source,
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io)?;
        }
        let file = SavedCatalog {
            version: 1,
            maps: &self.maps,
        };
        let data = serde_json::to_vec(&file).map_err(|source| CatalogError::Format {
            path: path.to_path_buf(),
            source,
        })?;
        write_atomic(path, &data).map_err(io)
    }

    pub fn from_osu_db(db: &OsuDb) -> Self {
        let mut catalog = Self::default();
        for beatmap in db.beatmaps.iter().filter(|beatmap| !beatmap.md5.is_empty()) {
            if beatmap.status != NOT_CHECKED {
                catalog
                    .uploaded
                    .entry(beatmap.md5.clone())
                    .or_insert(beatmap.status != NOT_SUBMITTED);
            }
            catalog
                .maps
                .entry(beatmap.md5.clone())
                .or_insert_with(|| MapInfo {
                    beatmap_id: (beatmap.beatmap_id > 0).then_some(beatmap.beatmap_id),
                    beatmapset_id: (beatmap.beatmapset_id > 0).then_some(beatmap.beatmapset_id),
                    status: MapStatus::from_osu_db(beatmap.status),
                    ranked_at: None,
                    outdated: false,
                    checked_at: None,
                });
        }
        catalog
    }

    pub fn from_table<'a>(
        table: &crate::map_table::MapTable,
        played: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let mut catalog = Self::default();
        for md5 in played {
            if let Some(map) = table.get(md5) {
                catalog
                    .maps
                    .entry(md5.to_ascii_lowercase())
                    .or_insert(MapInfo {
                        beatmap_id: Some(map.beatmap_id),
                        beatmapset_id: Some(map.beatmapset_id),
                        status: map.status,
                        ranked_at: map.ranked_at,
                        outdated: false,
                        checked_at: None,
                    });
            }
        }
        catalog
    }

    pub fn absorb(&mut self, other: MapCatalog) {
        self.maps.extend(other.maps);
    }

    pub fn merge_saved(&mut self, saved: MapCatalog) {
        for (md5, info) in saved.maps {
            match self.maps.get_mut(&md5) {
                Some(mine) if info.checked_at > mine.checked_at => *mine = info,
                Some(_) => {}
                None => {
                    self.maps.insert(md5, info);
                }
            }
        }
    }

    pub fn with_fallback(&self, fallback: &MapCatalog) -> MapCatalog {
        let mut known = self.clone();
        for (md5, uploaded) in &fallback.uploaded {
            known.uploaded.entry(md5.clone()).or_insert(*uploaded);
        }
        for (md5, info) in &fallback.maps {
            match known.maps.get_mut(md5) {
                Some(saved) if saved.status == MapStatus::Unknown && saved.checked_at.is_none() => {
                    *saved = info.clone();
                }
                Some(_) => {}
                None => {
                    known.maps.insert(md5.clone(), info.clone());
                }
            }
        }
        known
    }

    pub fn insert(&mut self, md5: String, info: MapInfo) {
        self.maps.insert(md5, info);
    }

    pub fn get(&self, md5: &str) -> Option<&MapInfo> {
        self.maps.get(md5)
    }

    pub fn uploaded(&self, md5: &str) -> Option<bool> {
        self.uploaded.get(md5).copied()
    }

    pub fn len(&self) -> usize {
        self.maps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.maps.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    pub md5: String,
    pub beatmap_id: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedMap {
    pub checksum: Option<String>,
    pub info: MapInfo,
}

pub trait MapSource {
    type Error;

    fn batch(&mut self, ids: &[u32]) -> Result<Vec<FetchedMap>, Self::Error>;
    fn lookup(&mut self, md5: &str) -> Result<Option<FetchedMap>, Self::Error>;

    fn batch_size(&self) -> usize {
        BATCH_SIZE
    }

    fn lookup_size(&self) -> usize {
        1
    }

    fn lookups(&mut self, md5s: &[String]) -> Result<Vec<Option<FetchedMap>>, Self::Error> {
        md5s.iter().map(|md5| self.lookup(md5)).collect()
    }

    fn set_name(&self, _set_id: u32) -> Option<String> {
        None
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FillReport {
    pub by_id: usize,
    pub by_md5: usize,
    pub outdated: usize,
    pub not_found: usize,
}

pub fn wanted(
    replays: &[ScannedReplay],
    catalog: &MapCatalog,
    local: &MapCatalog,
    local_saved: Option<i64>,
) -> Vec<Wanted> {
    let mut groups: HashMap<(&str, u32), usize> = HashMap::new();
    let mut hints: HashMap<&str, Option<u32>> = HashMap::new();
    let mut newest: HashMap<&str, i64> = HashMap::new();
    for replay in replays.iter().filter(|replay| replay.pp.is_some()) {
        let md5 = replay.header.beatmap_md5.as_str();
        let time = replay.header.unix_time();
        newest
            .entry(md5)
            .and_modify(|seen| *seen = (*seen).max(time))
            .or_insert(time);
        *groups
            .entry((md5, reference_mod_bits(replay.header.mods)))
            .or_default() += 1;
        let hint = replay
            .beatmap
            .as_ref()
            .and_then(|beatmap| beatmap.metadata.beatmap_id);
        let slot = hints.entry(md5).or_default();
        if slot.is_none() {
            *slot = hint;
        }
    }
    let repeated: HashSet<&str> = groups
        .iter()
        .filter(|(_, plays)| **plays >= 2)
        .map(|((md5, _), _)| *md5)
        .collect();
    let mut wanted: Vec<Wanted> = hints
        .into_iter()
        .filter(|(md5, _)| {
            let known_locally = local.get(md5).is_some()
                && local_saved
                    .is_none_or(|saved| newest.get(md5).is_none_or(|time| *time <= saved));
            catalog.get(md5).is_none() && (repeated.contains(md5) || !known_locally)
        })
        .map(|(md5, beatmap_id)| Wanted {
            md5: md5.to_owned(),
            beatmap_id,
        })
        .collect();
    wanted.sort_by(|a, b| a.md5.cmp(&b.md5));
    wanted
}

pub const BATCH_SIZE: usize = 50;

pub fn fill<S: MapSource + ?Sized>(
    catalog: &mut MapCatalog,
    wanted: &[Wanted],
    source: &mut S,
    now: i64,
    mut progress: impl FnMut(usize, usize),
) -> Result<FillReport, S::Error> {
    let mut report = FillReport::default();
    let mut ids: Vec<u32> = wanted.iter().filter_map(|item| item.beatmap_id).collect();
    ids.sort_unstable();
    ids.dedup();
    let size = source.batch_size();
    let group = source.lookup_size().max(1);
    let total = wanted.len();
    let asked: HashSet<&str> = wanted.iter().map(|item| item.md5.as_str()).collect();
    let mut matched: HashSet<String> = HashSet::new();
    progress(0, total);
    let mut fetched = Vec::new();
    for chunk in ids.chunks(size) {
        let answer = source.batch(chunk)?;
        matched.extend(
            answer
                .iter()
                .filter_map(|map| map.checksum.clone())
                .filter(|md5| asked.contains(md5.as_str())),
        );
        fetched.extend(answer);
        progress(matched.len(), total);
    }
    let mut done = matched.len();
    let by_checksum: HashMap<&str, &MapInfo> = fetched
        .iter()
        .filter_map(|map| Some((map.checksum.as_deref()?, &map.info)))
        .collect();
    let known_ids: HashMap<u32, &MapInfo> = fetched
        .iter()
        .filter_map(|map| Some((map.info.beatmap_id?, &map.info)))
        .collect();
    let mut unmatched = Vec::new();
    for item in wanted {
        match by_checksum.get(item.md5.as_str()) {
            Some(info) => {
                catalog.insert(
                    item.md5.clone(),
                    MapInfo {
                        checked_at: Some(now),
                        ..(*info).clone()
                    },
                );
                report.by_id += 1;
            }
            None => unmatched.push(item),
        }
    }
    for chunk in unmatched.chunks(group) {
        let md5s: Vec<String> = chunk.iter().map(|item| item.md5.clone()).collect();
        let answers = source.lookups(&md5s)?;
        done += chunk.len();
        progress(done, total);
        for (item, found) in chunk.iter().zip(answers) {
            let known = item.beatmap_id.and_then(|id| known_ids.get(&id));
            let info = match (found, known) {
                (Some(found), _) => {
                    report.by_md5 += 1;
                    found.info
                }
                (None, Some(info)) => {
                    report.outdated += 1;
                    MapInfo {
                        outdated: true,
                        ..(*info).clone()
                    }
                }
                (None, None) => {
                    report.not_found += 1;
                    MapInfo {
                        beatmap_id: None,
                        beatmapset_id: None,
                        status: MapStatus::Unknown,
                        ranked_at: None,
                        outdated: false,
                        checked_at: None,
                    }
                }
            };
            catalog.insert(
                item.md5.clone(),
                MapInfo {
                    checked_at: Some(now),
                    ..info
                },
            );
        }
    }
    Ok(report)
}

pub fn stale(catalog: &MapCatalog, now: i64) -> Vec<u32> {
    let mut ids: Vec<u32> = catalog
        .maps
        .values()
        .filter(|info| info.status.can_change())
        .filter(|info| info.checked_at.is_none_or(|at| now - at > RECHECK_AFTER))
        .filter_map(|info| info.beatmap_id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

pub fn refresh<S: MapSource + ?Sized>(
    catalog: &mut MapCatalog,
    ids: &[u32],
    source: &mut S,
    now: i64,
    mut progress: impl FnMut(usize, usize),
) -> Result<usize, S::Error> {
    let size = source.batch_size();
    let mut done = 0;
    progress(done, ids.len());
    let mut fetched = Vec::new();
    for chunk in ids.chunks(size) {
        fetched.extend(source.batch(chunk)?);
        done += chunk.len();
        progress(done, ids.len());
    }
    let by_id: HashMap<u32, &MapInfo> = fetched
        .iter()
        .filter_map(|map| Some((map.info.beatmap_id?, &map.info)))
        .collect();
    let mut changed = 0;
    for info in catalog.maps.values_mut() {
        let Some(id) = info.beatmap_id.filter(|id| ids.contains(id)) else {
            continue;
        };
        if let Some(found) = by_id.get(&id) {
            if info.status != found.status {
                changed += 1;
            }
            info.status = found.status;
            info.ranked_at = found.ranked_at;
            info.beatmapset_id = found.beatmapset_id.or(info.beatmapset_id);
        }
        info.checked_at = Some(now);
    }
    Ok(changed)
}

pub fn fill_set_ids<S: MapSource + ?Sized>(
    catalog: &mut MapCatalog,
    ids: &[u32],
    source: &mut S,
) -> Result<HashMap<u32, u32>, S::Error> {
    let mut sets = HashMap::new();
    for chunk in ids.chunks(source.batch_size()) {
        for map in source.batch(chunk)? {
            if let (Some(id), Some(set)) = (map.info.beatmap_id, map.info.beatmapset_id) {
                sets.insert(id, set);
            }
        }
    }
    for info in catalog.maps.values_mut() {
        if info.beatmapset_id.is_none()
            && let Some(set) = info.beatmap_id.and_then(|id| sets.get(&id))
        {
            info.beatmapset_id = Some(*set);
        }
    }
    Ok(sets)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use std::collections::HashMap;
    use std::path::PathBuf;

    use osu_formats::{BeatmapMetadata, DbBeatmap, Mods, OsuDb, ReplayHeader};

    use super::{
        BATCH_SIZE, CatalogError, FetchedMap, FillReport, MapCatalog, MapInfo, MapSource,
        MapStatus, RECHECK_AFTER, Wanted, fill, fill_set_ids, refresh, stale, wanted,
    };
    use crate::{LocalBeatmap, ScannedReplay};

    const CATALOG: &str = r#"{
        "version": 1,
        "maps": {
            "aaaa": {"beatmap_id": 11, "status": "ranked", "ranked_at": 1557000000},
            "bbbb": {"beatmap_id": 22, "status": "loved", "ranked_at": null},
            "cccc": {"beatmap_id": null, "status": "not found", "ranked_at": null}
        }
    }"#;

    fn in_db(md5: &str, status: u8, beatmap_id: u32, beatmapset_id: u32) -> DbBeatmap {
        DbBeatmap {
            md5: md5.to_owned(),
            status,
            beatmap_id,
            beatmapset_id,
            mode: 0,
            checked_ticks: 0,
        }
    }

    #[test]
    fn osu_db_statuses_become_catalog_statuses() {
        let expected = [
            (0, MapStatus::Unknown),
            (1, MapStatus::Unknown),
            (2, MapStatus::Graveyard),
            (3, MapStatus::Unknown),
            (4, MapStatus::Ranked),
            (5, MapStatus::Approved),
            (6, MapStatus::Qualified),
            (7, MapStatus::Loved),
        ];
        for (byte, status) in expected {
            assert_eq!(MapStatus::from_osu_db(byte), status, "{byte}");
        }
    }

    #[test]
    fn the_osu_db_gives_ids_and_statuses_but_no_ranked_date() {
        let db = OsuDb {
            version: 20_260_924,
            beatmaps: vec![
                in_db("aaaa", 4, 11, 21),
                in_db("", 4, 12, 22),
                in_db("bbbb", 7, 0, 0),
            ],
        };
        let catalog = MapCatalog::from_osu_db(&db);
        assert_eq!(catalog.len(), 2);
        assert_eq!(
            catalog.get("aaaa"),
            Some(&MapInfo {
                beatmap_id: Some(11),
                beatmapset_id: Some(21),
                status: MapStatus::Ranked,
                ranked_at: None,
                outdated: false,
                checked_at: None,
            })
        );
        let loved = catalog.get("bbbb").unwrap();
        assert_eq!((loved.beatmap_id, loved.beatmapset_id), (None, None));
        assert_eq!(loved.status, MapStatus::Loved);
    }

    #[test]
    fn the_osu_db_tells_which_maps_were_never_uploaded() {
        let local = MapCatalog::from_osu_db(&OsuDb {
            version: 20_260_924,
            beatmaps: (0..8)
                .map(|status| in_db(&format!("map {status}"), status, 0, 0))
                .collect(),
        });
        let said = |catalog: &MapCatalog| {
            (0..8)
                .map(|status| catalog.uploaded(&format!("map {status}")))
                .collect::<Vec<_>>()
        };
        let mut expected = vec![Some(true); 8];
        expected[0] = None;
        expected[1] = Some(false);
        assert_eq!(said(&local), expected);
        assert_eq!(said(&MapCatalog::default()), vec![None; 8]);
        let known = MapCatalog::default().with_fallback(&local);
        assert_eq!(said(&known), expected);
        assert_eq!(said(&known.with_fallback(&MapCatalog::default())), expected);
        assert_eq!(local.uploaded("unseen"), None);
    }

    #[test]
    fn checked_maps_win_over_the_osu_db() {
        let mut checked = MapCatalog::default();
        checked.insert(
            "aaaa".to_owned(),
            MapInfo {
                beatmap_id: Some(11),
                beatmapset_id: Some(21),
                status: MapStatus::Loved,
                ranked_at: None,
                outdated: false,
                checked_at: Some(100),
            },
        );
        let local = MapCatalog::from_osu_db(&OsuDb {
            version: 20_260_924,
            beatmaps: vec![in_db("aaaa", 4, 11, 21), in_db("cccc", 4, 31, 41)],
        });
        let known = checked.with_fallback(&local);
        assert_eq!(known.get("aaaa"), checked.get("aaaa"));
        assert_eq!(known.get("cccc"), local.get("cccc"));
        assert_eq!(known.len(), 2);
        assert_eq!(checked.len(), 1);
    }

    #[test]
    fn merging_a_saved_catalog_keeps_the_newer_check_of_each_map() {
        let checked = |id: u32, status: MapStatus, at: Option<i64>| MapInfo {
            checked_at: at,
            ..info(id, status)
        };
        let mut mine = MapCatalog::default();
        mine.insert("a".to_owned(), checked(1, MapStatus::Ranked, Some(10)));
        mine.insert("b".to_owned(), checked(2, MapStatus::Unknown, None));
        let mut saved = MapCatalog::default();
        saved.insert("a".to_owned(), checked(1, MapStatus::Loved, Some(5)));
        saved.insert("b".to_owned(), checked(2, MapStatus::Graveyard, Some(7)));
        saved.insert("c".to_owned(), checked(3, MapStatus::Ranked, None));
        mine.merge_saved(saved);
        let statuses: Vec<MapStatus> = ["a", "b", "c"]
            .iter()
            .map(|md5| mine.get(md5).unwrap().status)
            .collect();
        assert_eq!(
            statuses,
            [MapStatus::Ranked, MapStatus::Graveyard, MapStatus::Ranked]
        );
    }

    #[test]
    fn absorbing_a_catalog_takes_all_its_maps() {
        let mut saved = MapCatalog::default();
        saved.insert(
            "a".to_owned(),
            MapInfo {
                checked_at: None,
                ..MapInfo::unknown()
            },
        );
        saved.insert(
            "b".to_owned(),
            MapInfo {
                checked_at: None,
                ..MapInfo::unknown()
            },
        );
        let mut found = MapCatalog::default();
        found.insert(
            "b".to_owned(),
            MapInfo {
                checked_at: Some(5),
                ..MapInfo::unknown()
            },
        );
        found.insert(
            "c".to_owned(),
            MapInfo {
                checked_at: Some(6),
                ..MapInfo::unknown()
            },
        );
        saved.absorb(found);
        assert_eq!(saved.len(), 3);
        assert_eq!(saved.get("b").unwrap().checked_at, Some(5));
        assert_eq!(saved.get("c").unwrap().checked_at, Some(6));
        assert_eq!(saved.get("a").unwrap().checked_at, None);
    }

    #[test]
    fn only_an_unknown_status_nobody_checked_gives_way_to_the_osu_db() {
        let unknown = |checked_at: Option<i64>| MapInfo {
            beatmap_id: Some(11),
            beatmapset_id: None,
            status: MapStatus::Unknown,
            ranked_at: None,
            outdated: false,
            checked_at,
        };
        let mut saved = MapCatalog::default();
        saved.insert("imported".to_owned(), unknown(None));
        saved.insert("not found".to_owned(), unknown(Some(100)));
        let local = MapCatalog::from_osu_db(&OsuDb {
            version: 20_260_924,
            beatmaps: vec![in_db("imported", 4, 11, 21), in_db("not found", 4, 12, 22)],
        });
        let known = saved.with_fallback(&local);
        assert_eq!(known.get("imported"), local.get("imported"));
        assert_eq!(known.get("not found"), saved.get("not found"));
    }

    #[test]
    fn loads_maps_by_md5() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("maps.json");
        fs::write(&path, CATALOG).unwrap();
        let catalog = MapCatalog::load(&path).unwrap();
        assert_eq!(catalog.len(), 3);
        assert_eq!(
            catalog.get("aaaa"),
            Some(&MapInfo {
                beatmap_id: Some(11),
                beatmapset_id: None,
                status: MapStatus::Ranked,
                ranked_at: Some(1557000000),
                outdated: false,
                checked_at: None,
            })
        );
        assert_eq!(catalog.get("cccc").unwrap().status, MapStatus::Unknown);
        assert_eq!(catalog.get("dddd"), None);
    }

    #[test]
    fn only_ranked_and_approved_maps_give_pp() {
        let giving: Vec<_> = [
            MapStatus::Ranked,
            MapStatus::Approved,
            MapStatus::Qualified,
            MapStatus::Loved,
            MapStatus::Pending,
            MapStatus::Wip,
            MapStatus::Graveyard,
            MapStatus::Unknown,
        ]
        .into_iter()
        .filter(|status| status.gives_pp())
        .collect();
        assert_eq!(giving, [MapStatus::Ranked, MapStatus::Approved]);
    }

    #[test]
    fn unreadable_or_invalid_catalog_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing.json");
        assert!(
            matches!(MapCatalog::load(&missing), Err(CatalogError::Io { path, .. }) if path == missing)
        );
        let broken = dir.path().join("broken.json");
        fs::write(&broken, "{").unwrap();
        assert!(matches!(
            MapCatalog::load(&broken),
            Err(CatalogError::Format { .. })
        ));
    }

    fn replay(md5: &str, mods: u32, pp: Option<f64>, beatmap_id: Option<u32>) -> ScannedReplay {
        ScannedReplay {
            file_name: format!("{md5}-{mods}.osr"),
            score_page: None,
            header: ReplayHeader {
                mode: 0,
                version: 20190906,
                beatmap_md5: md5.into(),
                player_name: "Lemon".into(),
                replay_md5: String::new(),
                count_300: 100,
                count_100: 0,
                count_50: 0,
                count_geki: 0,
                count_katu: 0,
                count_miss: 0,
                score: 1,
                max_combo: 100,
                perfect: false,
                mods: Mods::from_bits(mods),
                timestamp_ticks: 0,
                lazer: None,
            },
            beatmap: Some(LocalBeatmap {
                path: PathBuf::from(md5),
                metadata: BeatmapMetadata {
                    beatmap_id,
                    ..BeatmapMetadata::default()
                },
            }),
            pp,
        }
    }

    fn info(id: u32, status: MapStatus) -> MapInfo {
        MapInfo {
            beatmap_id: Some(id),
            beatmapset_id: None,
            status,
            ranked_at: Some(1_400_000_000),
            outdated: false,
            checked_at: None,
        }
    }

    #[derive(Default)]
    struct FakeSource {
        batch: Vec<FetchedMap>,
        lookups: HashMap<String, FetchedMap>,
        batch_calls: Vec<Vec<u32>>,
        lookup_calls: Vec<String>,
        size: Option<usize>,
        group: Option<usize>,
        groups: Vec<Vec<String>>,
    }

    impl MapSource for FakeSource {
        type Error = ();

        fn batch_size(&self) -> usize {
            self.size.unwrap_or(BATCH_SIZE)
        }

        fn lookup_size(&self) -> usize {
            self.group.unwrap_or(1)
        }

        fn lookups(&mut self, md5s: &[String]) -> Result<Vec<Option<FetchedMap>>, ()> {
            self.groups.push(md5s.to_vec());
            md5s.iter().map(|md5| self.lookup(md5)).collect()
        }

        fn batch(&mut self, ids: &[u32]) -> Result<Vec<FetchedMap>, ()> {
            self.batch_calls.push(ids.to_vec());
            Ok(self.batch.clone())
        }

        fn lookup(&mut self, md5: &str) -> Result<Option<FetchedMap>, ()> {
            self.lookup_calls.push(md5.into());
            Ok(self.lookups.get(md5).cloned())
        }
    }

    #[test]
    fn status_names_follow_the_api() {
        assert_eq!(MapStatus::from_name("ranked"), MapStatus::Ranked);
        assert_eq!(MapStatus::from_name("loved"), MapStatus::Loved);
        assert_eq!(MapStatus::from_name("graveyard"), MapStatus::Graveyard);
        assert_eq!(MapStatus::from_name("something new"), MapStatus::Unknown);
    }

    #[test]
    fn a_map_played_after_osu_db_was_last_saved_is_asked_about() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("local.json");
        std::fs::write(
            &path,
            r#"{"version":1,"maps":{"f":{"beatmap_id":66,"status":"loved","ranked_at":null}}}"#,
        )
        .unwrap();
        let local = MapCatalog::load(&path).unwrap();
        let mut late = replay("f", 0, Some(100.0), Some(66));
        late.header.timestamp_ticks = ReplayHeader::ticks_at(2_000_000);
        let asked = |saved: Option<i64>| {
            wanted(
                std::slice::from_ref(&late),
                &MapCatalog::default(),
                &local,
                saved,
            )
            .into_iter()
            .map(|item| item.md5)
            .collect::<Vec<_>>()
        };
        assert_eq!(asked(Some(1_000_000)), ["f"]);
        assert!(asked(Some(3_000_000)).is_empty());
        assert!(asked(None).is_empty());
    }

    #[test]
    fn wanted_lists_maps_with_lost_chances_and_maps_osu_db_does_not_know() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("maps.json");
        std::fs::write(
            &path,
            r#"{"version":1,"maps":{"c":{"beatmap_id":3,"status":"ranked","ranked_at":null}}}"#,
        )
        .unwrap();
        let catalog = MapCatalog::load(&path).unwrap();
        let local_path = dir.path().join("local.json");
        std::fs::write(
            &local_path,
            r#"{"version":1,"maps":{"a":{"beatmap_id":11,"status":"ranked","ranked_at":null},"f":{"beatmap_id":66,"status":"loved","ranked_at":null}}}"#,
        )
        .unwrap();
        let local = MapCatalog::load(&local_path).unwrap();
        let replays = [
            replay("a", 0, Some(100.0), Some(11)),
            replay("a", 0, Some(90.0), Some(11)),
            replay("b", 0, Some(100.0), Some(22)),
            replay("b", 8, Some(90.0), Some(22)),
            replay("c", 0, Some(100.0), Some(3)),
            replay("c", 0, Some(90.0), Some(3)),
            replay("d", 0, Some(100.0), None),
            replay("d", 0, None, None),
            replay("e", 4, Some(100.0), None),
            replay("e", 0, Some(90.0), None),
            replay("f", 0, Some(100.0), Some(66)),
            replay("g", 0, None, Some(77)),
        ];
        assert_eq!(
            wanted(&replays, &catalog, &local, None),
            [
                Wanted {
                    md5: "a".into(),
                    beatmap_id: Some(11)
                },
                Wanted {
                    md5: "b".into(),
                    beatmap_id: Some(22)
                },
                Wanted {
                    md5: "d".into(),
                    beatmap_id: None
                },
                Wanted {
                    md5: "e".into(),
                    beatmap_id: None
                },
            ]
        );
    }
    #[test]
    fn fill_matches_batches_by_checksum_and_falls_back_to_lookup() {
        let mut source = FakeSource {
            batch: vec![
                FetchedMap {
                    checksum: Some("a".into()),
                    info: info(11, MapStatus::Ranked),
                },
                FetchedMap {
                    checksum: Some("newer version".into()),
                    info: info(22, MapStatus::Ranked),
                },
            ],
            lookups: HashMap::from([(
                "b".to_string(),
                FetchedMap {
                    checksum: Some("b".into()),
                    info: info(222, MapStatus::Loved),
                },
            )]),
            ..FakeSource::default()
        };
        let wanted = [
            Wanted {
                md5: "a".into(),
                beatmap_id: Some(11),
            },
            Wanted {
                md5: "b".into(),
                beatmap_id: Some(22),
            },
            Wanted {
                md5: "c".into(),
                beatmap_id: None,
            },
        ];
        let mut catalog = MapCatalog::default();
        let report = fill(&mut catalog, &wanted, &mut source, NOW, |_, _| {}).unwrap();
        assert_eq!(
            report,
            FillReport {
                by_id: 1,
                by_md5: 1,
                outdated: 0,
                not_found: 1
            }
        );
        assert_eq!(source.batch_calls, [vec![11, 22]]);
        assert_eq!(source.lookup_calls, ["b", "c"]);
        assert_eq!(
            catalog.get("a"),
            Some(&MapInfo {
                checked_at: Some(NOW),
                ..info(11, MapStatus::Ranked)
            })
        );
        assert_eq!(
            catalog.get("b"),
            Some(&MapInfo {
                checked_at: Some(NOW),
                ..info(222, MapStatus::Loved)
            })
        );
        assert_eq!(catalog.get("c").unwrap().status, MapStatus::Unknown);
    }

    #[test]
    fn old_version_of_a_known_map_keeps_the_map_status() {
        let mut source = FakeSource {
            batch: vec![FetchedMap {
                checksum: Some("current version".into()),
                info: info(33, MapStatus::Ranked),
            }],
            ..FakeSource::default()
        };
        let wanted = [Wanted {
            md5: "old version".into(),
            beatmap_id: Some(33),
        }];
        let mut catalog = MapCatalog::default();
        let report = fill(&mut catalog, &wanted, &mut source, NOW, |_, _| {}).unwrap();
        assert_eq!(report.outdated, 1);
        assert_eq!(source.lookup_calls, ["old version"]);
        assert_eq!(
            catalog.get("old version"),
            Some(&MapInfo {
                outdated: true,
                checked_at: Some(NOW),
                ..info(33, MapStatus::Ranked)
            })
        );
    }

    #[test]
    fn saved_catalog_loads_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("maps.json");
        let mut catalog = MapCatalog::default();
        catalog.insert("a".into(), info(11, MapStatus::Ranked));
        catalog.save(&path).unwrap();
        let loaded = MapCatalog::load(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded.get("a"), Some(&info(11, MapStatus::Ranked)));
    }

    #[test]
    fn set_numbers_are_filled_in_only_where_they_are_missing() {
        let mut catalog = MapCatalog::default();
        catalog.insert("old".into(), info(11, MapStatus::Ranked));
        catalog.insert(
            "known".into(),
            MapInfo {
                beatmapset_id: Some(7),
                ..info(12, MapStatus::Ranked)
            },
        );
        let mut source = FakeSource {
            batch: vec![
                FetchedMap {
                    checksum: Some("old".into()),
                    info: MapInfo {
                        beatmapset_id: Some(5),
                        ..info(11, MapStatus::Loved)
                    },
                },
                FetchedMap {
                    checksum: Some("known".into()),
                    info: MapInfo {
                        beatmapset_id: Some(9),
                        ..info(12, MapStatus::Ranked)
                    },
                },
            ],
            size: Some(1),
            ..FakeSource::default()
        };
        let sets = fill_set_ids(&mut catalog, &[11, 12], &mut source).unwrap();
        assert_eq!(source.batch_calls, [vec![11], vec![12]]);
        assert_eq!(sets.get(&11), Some(&5));
        assert_eq!(catalog.get("old").unwrap().beatmapset_id, Some(5));
        assert_eq!(catalog.get("old").unwrap().status, MapStatus::Ranked);
        assert_eq!(catalog.get("known").unwrap().beatmapset_id, Some(7));
    }

    #[test]
    fn an_old_catalog_without_set_numbers_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("maps.json");
        fs::write(
            &path,
            r#"{"version":1,"maps":{"a":{"beatmap_id":11,"status":"ranked","ranked_at":1400000000}}}"#,
        )
        .unwrap();
        let loaded = MapCatalog::load(&path).unwrap();
        assert_eq!(loaded.get("a").unwrap().beatmapset_id, None);
        let mut known = loaded.clone();
        known.insert(
            "b".into(),
            MapInfo {
                beatmapset_id: Some(3),
                ..info(12, MapStatus::Ranked)
            },
        );
        known.save(&path).unwrap();
        assert_eq!(
            MapCatalog::load(&path)
                .unwrap()
                .get("b")
                .unwrap()
                .beatmapset_id,
            Some(3)
        );
    }

    const NOW: i64 = 1_800_000_000;

    fn entry(id: u32, status: MapStatus, checked_at: Option<i64>) -> MapInfo {
        MapInfo {
            beatmap_id: Some(id),
            beatmapset_id: None,
            status,
            ranked_at: None,
            outdated: false,
            checked_at,
        }
    }

    #[test]
    fn final_and_unknown_statuses_are_never_stale() {
        let mut catalog = MapCatalog::default();
        let statuses = [
            MapStatus::Ranked,
            MapStatus::Approved,
            MapStatus::Loved,
            MapStatus::Unknown,
        ];
        for (id, status) in (1..).zip(statuses) {
            catalog.insert(format!("m{id}"), entry(id, status, None));
        }
        assert!(stale(&catalog, NOW).is_empty());
    }

    #[test]
    fn a_catalog_without_checked_at_counts_as_stale() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("maps.json");
        fs::write(
            &path,
            r#"{"version":1,"maps":{"m":{"beatmap_id":5,"status":"graveyard","ranked_at":null}}}"#,
        )
        .unwrap();
        assert_eq!(stale(&MapCatalog::load(&path).unwrap(), NOW), [5]);
    }

    #[test]
    fn a_week_old_check_is_stale_and_a_day_old_one_is_not() {
        let mut catalog = MapCatalog::default();
        catalog.insert(
            "old".into(),
            entry(1, MapStatus::Graveyard, Some(NOW - RECHECK_AFTER - 1)),
        );
        catalog.insert(
            "new".into(),
            entry(2, MapStatus::Graveyard, Some(NOW - 86_400)),
        );
        assert_eq!(stale(&catalog, NOW), [1]);
    }

    #[test]
    fn refresh_updates_status_and_ranked_date() {
        let mut catalog = MapCatalog::default();
        catalog.insert("m".into(), entry(5, MapStatus::Graveyard, None));
        let mut source = FakeSource {
            batch: vec![FetchedMap {
                checksum: Some("m".into()),
                info: MapInfo {
                    ranked_at: Some(1_700_000_000),
                    ..entry(5, MapStatus::Ranked, None)
                },
            }],
            ..FakeSource::default()
        };
        assert_eq!(
            refresh(&mut catalog, &[5], &mut source, NOW, |_, _| {}).unwrap(),
            1
        );
        let info = catalog.get("m").unwrap();
        assert_eq!(
            (info.status, info.ranked_at, info.checked_at),
            (MapStatus::Ranked, Some(1_700_000_000), Some(NOW))
        );
    }

    #[test]
    fn fill_records_when_it_checked() {
        let mut source = FakeSource {
            batch: vec![FetchedMap {
                checksum: Some("a".into()),
                info: info(11, MapStatus::Ranked),
            }],
            ..FakeSource::default()
        };
        let mut catalog = MapCatalog::default();
        let wanted = [Wanted {
            md5: "a".into(),
            beatmap_id: Some(11),
        }];
        fill(&mut catalog, &wanted, &mut source, NOW, |_, _| {}).unwrap();
        assert_eq!(catalog.get("a").unwrap().checked_at, Some(NOW));
    }

    fn wanted_ids(count: u32) -> Vec<Wanted> {
        (1..=count)
            .map(|id| Wanted {
                md5: format!("m{id}"),
                beatmap_id: Some(id),
            })
            .collect()
    }

    #[test]
    fn fill_asks_for_at_most_50_maps_per_request() {
        let mut source = FakeSource::default();
        let mut catalog = MapCatalog::default();
        fill(&mut catalog, &wanted_ids(51), &mut source, NOW, |_, _| {}).unwrap();
        let sizes: Vec<usize> = source.batch_calls.iter().map(Vec::len).collect();
        assert_eq!(sizes, [50, 1]);
    }

    #[test]
    fn fill_and_refresh_ask_as_many_maps_as_the_source_takes() {
        let mut source = FakeSource {
            size: Some(3),
            ..FakeSource::default()
        };
        fill(
            &mut MapCatalog::default(),
            &wanted_ids(7),
            &mut source,
            NOW,
            |_, _| {},
        )
        .unwrap();
        let ids: Vec<u32> = (1..=7).collect();
        refresh(
            &mut MapCatalog::default(),
            &ids,
            &mut source,
            NOW,
            |_, _| {},
        )
        .unwrap();
        let sizes: Vec<usize> = source.batch_calls.iter().map(Vec::len).collect();
        assert_eq!(sizes, [3, 3, 1, 3, 3, 1]);
    }

    #[test]
    fn fill_asks_md5s_in_groups_of_the_source_lookup_size() {
        let found = FetchedMap {
            checksum: Some("b".into()),
            info: info(22, MapStatus::Ranked),
        };
        let mut source = FakeSource {
            lookups: HashMap::from([("b".to_owned(), found)]),
            group: Some(2),
            ..FakeSource::default()
        };
        let wanted: Vec<Wanted> = ["a", "b", "c"]
            .into_iter()
            .map(|md5| Wanted {
                md5: md5.into(),
                beatmap_id: None,
            })
            .collect();
        let mut catalog = MapCatalog::default();
        let mut steps = Vec::new();
        let report = fill(&mut catalog, &wanted, &mut source, NOW, |done, total| {
            steps.push((done, total))
        })
        .unwrap();
        assert_eq!(source.groups, [vec!["a", "b"], vec!["c"]]);
        assert_eq!(steps, [(0, 3), (2, 3), (3, 3)]);
        assert_eq!((report.by_md5, report.not_found), (1, 2));
        assert_eq!(catalog.get("b").unwrap().beatmap_id, Some(22));
    }

    #[test]
    fn fill_reports_progress_in_maps_after_every_request() {
        let mut source = FakeSource {
            batch: vec![
                FetchedMap {
                    checksum: Some("a".into()),
                    info: info(11, MapStatus::Ranked),
                },
                FetchedMap {
                    checksum: Some("newer b".into()),
                    info: info(22, MapStatus::Ranked),
                },
            ],
            ..FakeSource::default()
        };
        let wanted = [
            Wanted {
                md5: "a".into(),
                beatmap_id: Some(11),
            },
            Wanted {
                md5: "b".into(),
                beatmap_id: Some(22),
            },
            Wanted {
                md5: "c".into(),
                beatmap_id: None,
            },
        ];
        let mut steps = Vec::new();
        fill(
            &mut MapCatalog::default(),
            &wanted,
            &mut source,
            NOW,
            |done, total| steps.push((done, total)),
        )
        .unwrap();
        assert_eq!(steps, [(0, 3), (1, 3), (2, 3), (3, 3)]);
    }

    #[test]
    fn refresh_asks_for_at_most_50_maps_per_request_and_reports_each() {
        let mut catalog = MapCatalog::default();
        for id in 1..=51 {
            catalog.insert(format!("m{id}"), entry(id, MapStatus::Graveyard, None));
        }
        let ids: Vec<u32> = (1..=51).collect();
        let mut source = FakeSource::default();
        let mut steps = Vec::new();
        refresh(&mut catalog, &ids, &mut source, NOW, |done, total| {
            steps.push((done, total))
        })
        .unwrap();
        let sizes: Vec<usize> = source.batch_calls.iter().map(Vec::len).collect();
        assert_eq!(sizes, [50, 1]);
        assert_eq!(steps, [(0, 51), (50, 51), (51, 51)]);
    }
}
