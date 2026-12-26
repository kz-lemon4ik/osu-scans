use std::path::Path;

use anyhow::{Context, Result};
use osu_scans_core::maps::{self, MapCatalog, MapSource, Wanted};
use osu_scans_core::missing::{MissingMaps, merge_found};

pub struct Found<E> {
    pub catalog: MapCatalog,
    pub missing: MissingMaps,
    pub error: Option<E>,
}

const GROUP: usize = 20;

pub fn find_sets<E>(
    missing: &MissingMaps,
    source: &mut dyn MapSource<Error = E>,
    now: i64,
    progress: &mut dyn FnMut(usize, usize),
    keep: &mut dyn FnMut(&MapCatalog, &MissingMaps),
) -> Found<E> {
    let wanted: Vec<Wanted> = missing
        .unlisted
        .iter()
        .map(|map| Wanted {
            md5: map.md5.clone(),
            beatmap_id: map.beatmap_id,
        })
        .collect();
    let mut catalog = MapCatalog::default();
    let mut left = missing.clone();
    for (index, group) in wanted.chunks(GROUP).enumerate() {
        let asked = index * GROUP;
        let filled = maps::fill(&mut catalog, group, source, now, |done, _| {
            progress(asked + done, wanted.len());
        });
        left = merge_found(missing, &catalog);
        left.name(|set_id| source.set_name(set_id));
        keep(&catalog, &left);
        if let Err(error) = filled {
            return Found {
                catalog,
                missing: left,
                error: Some(error),
            };
        }
    }
    Found {
        catalog,
        missing: left,
        error: None,
    }
}

