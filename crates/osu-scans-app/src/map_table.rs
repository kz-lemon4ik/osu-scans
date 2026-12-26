use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use osu_scans_core::files::write_atomic;
use osu_scans_core::map_table::{FILE_NAME, MapTable};
use osu_scans_core::missing::MissingMaps;

use crate::updates::Download;
use crate::{online, setup, shared};

const TIMEOUT: Duration = Duration::from_secs(60);
const LIMIT: u64 = 16 << 20;
const NEWER_AFTER: i64 = 32 * 24 * 60 * 60;
const ASK_AGAIN_AFTER: i64 = 24 * 60 * 60;
const ASK_STALE_AFTER: i64 = 7 * 24 * 60 * 60;

#[derive(Debug, PartialEq, Eq)]
pub enum Refresh {
    Kept,
    Fetched(usize),
    Failed(String),
}

pub fn table_file() -> Option<PathBuf> {
    setup::cache_root().map(|root| root.join(FILE_NAME))
}

pub fn table_url(server: &str) -> String {
    format!("{}/dl/maps/{FILE_NAME}", server.trim_end_matches('/'))
}

pub fn update(path: &Path, now: i64) -> Refresh {
    let mut agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .user_agent(online::USER_AGENT)
        .build()
        .into();
    refresh(path, &mut agent, &table_url(&shared::server_url()), now)
}

pub fn note(refresh: &Refresh) -> Option<String> {
    match refresh {
        Refresh::Kept => None,
        Refresh::Fetched(count) => Some(format!("the map table was updated: {count} maps")),
        Refresh::Failed(error) => Some(format!("could not update the map table: {error}")),
    }
}

pub fn name_sets(missing: &mut MissingMaps, path: Option<&Path>) {
    if let Some(table) = path.and_then(load) {
        missing.name(|set| {
            table
                .set(set)
                .filter(|found| !found.title.is_empty())
                .map(|found| found.title.clone())
        });
        missing.mark_download_disabled(|set| {
            table.set(set).is_some_and(|found| found.download_disabled)
        });
    }
}

pub fn load(path: &Path) -> Option<MapTable> {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| MapTable::parse(&bytes).ok())
}

