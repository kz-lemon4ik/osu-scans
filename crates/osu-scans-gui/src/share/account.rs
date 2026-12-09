use jiff::Timestamp;
use jiff::civil::date;
use jiff::tz::TimeZone;
use osu_scans_app::timeline::SavedTimeline;

use crate::share::milestones::{Mark, Side, Stats, stats};
use crate::timeline_view::{about, approximate_at};

pub const TRACK: f64 = 470.0;
const DAY: i64 = 86_400;
const HOUR: i64 = 3_600;
const MINUTE: i64 = 60;
const YEARS_SHOWN: i32 = 6;

#[derive(Clone, Debug, PartialEq)]
pub struct AccountRow {
    pub label: String,
    pub then_x: f32,
    pub now_x: Option<f32>,
    pub then_text: String,
    pub now_text: String,
    pub gap: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AccountCard {
    pub subtitle: String,
    pub stats: Stats,
    pub rows: Vec<AccountRow>,
    pub years: Vec<Mark>,
}

pub fn account_card(timeline: &SavedTimeline, zone: &TimeZone) -> Option<AccountCard> {
    if timeline.totals_then.is_empty() {
        return None;
    }
    let (start, end) = (timeline.points.first()?.time, timeline.points.last()?.time);
    if timeline.points.len() < 2 {
        return None;
    }
    let stats = stats(timeline)?;
    let subtitle = format!(
        "total pp milestones, {} to {}",
        year(start, &TimeZone::UTC),
        year(end, &TimeZone::UTC)
    );
    let tx = |at: i64| {
        ((at - start) as f64 / (end - start).max(1) as f64 * TRACK).clamp(0.0, TRACK) as f32
    };
    let mut marks = timeline.totals_then.clone();
    marks.sort_by_key(|mark| std::cmp::Reverse(mark.milestone));
    let rows = marks
        .iter()
        .map(|then| {
            let now = timeline
                .totals_now
                .iter()
                .find(|now| now.milestone == then.milestone);
            AccountRow {
                label: kilo(then.milestone),
                then_x: tx(then.time),
                now_x: now.map(|now| tx(now.time)),
                then_text: format!(
                    "{}{}",
                    about(approximate_at(&timeline.systems, then.time)),
                    moment(then.time, zone)
                ),
                now_text: now.map_or_else(String::new, |now| moment(now.time, zone)),
                gap: now.map_or_else(
                    || "not reached today".to_owned(),
                    |now| gap(then.time, now.time),
                ),
            }
        })
        .collect();
    let (first, last) = (year(start, &TimeZone::UTC), year(end, &TimeZone::UTC));
    let step = if last - first > YEARS_SHOWN { 2 } else { 1 };
    let years = (first + 1..=last)
        .filter(|year| year % step == 0)
        .filter_map(|year| {
            let at = date(i16::try_from(year).ok()?, 1, 1)
                .to_zoned(TimeZone::UTC)
                .ok()?
                .timestamp()
                .as_second();
            Some(Mark {
                x: tx(at),
                y: 0.0,
                label: year.to_string(),
                side: Side::Above,
                at,
            })
        })
        .collect();
    Some(AccountCard {
        subtitle,
        stats,
        rows,
        years,
    })
}

pub fn kilo(milestone: u32) -> String {
    format!("{}k", milestone / 1_000)
}

fn year(unix: i64, zone: &TimeZone) -> i32 {
    Timestamp::from_second(unix)
        .map(|time| i32::from(time.to_zoned(zone.clone()).year()))
        .unwrap_or_default()
}

fn moment(unix: i64, zone: &TimeZone) -> String {
    Timestamp::from_second(unix)
        .map(|time| {
            time.to_zoned(zone.clone())
                .strftime("%-d %b %Y  %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn gap(then: i64, now: i64) -> String {
    let apart = (then - now).abs();
    if apart == 0 {
        return "same moment".to_owned();
    }
    let (size, unit) = if apart >= DAY {
        (apart / DAY, "day")
    } else if apart >= HOUR {
        (apart / HOUR, "hour")
    } else {
        ((apart / MINUTE).max(1), "minute")
    };
    let units = if size == 1 {
        unit.to_owned()
    } else {
        format!("{unit}s")
    };
    let way = if now < then { "earlier" } else { "later" };
    format!("{size} {units} {way}")
}

#[cfg(test)]
mod tests {
    use jiff::tz::{TimeZone, offset};
    use osu_scans_app::timeline::{SavedSystem, SavedTimeline};
    use osu_scans_core::timeline::{TimelinePoint, TotalMark};

    use super::{AccountRow, TRACK, account_card};

    const JAN_2017: i64 = 1_483_228_800;
    const JAN_2019: i64 = 1_546_300_800;
    const DAY: i64 = 86_400;
    const HOUR: i64 = 3_600;

    fn total(milestone: u32, time: i64) -> TotalMark {
        TotalMark { milestone, time }
    }

    fn timeline(then: Vec<TotalMark>, now: Vec<TotalMark>) -> SavedTimeline {
        let point = |time: i64, kept: f64| TimelinePoint {
            time,
            kept,
            all: kept,
            today: 0.0,
        };
        SavedTimeline {
            made_at: JAN_2019,
            first_play: Some(JAN_2017),
            systems: vec![SavedSystem {
                start: 0,
                name: "Old".to_owned(),
                approximate: false,
            }],
            points: vec![point(JAN_2017, 100.0), point(JAN_2019, 2_400.0)],
            reworks: Vec::new(),
            firsts_then: Vec::new(),
            firsts_now: Vec::new(),
            regains: Vec::new(),
            totals_then: then,
            totals_now: now,
            stars: Default::default(),
            formulas: Vec::new(),
            playcounts: Vec::new(),
            partial: false,
            first_lazer: None,
            lazer_since: None,
        }
    }

    #[test]
    fn each_thousand_gets_a_row_from_the_top_with_when_it_was_reached_then_and_by_todays_formula() {
        let card = account_card(
            &timeline(
                vec![
                    total(1_000, JAN_2017 + 100 * DAY + 13 * HOUR),
                    total(2_000, JAN_2017 + 400 * DAY),
                ],
                vec![
                    total(1_000, JAN_2017 + 90 * DAY + 13 * HOUR),
                    total(2_000, JAN_2017 + 400 * DAY + 3 * HOUR),
                ],
            ),
            &TimeZone::fixed(offset(5)),
        )
        .unwrap();
        let texts: Vec<(&str, &str, &str, &str)> = card
            .rows
            .iter()
            .map(|row| {
                (
                    row.label.as_str(),
                    row.then_text.as_str(),
                    row.now_text.as_str(),
                    row.gap.as_str(),
                )
            })
            .collect();
        assert_eq!(
            texts,
            [
                (
                    "2k",
                    "5 Feb 2018  05:00",
                    "5 Feb 2018  08:00",
                    "3 hours later"
                ),
                (
                    "1k",
                    "11 Apr 2017  18:00",
                    "1 Apr 2017  18:00",
                    "10 days earlier"
                ),
            ]
        );
        assert_eq!(card.subtitle, "total pp milestones, 2017 to 2019");
    }

    #[test]
    fn a_thousand_lost_by_todays_formula_says_so_and_one_moment_is_the_same_moment() {
        let card = account_card(
            &timeline(
                vec![total(1_000, JAN_2017 + DAY), total(2_000, JAN_2019 - DAY)],
                vec![total(1_000, JAN_2017 + DAY)],
            ),
            &TimeZone::UTC,
        )
        .unwrap();
        let gaps: Vec<(&str, bool)> = card
            .rows
            .iter()
            .map(|row| (row.gap.as_str(), row.now_x.is_some()))
            .collect();
        assert_eq!(gaps, [("not reached today", false), ("same moment", true)]);
        assert_eq!(card.rows[0].now_text, "");
    }

    #[test]
    fn the_dots_share_one_time_track_from_the_first_point_to_the_last() {
        let card = account_card(
            &timeline(
                vec![total(1_000, JAN_2017), total(2_000, JAN_2019)],
                vec![total(1_000, JAN_2017 - 5 * DAY), total(2_000, JAN_2019)],
            ),
            &TimeZone::UTC,
        )
        .unwrap();
        let at = |row: &AccountRow| (row.then_x, row.now_x);
        assert_eq!(at(&card.rows[0]), (TRACK as f32, Some(TRACK as f32)));
        assert_eq!(at(&card.rows[1]), (0.0, Some(0.0)));
        let years: Vec<&str> = card.years.iter().map(|mark| mark.label.as_str()).collect();
        assert_eq!(years, ["2018", "2019"]);
        assert!(
            card.years
                .iter()
                .all(|mark| (0.0..=TRACK as f32).contains(&mark.x))
        );
    }

    #[test]
    fn a_history_without_thousands_has_no_account_picture() {
        assert!(account_card(&timeline(Vec::new(), Vec::new()), &TimeZone::UTC).is_none());
    }
}
