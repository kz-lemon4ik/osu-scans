use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use std::collections::{BTreeMap, BTreeSet};

use md5::{Digest, Md5};
use osu_formats::BeatmapMetadata;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::files::write_atomic;
use crate::lost;
use crate::maps::{MapCatalog, MapInfo, MapSource, MapStatus};
use crate::songs::hex;
use crate::{LocalBeatmap, ScannedReplay};

pub trait OsuFiles {
    type Error;

    fn download(&mut self, beatmap_id: u32) -> Result<Vec<u8>, Self::Error>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MissingReport {
    pub maps: usize,
    pub cached: usize,
    pub downloaded: usize,
    pub not_found: usize,
    pub mismatched: usize,
}

#[derive(Debug, Error)]
pub enum MissingError<E> {
    #[error(transparent)]
    Source(E),
    #[error("cannot write {}", .path.display())]
    Cache { path: PathBuf, source: io::Error },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingSet {
    pub set_id: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub beatmap_ids: Vec<u32>,
    pub md5s: Vec<String>,
    pub plays: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnlistedMap {
    pub md5: String,
    pub beatmap_id: Option<u32>,
    pub plays: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingMaps {
    pub sets: Vec<MissingSet>,
    pub unknown: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unlisted: Vec<UnlistedMap>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub titles: BTreeMap<u32, String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub download_disabled: BTreeSet<u32>,
}

impl MissingMaps {
    pub fn title(&self, set_id: u32) -> Option<&str> {
        self.titles.get(&set_id).map(String::as_str)
    }

    pub fn is_download_disabled(&self, set_id: u32) -> bool {
        self.download_disabled.contains(&set_id)
    }

    pub fn mark_download_disabled(&mut self, disabled: impl Fn(u32) -> bool) {
        for set in &self.sets {
            if disabled(set.set_id) {
                self.download_disabled.insert(set.set_id);
            }
        }
    }

    pub fn name(&mut self, title: impl Fn(u32) -> Option<String>) {
        for set in &self.sets {
            if !self.titles.contains_key(&set.set_id)
                && let Some(found) = title(set.set_id)
            {
                self.titles.insert(set.set_id, found);
            }
        }
    }
}

pub fn missing_sets(
    replays: &[ScannedReplay],
    catalog: &MapCatalog,
    osu_dir: &Path,
    songs: &Path,
) -> MissingMaps {
    let mut sets: BTreeMap<u32, (BTreeSet<&str>, usize)> = BTreeMap::new();
    let mut unknown: BTreeMap<&str, (Option<u32>, usize)> = BTreeMap::new();
    for replay in replays {
        if replay.file_name.starts_with(crate::lazer_store::PREFIX) {
            continue;
        }
        if replay
            .beatmap
            .as_ref()
            .is_some_and(|beatmap| osu_dir.join(&beatmap.path).starts_with(songs))
        {
            continue;
        }
        let md5 = replay.header.beatmap_md5.as_str();
        let info = catalog.get(md5);
        match info.and_then(|info| info.beatmapset_id) {
            Some(set_id) => {
                let (md5s, plays) = sets.entry(set_id).or_default();
                md5s.insert(md5);
                *plays += 1;
            }
            None => {
                let hint = info.and_then(|info| info.beatmap_id).or_else(|| {
                    replay
                        .beatmap
                        .as_ref()
                        .and_then(|beatmap| beatmap.metadata.beatmap_id)
                });
                let (id, plays) = unknown.entry(md5).or_default();
                *id = id.or(hint);
                *plays += 1;
            }
        }
    }
    let mut unlisted: Vec<UnlistedMap> = unknown
        .iter()
        .filter(|(md5, (id, _))| {
            catalog
                .get(md5)
                .is_none_or(|info| info.checked_at.is_none() || id.is_some())
        })
        .map(|(md5, (id, plays))| UnlistedMap {
            md5: (*md5).to_owned(),
            beatmap_id: *id,
            plays: *plays,
        })
        .collect();
    unlisted.sort_by(|a, b| b.plays.cmp(&a.plays).then(a.md5.cmp(&b.md5)));
    MissingMaps {
        sets: sorted_sets(
            sets.into_iter()
                .map(|(set_id, (md5s, plays))| MissingSet {
                    set_id,
                    beatmap_ids: Vec::new(),
                    md5s: md5s.into_iter().map(str::to_owned).collect(),
                    plays,
                })
                .collect(),
        ),
        unknown: unknown.len(),
        unlisted,
        titles: BTreeMap::new(),
        download_disabled: BTreeSet::new(),
    }
}

fn sorted_sets(mut sets: Vec<MissingSet>) -> Vec<MissingSet> {
    sets.sort_by(|a, b| b.plays.cmp(&a.plays).then(a.set_id.cmp(&b.set_id)));
    sets
}

pub fn merge_found(missing: &MissingMaps, catalog: &MapCatalog) -> MissingMaps {
    let mut ids: BTreeMap<u32, Vec<u32>> = missing
        .sets
        .iter()
        .map(|s| (s.set_id, s.beatmap_ids.clone()))
        .collect();
    let mut sets: BTreeMap<u32, (BTreeSet<String>, usize)> = missing
        .sets
        .iter()
        .map(|set| (set.set_id, (set.md5s.iter().cloned().collect(), set.plays)))
        .collect();
    let mut unlisted = Vec::new();
    let mut found = 0;
    for map in &missing.unlisted {
        let info = catalog.get(&map.md5);
        match info.and_then(|info| info.beatmapset_id) {
            Some(set_id) => {
                let (md5s, plays) = sets.entry(set_id).or_default();
                md5s.insert(map.md5.clone());
                *plays += map.plays;
                found += 1;
            }
            None if info.is_some_and(|info| info.checked_at.is_some()) => {}
            None => unlisted.push(map.clone()),
        }
    }
    MissingMaps {
        sets: sorted_sets(
            sets.into_iter()
                .map(|(set_id, (md5s, plays))| MissingSet {
                    set_id,
                    beatmap_ids: ids.remove(&set_id).unwrap_or_default(),
                    md5s: md5s.into_iter().collect(),
                    plays,
                })
                .collect(),
        ),
        unknown: missing.unknown.saturating_sub(found),
        unlisted,
        titles: missing.titles.clone(),
        download_disabled: missing.download_disabled.clone(),
    }
}

pub fn missing_maps(replays: &[ScannedReplay], catalog: &MapCatalog) -> Vec<String> {
    let without_file = replays.iter().filter(|replay| replay.beatmap.is_none());
    lost::candidate_maps(without_file)
        .into_iter()
        .filter(|md5| {
            !catalog
                .get(md5)
                .is_some_and(|info| info.status == MapStatus::Unknown && info.beatmap_id.is_none())
        })
        .map(str::to_owned)
        .collect()
}

pub fn fetch_missing<E, S: MapSource<Error = E> + OsuFiles<Error = E> + ?Sized>(
    md5s: &[String],
    replays: &mut [ScannedReplay],
    catalog: &mut MapCatalog,
    cache_dir: &Path,
    source: &mut S,
    now: i64,
    mut progress: impl FnMut(usize, usize),
) -> Result<MissingReport, MissingError<E>> {
    let mut report = MissingReport::default();
    progress(0, md5s.len());
    for (done, md5) in md5s.iter().enumerate() {
        if !is_md5(md5) {
            progress(done + 1, md5s.len());
            continue;
        }
        report.maps += 1;
        let path = cache_dir.join(format!("{md5}.osu"));
        let cached = fs::read(&path).ok().filter(|bytes| md5_hex(bytes) == *md5);
        let bytes = match cached {
            Some(bytes) => {
                report.cached += 1;
                Some(bytes)
            }
            None => download(md5, &path, catalog, source, now, &mut report)?,
        };
        if let Some(bytes) = bytes {
            attach(replays, md5, &path, &bytes);
        }
        progress(done + 1, md5s.len());
    }
    Ok(report)
}

fn download<E, S: MapSource<Error = E> + OsuFiles<Error = E> + ?Sized>(
    md5: &str,
    path: &Path,
    catalog: &mut MapCatalog,
    source: &mut S,
    now: i64,
    report: &mut MissingReport,
) -> Result<Option<Vec<u8>>, MissingError<E>> {
    let found = source.lookup(md5).map_err(MissingError::Source)?;
    let Some((beatmap_id, found)) = found.and_then(|map| Some((map.info.beatmap_id?, map))) else {
        if catalog
            .get(md5)
            .is_none_or(|known| known.beatmap_id.is_none())
        {
            record(
                catalog,
                md5,
                MapInfo {
                    beatmap_id: None,
                    beatmapset_id: None,
                    status: MapStatus::Unknown,
                    ranked_at: None,
                    outdated: false,
                    checked_at: Some(now),
                },
            );
        }
        report.not_found += 1;
        return Ok(None);
    };
    record(
        catalog,
        md5,
        MapInfo {
            checked_at: Some(now),
            ..found.info
        },
    );
    let bytes = source.download(beatmap_id).map_err(MissingError::Source)?;
    if md5_hex(&bytes) != md5 {
        report.mismatched += 1;
        return Ok(None);
    }
    let cache_error = |source| MissingError::Cache {
        path: path.to_path_buf(),
        source,
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(cache_error)?;
    }
    write_atomic(path, &bytes).map_err(cache_error)?;
    report.downloaded += 1;
    Ok(Some(bytes))
}

fn record(catalog: &mut MapCatalog, md5: &str, info: MapInfo) {
    let newer = catalog
        .get(md5)
        .is_some_and(|known| known.checked_at > info.checked_at);
    if !newer {
        catalog.insert(md5.to_owned(), info);
    }
}

fn is_md5(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn attach(replays: &mut [ScannedReplay], md5: &str, path: &Path, bytes: &[u8]) {
    let metadata = BeatmapMetadata::parse(bytes);
    let missing = replays
        .iter_mut()
        .filter(|replay| replay.beatmap.is_none() && replay.header.beatmap_md5 == md5);
    for replay in missing {
        replay.beatmap = Some(LocalBeatmap {
            path: path.to_path_buf(),
            metadata: metadata.clone(),
        });
    }
}

pub fn md5_hex(bytes: &[u8]) -> String {
    hex(Md5::digest(bytes).as_slice())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;

    use md5::{Digest, Md5};
    use osu_formats::{BeatmapMetadata, Mods, ReplayHeader};

    use super::*;
    use crate::lost::SCORE_V1_END;
    use crate::maps::{FetchedMap, MapCatalog, MapInfo, MapSource, MapStatus};
    use crate::songs::hex;
    use crate::{LocalBeatmap, ScannedReplay};

    const NOW: i64 = 1_800_000_000;
    const GONE: &str = "0123456789abcdef0123456789abcdef";

    const MAP: &[u8] = b"osu file format v14\r\n\r\n[Metadata]\r\nTitle:T\r\nArtist:A\r\nCreator:c\r\nVersion:v\r\nBeatmapID:5\r\nBeatmapSetID:1\r\n";

    fn md5_of(bytes: &[u8]) -> String {
        hex(Md5::digest(bytes).as_slice())
    }

    #[derive(Default)]
    struct Fake {
        maps: HashMap<String, u32>,
        files: HashMap<u32, Vec<u8>>,
        calls: Vec<String>,
    }

    impl MapSource for Fake {
        type Error = String;

        fn batch(&mut self, _ids: &[u32]) -> Result<Vec<FetchedMap>, String> {
            Ok(Vec::new())
        }

        fn lookup(&mut self, md5: &str) -> Result<Option<FetchedMap>, String> {
            self.calls.push(format!("lookup {md5}"));
            Ok(self.maps.get(md5).map(|&id| FetchedMap {
                checksum: Some(md5.into()),
                info: MapInfo {
                    beatmap_id: Some(id),
                    beatmapset_id: None,
                    status: MapStatus::Ranked,
                    ranked_at: None,
                    outdated: false,
                    checked_at: None,
                },
            }))
        }
    }

    impl OsuFiles for Fake {
        type Error = String;

        fn download(&mut self, beatmap_id: u32) -> Result<Vec<u8>, String> {
            self.calls.push(format!("download {beatmap_id}"));
            Ok(self.files.get(&beatmap_id).cloned().unwrap_or_default())
        }
    }

    fn replay(md5: &str) -> ScannedReplay {
        ScannedReplay {
            file_name: "r.osr".into(),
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
                score: 1_000_000,
                max_combo: 100,
                perfect: false,
                mods: Mods::from_bits(0),
                timestamp_ticks: 0,
                lazer: None,
            },
            beatmap: None,
            pp: None,
        }
    }

    fn set(md5: &str, beatmapset_id: Option<u32>) -> (String, MapInfo) {
        (
            md5.to_owned(),
            MapInfo {
                beatmap_id: Some(1),
                beatmapset_id,
                status: MapStatus::Ranked,
                ranked_at: None,
                outdated: false,
                checked_at: None,
            },
        )
    }

    fn info(
        beatmap_id: Option<u32>,
        beatmapset_id: Option<u32>,
        checked_at: Option<i64>,
    ) -> MapInfo {
        MapInfo {
            beatmap_id,
            beatmapset_id,
            status: if beatmapset_id.is_some() {
                MapStatus::Ranked
            } else {
                MapStatus::Unknown
            },
            ranked_at: None,
            outdated: false,
            checked_at,
        }
    }

    #[test]
    fn stable_downloads_ignore_replays_stored_in_lazer_even_after_import() {
        let catalog = MapCatalog::default();
        let mut imported = replay("imported");
        imported.file_name = format!("lazer/{}", "a".repeat(64));
        let check = |rows: &[ScannedReplay]| {
            missing_sets(rows, &catalog, Path::new("/osu"), Path::new("/osu/Songs"))
        };
        assert_eq!(
            check(std::slice::from_ref(&imported)),
            super::MissingMaps::default()
        );
        let mixed = check(&[imported, replay("stable")]);
        assert_eq!(mixed.unknown, 1);
        assert_eq!(mixed.unlisted[0].md5, "stable");
    }

    #[test]
    fn maps_worth_a_lookup_are_listed_with_their_plays() {
        let mut catalog = MapCatalog::default();
        catalog.insert("imported".into(), info(Some(5), None, None));
        catalog.insert("not found".into(), info(None, None, Some(100)));
        catalog.insert("set unknown".into(), info(Some(7), None, Some(100)));
        let replays = [
            replay("new"),
            replay("new"),
            replay("imported"),
            replay("not found"),
            replay("set unknown"),
        ];
        let missing = missing_sets(
            &replays,
            &catalog,
            Path::new("/osu"),
            Path::new("/osu/Songs"),
        );
        assert!(missing.sets.is_empty());
        assert_eq!(missing.unknown, 4);
        assert_eq!(
            missing.unlisted,
            [
                UnlistedMap {
                    md5: "new".into(),
                    beatmap_id: None,
                    plays: 2,
                },
                UnlistedMap {
                    md5: "imported".into(),
                    beatmap_id: Some(5),
                    plays: 1,
                },
                UnlistedMap {
                    md5: "set unknown".into(),
                    beatmap_id: Some(7),
                    plays: 1,
                },
            ]
        );
    }

    #[test]
    fn found_sets_join_the_list_and_the_rest_stays_unknown() {
        let unlisted = |md5: &str, plays: usize| UnlistedMap {
            md5: md5.into(),
            beatmap_id: None,
            plays,
        };
        let missing = MissingMaps {
            sets: vec![MissingSet {
                set_id: 10,
                beatmap_ids: Vec::new(),
                md5s: vec!["a".into()],
                plays: 1,
            }],
            unknown: 4,
            unlisted: vec![
                unlisted("x", 2),
                unlisted("y", 3),
                unlisted("gone", 1),
                unlisted("later", 1),
            ],
            titles: [(10, "Camellia - Ghost".to_owned())].into(),
            download_disabled: [10].into(),
        };
        let mut catalog = MapCatalog::default();
        catalog.insert("x".into(), info(Some(1), Some(10), Some(100)));
        catalog.insert("y".into(), info(Some(2), Some(20), Some(100)));
        catalog.insert("gone".into(), info(None, None, Some(100)));
        let merged = merge_found(&missing, &catalog);
        assert_eq!(
            merged.sets,
            [
                MissingSet {
                    set_id: 10,
                    beatmap_ids: Vec::new(),
                    md5s: vec!["a".into(), "x".into()],
                    plays: 3,
                },
                MissingSet {
                    set_id: 20,
                    beatmap_ids: Vec::new(),
                    md5s: vec!["y".into()],
                    plays: 3,
                },
            ]
        );
        assert_eq!(merged.unknown, 2);
        assert_eq!(merged.unlisted, [unlisted("later", 1)]);
        assert_eq!(merged.title(10), Some("Camellia - Ghost"));
        assert_eq!(merged.title(20), None);
        assert!(merged.is_download_disabled(10));
        assert!(!merged.is_download_disabled(20));
    }

    #[test]
    fn sets_are_named_once_and_only_while_they_are_missing() {
        let mut missing = MissingMaps {
            sets: vec![
                MissingSet {
                    set_id: 10,
                    beatmap_ids: Vec::new(),
                    md5s: vec!["a".into()],
                    plays: 1,
                },
                MissingSet {
                    set_id: 20,
                    beatmap_ids: Vec::new(),
                    md5s: vec!["b".into()],
                    plays: 1,
                },
            ],
            titles: [(10, "Kept".to_owned())].into(),
            ..MissingMaps::default()
        };
        missing.name(|set| Some(format!("Set {set}")));
        missing.mark_download_disabled(|set| set == 20 || set == 30);
        assert!(!missing.is_download_disabled(10));
        assert!(missing.is_download_disabled(20));
        assert!(!missing.is_download_disabled(30));
        assert_eq!(missing.title(10), Some("Kept"));
        assert_eq!(missing.title(20), Some("Set 20"));
        assert_eq!(missing.title(30), None);
        let saved = serde_json::to_value(MissingMaps::default()).unwrap();
        assert!(saved.get("titles").is_none());
        assert!(saved.get("download_disabled").is_none());
    }

    #[test]
    fn maps_that_are_not_in_songs_are_grouped_by_their_set() {
        let songs = Path::new("/osu/Songs");
        let mut catalog = MapCatalog::default();
        for (md5, info) in [
            set("a", Some(10)),
            set("b", Some(10)),
            set("c", Some(20)),
            set("d", None),
            set("f", Some(30)),
        ] {
            catalog.insert(md5, info);
        }
        let in_cache = |md5: &str| {
            let mut played = replay(md5);
            played.beatmap = Some(LocalBeatmap {
                path: PathBuf::from("/cache/maps").join(format!("{md5}.osu")),
                metadata: BeatmapMetadata::default(),
            });
            played
        };
        let mut in_songs = replay("c");
        in_songs.beatmap = Some(LocalBeatmap {
            path: songs.join("20 Artist - Title").join("c.osu"),
            metadata: BeatmapMetadata::default(),
        });
        let replays = [
            replay("a"),
            replay("a"),
            in_cache("b"),
            in_songs,
            replay("d"),
            replay("e"),
            replay("f"),
        ];
        let missing = missing_sets(&replays, &catalog, Path::new("/osu"), songs);
        assert_eq!(
            missing.sets,
            [
                MissingSet {
                    set_id: 10,
                    beatmap_ids: Vec::new(),
                    md5s: vec!["a".into(), "b".into()],
                    plays: 3,
                },
                MissingSet {
                    set_id: 30,
                    beatmap_ids: Vec::new(),
                    md5s: vec!["f".into()],
                    plays: 1,
                },
            ]
        );
        assert_eq!(missing.unknown, 2);
    }

    #[test]
    fn a_map_in_songs_inside_the_osu_folder_is_not_missing() {
        let mut catalog = MapCatalog::default();
        let (md5, info) = set("c", Some(20));
        catalog.insert(md5, info);
        let mut in_songs = replay("c");
        in_songs.beatmap = Some(LocalBeatmap {
            path: PathBuf::from("Songs")
                .join("20 Artist - Title")
                .join("c.osu"),
            metadata: BeatmapMetadata::default(),
        });
        let missing = missing_sets(
            &[in_songs],
            &catalog,
            Path::new("/osu"),
            Path::new("/osu/Songs"),
        );
        assert_eq!(missing, MissingMaps::default());
    }

    fn scored(md5: &str, score: u32) -> ScannedReplay {
        let mut replay = replay(md5);
        replay.header.score = score;
        replay
    }

    fn in_songs(md5: &str, score: u32) -> ScannedReplay {
        let mut replay = scored(md5, score);
        replay.beatmap = Some(LocalBeatmap {
            path: format!("Songs/{md5}.osu").into(),
            metadata: BeatmapMetadata::default(),
        });
        replay
    }

    fn fetch(
        md5s: &[&str],
        replays: &mut [ScannedReplay],
        catalog: &mut MapCatalog,
        cache: &Path,
        fake: &mut Fake,
    ) -> MissingReport {
        let md5s: Vec<String> = md5s.iter().map(|md5| md5.to_string()).collect();
        fetch_missing(&md5s, replays, catalog, cache, fake, NOW, |_, _| {}).unwrap()
    }

    #[test]
    fn only_maps_that_can_hold_a_lost_play_are_looked_up() {
        let mut hidden = scored("other_mods", 900_000);
        hidden.header.mods = Mods::from_bits(8);
        let mut late = scored("late", 900_000);
        late.header.timestamp_ticks = (SCORE_V1_END + 1) * 10_000_000 + 621_355_968_000_000_000;
        let replays = [
            replay("single"),
            replay("pair"),
            scored("pair", 900_000),
            replay("same_score"),
            replay("same_score"),
            replay("other_mods"),
            hidden,
            replay("late"),
            late,
        ];
        assert_eq!(missing_maps(&replays, &MapCatalog::default()), ["pair"]);
    }

    #[test]
    fn maps_in_songs_are_not_looked_up() {
        let replays = [
            in_songs("local", 1_000_000),
            in_songs("local", 900_000),
            replay("missing"),
            scored("missing", 900_000),
        ];
        assert_eq!(missing_maps(&replays, &MapCatalog::default()), ["missing"]);
    }

    #[test]
    fn downloads_the_map_of_a_replay_missing_from_songs() {
        let cache = tempfile::tempdir().unwrap();
        let md5 = md5_of(MAP);
        let mut fake = Fake::default();
        fake.maps.insert(md5.clone(), 5);
        fake.files.insert(5, MAP.to_vec());
        let mut replays = [replay(&md5)];
        let report = fetch(
            &[&md5],
            &mut replays,
            &mut MapCatalog::default(),
            cache.path(),
            &mut fake,
        );
        let path = cache.path().join(format!("{md5}.osu"));
        let beatmap = replays[0].beatmap.as_ref().unwrap();
        assert_eq!(beatmap.path, path);
        assert_eq!(beatmap.metadata.title, "T");
        assert!(path.is_file());
        assert_eq!((report.maps, report.downloaded), (1, 1));
    }

    #[test]
    fn a_cached_file_needs_no_request() {
        let cache = tempfile::tempdir().unwrap();
        let md5 = md5_of(MAP);
        fs::write(cache.path().join(format!("{md5}.osu")), MAP).unwrap();
        let mut fake = Fake::default();
        let mut replays = [replay(&md5)];
        let report = fetch(
            &[&md5],
            &mut replays,
            &mut MapCatalog::default(),
            cache.path(),
            &mut fake,
        );
        assert!(fake.calls.is_empty());
        assert_eq!(report.cached, 1);
        assert!(replays[0].beatmap.is_some());
    }

    #[test]
    fn a_damaged_cached_file_is_downloaded_again() {
        let cache = tempfile::tempdir().unwrap();
        let md5 = md5_of(MAP);
        let path = cache.path().join(format!("{md5}.osu"));
        fs::write(&path, &MAP[..20]).unwrap();
        let mut fake = Fake::default();
        fake.maps.insert(md5.clone(), 5);
        fake.files.insert(5, MAP.to_vec());
        let mut replays = [replay(&md5)];
        let report = fetch(
            &[&md5],
            &mut replays,
            &mut MapCatalog::default(),
            cache.path(),
            &mut fake,
        );
        assert_eq!((report.cached, report.downloaded), (0, 1));
        assert_eq!(fs::read(&path).unwrap(), MAP);
        assert_eq!(replays[0].beatmap.as_ref().unwrap().metadata.title, "T");
    }

    #[test]
    fn a_map_gone_from_the_server_is_remembered() {
        let cache = tempfile::tempdir().unwrap();
        let mut fake = Fake::default();
        let mut catalog = MapCatalog::default();
        let mut replays = [replay(GONE), scored(GONE, 900_000)];
        assert_eq!(missing_maps(&replays, &catalog), [GONE]);
        let report = fetch(&[GONE], &mut replays, &mut catalog, cache.path(), &mut fake);
        assert_eq!(report.not_found, 1);
        let info = catalog.get(GONE).unwrap();
        assert_eq!((info.beatmap_id, info.status), (None, MapStatus::Unknown));
        assert!(missing_maps(&replays, &catalog).is_empty());
    }

    #[test]
    fn a_changed_map_is_not_attached() {
        let cache = tempfile::tempdir().unwrap();
        let md5 = md5_of(MAP);
        let mut fake = Fake::default();
        fake.maps.insert(md5.clone(), 5);
        fake.files.insert(5, b"osu file format v14\r\n".to_vec());
        let mut replays = [replay(&md5)];
        let report = fetch(
            &[&md5],
            &mut replays,
            &mut MapCatalog::default(),
            cache.path(),
            &mut fake,
        );
        assert!(replays[0].beatmap.is_none());
        assert_eq!(report.mismatched, 1);
        assert!(!cache.path().join(format!("{md5}.osu")).exists());
    }

    #[test]
    fn progress_is_reported_for_every_map() {
        let cache = tempfile::tempdir().unwrap();
        let md5 = md5_of(MAP);
        let mut fake = Fake::default();
        fake.maps.insert(md5.clone(), 5);
        fake.files.insert(5, MAP.to_vec());
        let mut replays = [replay(&md5), replay(GONE)];
        let mut done = Vec::new();
        fetch_missing(
            &[md5, GONE.into()],
            &mut replays,
            &mut MapCatalog::default(),
            cache.path(),
            &mut fake,
            NOW,
            |count, total| done.push((count, total)),
        )
        .unwrap();
        assert_eq!(done, [(0, 2), (1, 2), (2, 2)]);
    }

    fn old_entry(checked_at: Option<i64>) -> MapInfo {
        MapInfo {
            beatmap_id: Some(5),
            beatmapset_id: None,
            status: MapStatus::Ranked,
            ranked_at: Some(1_500_000_000),
            outdated: true,
            checked_at,
        }
    }

    #[test]
    fn a_map_gone_from_the_server_keeps_an_older_known_entry() {
        let cache = tempfile::tempdir().unwrap();
        let mut catalog = MapCatalog::default();
        catalog.insert(GONE.into(), old_entry(Some(NOW - 100)));
        let mut replays = [replay(GONE)];
        fetch(
            &[GONE],
            &mut replays,
            &mut catalog,
            cache.path(),
            &mut Fake::default(),
        );
        assert_eq!(catalog.get(GONE), Some(&old_entry(Some(NOW - 100))));
    }

    #[test]
    fn a_lookup_never_replaces_a_newer_entry() {
        let cache = tempfile::tempdir().unwrap();
        let mut fake = Fake::default();
        fake.maps.insert(GONE.into(), 9);
        let mut catalog = MapCatalog::default();
        catalog.insert(GONE.into(), old_entry(Some(NOW + 100)));
        let mut replays = [replay(GONE)];
        fetch(&[GONE], &mut replays, &mut catalog, cache.path(), &mut fake);
        assert_eq!(catalog.get(GONE), Some(&old_entry(Some(NOW + 100))));
    }

    #[test]
    fn entries_added_by_check_carry_the_time_they_were_checked() {
        let cache = tempfile::tempdir().unwrap();
        let md5 = md5_of(MAP);
        let mut fake = Fake::default();
        fake.maps.insert(md5.clone(), 5);
        fake.files.insert(5, MAP.to_vec());
        let mut catalog = MapCatalog::default();
        let mut replays = [replay(&md5), replay(GONE)];
        fetch(
            &[&md5, GONE],
            &mut replays,
            &mut catalog,
            cache.path(),
            &mut fake,
        );
        assert_eq!(catalog.get(&md5).unwrap().checked_at, Some(NOW));
        assert_eq!(catalog.get(GONE).unwrap().checked_at, Some(NOW));
    }

    #[test]
    fn a_hash_that_is_not_32_hex_characters_never_reaches_the_cache_path() {
        let root = tempfile::tempdir().unwrap();
        let cache = root.path().join("cache");
        fs::create_dir(&cache).unwrap();
        fs::write(root.path().join("secret.osu"), MAP).unwrap();
        let mut fake = Fake::default();
        let mut catalog = MapCatalog::default();
        let bad = ["../secret", "short", "0123456789abcdef0123456789abcdeg"];
        let mut replays: Vec<ScannedReplay> = bad.iter().map(|md5| replay(md5)).collect();
        let report = fetch(&bad, &mut replays, &mut catalog, &cache, &mut fake);
        assert!(fake.calls.is_empty(), "{:?}", fake.calls);
        assert_eq!(report.maps, 0);
        assert!(replays.iter().all(|replay| replay.beatmap.is_none()));
        assert!(catalog.is_empty());
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
    }
}
