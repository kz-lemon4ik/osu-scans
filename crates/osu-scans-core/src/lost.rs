use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap};
use std::ptr;

use crate::ScannedReplay;
use crate::maps::{MapCatalog, MapStatus};
use crate::pp::reference_mod_bits;

pub const SCORE_V1_END: i64 = 1_728_470_822;

#[derive(Debug)]
pub struct LostScore<'a> {
    pub play: &'a ScannedReplay,
    pub kept: &'a ScannedReplay,
    pub counted: f64,
    pub status: MapStatus,
}

type Groups<'a> = HashMap<(&'a str, u32), Vec<Play<'a>>>;

pub fn counted_on_maps<'a>(
    replays: &'a [ScannedReplay],
    catalog: &MapCatalog,
) -> HashMap<&'a str, Play<'a>> {
    counted_of(&grouped(replays, catalog).0)
}

fn counted_of<'a>(groups: &Groups<'a>) -> HashMap<&'a str, Play<'a>> {
    let mut counted: HashMap<&str, Play<'a>> = HashMap::new();
    for ((md5, _), plays) in groups {
        let kept = first_max(plays.iter().filter(|play| by_score_v1(play)), by_score);
        let later = plays.iter().filter(|play| !by_score_v1(play));
        for play in kept.into_iter().chain(later) {
            counted
                .entry(md5)
                .and_modify(|best| {
                    if by_pp(play, best) == Ordering::Greater {
                        *best = *play;
                    }
                })
                .or_insert(*play);
        }
    }
    counted
}

fn grouped<'a>(
    replays: &'a [ScannedReplay],
    catalog: &MapCatalog,
) -> (Groups<'a>, HashMap<&'a str, Play<'a>>) {
    let mut groups: Groups<'a> = HashMap::new();
    let mut best_on_map: HashMap<&str, Play<'a>> = HashMap::new();
    for replay in replays {
        let Some(pp) = replay.pp else {
            continue;
        };
        let md5 = replay.header.beatmap_md5.as_str();
        let ranked_at = catalog.get(md5).and_then(|info| info.ranked_at);
        if ranked_at.is_some_and(|at| replay.header.unix_time() < at) {
            continue;
        }
        let play = (replay, pp);
        groups
            .entry((md5, reference_mod_bits(replay.header.mods)))
            .or_default()
            .push(play);
        best_on_map
            .entry(md5)
            .and_modify(|best| {
                if by_pp(&play, best) == Ordering::Greater {
                    *best = play;
                }
            })
            .or_insert(play);
    }
    (groups, best_on_map)
}

pub fn find<'a>(replays: &'a [ScannedReplay], catalog: &MapCatalog) -> Vec<LostScore<'a>> {
    let (groups, best_on_map) = grouped(replays, catalog);
    let counted = counted_of(&groups);
    let mut lost = Vec::new();
    for ((md5, _), plays) in &groups {
        let Some(candidate) =
            first_max(plays.iter().filter(|play| !play.0.header.is_lazer()), by_pp)
        else {
            continue;
        };
        let in_range = plays.iter().filter(|play| by_score_v1(play));
        let Some(kept) = first_max(in_range, by_score) else {
            continue;
        };
        let is_lost = !ptr::eq(candidate.0, kept.0)
            && candidate.1 > kept.1
            && candidate.0.header.score < kept.0.header.score
            && candidate.0.header.unix_time() < SCORE_V1_END
            && best_on_map
                .get(md5)
                .is_some_and(|best| ptr::eq(best.0, candidate.0));
        if is_lost {
            lost.push(LostScore {
                play: candidate.0,
                kept: kept.0,
                counted: counted.get(md5).map_or(kept.1, |play| play.1),
                status: catalog
                    .get(md5)
                    .map_or(MapStatus::Unknown, |info| info.status),
            });
        }
    }
    lost.sort_by(|a, b| {
        pp_of(b.play)
            .total_cmp(&pp_of(a.play))
            .then(
                a.play
                    .header
                    .timestamp_ticks
                    .cmp(&b.play.header.timestamp_ticks),
            )
            .then(a.play.file_name.cmp(&b.play.file_name))
    });
    lost
}

fn by_score_v1(play: &Play<'_>) -> bool {
    play.0.header.unix_time() < SCORE_V1_END && !play.0.header.is_lazer()
}

