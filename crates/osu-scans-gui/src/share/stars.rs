use std::borrow::Cow;

use jiff::tz::TimeZone;
use osu_scans_app::setup::Settings;
use osu_scans_app::timeline::{SavedFirst, SavedStars, SavedTimeline};

use crate::share::milestones::{Lane, PER_ROW, Scale, lanes_of};

#[derive(Clone, Debug, PartialEq)]
pub struct StarSection {
    pub title: &'static str,
    pub lanes: Vec<Lane>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StarsCard {
    pub subtitle: String,
    pub sections: Vec<StarSection>,
    pub best_pass: String,
    pub best_full_combo: String,
    pub best_perfect: String,
}

impl StarsCard {
    pub fn rows(&self) -> usize {
        self.sections
            .iter()
            .flat_map(|section| &section.lanes)
            .map(|lane| lane.plays.len().div_ceil(PER_ROW))
            .sum()
    }

    pub fn extra_lines(&self) -> usize {
        crate::share::milestones::extra_lines(
            self.sections.iter().flat_map(|section| &section.lanes),
        )
    }
}

pub fn has_strict(timeline: &SavedTimeline) -> bool {
    let stars = &timeline.stars;
    [&stars.then_strict, &stars.now_strict].iter().any(|side| {
        [&side.pass, &side.full_combo, &side.perfect]
            .iter()
            .any(|kind| !kind.is_empty())
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StarChoice {
    pub strict: bool,
    pub loved: bool,
    pub unranked: bool,
}

impl StarChoice {
    pub const fn of(settings: &Settings) -> Self {
        Self {
            strict: settings.strict_stars,
            loved: settings.loved_stars,
            unranked: settings.unranked_stars,
        }
    }
}

pub fn has_unranked(timeline: &SavedTimeline) -> bool {
    !timeline.stars.then_unranked.is_empty() || !timeline.stars.now_unranked.is_empty()
}

pub fn has_loved(timeline: &SavedTimeline) -> bool {
    !timeline.stars.then_loved.is_empty() || !timeline.stars.now_loved.is_empty()
}

pub fn stars_card(
    timeline: &SavedTimeline,
    zone: &TimeZone,
    choice: StarChoice,
) -> Option<StarsCard> {
    let stars = &timeline.stars;
    let strict = choice.strict && has_strict(timeline);
    let loved = choice.loved && has_loved(timeline);
    let (plain, with_loved) = if strict {
        (
            [&stars.then_strict, &stars.now_strict],
            [&stars.then_loved_strict, &stars.now_loved_strict],
        )
    } else {
        (
            [&stars.then, &stars.now],
            [&stars.then_loved, &stars.now_loved],
        )
    };
    let joining = if strict {
        [&stars.then_unranked_strict, &stars.now_unranked_strict]
    } else {
        [&stars.then_unranked, &stars.now_unranked]
    };
    let unranked = choice.unranked && has_unranked(timeline);
    let mut counted = plain.to_vec();
    if loved {
        counted.extend(with_loved);
    }
    if unranked {
        counted.extend(joining);
    }
    let [then, now] = if loved { with_loved } else { plain };
    let (then, now) = if unranked {
        (
            Cow::Owned(then.joined(joining[0])),
            Cow::Owned(now.joined(joining[1])),
        )
    } else {
        (Cow::Borrowed(then), Cow::Borrowed(now))
    };
    let kinds = [
        ("Pass", &then.pass, &now.pass),
        ("Full combo", &then.full_combo, &now.full_combo),
        ("Perfect", &then.perfect, &now.perfect),
    ];
    let sections: Vec<StarSection> = kinds
        .iter()
        .map(|(title, then, now)| StarSection {
            title,
            lanes: lanes_of(
                then,
                &[],
                now,
                (
                    Scale::Stars,
                    &timeline.systems,
                    timeline.first_lazer.is_some(),
                ),
                zone,
            ),
        })
        .filter(|section| !section.lanes.is_empty())
        .collect();
    let levels = sections
        .iter()
        .flat_map(|section| &section.lanes)
        .map(|lane| lane.milestone);
    let (low, high) = (levels.clone().min()?, levels.max()?);
    let best = |kind: fn(&SavedStars) -> &Vec<SavedFirst>| {
        counted
            .iter()
            .flat_map(|side| kind(side))
            .map(|first| first.then)
            .reduce(f64::max)
            .map_or_else(String::new, |value| {
                format!("{}\u{2605}", Scale::Stars.show(value))
            })
    };
    Some(StarsCard {
        subtitle: format!("passes, full combos and perfects, {low}\u{2605} to {high}\u{2605}"),
        best_pass: best(|side| &side.pass),
        best_full_combo: best(|side| &side.full_combo),
        best_perfect: best(|side| &side.perfect),
        sections,
    })
}

#[cfg(test)]
mod tests {
    use jiff::tz::TimeZone;
    use osu_scans_app::timeline::{SavedFirst, SavedStars, SavedTimeline, StarMilestones};
    use osu_scans_core::timeline::TimelinePoint;

    use super::{StarChoice, has_loved, has_unranked, stars_card};
    use crate::share::milestones::{Lane, Ring};

    const ALL: StarChoice = StarChoice {
        strict: false,
        loved: false,
        unranked: false,
    };
    const STRICT: StarChoice = StarChoice {
        strict: true,
        loved: false,
        unranked: false,
    };
    const JAN_2017: i64 = 1_483_228_800;
    const DAY: i64 = 86_400;

    fn star(id: u32, milestone: u32, then: f64, now: f64) -> SavedFirst {
        SavedFirst {
            milestone,
            time: JAN_2017 + i64::from(id) * DAY,
            then,
            now,
            deleted: false,
            overweighted: false,
            title: format!("Song {id}"),
            version: "Insane".to_owned(),
            beatmap_id: id,
            beatmapset_id: id * 10,
            earlier: None,
            from_profile: false,
            mods: String::new(),
            details: None,
            lazer: false,
        }
    }

    fn timeline(then: SavedStars, now: SavedStars) -> SavedTimeline {
        let point = |time: i64, kept: f64| TimelinePoint {
            time,
            kept,
            all: kept,
            today: 0.0,
        };
        SavedTimeline {
            made_at: JAN_2017 + 400 * DAY,
            first_play: Some(JAN_2017),
            systems: Vec::new(),
            points: vec![point(JAN_2017, 100.0), point(JAN_2017 + 400 * DAY, 900.0)],
            reworks: Vec::new(),
            firsts_then: Vec::new(),
            firsts_now: Vec::new(),
            regains: Vec::new(),
            totals_then: Vec::new(),
            totals_now: Vec::new(),
            stars: StarMilestones {
                then,
                now,
                ..StarMilestones::default()
            },
            formulas: Vec::new(),
            playcounts: Vec::new(),
            partial: false,
            first_lazer: None,
            lazer_since: None,
        }
    }

    fn rings(lane: &Lane) -> (u32, Vec<(Ring, &str, &str)>) {
        (
            lane.milestone,
            lane.plays
                .iter()
                .map(|play| (play.ring, play.then.as_str(), play.now.as_str()))
                .collect(),
        )
    }

    #[test]
    fn every_star_level_of_pass_full_combo_and_perfect_gets_a_lane_from_the_top() {
        let passes: Vec<SavedFirst> = (1..=7)
            .map(|level| star(level, level, f64::from(level) + 0.2, f64::from(level) + 0.3))
            .collect();
        let card = stars_card(
            &timeline(
                SavedStars {
                    pass: passes.clone(),
                    full_combo: vec![star(20, 2, 2.4, 2.5), star(21, 3, 3.1, 3.2)],
                    perfect: vec![star(30, 1, 1.5, 1.6)],
                },
                SavedStars {
                    pass: passes,
                    full_combo: vec![star(20, 2, 2.4, 2.5), star(22, 3, 2.9, 3.4)],
                    perfect: vec![star(30, 1, 1.5, 1.6)],
                },
            ),
            &TimeZone::UTC,
            ALL,
        )
        .unwrap();
        let titles: Vec<&str> = card.sections.iter().map(|section| section.title).collect();
        assert_eq!(titles, ["Pass", "Full combo", "Perfect"]);
        let levels: Vec<u32> = card.sections[0]
            .lanes
            .iter()
            .map(|lane| lane.milestone)
            .collect();
        assert_eq!(levels, [7, 6, 5, 4, 3, 2, 1]);
        assert_eq!(
            rings(&card.sections[1].lanes[0]),
            (
                3,
                vec![(Ring::First, "3.10", "3.20"), (Ring::Today, "2.90", "3.40")]
            )
        );
        assert_eq!(
            rings(&card.sections[1].lanes[1]),
            (2, vec![(Ring::First, "2.40", "2.50")])
        );
        assert_eq!(
            card.subtitle,
            "passes, full combos and perfects, 1\u{2605} to 7\u{2605}"
        );
        assert_eq!(
            [
                card.best_pass.as_str(),
                card.best_full_combo.as_str(),
                card.best_perfect.as_str()
            ],
            ["7.20\u{2605}", "3.10\u{2605}", "1.50\u{2605}"]
        );
        assert_eq!(card.rows(), 7 + 2 + 1);
    }

    #[test]
    fn a_level_lost_by_todays_formula_gets_an_empty_card_and_stars_are_cut_to_two_decimals() {
        let card = stars_card(
            &timeline(
                SavedStars {
                    pass: vec![star(1, 10, 10.139, 9.996)],
                    ..SavedStars::default()
                },
                SavedStars::default(),
            ),
            &TimeZone::UTC,
            ALL,
        )
        .unwrap();
        let lane = &card.sections[0].lanes[0];
        assert_eq!(
            rings(lane),
            (
                10,
                vec![(Ring::First, "10.13", "9.99"), (Ring::Missing, "", "")]
            )
        );
        assert!(lane.plays[0].below);
        assert_eq!(card.sections.len(), 1);
        assert_eq!(card.best_full_combo, "");
    }

    #[test]
    fn a_history_without_star_milestones_has_no_stars_picture() {
        assert!(
            stars_card(
                &timeline(SavedStars::default(), SavedStars::default()),
                &TimeZone::UTC,
                ALL,
            )
            .is_none()
        );
    }

    #[test]
    fn the_strict_card_leaves_out_plays_with_easier_mods() {
        let mut shown = timeline(
            SavedStars {
                pass: vec![star(1, 5, 5.2, 5.3), star(2, 6, 6.1, 6.2)],
                ..SavedStars::default()
            },
            SavedStars::default(),
        );
        assert!(!super::has_strict(&shown));
        let levels = |card: &super::StarsCard| -> Vec<u32> {
            card.sections[0]
                .lanes
                .iter()
                .map(|lane| lane.milestone)
                .collect()
        };
        let plain = stars_card(&shown, &TimeZone::UTC, STRICT).unwrap();
        assert_eq!(levels(&plain), [6, 5], "older scans have no strict lists");
        shown.stars.then_strict.pass = vec![star(1, 5, 5.2, 5.3)];
        assert!(super::has_strict(&shown));
        let strict = stars_card(&shown, &TimeZone::UTC, STRICT).unwrap();
        assert_eq!(levels(&strict), [5]);
        assert_eq!(strict.best_pass, "5.20\u{2605}");
        let all = stars_card(&shown, &TimeZone::UTC, ALL).unwrap();
        assert_eq!(levels(&all), [6, 5]);
    }

    #[test]
    fn loved_plays_join_the_stars_only_when_they_are_asked_for() {
        let pass = |id: u32, level: u32| SavedStars {
            pass: vec![star(id, level, 8.2, 8.6)],
            ..SavedStars::default()
        };
        let mut shown = timeline(pass(1, 7), pass(1, 7));
        assert!(!has_loved(&shown));
        shown.stars.then_loved = pass(2, 8);
        shown.stars.now_loved = pass(2, 8);
        shown.stars.then_strict = pass(3, 6);
        shown.stars.now_strict = pass(3, 6);
        shown.stars.then_loved_strict = pass(4, 5);
        shown.stars.now_loved_strict = pass(4, 5);
        assert!(has_loved(&shown));
        let titles = |strict: bool, loved: bool| {
            let choice = StarChoice {
                strict,
                loved,
                unranked: false,
            };
            let card = stars_card(&shown, &TimeZone::UTC, choice).unwrap();
            card.sections[0].lanes[0].plays[0].title.clone()
        };
        assert_eq!(titles(false, false), "Song 1");
        assert_eq!(titles(false, true), "Song 2");
        assert_eq!(titles(true, false), "Song 3");
        assert_eq!(titles(true, true), "Song 4");
        let older = timeline(pass(1, 7), pass(1, 7));
        let choice = StarChoice {
            strict: false,
            loved: true,
            unranked: false,
        };
        let card = stars_card(&older, &TimeZone::UTC, choice).unwrap();
        assert_eq!(card.sections[0].lanes[0].plays[0].title, "Song 1");
    }

    #[test]
    fn a_tick_that_adds_plays_never_lowers_the_best() {
        let pass = |id: u32, then: f64, now: f64| SavedStars {
            pass: vec![star(id, 10, then, now)],
            ..SavedStars::default()
        };
        let mut shown = timeline(pass(1, 10.13, 10.09), pass(1, 10.13, 10.09));
        shown.stars.then_loved = pass(2, 10.02, 6.78);
        shown.stars.now_loved = pass(2, 10.02, 10.01);
        shown.stars.then_strict = pass(3, 9.5, 9.4);
        shown.stars.now_strict = pass(3, 9.5, 9.4);
        shown.stars.then_loved_strict = pass(4, 9.2, 9.1);
        shown.stars.now_loved_strict = pass(4, 9.2, 9.1);
        let best = |timeline: &SavedTimeline, strict: bool, loved: bool| {
            let choice = StarChoice {
                strict,
                loved,
                ..ALL
            };
            let card = stars_card(timeline, &TimeZone::UTC, choice).unwrap();
            card.best_pass
        };
        assert_eq!(best(&shown, false, false), "10.13\u{2605}");
        assert_eq!(best(&shown, false, true), "10.13\u{2605}");
        assert_eq!(best(&shown, true, false), "9.50\u{2605}");
        assert_eq!(best(&shown, true, true), "9.50\u{2605}");
        shown.stars.then_loved = pass(2, 10.5, 6.78);
        assert_eq!(best(&shown, false, true), "10.50\u{2605}");
        assert_eq!(best(&shown, false, false), "10.13\u{2605}");
        shown.stars.now = pass(5, 10.4, 10.3);
        assert_eq!(best(&shown, false, false), "10.40\u{2605}");
        let unranked = |timeline: &SavedTimeline, loved: bool| {
            let choice = StarChoice {
                loved,
                unranked: true,
                ..ALL
            };
            stars_card(timeline, &TimeZone::UTC, choice)
                .unwrap()
                .best_pass
        };
        shown.stars.then_unranked = pass(6, 10.05, 10.04);
        shown.stars.now_unranked = pass(6, 10.05, 10.04);
        assert_eq!(unranked(&shown, false), "10.40\u{2605}");
        assert_eq!(unranked(&shown, true), "10.50\u{2605}");
        shown.stars.then_unranked = pass(6, 10.6, 10.04);
        assert_eq!(unranked(&shown, false), "10.60\u{2605}");
        assert_eq!(best(&shown, false, false), "10.40\u{2605}");
    }

    #[test]
    fn unranked_plays_join_the_stars_only_when_they_are_asked_for() {
        let pass = |id: u32, level: u32| SavedStars {
            pass: vec![star(id, level, 8.2, 8.6)],
            ..SavedStars::default()
        };
        let mut shown = timeline(pass(5, 7), pass(5, 7));
        assert!(!has_unranked(&shown));
        shown.stars.then_loved = pass(4, 7);
        shown.stars.now_loved = pass(4, 7);
        shown.stars.then_strict = pass(6, 6);
        shown.stars.now_strict = pass(6, 6);
        shown.stars.then_unranked = pass(1, 8);
        assert!(has_unranked(&shown));
        shown.stars.now_unranked = pass(1, 8);
        shown.stars.then_unranked_strict = pass(2, 9);
        shown.stars.now_unranked_strict = pass(2, 9);
        let titles = |strict: bool, loved: bool, unranked: bool| -> Vec<String> {
            let choice = StarChoice {
                strict,
                loved,
                unranked,
            };
            let card = stars_card(&shown, &TimeZone::UTC, choice).unwrap();
            card.sections[0]
                .lanes
                .iter()
                .map(|lane| lane.plays[0].title.clone())
                .collect()
        };
        assert_eq!(titles(false, false, false), ["Song 5"]);
        assert_eq!(titles(false, false, true), ["Song 1", "Song 5"]);
        assert_eq!(titles(false, true, true), ["Song 1", "Song 4"]);
        assert_eq!(titles(true, false, true), ["Song 2", "Song 6"]);
        assert_eq!(titles(true, false, false), ["Song 6"]);
        let card = stars_card(
            &shown,
            &TimeZone::UTC,
            StarChoice {
                unranked: true,
                ..ALL
            },
        )
        .unwrap();
        assert!(card.subtitle.ends_with("7\u{2605} to 8\u{2605}"));
    }

    #[test]
    fn the_pictures_take_the_ticks_of_the_settings() {
        use osu_scans_app::setup::Settings;

        let ticks = |strict_stars: bool, loved_stars: bool, unranked_stars: bool| {
            let choice = StarChoice::of(&Settings {
                strict_stars,
                loved_stars,
                unranked_stars,
                ..Settings::default()
            });
            (choice.strict, choice.loved, choice.unranked)
        };
        assert_eq!(ticks(true, false, false), (true, false, false));
        assert_eq!(ticks(false, true, false), (false, true, false));
        assert_eq!(ticks(false, false, true), (false, false, true));
    }

    #[test]
    fn unranked_plays_join_the_first_stars_and_the_ones_of_today() {
        let pass = |id: u32, level: u32| SavedStars {
            pass: vec![star(id, level, 8.2, 8.6)],
            ..SavedStars::default()
        };
        let rings = |then: bool, now: bool, strict: bool| -> Vec<Ring> {
            let mut shown = timeline(pass(5, 7), pass(5, 7));
            let stars = &mut shown.stars;
            stars.then_strict = pass(5, 7);
            stars.now_strict = pass(5, 7);
            let joining = |on: bool| {
                if on {
                    pass(1, 8)
                } else {
                    SavedStars::default()
                }
            };
            stars.then_unranked = joining(then);
            stars.now_unranked = joining(now);
            stars.then_unranked_strict = joining(then);
            stars.now_unranked_strict = joining(now);
            let choice = StarChoice {
                strict,
                loved: false,
                unranked: true,
            };
            let card = stars_card(&shown, &TimeZone::UTC, choice).unwrap();
            let top = &card.sections[0].lanes[0];
            assert_eq!(top.milestone, 8);
            top.plays.iter().map(|play| play.ring).collect()
        };
        for strict in [false, true] {
            assert_eq!(rings(true, true, strict), [Ring::First]);
            assert_eq!(rings(true, false, strict), [Ring::First, Ring::Missing]);
            assert_eq!(rings(false, true, strict), [Ring::Today]);
        }
    }
}
