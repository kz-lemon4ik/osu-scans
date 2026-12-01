use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::ScannedReplay;
use crate::maps::{MapCatalog, MapStatus};
use crate::potential::Play;
use crate::pp::accuracy;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Extra {
    Loved,
    Unranked,
    Practice,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExtraPlay {
    pub replay: usize,
    pub extra: Extra,
    pub play: Play,
}

pub fn extra(catalog: &MapCatalog, md5: &str, id_in_file: Option<u32>) -> Option<Extra> {
    match catalog.get(md5)?.status {
        MapStatus::Loved => Some(Extra::Loved),
        MapStatus::Ranked | MapStatus::Approved | MapStatus::Qualified => None,
        MapStatus::Pending | MapStatus::Wip | MapStatus::Graveyard => Some(Extra::Unranked),
        MapStatus::Unknown => Some(if catalog.uploaded(md5).unwrap_or(id_in_file.is_some()) {
            Extra::Unranked
        } else {
            Extra::Practice
        }),
    }
}

pub fn extra_plays(replays: &[ScannedReplay], catalog: &MapCatalog) -> Vec<ExtraPlay> {
    let mut best: HashMap<&str, (usize, Extra, f64)> = HashMap::new();
    for (index, replay) in replays.iter().enumerate() {
        let (Some(pp), Some(beatmap)) = (replay.pp, &replay.beatmap) else {
            continue;
        };
        let md5 = replay.header.beatmap_md5.as_str();
        let Some(found) = extra(catalog, md5, beatmap.metadata.beatmap_id) else {
            continue;
        };
        if best.get(md5).is_none_or(|(_, _, kept)| pp > *kept) {
            best.insert(md5, (index, found, pp));
        }
    }
    let mut plays: Vec<ExtraPlay> = best
        .into_iter()
        .map(|(md5, (index, found, pp))| {
            let replay = &replays[index];
            ExtraPlay {
                replay: index,
                extra: found,
                play: Play {
                    beatmap_id: catalog
                        .get(md5)
                        .and_then(|info| info.beatmap_id)
                        .or_else(|| {
                            replay
                                .beatmap
                                .as_ref()
                                .and_then(|beatmap| beatmap.metadata.beatmap_id)
                        })
                        .unwrap_or(0),
                    pp,
                    accuracy: accuracy(&replay.header),
                },
            }
        })
        .collect();
    plays.sort_unstable_by_key(|play| play.replay);
    plays
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use osu_formats::{BeatmapMetadata, DbBeatmap, Mods, OsuDb, ReplayHeader};

    use super::{Extra, extra, extra_plays};
    use crate::maps::{MapCatalog, MapInfo, MapStatus};
    use crate::{LocalBeatmap, ScannedReplay};

    fn replay(md5: &str, version: &str, pp: Option<f64>) -> ScannedReplay {
        ScannedReplay {
            file_name: format!("{md5}.osr"),
            score_page: None,
            header: ReplayHeader {
                mode: 0,
                version: 20190906,
                beatmap_md5: md5.into(),
                player_name: "Lemon".into(),
                replay_md5: String::new(),
                count_300: 90,
                count_100: 10,
                count_50: 0,
                count_geki: 0,
                count_katu: 0,
                count_miss: 0,
                score: 1_000_000,
                max_combo: 100,
                perfect: false,
                mods: Mods::from_bits(0),
                timestamp_ticks: 0,
            },
            beatmap: Some(LocalBeatmap {
                path: PathBuf::from("Songs").join(md5),
                metadata: BeatmapMetadata {
                    version: version.to_owned(),
                    beatmap_id: Some(7),
                    ..BeatmapMetadata::default()
                },
            }),
            pp,
        }
    }

    fn catalog(maps: &[(&str, MapStatus, Option<u32>)]) -> MapCatalog {
        let mut catalog = MapCatalog::default();
        for (md5, status, beatmap_id) in maps {
            catalog.insert(
                (*md5).to_owned(),
                MapInfo {
                    beatmap_id: *beatmap_id,
                    beatmapset_id: None,
                    status: *status,
                    ranked_at: None,
                    outdated: false,
                    checked_at: None,
                },
            );
        }
        catalog
    }

    fn in_db(md5: &str, status: u8) -> DbBeatmap {
        DbBeatmap {
            md5: md5.to_owned(),
            status,
            beatmap_id: 0,
            beatmapset_id: 0,
            mode: 0,
            checked_ticks: 0,
        }
    }

    #[test]
    fn each_status_gives_its_source() {
        let known = catalog(&[
            ("loved", MapStatus::Loved, None),
            ("grave", MapStatus::Graveyard, None),
            ("pending", MapStatus::Pending, None),
            ("wip", MapStatus::Wip, None),
            ("ranked", MapStatus::Ranked, None),
            ("approved", MapStatus::Approved, None),
            ("qualified", MapStatus::Qualified, None),
        ]);
        let source = |md5: &str| extra(&known, md5, None);
        assert_eq!(source("loved"), Some(Extra::Loved));
        for md5 in ["grave", "pending", "wip"] {
            assert_eq!(source(md5), Some(Extra::Unranked), "{md5}");
        }
        for md5 in ["ranked", "approved", "qualified", "unseen"] {
            assert_eq!(source(md5), None, "{md5}");
        }
    }

    #[test]
    fn a_map_that_never_reached_osu_is_practice() {
        let local = MapCatalog::from_osu_db(&OsuDb {
            version: 20_260_924,
            beatmaps: vec![in_db("own", 1), in_db("gone", 2), in_db("fresh", 0)],
        });
        let checked = catalog(&[
            ("own", MapStatus::Unknown, None),
            ("gone", MapStatus::Unknown, None),
            ("fresh", MapStatus::Unknown, None),
            ("elsewhere", MapStatus::Unknown, None),
        ]);
        let known = checked.with_fallback(&local);
        let source = |md5: &str, id: Option<u32>| extra(&known, md5, id);
        for id in [None, Some(7)] {
            assert_eq!(source("own", id), Some(Extra::Practice), "{id:?}");
            assert_eq!(source("gone", id), Some(Extra::Unranked), "{id:?}");
        }
        for md5 in ["fresh", "elsewhere"] {
            assert_eq!(source(md5, None), Some(Extra::Practice), "{md5}");
            assert_eq!(source(md5, Some(7)), Some(Extra::Unranked), "{md5}");
        }
        assert_eq!(extra(&local, "own", Some(7)), Some(Extra::Practice));
    }

    #[test]
    fn what_osu_knows_about_a_map_wins_over_the_local_database() {
        let local = MapCatalog::from_osu_db(&OsuDb {
            version: 20_260_924,
            beatmaps: vec![in_db("grave", 1), in_db("loved", 1), in_db("ranked", 1)],
        });
        let known = catalog(&[
            ("grave", MapStatus::Graveyard, None),
            ("loved", MapStatus::Loved, None),
            ("ranked", MapStatus::Ranked, None),
        ])
        .with_fallback(&local);
        assert_eq!(extra(&known, "grave", None), Some(Extra::Unranked));
        assert_eq!(extra(&known, "loved", None), Some(Extra::Loved));
        assert_eq!(extra(&known, "ranked", None), None);
    }

    #[test]
    fn the_best_finished_play_per_map_counts_once() {
        let catalog = catalog(&[
            ("loved", MapStatus::Loved, Some(11)),
            ("grave", MapStatus::Graveyard, None),
            ("own", MapStatus::Unknown, None),
            ("ranked", MapStatus::Ranked, Some(33)),
        ]);
        let mut own = replay("own", "Insane", Some(90.0));
        own.beatmap.as_mut().unwrap().metadata.beatmap_id = None;
        let replays = [
            replay("loved", "Extra", Some(300.0)),
            replay("loved", "Extra", Some(320.0)),
            replay("loved", "Extra", None),
            replay("grave", "Tapping", Some(150.0)),
            own,
            replay("ranked", "Insane", Some(400.0)),
            replay("unseen", "Insane", Some(500.0)),
        ];
        let plays = extra_plays(&replays, &catalog);
        assert_eq!(
            plays
                .iter()
                .map(|play| (play.replay, play.extra, play.play.beatmap_id, play.play.pp))
                .collect::<Vec<_>>(),
            [
                (1, Extra::Loved, 11, 320.0),
                (3, Extra::Unranked, 7, 150.0),
                (4, Extra::Practice, 0, 90.0)
            ]
        );
    }
}
