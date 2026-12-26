use jiff::Timestamp;
use jiff::tz::TimeZone;
use osu_scans_app::rows::thousands;
use osu_scans_app::timeline::{Coverage, CoverageKind, SavedFirst, SavedSystem, SavedTimeline};
use osu_scans_core::timeline::{Moved, ReworkChange, TotalMark};

use crate::table::{month_year, when_short};

const BEFORE_PLAYS: &str = "Before your first play";
const EARLIER_FORMULA: &str = "Before your first play: the change is what this formula does to your plays of today, against the formula before it";
const ESTIMATES: &str = "Estimates: no open code of these formulas exists";
const APPROXIMATE: &str =
    "\u{2248} This formula is rebuilt from what is known about it; no open code of it exists";

#[derive(Clone, Debug, PartialEq)]
pub struct HoverPoint {
    pub time: i64,
    pub when: String,
    pub pp: String,
}

pub const EARNED: &str =
    "What your plays brought, by the formulas of their day. Earned plus reworks is your pp now.";

#[derive(Clone, Debug, PartialEq)]
pub struct Kpi {
    pub label: String,
    pub value: String,
    pub note: String,
    pub tone: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    pub label: String,
    pub value: f32,
    pub up: bool,
    pub text: String,
    pub tone: i32,
    pub tip: String,
    pub pp: String,
    pub best: bool,
    pub divider: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FirstRow {
    pub pp: String,
    pub map: String,
    pub date: String,
    pub values: String,
    pub gap: String,
    pub deleted: bool,
    pub overweighted: bool,
    pub beatmap_id: u32,
    pub beatmapset_id: u32,
    pub earlier: String,
    pub earlier_tip: String,
    pub from_profile: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TotalRow {
    pub label: String,
    pub date: String,
    pub gap: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TimelineView {
    pub hover: Vec<HoverPoint>,
    pub spark: String,
    pub since: String,
    pub kpis: Vec<Kpi>,
    pub rework_title: String,
    pub rework_note: String,
    pub rework_bars: Vec<Bar>,
    pub firsts_then: Vec<FirstRow>,
    pub firsts_now: Vec<FirstRow>,
    pub totals_then: Vec<TotalRow>,
    pub totals_now: Vec<TotalRow>,
}

pub fn signed(value: f64) -> String {
    let rounded = value.round();
    if rounded > 0.0 {
        format!("+{}", thousands(rounded))
    } else if rounded < 0.0 {
        format!("\u{2212}{}", thousands(-rounded))
    } else {
        "0".to_owned()
    }
}

pub fn gap_text(previous: Option<i64>, at: i64) -> String {
    let Some(previous) = previous else {
        return String::new();
    };
    let days = (at - previous) as f64 / 86_400.0;
    if days < 1.0 {
        return "same day".to_owned();
    }
    if days < 45.0 {
        return format!("+{days:.0} d");
    }
    let months = (days / 30.44).round() as i64;
    match (months / 12, months % 12) {
        (0, months) => format!("+{months} mo"),
        (years, 0) => format!("+{years} y"),
        (years, months) => format!("+{years} y {months} mo"),
    }
}

fn rework_label(time: i64, name: &str) -> String {
    let month = Timestamp::from_second(time)
        .map(|at| at.to_zoned(TimeZone::UTC).strftime("%B %Y").to_string())
        .unwrap_or_default();
    if name.is_empty() || name == month {
        month_year(time, &TimeZone::UTC)
    } else {
        format!("{} \u{b7} {name}", month_year(time, &TimeZone::UTC))
    }
}

fn year_of(unix: i64) -> i64 {
    Timestamp::from_second(unix).map_or(1970, |time| i64::from(time.to_zoned(TimeZone::UTC).year()))
}

fn path(points: &[(f64, f64)]) -> String {
    points
        .iter()
        .enumerate()
        .map(|(index, (x, y))| format!("{} {x:.1} {y:.1}", if index == 0 { "M" } else { "L" }))
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn approximate_at(systems: &[SavedSystem], at: i64) -> bool {
    let index = systems
        .iter()
        .rposition(|system| at >= system.start)
        .unwrap_or(0);
    systems.get(index).is_some_and(|system| system.approximate)
}

pub(crate) fn about(approximate: bool) -> &'static str {
    if approximate { "\u{2248}" } else { "" }
}

pub fn first_rows(
    firsts: &[SavedFirst],
    systems: &[SavedSystem],
    zone: &TimeZone,
) -> Vec<FirstRow> {
    let mut previous = None;
    firsts
        .iter()
        .map(|first| {
            let row = FirstRow {
                pp: first.milestone.to_string(),
                map: format!("{} [{}]", first.title, first.version),
                date: when_short(first.time, zone),
                values: format!(
                    "{}{} then \u{b7} {} now",
                    about(approximate_at(systems, first.time)),
                    thousands(first.then),
                    thousands(first.now)
                ),
                gap: gap_text(previous, first.time),
                deleted: first.deleted,
                overweighted: first.overweighted,
                beatmap_id: first.beatmap_id,
                beatmapset_id: first.beatmapset_id,
                earlier: first.earlier.as_ref().map_or_else(String::new, |earlier| {
                    format!("earlier: {}", when_short(earlier.time, zone))
                }),
                earlier_tip: first.earlier.as_ref().map_or_else(String::new, |earlier| {
                    format!(
                        "{} pp on {} [{}] on {}. The map was not ranked yet, so osu! did not count it.",
                        thousands(earlier.pp),
                        earlier.title,
                        earlier.version,
                        when_short(earlier.time, zone)
                    )
                }),
                from_profile: first.from_profile,
            };
            previous = Some(first.time);
            row
        })
        .collect()
}

pub fn total_rows(
    marks: &[TotalMark],
    approximate: &dyn Fn(i64) -> bool,
    zone: &TimeZone,
) -> Vec<TotalRow> {
    let mut previous = None;
    marks
        .iter()
        .map(|mark| {
            let row = TotalRow {
                label: format!("{}K", mark.milestone / 1000),
                date: format!(
                    "{}{}",
                    about(approximate(mark.time)),
                    when_short(mark.time, zone)
                ),
                gap: gap_text(previous, mark.time),
            };
            previous = Some(mark.time);
            row
        })
        .collect()
}

fn moved_tip(moved: &[Moved]) -> String {
    if moved.is_empty() {
        return String::new();
    }
    let lines: String = moved
        .iter()
        .map(|play| {
            format!(
                "\n{}: {} \u{2192} {}",
                moved_name(play, moved),
                thousands(play.before),
                thousands(play.after)
            )
        })
        .collect();
    format!("Moved most:{lines}")
}

fn moved_name(play: &Moved, all: &[Moved]) -> String {
    let namesakes = all
        .iter()
        .filter(|other| other.title == play.title && other.version == play.version)
        .count();
    if namesakes > 1 && !play.creator.is_empty() {
        format!("{} ({}) [{}]", play.title, play.creator, play.version)
    } else {
        format!("{} [{}]", play.title, play.version)
    }
}

pub fn first_label(partial: bool) -> &'static str {
    if partial { "earliest known" } else { "first" }
}

pub fn coverage_note(coverage: Option<Coverage>, zone: &TimeZone) -> String {
    let Some(coverage) = coverage.filter(|found| found.kind == CoverageKind::Partial) else {
        return String::new();
    };
    match coverage.first.filter(|_| coverage.late) {
        Some(first) => format!("Replays here start in {}", month_year(first, zone)),
        None => "Replays of some months are missing".to_owned(),
    }
}

pub fn view(timeline: &SavedTimeline, zone: &TimeZone) -> Option<TimelineView> {
    let first_replay = timeline.first_play;
    let first = timeline.points.first()?;
    let last = timeline.points.last()?;
    let from = first.time;
    let changes: Vec<(f64, bool, String, bool)> = timeline
        .reworks
        .iter()
        .filter(|change| (change.after - change.before).abs() >= 0.5)
        .map(|change| {
            let name = timeline
                .systems
                .get(change.system)
                .map_or_else(String::new, |system| system.name.clone());
            let approximate = change
                .system
                .checked_sub(1)
                .and_then(|before| timeline.systems.get(before))
                .is_some_and(|system| system.approximate);
            (
                change.after - change.before,
                change.after > change.before,
                name,
                approximate,
            )
        })
        .collect();
    let names: Vec<(i64, &str)> = timeline
        .systems
        .iter()
        .map(|system| (system.start, system.name.as_str()))
        .collect();
    let hover = timeline
        .points
        .iter()
        .map(|point| {
            let mut when = when_short(point.time, zone);
            if let Some((_, name)) = names.iter().find(|(start, _)| *start == point.time) {
                when = format!("{when} \u{b7} {name}");
            }
            let mark = about(approximate_at(&timeline.systems, point.time));
            HoverPoint {
                time: point.time,
                when,
                pp: format!("{mark}{} pp", thousands(point.kept)),
            }
        })
        .collect();
    let shown = crate::share::milestones::stats(timeline)?;
    let mut kpis = vec![
        Kpi {
            label: "playing since".to_owned(),
            value: shown.since,
            note: String::new(),
            tone: 0,
        },
        Kpi {
            label: "peak pp".to_owned(),
            value: shown.peak,
            note: String::new(),
            tone: 0,
        },
        Kpi {
            label: "pp earned".to_owned(),
            value: shown.earned,
            note: EARNED.to_owned(),
            tone: 1,
        },
        Kpi {
            label: "pp from reworks".to_owned(),
            value: shown.reworks,
            note: String::new(),
            tone: match shown.reworks_tone {
                crate::share::milestones::Tone::Plain => 0,
                crate::share::milestones::Tone::Up => 1,
                crate::share::milestones::Tone::Down => 3,
            },
        },
        Kpi {
            label: "pp now".to_owned(),
            value: shown.now,
            note: "By today's formula, counted from your replays and your osu! profile; the pp on the profile itself can differ a little".to_owned(),
            tone: 0,
        },
    ];
    if !shown.lazer_since.is_empty() {
        kpis.insert(
            1,
            Kpi {
                label: format!("plays mostly on\nsince {}", shown.lazer_since),
                value: "osu!lazer".to_owned(),
                note: format!(
                    "From {} on, osu!lazer plays never fell behind osu!stable ones. First osu!lazer play: {}",
                    shown.lazer_since, shown.first_lazer
                ),
                tone: 5,
            },
        );
    }
    let formulas = (timeline.formulas.len() == timeline.systems.len()
        && !timeline.formulas.is_empty())
    .then_some(timeline.formulas.as_slice());
    let earlier_shift = |system: usize| {
        let totals = formulas?;
        let before = system.checked_sub(1)?;
        timeline
            .reworks
            .iter()
            .all(|change| change.system != system)
            .then(|| totals[system] - totals[before])
    };
    let largest = changes
        .iter()
        .map(|change| change.0.abs())
        .chain((0..timeline.systems.len()).filter_map(|system| earlier_shift(system).map(f64::abs)))
        .fold(0.0, f64::max)
        .max(1.0);
    let mut rows: Vec<(usize, Option<&ReworkChange>)> = (0..timeline.systems.len())
        .map(|system| {
            (
                system,
                timeline
                    .reworks
                    .iter()
                    .find(|change| change.system == system),
            )
        })
        .collect();
    rows.sort_by_key(|(system, _)| std::cmp::Reverse(timeline.systems[*system].start));
    let today_total = formulas.and_then(|totals| totals.last().copied());
    let best = formulas.and_then(|totals| {
        rows.iter()
            .map(|(system, _)| *system)
            .filter(|system| !timeline.systems[*system].approximate)
            .max_by(|a, b| totals[*a].total_cmp(&totals[*b]))
    });
    let mut rework_bars: Vec<Bar> = rows
        .iter()
        .map(|(system, change)| {
            let known = &timeline.systems[*system];
            let pp = formulas.map_or_else(String::new, |totals| {
                format!(
                    "{}{} pp",
                    about(known.approximate),
                    thousands(totals[*system])
                )
            });
            let best = Some(*system) == best
                && today_total
                    .zip(formulas)
                    .is_some_and(|(today, totals)| totals[*system] - today >= 0.5);
            let Some(change) = change else {
                if let Some(shift) = earlier_shift(*system).filter(|shift| shift.abs() >= 0.5) {
                    let approximate =
                        known.approximate || timeline.systems[*system - 1].approximate;
                    return Bar {
                        label: rework_label(known.start, &known.name),
                        value: (shift.abs() / largest) as f32,
                        up: shift > 0.0,
                        text: format!("{}{}", about(approximate), signed(shift)),
                        tone: 4,
                        tip: if approximate {
                            format!("{EARLIER_FORMULA}\n{APPROXIMATE}")
                        } else {
                            EARLIER_FORMULA.to_owned()
                        },
                        pp,
                        best,
                        divider: "",
                    };
                }
                return Bar {
                    label: rework_label(known.start, &known.name),
                    value: 0.0,
                    up: false,
                    text: String::new(),
                    tone: 0,
                    tip: if known.approximate {
                        format!("{BEFORE_PLAYS}\n{APPROXIMATE}")
                    } else {
                        BEFORE_PLAYS.to_owned()
                    },
                    pp,
                    best,
                    divider: "",
                };
            };
            let delta = change.after - change.before;
            let approximate = change
                .system
                .checked_sub(1)
                .and_then(|before| timeline.systems.get(before))
                .is_some_and(|system| system.approximate);
            let zero = delta.abs() < 0.5;
            Bar {
                label: rework_label(change.time, &known.name),
                value: if zero {
                    0.0
                } else {
                    (delta.abs() / largest) as f32
                },
                up: delta > 0.0,
                text: if zero {
                    "0".to_owned()
                } else {
                    format!("{}{}", about(approximate), signed(delta))
                },
                tone: if zero {
                    0
                } else if delta > 0.0 {
                    1
                } else {
                    3
                },
                tip: moved_tip(&change.moved),
                pp,
                best,
                divider: "",
            }
        })
        .collect();
    let first_estimate = rows
        .iter()
        .position(|(system, _)| timeline.systems[*system].approximate);
    if let Some(index) = first_estimate.filter(|index| *index > 0) {
        rework_bars[index].divider = ESTIMATES;
    }
    let helped = changes.iter().filter(|change| change.1).count();
    let net = changes.iter().fold(0.0, |sum, change| sum + change.0);
    let estimated = timeline.partial || changes.iter().any(|change| change.3);
    let net_mark = about(estimated && net.abs() >= 0.5);
    let worst = changes.iter().min_by(|a, b| a.0.total_cmp(&b.0));
    let rework_title = if net < 0.0 {
        format!("Reworks took {net_mark}{} pp from you", thousands(-net))
    } else {
        format!("Reworks gave you {net_mark}{} pp", thousands(net))
    };
    let mut rework_note = format!("{helped} helped, {} hurt", changes.len() - helped);
    if let Some(worst) = worst.filter(|worst| worst.0 < 0.0) {
        rework_note.push_str(&format!(
            " \u{b7} worst: {} {}{}",
            worst.2,
            about(worst.3),
            signed(worst.0)
        ));
    }
    if let (Some(best), Some(totals), Some(today)) = (best, formulas, today_total) {
        let more = totals[best] - today;
        let top = totals[best].max(today);
        let estimates_higher = timeline
            .systems
            .iter()
            .zip(totals)
            .any(|(system, total)| system.approximate && *total - top >= 0.5);
        if more >= 0.5 {
            let system = &timeline.systems[best];
            rework_note.push_str(&format!(
                "\nYour plays score most by the {} formula ({}): {} pp, {} more than by today's.",
                system.name,
                month_year(system.start, &TimeZone::UTC),
                thousands(totals[best]),
                thousands(more)
            ));
        } else {
            rework_note.push_str(&format!(
                "\nToday's formula gives your plays the most: {} pp.",
                thousands(today)
            ));
        }
        if estimates_higher {
            rework_note.push_str(" Formulas marked \u{2248} are estimates and left out.");
        }
    }
    let spark_top = timeline
        .points
        .iter()
        .map(|point| point.kept)
        .fold(1.0, f64::max);
    let spark_points: Vec<(f64, f64)> = timeline
        .points
        .iter()
        .map(|point| {
            (
                (point.time - from) as f64 / (last.time - from).max(1) as f64 * 100.0,
                32.0 - point.kept / spark_top * 30.0,
            )
        })
        .collect();
    Some(TimelineView {
        spark: path(&spark_points),
        since: format!(
            "since {}",
            year_of(first_replay.map_or(from, |replay| replay.min(from)))
        ),
        hover,
        kpis,
        rework_title,
        rework_note,
        rework_bars,
        firsts_then: first_rows(&timeline.firsts_then, &timeline.systems, zone),
        firsts_now: first_rows(&timeline.firsts_now, &timeline.systems, zone),
        totals_then: total_rows(
            &timeline.totals_then,
            &|at| approximate_at(&timeline.systems, at),
            zone,
        ),
        totals_now: total_rows(&timeline.totals_now, &|_| false, zone),
    })
}

#[cfg(test)]
mod tests {
    use jiff::tz::TimeZone;
    use osu_scans_app::timeline::{SavedEarlier, SavedFirst, SavedSystem, SavedTimeline};
    use osu_scans_core::timeline::{ReworkChange, TimelinePoint, TotalMark};

    use super::{APPROXIMATE, EARLIER_FORMULA, first_rows, gap_text, rework_label, signed, view};

    const DAY: i64 = 86_400;

    fn civil_to_unix(year: i64, month: i64, day: i64) -> i64 {
        let year = if month <= 2 { year - 1 } else { year };
        let era = year.div_euclid(400);
        let year_of_era = year - era * 400;
        let shifted = if month > 2 { month - 3 } else { month + 9 };
        let day_of_year = (153 * shifted + 2) / 5 + day - 1;
        let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
        (era * 146_097 + day_of_era - 719_468) * 86_400
    }

    fn first(milestone: u32, time: i64) -> SavedFirst {
        SavedFirst {
            milestone,
            time,
            then: f64::from(milestone) + 5.0,
            now: f64::from(milestone) - 20.0,
            deleted: false,
            overweighted: false,
            title: "Map".to_owned(),
            version: "Insane".to_owned(),
            beatmap_id: 1,
            beatmapset_id: 2,
            earlier: None,
            from_profile: false,
            mods: String::new(),
            details: None,
            lazer: false,
        }
    }

    #[test]
    fn a_rework_named_after_its_month_is_not_named_twice() {
        assert_eq!(
            rework_label(civil_to_unix(2021, 1, 14), "January 2021"),
            "Jan 2021"
        );
        assert_eq!(
            rework_label(civil_to_unix(2017, 12, 1), "Touch device nerf"),
            "Dec 2017 \u{b7} Touch device nerf"
        );
    }

    #[test]
    fn gaps_read_the_way_people_say_them() {
        let start = civil_to_unix(2017, 6, 18);
        assert_eq!(gap_text(None, start), "");
        assert_eq!(gap_text(Some(start), start + 3_600), "same day");
        assert_eq!(gap_text(Some(start), start + 12 * DAY), "+12 d");
        assert_eq!(gap_text(Some(start), civil_to_unix(2018, 2, 8)), "+8 mo");
        assert_eq!(gap_text(Some(start), civil_to_unix(2018, 6, 18)), "+1 y");
        assert_eq!(
            gap_text(Some(start), civil_to_unix(2018, 8, 20)),
            "+1 y 2 mo"
        );
    }

    #[test]
    fn a_first_beaten_by_a_play_before_ranking_names_it() {
        let mut marked = first(300, civil_to_unix(2024, 8, 25));
        marked.earlier = Some(SavedEarlier {
            time: civil_to_unix(2024, 8, 18),
            pp: 1_269.4,
            title: "Qualified Song".to_owned(),
            version: "Extra".to_owned(),
        });
        let rows = first_rows(
            &[first(200, civil_to_unix(2024, 1, 2)), marked],
            &[],
            &TimeZone::UTC,
        );
        assert_eq!(
            (rows[0].earlier.as_str(), rows[0].earlier_tip.as_str()),
            ("", "")
        );
        assert_eq!(rows[1].earlier, "earlier: 18 Aug 2024");
        assert_eq!(
            rows[1].earlier_tip,
            "1,269 pp on Qualified Song [Extra] on 18 Aug 2024. The map was not ranked yet, so osu! did not count it."
        );
    }

    #[test]
    fn a_first_from_the_profile_is_marked() {
        let mut online = first(400, civil_to_unix(2023, 5, 1));
        online.from_profile = true;
        let rows = first_rows(
            &[first(300, civil_to_unix(2023, 1, 2)), online],
            &[],
            &TimeZone::UTC,
        );
        assert_eq!((rows[0].from_profile, rows[1].from_profile), (false, true));
    }

    #[test]
    fn signed_numbers_use_a_real_minus() {
        assert_eq!(signed(-444.4), "\u{2212}444");
        assert_eq!(signed(235.2), "+235");
        assert_eq!(signed(0.2), "0");
    }

    fn timeline() -> SavedTimeline {
        let system = |start: i64, name: &str, approximate: bool| SavedSystem {
            start,
            name: name.to_owned(),
            approximate,
        };
        SavedTimeline {
            made_at: civil_to_unix(2026, 11, 24),
            first_play: None,
            systems: vec![
                system(civil_to_unix(2014, 1, 27), "ppv2 launch", true),
                system(civil_to_unix(2018, 5, 16), "Hidden rework", false),
                system(civil_to_unix(2019, 2, 5), "Angles and streams", false),
                system(civil_to_unix(2021, 11, 9), "The big rework", false),
            ],
            points: vec![
                TimelinePoint {
                    time: civil_to_unix(2017, 1, 1),
                    kept: 500.0,
                    all: 500.0,
                    today: 0.0,
                },
                TimelinePoint {
                    time: civil_to_unix(2019, 2, 5) - 1,
                    kept: 5_000.0,
                    all: 5_100.0,
                    today: 0.0,
                },
                TimelinePoint {
                    time: civil_to_unix(2019, 2, 5),
                    kept: 5_200.0,
                    all: 5_300.0,
                    today: 0.0,
                },
                TimelinePoint {
                    time: civil_to_unix(2021, 11, 9) - 1,
                    kept: 7_100.0,
                    all: 7_150.0,
                    today: 0.0,
                },
                TimelinePoint {
                    time: civil_to_unix(2021, 11, 9),
                    kept: 6_700.0,
                    all: 6_760.0,
                    today: 0.0,
                },
                TimelinePoint {
                    time: civil_to_unix(2026, 11, 24),
                    kept: 8_400.0,
                    all: 8_460.0,
                    today: 0.0,
                },
            ],
            reworks: vec![
                ReworkChange {
                    system: 1,
                    time: civil_to_unix(2018, 5, 16),
                    before: 4_000.0,
                    after: 4_000.0,
                    moved: Vec::new(),
                },
                ReworkChange {
                    system: 2,
                    time: civil_to_unix(2019, 2, 5),
                    before: 5_000.0,
                    after: 5_200.0,
                    moved: Vec::new(),
                },
                ReworkChange {
                    system: 3,
                    time: civil_to_unix(2021, 11, 9),
                    before: 7_100.0,
                    after: 6_700.0,
                    moved: Vec::new(),
                },
            ],
            firsts_then: vec![first(100, civil_to_unix(2017, 6, 18))],
            firsts_now: Vec::new(),
            regains: Vec::new(),
            totals_then: Vec::new(),
            totals_now: Vec::new(),
            stars: Default::default(),
            formulas: vec![9_800.0, 8_800.0, 9_050.0, 8_460.0],
            playcounts: Vec::new(),
            partial: false,
            first_lazer: None,
            lazer_since: None,
        }
    }

    #[test]
    fn a_saved_timeline_becomes_a_history_view() {
        let shown = view(&timeline(), &TimeZone::UTC).unwrap();
        let labels: Vec<&str> = shown.kpis.iter().map(|kpi| kpi.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "playing since",
                "peak pp",
                "pp earned",
                "pp from reworks",
                "pp now"
            ]
        );
        assert_eq!(shown.kpis[3].value, "\u{2212}200");
        let tips: Vec<bool> = shown.kpis.iter().map(|kpi| !kpi.note.is_empty()).collect();
        assert_eq!(tips, [false, false, true, false, true]);
        assert_eq!(shown.rework_title, "Reworks took 200 pp from you");
        assert_eq!(
            shown.rework_bars.len(),
            4,
            "every pp system gets its row, from before the first play too"
        );
    }

    #[test]
    fn every_rework_is_a_row_from_the_newest_with_the_pp_of_all_plays_by_its_formula() {
        let shown = view(&timeline(), &TimeZone::UTC).unwrap();
        let rows: Vec<(&str, &str, &str, bool)> = shown
            .rework_bars
            .iter()
            .map(|bar| {
                (
                    bar.label.as_str(),
                    bar.text.as_str(),
                    bar.pp.as_str(),
                    bar.best,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (
                    "Nov 2021 \u{b7} The big rework",
                    "\u{2212}400",
                    "8,460 pp",
                    false
                ),
                (
                    "Feb 2019 \u{b7} Angles and streams",
                    "+200",
                    "9,050 pp",
                    true
                ),
                ("May 2018 \u{b7} Hidden rework", "0", "8,800 pp", false),
                ("Jan 2014 \u{b7} ppv2 launch", "", "\u{2248}9,800 pp", false),
            ]
        );
        assert!(
            shown.rework_note.ends_with(
                "\nYour plays score most by the Angles and streams formula (Feb 2019): 9,050 pp, 590 more than by today's. Formulas marked \u{2248} are estimates and left out."
            ),
            "{}",
            shown.rework_note
        );
    }

    #[test]
    fn a_formula_from_before_the_first_play_shows_how_it_moves_the_plays_of_today() {
        let mut shown_timeline = timeline();
        shown_timeline.systems.insert(
            1,
            SavedSystem {
                start: civil_to_unix(2014, 7, 1),
                name: "Length bonus".to_owned(),
                approximate: true,
            },
        );
        for change in &mut shown_timeline.reworks {
            change.system += 1;
        }
        shown_timeline.formulas.insert(1, 9_300.0);
        let shown = view(&shown_timeline, &TimeZone::UTC).unwrap();
        let early: Vec<(&str, &str, i32, bool)> = shown.rework_bars[3..]
            .iter()
            .map(|bar| (bar.label.as_str(), bar.text.as_str(), bar.tone, bar.up))
            .collect();
        assert_eq!(
            early,
            [
                (
                    "Jul 2014 \u{b7} Length bonus",
                    "\u{2248}\u{2212}500",
                    4,
                    false
                ),
                ("Jan 2014 \u{b7} ppv2 launch", "", 0, false),
            ]
        );
        assert!((shown.rework_bars[3].value - 1.0).abs() < 1e-6);
        assert!((shown.rework_bars[0].value - 0.8).abs() < 1e-6);
        assert_eq!(
            shown.rework_bars[3].tip,
            format!("{EARLIER_FORMULA}\n{APPROXIMATE}")
        );
        assert_eq!(shown.rework_title, "Reworks took 200 pp from you");
    }

    #[test]
    fn the_hover_tells_the_day_in_the_players_zone() {
        let zone = TimeZone::fixed(jiff::tz::offset(-5));
        let shown = view(&timeline(), &zone).unwrap();
        assert!(
            shown.hover[0].when.starts_with("31 Dec 2016"),
            "{}",
            shown.hover[0].when
        );
    }

    #[test]
    fn the_window_and_the_pictures_show_the_same_five_numbers() {
        let mut shown_timeline = timeline();
        shown_timeline.reworks[0].after = 4_100.0;
        shown_timeline.points[0].kept = 9_000.0;
        let shown = view(&shown_timeline, &TimeZone::UTC).unwrap();
        let kpis: Vec<(&str, &str, i32)> = shown
            .kpis
            .iter()
            .map(|kpi| (kpi.label.as_str(), kpi.value.as_str(), kpi.tone))
            .collect();
        assert_eq!(
            kpis,
            [
                ("playing since", "2017", 0),
                ("peak pp", "\u{2248}9,000", 0),
                ("pp earned", "\u{2248}8,500", 1),
                ("pp from reworks", "\u{2248}\u{2212}100", 3),
                ("pp now", "8,400", 0),
            ]
        );
        let drawn = crate::share::milestones::chart(
            &shown_timeline,
            &[],
            &|milestone| milestone.to_string(),
            &[],
        )
        .unwrap();
        assert_eq!(
            [
                drawn.since,
                drawn.peak,
                drawn.earned,
                drawn.reworks,
                drawn.now
            ],
            [
                "2017",
                "\u{2248}9,000",
                "\u{2248}8,500",
                "\u{2248}\u{2212}100",
                "8,400"
            ]
        );
    }

    #[test]
    fn numbers_from_reconstructed_eras_carry_an_approximate_mark() {
        let mut shown_timeline = timeline();
        shown_timeline.reworks[0].after = 4_100.0;
        shown_timeline.firsts_now = vec![first(200, civil_to_unix(2019, 3, 1))];
        shown_timeline.totals_then = vec![
            TotalMark {
                milestone: 1_000,
                time: civil_to_unix(2017, 3, 1),
            },
            TotalMark {
                milestone: 2_000,
                time: civil_to_unix(2018, 6, 1),
            },
        ];
        shown_timeline.totals_now = shown_timeline.totals_then.clone();
        let shown = view(&shown_timeline, &TimeZone::UTC).unwrap();
        assert_eq!(
            shown.firsts_then[0].values,
            "\u{2248}105 then \u{b7} 80 now"
        );
        assert_eq!(shown.firsts_now[0].values, "205 then \u{b7} 180 now");
        assert_eq!(shown.totals_then[0].date, "\u{2248}1 Mar 2017");
        assert_eq!(shown.totals_then[1].date, "1 Jun 2018");
        assert_eq!(shown.totals_now[0].date, "1 Mar 2017");
        assert_eq!(shown.hover[0].pp, "\u{2248}500 pp");
        assert!(!shown.hover[1].pp.contains('\u{2248}'));
        assert_eq!(shown.rework_bars[2].text, "\u{2248}+100");
        assert_eq!(shown.rework_bars[1].text, "+200");
        assert_eq!(shown.rework_title, "Reworks took \u{2248}100 pp from you");
    }

    #[test]
    fn the_title_of_the_reworks_marks_an_estimate_like_the_number_above_it() {
        let title = |partial: bool, after: f64| {
            let mut shown = timeline();
            shown.partial = partial;
            shown.reworks = vec![ReworkChange {
                system: 3,
                time: 1_600_000_000,
                before: 1000.0,
                after,
                moved: Vec::new(),
            }];
            view(&shown, &TimeZone::UTC).unwrap().rework_title
        };
        assert_eq!(title(true, 800.0), "Reworks took \u{2248}200 pp from you");
        assert_eq!(title(true, 1200.0), "Reworks gave you \u{2248}200 pp");
        assert_eq!(title(false, 800.0), "Reworks took 200 pp from you");
        assert_eq!(title(true, 1000.0), "Reworks gave you 0 pp");
    }

    #[test]
    fn a_rework_bar_names_the_plays_it_moved_most() {
        let mut shown_timeline = timeline();
        shown_timeline.reworks[1].moved = vec![
            osu_scans_core::timeline::Moved {
                play: 0,
                title: "Hidamari no Uta".to_owned(),
                version: "Expert".to_owned(),
                creator: String::new(),
                before: 527.4,
                after: 219.0,
            },
            osu_scans_core::timeline::Moved {
                play: 1,
                title: "Lonely Go!".to_owned(),
                version: "Fiery's Extreme".to_owned(),
                creator: String::new(),
                before: 318.2,
                after: 345.8,
            },
        ];
        let shown = view(&shown_timeline, &TimeZone::UTC).unwrap();
        assert_eq!(
            shown.rework_bars[1].tip,
            "Moved most:\nHidamari no Uta [Expert]: 527 \u{2192} 219\nLonely Go! [Fiery's Extreme]: 318 \u{2192} 346"
        );
        assert_eq!(
            view(&timeline(), &TimeZone::UTC).unwrap().rework_bars[1].tip,
            ""
        );
    }

    #[test]
    fn maps_of_one_name_in_a_rework_are_told_apart_by_their_mapper() {
        let moved = |play: usize, title: &str, creator: &str, before: f64, after: f64| {
            osu_scans_core::timeline::Moved {
                play,
                title: title.to_owned(),
                version: "Expert".to_owned(),
                creator: creator.to_owned(),
                before,
                after,
            }
        };
        let mut shown_timeline = timeline();
        shown_timeline.reworks[1].moved = vec![
            moved(0, "Hidamari no Uta", "-Keitaro", 446.0, 254.0),
            moved(1, "Hidamari no Uta", "Seto Kousuke", 296.0, 188.0),
            moved(2, "Zan'ei", "Someone", 316.0, 255.0),
        ];
        let shown = view(&shown_timeline, &TimeZone::UTC).unwrap();
        assert_eq!(
            shown.rework_bars[1].tip,
            "Moved most:\nHidamari no Uta (-Keitaro) [Expert]: 446 \u{2192} 254\nHidamari no Uta (Seto Kousuke) [Expert]: 296 \u{2192} 188\nZan'ei [Expert]: 316 \u{2192} 255"
        );
    }

    #[test]
    fn era_starts_read_the_same_month_everywhere() {
        let mut shown_timeline = timeline();
        shown_timeline.systems[1].start = civil_to_unix(2018, 5, 1);
        shown_timeline.reworks[0].time = civil_to_unix(2018, 5, 1);
        shown_timeline.reworks[0].after = 4_100.0;
        let west = TimeZone::fixed(jiff::tz::offset(-5));
        let shown = view(&shown_timeline, &west).unwrap();
        assert_eq!(shown.rework_bars[2].label, "May 2018 \u{b7} Hidden rework");
        let boundary = shown_timeline.points[1].time;
        let point = shown_timeline
            .points
            .iter()
            .position(|point| point.time == boundary)
            .unwrap();
        assert!(shown.hover[point].when.starts_with("4 Feb 2019"));
    }
}