pub fn save_found(path: &Path, found: &MapCatalog) -> Result<()> {
    let mut catalog = if path.is_file() {
        MapCatalog::load(path)?
    } else {
        MapCatalog::default()
    };
    catalog.absorb(found.clone());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    }
    catalog.save(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use osu_scans_core::maps::{FetchedMap, MapCatalog, MapInfo, MapSource, MapStatus};
    use osu_scans_core::missing::{MissingMaps, MissingSet, UnlistedMap};

    use super::{find_sets, save_found};

    fn nothing(_: &MapCatalog, _: &MissingMaps) {}

    struct Osu {
        broken_after: usize,
        asked: usize,
    }

    fn found(md5: &str, beatmap_id: u32, beatmapset_id: u32) -> FetchedMap {
        FetchedMap {
            checksum: Some(md5.to_owned()),
            info: MapInfo {
                beatmap_id: Some(beatmap_id),
                beatmapset_id: Some(beatmapset_id),
                status: MapStatus::Ranked,
                ranked_at: None,
                outdated: false,
                checked_at: None,
            },
        }
    }

    impl MapSource for Osu {
        type Error = String;

        fn batch(&mut self, ids: &[u32]) -> Result<Vec<FetchedMap>, String> {
            Ok(ids
                .iter()
                .filter(|id| **id == 5)
                .map(|_| found("imported", 5, 50))
                .collect())
        }

        fn lookup(&mut self, md5: &str) -> Result<Option<FetchedMap>, String> {
            self.asked += 1;
            if self.asked > self.broken_after {
                return Err("osu! did not answer".to_owned());
            }
            Ok((md5 == "x").then(|| found("x", 9, 90)))
        }

        fn set_name(&self, set_id: u32) -> Option<String> {
            Some(format!("Name of {set_id}"))
        }
    }

    fn unlisted(md5: &str, beatmap_id: Option<u32>, plays: usize) -> UnlistedMap {
        UnlistedMap {
            md5: md5.to_owned(),
            beatmap_id,
            plays,
        }
    }

    fn missing() -> MissingMaps {
        MissingMaps {
            sets: Vec::new(),
            unknown: 3,
            unlisted: vec![
                unlisted("x", None, 2),
                unlisted("y", None, 1),
                unlisted("imported", Some(5), 1),
            ],
            titles: Default::default(),
            download_disabled: Default::default(),
        }
    }

    #[test]
    fn sets_are_found_by_id_and_by_md5_and_the_rest_stays_unknown() {
        let mut osu = Osu {
            broken_after: usize::MAX,
            asked: 0,
        };
        let mut seen = Vec::new();
        let mut progress = |done, total| seen.push((done, total));
        let result = find_sets(&missing(), &mut osu, 100, &mut progress, &mut nothing);
        assert_eq!(result.error, None);
        assert_eq!(
            result.missing.sets,
            [
                MissingSet {
                    set_id: 90,
                    beatmap_ids: Vec::new(),
                    md5s: vec!["x".into()],
                    plays: 2,
                },
                MissingSet {
                    set_id: 50,
                    beatmap_ids: Vec::new(),
                    md5s: vec!["imported".into()],
                    plays: 1,
                },
            ]
        );
        assert_eq!(result.missing.unknown, 1);
        assert!(result.missing.unlisted.is_empty());
        assert_eq!(result.catalog.len(), 3);
        assert_eq!(seen.last(), Some(&(3, 3)));
    }

    #[test]
    fn found_sets_take_the_names_the_source_knows() {
        let mut osu = Osu {
            broken_after: 1,
            asked: 0,
        };
        let mut before = missing();
        before.titles.insert(50, "Kept - Name".to_owned());
        let mut kept = Vec::new();
        let result = find_sets(
            &before,
            &mut osu,
            100,
            &mut |_, _| {},
            &mut |_, missing: &MissingMaps| kept.push(missing.titles.clone()),
        );
        let named = [
            (50, "Kept - Name".to_owned()),
            (90, "Name of 90".to_owned()),
        ]
        .into();
        assert_eq!(result.missing.titles, named);
        assert_eq!(kept.last(), Some(&named));
    }

    #[test]
    fn a_search_that_breaks_keeps_the_maps_it_did_not_reach() {
        let mut osu = Osu {
            broken_after: 1,
            asked: 0,
        };
        let result = find_sets(&missing(), &mut osu, 100, &mut |_, _| {}, &mut nothing);
        assert_eq!(result.error.as_deref(), Some("osu! did not answer"));
        assert_eq!(result.missing.sets.len(), 2);
        assert_eq!(result.missing.unlisted, [unlisted("y", None, 1)]);
    }

    struct Server {
        groups: Vec<usize>,
        broken_at: usize,
    }

    impl MapSource for Server {
        type Error = String;

        fn batch(&mut self, ids: &[u32]) -> Result<Vec<FetchedMap>, String> {
            self.groups.push(ids.len());
            Ok(Vec::new())
        }

        fn lookup(&mut self, _: &str) -> Result<Option<FetchedMap>, String> {
            unreachable!("the maps are asked in groups")
        }

        fn lookup_size(&self) -> usize {
            200
        }

        fn lookups(&mut self, md5s: &[String]) -> Result<Vec<Option<FetchedMap>>, String> {
            self.groups.push(md5s.len());
            if self.groups.len() > self.broken_at {
                return Err("osu! did not answer".to_owned());
            }
            Ok(md5s
                .iter()
                .map(|md5| (md5 == "m0").then(|| found("m0", 9, 90)))
                .collect())
        }
    }

    fn many(count: usize) -> MissingMaps {
        MissingMaps {
            unknown: count,
            unlisted: (0..count)
                .map(|index| unlisted(&format!("m{index}"), None, 1))
                .collect(),
            ..MissingMaps::default()
        }
    }

    #[test]
    fn every_group_of_answers_is_kept_before_the_next_is_asked() {
        let mut server = Server {
            groups: Vec::new(),
            broken_at: usize::MAX,
        };
        let mut kept = Vec::new();
        let mut seen = Vec::new();
        let result = find_sets(
            &many(45),
            &mut server,
            100,
            &mut |done, total| seen.push((done, total)),
            &mut |catalog: &MapCatalog, missing: &MissingMaps| {
                kept.push((catalog.len(), missing.unlisted.len(), missing.sets.len()));
            },
        );
        assert_eq!(server.groups, [20, 20, 5]);
        assert_eq!(kept, [(20, 25, 1), (40, 5, 1), (45, 0, 1)]);
        assert_eq!(seen.first(), Some(&(0, 45)));
        assert_eq!(seen.last(), Some(&(45, 45)));
        assert!(seen.windows(2).all(|two| two[0].0 <= two[1].0));
        assert_eq!(result.error, None);
    }

    #[test]
    fn what_was_answered_before_a_break_stays() {
        let mut server = Server {
            groups: Vec::new(),
            broken_at: 1,
        };
        let mut kept = Vec::new();
        let result = find_sets(
            &many(45),
            &mut server,
            100,
            &mut |_, _| {},
            &mut |catalog: &MapCatalog, _: &MissingMaps| kept.push(catalog.len()),
        );
        assert_eq!(server.groups, [20, 20]);
        assert_eq!(kept, [20, 20]);
        assert_eq!(result.error.as_deref(), Some("osu! did not answer"));
        assert_eq!(result.missing.unlisted.len(), 25);
        assert_eq!(result.missing.sets.len(), 1);
    }

    #[test]
    fn found_maps_join_the_saved_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("maps.json");
        let mut saved = MapCatalog::default();
        saved.insert("old".to_owned(), MapInfo::unknown());
        saved.save(&path).unwrap();
        let mut found = MapCatalog::default();
        found.insert("new".to_owned(), MapInfo::unknown());
        save_found(&path, &found).unwrap();
        let catalog = MapCatalog::load(&path).unwrap();
        assert!(catalog.get("old").is_some() && catalog.get("new").is_some());
        let fresh = dir.path().join("nested").join("maps.json");
        save_found(&fresh, &found).unwrap();
        assert!(MapCatalog::load(&fresh).unwrap().get("new").is_some());
    }
}
