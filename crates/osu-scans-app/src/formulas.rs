use std::path::Path;

use losu_pp::{BONUS_CHANGE, Lazer, Map, Score, System, UNRANKED_MODS, VERSION, rated, total_pp};
use osu_formats::ReplayHeader;
use osu_scans_core::timeline::{Rater, Rating};

use crate::rows::EARLIEST_PLAY;
use crate::timeline::{Formulas, SavedSystem};

pub struct Losu;

impl Rater for Losu {
    type Map = Map;

    fn formulas(&self) -> String {
        format!(
            "losu-pp {VERSION}, {} systems, live {}, stars, odd",
            System::ALL.len(),
            osu_scans_core::pp::FORMULA
        )
    }

    fn load(&self, path: &Path) -> Option<Map> {
        Map::from_path(path).ok()
    }

    fn rate(&self, map: &Map, header: &ReplayHeader) -> Rating {
        let score = Score {
            mods: header.mods.bits(),
            max_combo: u32::from(header.max_combo),
            n300: u32::from(header.count_300),
            n100: u32::from(header.count_100),
            n50: u32::from(header.count_50),
            misses: u32::from(header.count_miss),
            legacy_total_score: (header.score > 0 && !header.is_lazer()).then_some(header.score),
            lazer: header.lazer.as_ref().map(|info| Lazer {
                large_tick_hits: info.large_tick_hits,
                slider_end_hits: info.slider_tail_hits,
                traceable: info.has("TC"),
                blinds: info.has("BL"),
            }),
        };
        let ranked = score.mods & UNRANKED_MODS == 0;
        let found: Vec<_> = System::ALL
            .iter()
            .map(|system| rated(*system, map, &score))
            .collect();
        Rating {
            pp: found.iter().map(|rating| Some(rating.pp)).collect(),
            stars: found
                .iter()
                .map(|rating| ranked.then_some(rating.stars))
                .collect(),
            max_combo: found
                .iter()
                .rev()
                .find_map(|rating| rating.max_combo)
                .unwrap_or(0),
            odd: map.two_b() || map.broken_timing(),
        }
    }
}

impl Formulas for Losu {
    fn systems(&self) -> Vec<SavedSystem> {
        System::ALL
            .iter()
            .map(|system| SavedSystem {
                start: system.start(),
                name: system.name().to_owned(),
                approximate: system.approximate(),
            })
            .collect()
    }

    fn breaks(&self) -> Vec<i64> {
        vec![BONUS_CHANGE]
    }

    fn total(&self, best: &[f64], at: i64) -> f64 {
        total_pp(best, at)
    }

    fn earliest(&self) -> i64 {
        EARLIEST_PLAY
    }
}

#[cfg(test)]
mod tests {
    use losu_pp::{BONUS_CHANGE, Map, Score, System, bonus_pp, performance};
    use osu_formats::{Mods, ReplayHeader};
    use osu_scans_core::timeline::Rater;

    use super::Losu;
    use crate::timeline::Formulas;

    fn jumps() -> Map {
        let mut text = String::from(
            "osu file format v14\n\n[General]\nMode: 0\n\n[Difficulty]\nHPDrainRate:5\nCircleSize:4\nOverallDifficulty:8\nApproachRate:9\nSliderMultiplier:1.4\nSliderTickRate:1\n\n[TimingPoints]\n0,400,4,2,0,100,1,0\n\n[HitObjects]\n",
        );
        for jump in 0..20 {
            let time = 1_000 + jump * 600;
            if jump % 2 == 0 {
                text.push_str(&format!("20,20,{time},1,0,0:0:0:0:\n"));
            } else {
                text.push_str(&format!("480,360,{time},2,0,L|480:200,1,140\n"));
            }
        }
        Map::from_bytes(text.as_bytes()).unwrap()
    }

