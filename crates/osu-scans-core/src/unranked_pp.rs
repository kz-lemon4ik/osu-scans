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

pub fn is_practice(version: &str) -> bool {
    let lower = version.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    words.iter().any(|word| {
        matches!(
            *word,
            "practice" | "training" | "warmup" | "stamina" | "tapping" | "test"
        )
    }) || words.windows(2).any(|pair| pair == ["warm", "up"])
}

pub fn extra(status: MapStatus, version: &str) -> Option<Extra> {
    match status {
        MapStatus::Loved => Some(Extra::Loved),
        MapStatus::Ranked | MapStatus::Approved | MapStatus::Qualified => None,
        MapStatus::Pending | MapStatus::Wip | MapStatus::Graveyard | MapStatus::Unknown => {
            Some(if is_practice(version) {
                Extra::Practice
            } else {
                Extra::Unranked
            })
        }
    }
}

pub fn extra_plays(replays: &[ScannedReplay], catalog: &MapCatalog) -> Vec<ExtraPlay> {
    let mut best: HashMap<&str, (usize, Extra, f64)> = HashMap::new();
    for (index, replay) in replays.iter().enumerate() {
        let (Some(pp), Some(beatmap)) = (replay.pp, &replay.beatmap) else {
            continue;
        };
        let md5 = replay.header.beatmap_md5.as_str();
        let Some(found) = catalog
            .get(md5)
            .and_then(|info| extra(info.status, &beatmap.metadata.version))
        else {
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

    use osu_formats::{BeatmapMetadata, Mods, ReplayHeader};

    use super::{Extra, extra, extra_plays, is_practice};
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

    #[test]
    fn practice_difficulties_are_told_by_whole_words() {
        for name in [
            "Stamina Training",
            "Jump Practice",
            "warm-up",
            "Warm Up",
            "Warmup",
            "tapping",
            "test",
        ] {
            assert!(is_practice(name), "{name}");
        }
        for name in ["Fastest", "Contest", "Insane", "Extra", "Greatest Hits"] {
            assert!(!is_practice(name), "{name}");
        }
    }

    #[test]
    fn each_status_gives_its_source() {
        assert_eq!(
            extra(MapStatus::Loved, "Stamina Training"),
            Some(Extra::Loved)
        );
        assert_eq!(extra(MapStatus::Graveyard, "Insane"), Some(Extra::Unranked));
        assert_eq!(extra(MapStatus::Unknown, "Insane"), Some(Extra::Unranked));
        assert_eq!(extra(MapStatus::Pending, "Practice"), Some(Extra::Practice));
        assert_eq!(extra(MapStatus::Ranked, "Practice"), None);
        assert_eq!(extra(MapStatus::Qualified, "Insane"), None);
    }

    #[test]
    fn the_best_finished_play_per_map_counts_once() {
        let catalog = catalog(&[
            ("loved", MapStatus::Loved, Some(11)),
            ("grave", MapStatus::Graveyard, None),
            ("ranked", MapStatus::Ranked, Some(33)),
        ]);
        let replays = [
            replay("loved", "Extra", Some(300.0)),
            replay("loved", "Extra", Some(320.0)),
            replay("loved", "Extra", None),
            replay("grave", "Tapping", Some(150.0)),
            replay("ranked", "Insane", Some(400.0)),
            replay("unseen", "Insane", Some(500.0)),
        ];
        let plays = extra_plays(&replays, &catalog);
        assert_eq!(
            plays
                .iter()
                .map(|play| (play.replay, play.extra, play.play.beatmap_id, play.play.pp))
                .collect::<Vec<_>>(),
            [(1, Extra::Loved, 11, 320.0), (3, Extra::Practice, 7, 150.0)]
        );
    }
}