pub fn refresh(path: &Path, download: &mut dyn Download, url: &str, now: i64) -> Refresh {
    if let Some(table) = load(path) {
        let written = std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_secs() as i64);
        let age = now.saturating_sub(table.made_at);
        let fresh = (-ASK_AGAIN_AFTER..NEWER_AFTER).contains(&age);
        let wait = if age >= NEWER_AFTER {
            ASK_STALE_AFTER
        } else {
            ASK_AGAIN_AFTER
        };
        if fresh || now.saturating_sub(written) < wait {
            return Refresh::Kept;
        }
    }
    let bytes = match download.bytes(url, LIMIT) {
        Ok(bytes) => bytes,
        Err(error) => return Refresh::Failed(format!("{error:#}")),
    };
    let table = match MapTable::parse(&bytes) {
        Ok(table) => table,
        Err(error) => return Refresh::Failed(error.to_string()),
    };
    if let Some(dir) = path.parent()
        && let Err(error) = std::fs::create_dir_all(dir)
    {
        return Refresh::Failed(format!("cannot create {}: {error}", dir.display()));
    }
    match write_atomic(path, &bytes) {
        Ok(()) => Refresh::Fetched(table.len()),
        Err(error) => Refresh::Failed(format!("cannot write {}: {error}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::Path;

    use anyhow::{Result, anyhow};
    use osu_scans_core::map_table::{MapTable, TableMap, TableSet};
    use osu_scans_core::maps::MapStatus;

    use osu_scans_core::missing::{MissingMaps, MissingSet};

    use super::{LIMIT, Refresh, load, name_sets, note, refresh, table_url};
    use crate::pipeline::unix_now;
    use crate::updates::Download;

    const DAY: i64 = 24 * 60 * 60;
    const URL: &str = "http://127.0.0.1:9/dl/maps/osu-maps-v1.bin";

    fn table(made_at: i64, beatmap_id: u32) -> MapTable {
        MapTable::new(
            made_at,
            vec![TableMap {
                md5: [0xab; 16],
                beatmap_id,
                beatmapset_id: 9,
                status: MapStatus::Ranked,
                ranked_at: Some(1_500_000_000),
            }],
        )
    }

    struct Fake {
        answer: Result<Vec<u8>, String>,
        calls: Cell<usize>,
    }

    impl Fake {
        fn serving(bytes: Vec<u8>) -> Self {
            Self {
                answer: Ok(bytes),
                calls: Cell::new(0),
            }
        }

        fn failing() -> Self {
            Self {
                answer: Err("the server did not answer".into()),
                calls: Cell::new(0),
            }
        }
    }

    impl Download for Fake {
        fn bytes(&mut self, url: &str, limit: u64) -> Result<Vec<u8>> {
            assert_eq!(url, URL);
            assert_eq!(limit, LIMIT);
            self.calls.set(self.calls.get() + 1);
            self.answer.clone().map_err(|text| anyhow!(text))
        }
    }

    fn stored(dir: &Path, made_at: i64) -> std::path::PathBuf {
        let path = dir.join("osu-maps.bin");
        std::fs::write(&path, table(made_at, 1).to_bytes()).unwrap();
        path
    }

    #[test]
    fn the_table_lives_next_to_the_release_mirror_of_the_server() {
        assert_eq!(table_url("http://127.0.0.1:9/"), URL);
        assert_eq!(
            table_url("https://osu.scans.moe"),
            "https://osu.scans.moe/dl/maps/osu-maps-v1.bin"
        );
        assert!(super::table_file().is_none_or(|path| path.ends_with("osu-maps-v1.bin")));
        assert_eq!(note(&Refresh::Kept), None);
        assert_eq!(
            note(&Refresh::Fetched(5)).as_deref(),
            Some("the map table was updated: 5 maps")
        );
    }

    #[test]
    fn a_missing_table_is_downloaded_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache").join("osu-maps.bin");
        let now = unix_now();
        let mut fake = Fake::serving(table(now - DAY, 7).to_bytes());
        assert_eq!(refresh(&path, &mut fake, URL, now), Refresh::Fetched(1));
        assert_eq!(fake.calls.get(), 1);
        assert_eq!(load(&path), Some(table(now - DAY, 7)));
    }

    #[test]
    fn a_recent_table_is_used_without_asking() {
        let dir = tempfile::tempdir().unwrap();
        let now = unix_now();
        let path = stored(dir.path(), now - 3 * DAY);
        let mut fake = Fake::failing();
        assert_eq!(refresh(&path, &mut fake, URL, now + 2 * DAY), Refresh::Kept);
        assert_eq!(fake.calls.get(), 0);
    }

    #[test]
    fn an_old_table_is_replaced_but_asked_for_once_a_week_at_most() {
        let dir = tempfile::tempdir().unwrap();
        let now = unix_now();
        for made_at in [now - 40 * DAY, i64::MIN] {
            let path = stored(dir.path(), made_at);
            let mut fake = Fake::serving(table(now - 2 * DAY, 8).to_bytes());
            assert_eq!(refresh(&path, &mut fake, URL, now), Refresh::Kept);
            assert_eq!(refresh(&path, &mut fake, URL, now + 2 * DAY), Refresh::Kept);
            assert_eq!(fake.calls.get(), 0);
            assert_eq!(
                refresh(&path, &mut fake, URL, now + 8 * DAY),
                Refresh::Fetched(1)
            );
            assert_eq!(fake.calls.get(), 1);
            assert_eq!(load(&path), Some(table(now - 2 * DAY, 8)));
        }
    }

    #[test]
    fn a_table_made_in_the_future_counts_as_old() {
        let dir = tempfile::tempdir().unwrap();
        let now = unix_now();
        for made_at in [now + 40 * DAY, i64::MAX] {
            let path = stored(dir.path(), made_at);
            let mut fake = Fake::serving(table(now - DAY, 9).to_bytes());
            assert_eq!(
                refresh(&path, &mut fake, URL, now + 2 * DAY),
                Refresh::Fetched(1),
                "{made_at}"
            );
            assert_eq!(load(&path), Some(table(now - DAY, 9)));
        }
    }

    #[test]
    fn missing_sets_take_their_titles_from_the_table() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("osu-maps.bin");
        let titled = table(unix_now(), 1).with_sets([(
            9,
            TableSet {
                title: "Kenji Ninuma - DISCO PRINCE".to_owned(),
                download_disabled: true,
            },
        )]);
        std::fs::write(&path, titled.to_bytes()).unwrap();
        let set = |set_id: u32| MissingSet {
            set_id,
            beatmap_ids: Vec::new(),
            md5s: vec!["a".repeat(32)],
            plays: 1,
        };
        let mut missing = MissingMaps {
            sets: vec![set(9), set(10)],
            ..MissingMaps::default()
        };
        name_sets(&mut missing, Some(&dir.path().join("missing.bin")));
        assert!(missing.titles.is_empty());
        name_sets(&mut missing, None);
        assert!(missing.titles.is_empty());
        name_sets(&mut missing, Some(&path));
        assert_eq!(missing.title(9), Some("Kenji Ninuma - DISCO PRINCE"));
        assert_eq!(missing.title(10), None);
        assert!(missing.is_download_disabled(9));
        assert!(!missing.is_download_disabled(10));
    }

    #[test]
    fn a_failed_or_broken_download_keeps_the_stored_table() {
        let dir = tempfile::tempdir().unwrap();
        let now = unix_now();
        let path = stored(dir.path(), now - 40 * DAY);
        let mut failing = Fake::failing();
        assert!(matches!(
            refresh(&path, &mut failing, URL, now + 8 * DAY),
            Refresh::Failed(text) if text.contains("did not answer")
        ));
        let mut broken = Fake::serving(b"not a table".to_vec());
        assert!(matches!(
            refresh(&path, &mut broken, URL, now + 8 * DAY),
            Refresh::Failed(_)
        ));
        assert_eq!(load(&path), Some(table(now - 40 * DAY, 1)));
    }
}