    fn header(score: u32) -> ReplayHeader {
        ReplayHeader {
            mode: 0,
            version: 0,
            beatmap_md5: String::new(),
            player_name: String::new(),
            replay_md5: String::new(),
            count_300: 16,
            count_100: 4,
            count_50: 0,
            count_geki: 0,
            count_katu: 0,
            count_miss: 0,
            score,
            max_combo: 15,
            perfect: false,
            mods: Mods::from_bits(0),
            timestamp_ticks: 0,
            lazer: None,
        }
    }

    fn rated(map: &Map, legacy_total_score: Option<u32>) -> Vec<Option<f64>> {
        let score = Score {
            mods: 0,
            max_combo: 15,
            n300: 16,
            n100: 4,
            n50: 0,
            misses: 0,
            legacy_total_score,
            lazer: None,
        };
        System::ALL
            .iter()
            .map(|system| Some(performance(*system, map, &score)))
            .collect()
    }

    #[test]
    fn the_rated_cache_changes_with_the_live_formula() {
        let key = Losu.formulas();
        assert!(key.contains(osu_scans_core::pp::FORMULA), "{key}");
        assert!(key.starts_with("losu-pp "), "{key}");
        assert!(key.ends_with(", stars, odd"), "{key}");
    }

    #[test]
    fn a_map_whose_stars_mean_nothing_is_odd() {
        let odd = |timing: &str, second: u32| {
            let text = format!(
                "osu file format v14\n\n[General]\nMode: 0\n\n[Difficulty]\nHPDrainRate:5\n\
                 CircleSize:4\nOverallDifficulty:8\nApproachRate:9\nSliderMultiplier:1\n\
                 SliderTickRate:1\n\n[TimingPoints]\n{timing},4,2,0,100,1,0\n\n[HitObjects]\n\
                 100,100,1000,1,0\n300,100,{second},1,0\n"
            );
            let map = Map::from_bytes(text.as_bytes()).unwrap();
            Losu.rate(&map, &header(1_234)).odd
        };
        assert!(!odd("0,400", 1_400));
        assert!(odd("0,400", 1_000));
        assert!(odd("0,1E+90", 1_400));
    }

    #[test]
    fn a_play_without_a_stable_score_is_rated_without_one() {
        let map = jumps();
        assert_eq!(Losu.rate(&map, &header(0)).pp, rated(&map, None));
        assert_eq!(Losu.rate(&map, &header(1_234)).pp, rated(&map, Some(1_234)));
        assert_ne!(rated(&map, None), rated(&map, Some(0)));
    }

    #[test]
    fn a_rating_has_the_stars_of_every_system_and_the_maps_full_combo() {
        let map = jumps();
        let rating = Losu.rate(&map, &header(1_234));
        let stars: Vec<Option<f64>> = System::ALL
            .iter()
            .map(|system| Some(losu_pp::stars(*system, &map, 0)))
            .collect();
        assert_eq!(rating.stars, stars);
        assert_eq!(
            Some(rating.max_combo),
            losu_pp::rated(System::July2026, &map, &Score::default()).max_combo
        );
        assert!(rating.max_combo >= 20, "{}", rating.max_combo);
    }

    #[test]
    fn a_play_with_relax_autopilot_or_autoplay_has_no_stars() {
        let map = jumps();
        for mods in [128, 8_192, 2_048] {
            let mut play = header(1_234);
            play.mods = Mods::from_bits(mods);
            let rating = Losu.rate(&map, &play);
            assert!(rating.stars.iter().all(Option::is_none), "{mods}");
        }
    }

    #[test]
    fn the_total_counts_the_bonus_of_its_date() {
        let best = vec![100.0; 1_000];
        let before = Losu.total(&best, BONUS_CHANGE - 1);
        let after = Losu.total(&best, BONUS_CHANGE);
        let gained = bonus_pp(1_000, BONUS_CHANGE) - bonus_pp(1_000, BONUS_CHANGE - 1);
        assert!(gained > 100.0, "{gained}");
        assert!((after - before - gained).abs() < 1e-9, "{before} {after}");
        assert_eq!(Losu.breaks(), [BONUS_CHANGE]);
    }
}