pub fn candidate_maps<'a>(
    replays: impl IntoIterator<Item = &'a ScannedReplay>,
) -> BTreeSet<&'a str> {
    let mut first_score: HashMap<(&str, u32), u32> = HashMap::new();
    let mut candidates = BTreeSet::new();
    for replay in replays {
        if replay.header.unix_time() >= SCORE_V1_END || replay.header.is_lazer() {
            continue;
        }
        let md5 = replay.header.beatmap_md5.as_str();
        let group = (md5, reference_mod_bits(replay.header.mods));
        let first = *first_score.entry(group).or_insert(replay.header.score);
        if first != replay.header.score {
            candidates.insert(md5);
        }
    }
    candidates
}

pub type Play<'a> = (&'a ScannedReplay, f64);

fn pp_of(replay: &ScannedReplay) -> f64 {
    replay.pp.unwrap_or_default()
}

fn by_pp(a: &Play, b: &Play) -> Ordering {
    a.1.total_cmp(&b.1)
        .then(a.0.header.score.cmp(&b.0.header.score))
        .then(b.0.header.unix_time().cmp(&a.0.header.unix_time()))
}

fn by_score(a: &Play, b: &Play) -> Ordering {
    a.0.header
        .score
        .cmp(&b.0.header.score)
        .then(a.1.total_cmp(&b.1))
        .then(b.0.header.unix_time().cmp(&a.0.header.unix_time()))
}

fn first_max<'p, 'a: 'p>(
    plays: impl Iterator<Item = &'p Play<'a>>,
    cmp: fn(&Play, &Play) -> Ordering,
) -> Option<&'p Play<'a>> {
    plays.fold(None, |best, play| match best {
        Some(best) if cmp(play, best) != Ordering::Greater => Some(best),
        _ => Some(play),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use osu_formats::{BeatmapMetadata, Mods, ReplayHeader};

    use super::{SCORE_V1_END, candidate_maps, counted_on_maps, find};
    use crate::maps::MapCatalog;
    use crate::{LocalBeatmap, ScannedReplay};

    const BEFORE: i64 = 1_700_000_000;
    const AFTER: i64 = SCORE_V1_END + 1;
    const HD: u32 = 8;
    const TD: u32 = 4;

    fn play(
        name: &str,
        md5: &str,
        mods: u32,
        score: u32,
        pp: Option<f64>,
        unix_time: i64,
    ) -> ScannedReplay {
        ScannedReplay {
            file_name: name.into(),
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
                score,
                max_combo: 100,
                perfect: false,
                mods: Mods::from_bits(mods),
                timestamp_ticks: unix_time * 10_000_000 + 621_355_968_000_000_000,
                lazer: None,
            },
            beatmap: Some(LocalBeatmap {
                path: PathBuf::from("Songs").join(md5),
                metadata: BeatmapMetadata::default(),
            }),
            pp,
        }
    }

    fn lost_names(replays: &[ScannedReplay], catalog: &MapCatalog) -> Vec<(String, String)> {
        let candidates = candidate_maps(replays);
        find(replays, catalog)
            .into_iter()
            .inspect(|lost| assert!(candidates.contains(lost.play.header.beatmap_md5.as_str())))
            .map(|lost| (lost.play.file_name.clone(), lost.kept.file_name.clone()))
            .collect()
    }

    fn pairs(items: &[(&str, &str)]) -> Vec<(String, String)> {
        items
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn the_play_osu_counts_on_each_map_is_the_best_it_kept() {
        let replays = [
            play("lost", "m", 0, 10_000_000, Some(300.0), BEFORE),
            play("kept", "m", 0, 11_000_000, Some(250.0), BEFORE + 100),
            play("kept hd", "m", HD, 12_000_000, Some(270.0), BEFORE + 50),
            play("later", "m", 0, 9_000_000, Some(260.0), AFTER),
            play("alone", "n", 0, 5_000_000, Some(200.0), BEFORE),
            play("lower score", "t", 0, 5_000_000, Some(180.0), BEFORE),
            play("higher score", "t", HD, 6_000_000, Some(180.0), BEFORE),
            play("no pp", "u", 0, 5_000_000, None, BEFORE),
        ];
        let counted = counted_on_maps(&replays, &MapCatalog::default());
        let named = |md5: &str| {
            counted
                .get(md5)
                .map(|(play, pp)| (play.file_name.as_str(), *pp))
        };
        assert_eq!(named("m"), Some(("kept hd", 270.0)));
        assert_eq!(named("n"), Some(("alone", 200.0)));
        assert_eq!(named("t"), Some(("higher score", 180.0)));
        assert_eq!(named("u"), None);
        let found = find(&replays, &MapCatalog::default());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].counted, 270.0);
    }

    #[test]
    fn play_overwritten_by_a_later_higher_score_is_lost() {
        let replays = [
            play("p", "m", 0, 10_000_000, Some(300.0), BEFORE),
            play("k", "m", 0, 11_000_000, Some(250.0), BEFORE + 100),
        ];
        assert_eq!(
            lost_names(&replays, &MapCatalog::default()),
            pairs(&[("p", "k")])
        );
    }

    fn set_in_lazer(mut replay: ScannedReplay) -> ScannedReplay {
        replay.header.version = 30_000_019;
        replay.header.lazer = Some(osu_formats::LazerScore::default());
        replay
    }

    #[test]
    fn a_lazer_play_is_never_lost_and_never_pushes_a_stable_play_out() {
        let replays = [
            set_in_lazer(play("l1", "m", 0, 10_000_000, Some(300.0), BEFORE)),
            set_in_lazer(play("l2", "m", 0, 11_000_000, Some(250.0), BEFORE + 100)),
            play("s", "n", 0, 10_000_000, Some(200.0), BEFORE),
            set_in_lazer(play("l3", "n", 0, 11_000_000, Some(150.0), BEFORE + 100)),
        ];
        assert_eq!(lost_names(&replays, &MapCatalog::default()), pairs(&[]));
        let counted = counted_on_maps(&replays, &MapCatalog::default());
        assert_eq!(counted["m"].0.file_name, "l1");
        assert_eq!(counted["n"].0.file_name, "s");
    }

    #[test]
    fn a_stable_play_is_not_lost_where_a_lazer_play_is_worth_more() {
        let replays = [
            play("p", "m", 0, 10_000_000, Some(300.0), BEFORE),
            play("k", "m", 0, 11_000_000, Some(250.0), BEFORE + 100),
            set_in_lazer(play("l", "m", 0, 900_000, Some(320.0), BEFORE + 200)),
        ];
        assert_eq!(lost_names(&replays, &MapCatalog::default()), pairs(&[]));
        let counted = counted_on_maps(&replays, &MapCatalog::default());
        assert_eq!(counted["m"].0.file_name, "l");
        let with_lazer_below = [
            play("p", "m", 0, 10_000_000, Some(300.0), BEFORE),
            play("k", "m", 0, 11_000_000, Some(250.0), BEFORE + 100),
            set_in_lazer(play("l", "m", 0, 900_000, Some(280.0), BEFORE + 200)),
        ];
        assert_eq!(
            lost_names(&with_lazer_below, &MapCatalog::default()),
            pairs(&[("p", "k")])
        );
    }

    #[test]
    fn play_below_an_earlier_higher_score_is_lost() {
        let replays = [
            play("k", "m", 0, 11_000_000, Some(250.0), BEFORE),
            play("p", "m", 0, 10_000_000, Some(300.0), BEFORE + 100),
        ];
        assert_eq!(
            lost_names(&replays, &MapCatalog::default()),
            pairs(&[("p", "k")])
        );
    }

    #[test]
    fn osu_counts_a_later_play_on_the_map_since_the_switch() {
        let replays = [
            play("p", "m", 0, 10_000_000, Some(300.0), BEFORE),
            play("k", "m", 0, 11_000_000, Some(250.0), BEFORE + 100),
            play("later", "m", 0, 10_500_000, Some(280.0), AFTER),
        ];
        let lost = find(&replays, &MapCatalog::default());
        assert_eq!(lost.len(), 1);
        assert_eq!(lost[0].kept.file_name, "k");
        assert_eq!(lost[0].counted, 280.0);
    }

    #[test]
    fn osu_counts_the_kept_play_of_another_mod_group() {
        let replays = [
            play("p", "m", 0, 10_000_000, Some(300.0), BEFORE),
            play("k", "m", 0, 11_000_000, Some(250.0), BEFORE + 100),
            play("hd", "m", HD, 9_000_000, Some(290.0), BEFORE + 200),
            play("other", "x", 0, 9_000_000, Some(299.0), AFTER),
        ];
        let lost = find(&replays, &MapCatalog::default());
        assert_eq!(lost.len(), 1);
        assert_eq!(lost[0].counted, 290.0);
    }

    #[test]
    fn osu_counts_the_kept_play_when_nothing_else_is_there() {
        let replays = [
            play("p", "m", 0, 10_000_000, Some(300.0), BEFORE),
            play("k", "m", 0, 11_000_000, Some(250.0), BEFORE + 100),
        ];
        assert_eq!(find(&replays, &MapCatalog::default())[0].counted, 250.0);
    }

    #[test]
    fn play_after_the_switch_is_kept() {
        let replays = [
            play("k", "m", 0, 11_000_000, Some(250.0), BEFORE),
            play("p", "m", 0, 10_000_000, Some(300.0), AFTER),
        ];
        assert!(lost_names(&replays, &MapCatalog::default()).is_empty());
    }

    #[test]
    fn record_beaten_only_after_the_switch_survives() {
        let replays = [
            play("p", "m", 0, 10_000_000, Some(300.0), BEFORE),
            play("k", "m", 0, 11_000_000, Some(250.0), AFTER),
        ];
        assert!(lost_names(&replays, &MapCatalog::default()).is_empty());
    }

    #[test]
    fn only_the_best_play_on_the_map_counts() {
        let replays = [
            play("p", "m", 0, 10_000_000, Some(300.0), BEFORE),
            play("k", "m", 0, 11_000_000, Some(250.0), BEFORE + 100),
            play("hd", "m", HD, 9_000_000, Some(320.0), BEFORE + 200),
        ];
        assert!(lost_names(&replays, &MapCatalog::default()).is_empty());
    }

    #[test]
    fn plays_before_ranking_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("maps.json");
        let ranked_at = BEFORE + 50;
        std::fs::write(
            &path,
            format!(r#"{{"version": 1, "maps": {{"m": {{"beatmap_id": 1, "status": "ranked", "ranked_at": {ranked_at}}}}}}}"#),
        )
        .unwrap();
        let catalog = MapCatalog::load(&path).unwrap();
        for replays in [
            [
                play("k", "m", 0, 11_000_000, Some(250.0), BEFORE),
                play("p", "m", 0, 10_000_000, Some(300.0), BEFORE + 100),
            ],
            [
                play("p", "m", 0, 10_000_000, Some(300.0), BEFORE),
                play("k", "m", 0, 11_000_000, Some(250.0), BEFORE + 100),
            ],
        ] {
            assert!(lost_names(&replays, &catalog).is_empty());
        }
    }

    #[test]
    fn equal_pp_goes_to_the_higher_score() {
        let replays = [
            play("p1", "m", 0, 10_000_000, Some(300.0), BEFORE),
            play("p2", "m", 0, 10_500_000, Some(300.0), BEFORE + 100),
            play("k", "m", 0, 11_000_000, Some(250.0), BEFORE + 200),
        ];
        assert_eq!(
            lost_names(&replays, &MapCatalog::default()),
            pairs(&[("p2", "k")])
        );
    }

    #[test]
    fn touch_device_plays_share_a_group_like_the_reference() {
        let replays = [
            play("p", "m", TD, 10_000_000, Some(300.0), BEFORE),
            play("k", "m", 0, 11_000_000, Some(250.0), BEFORE + 100),
        ];
        assert_eq!(
            lost_names(&replays, &MapCatalog::default()),
            pairs(&[("p", "k")])
        );
    }

    #[test]
    fn replays_without_pp_are_skipped() {
        let replays = [
            play("p", "m", 0, 10_000_000, None, BEFORE),
            play("k", "m", 0, 11_000_000, Some(250.0), BEFORE + 100),
        ];
        assert!(lost_names(&replays, &MapCatalog::default()).is_empty());
    }

    #[test]
    fn lost_scores_come_sorted_by_pp() {
        let replays = [
            play("p1", "a", 0, 10_000_000, Some(200.0), BEFORE),
            play("k1", "a", 0, 11_000_000, Some(150.0), BEFORE + 100),
            play("p2", "b", 0, 10_000_000, Some(300.0), BEFORE),
            play("k2", "b", 0, 11_000_000, Some(250.0), BEFORE + 100),
        ];
        assert_eq!(
            lost_names(&replays, &MapCatalog::default()),
            pairs(&[("p2", "k2"), ("p1", "k1")])
        );
    }
}
