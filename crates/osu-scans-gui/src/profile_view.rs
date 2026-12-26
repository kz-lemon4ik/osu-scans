use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};
use osu_scans_app::history::SavedScan;
use osu_scans_app::rows::{OnlineRow, mod_acronyms, thousands};
use osu_scans_app::timeline::MonthPlays;

use crate::share::milestones::{Lane, MilestonePlay, Ring};
use crate::share::rasters::CoverKey;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Count {
    pub label: String,
    pub count: usize,
    pub share: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProfileView {
    pub stats: Vec<(String, String)>,
    pub plays: Vec<f32>,
    pub plays_note: String,
    pub years: Vec<(f32, String)>,
    pub by_pp: Vec<Count>,
    pub by_year: Vec<Count>,
    pub top_note: String,
}

const ROWS: usize = 8;
const STEPS: [u32; 5] = [100, 200, 250, 500, 1_000];
const MANY_YEARS: i32 = 10;

pub fn profile_view(scan: &SavedScan, zone: &TimeZone) -> Option<ProfileView> {
    let rows = scan.online();
    let months = scan
        .profile
        .as_ref()
        .map(|profile| profile.playcounts.as_slice())
        .unwrap_or_default();
    if rows.is_empty() && scan.profile.is_none() {
        return None;
    }
    let (plays, years) = plays(months);
    Some(ProfileView {
        stats: stats(scan, months, zone),
        plays,
        plays_note: busiest(months),
        years,
        by_pp: by_pp(rows),
        by_year: by_year(rows, zone),
        top_note: top_note(rows, zone),
    })
}

fn at(unix: i64, zone: &TimeZone) -> Option<Zoned> {
    Timestamp::from_second(unix)
        .ok()
        .map(|time| time.to_zoned(zone.clone()))
}

fn stats(scan: &SavedScan, months: &[MonthPlays], zone: &TimeZone) -> Vec<(String, String)> {
    let mut stats = Vec::new();
    if let Some(first) = months
        .first()
        .and_then(|month| at(month.time, &TimeZone::UTC))
    {
        let total: u64 = months.iter().map(|month| u64::from(month.count)).sum();
        stats.push((first.year().to_string(), "playing since".to_owned()));
        stats.push((thousands(total as f64), "plays".to_owned()));
    }
    let best = scan.online().iter().map(|row| row.pp).reduce(f64::max);
    if let Some(best) = best {
        stats.push((thousands(best), "top play pp".to_owned()));
    }
    let profile = scan.profile.as_ref();
    if let Some(peak) = profile.and_then(|profile| profile.rank_highest) {
        let day = at(peak.time, zone).map_or_else(String::new, |day| {
            format!(", {}", day.strftime("%-d %b %Y"))
        });
        stats.push((
            format!("#{}", thousands(f64::from(peak.rank))),
            format!("best rank{day}"),
        ));
    }
    if let Some(rank) = profile.and_then(|profile| profile.rank_before) {
        stats.push((
            format!("#{}", thousands(f64::from(rank))),
            "rank 90 days ago".to_owned(),
        ));
    }
    stats
}

fn month_number(unix: i64) -> Option<i32> {
    let day = at(unix, &TimeZone::UTC)?;
    Some(i32::from(day.year()) * 12 + i32::from(day.month()) - 1)
}

fn plays(months: &[MonthPlays]) -> (Vec<f32>, Vec<(f32, String)>) {
    let most = months.iter().map(|month| month.count).max().unwrap_or(0);
    let ends = (
        months.first().and_then(|month| month_number(month.time)),
        months.last().and_then(|month| month_number(month.time)),
    );
    let (Some(first), Some(last)) = ends else {
        return (Vec::new(), Vec::new());
    };
    if most == 0 || last <= first {
        return (Vec::new(), Vec::new());
    }
    let mut shares = vec![0.0; usize::try_from(last - first + 1).unwrap_or_default()];
    for month in months {
        let index =
            month_number(month.time).and_then(|number| usize::try_from(number - first).ok());
        if let Some(share) = index.and_then(|index| shares.get_mut(index)) {
            *share = month.count as f32 / most as f32;
        }
    }
    let (start, end) = (first.div_euclid(12), last.div_euclid(12));
    let every = if end - start > MANY_YEARS { 2 } else { 1 };
    let years = (start + 1..=end)
        .filter(|year| (end - year) % every == 0)
        .map(|year| {
            (
                (year * 12 - first) as f32 / shares.len() as f32,
                year.to_string(),
            )
        })
        .collect();
    (shares, years)
}

fn busiest(months: &[MonthPlays]) -> String {
    months
        .iter()
        .max_by_key(|month| month.count)
        .filter(|month| month.count > 0)
        .and_then(|month| {
            let day = at(month.time, &TimeZone::UTC)?;
            Some(format!(
                "most in {}: {} plays",
                day.strftime("%B %Y"),
                thousands(f64::from(month.count))
            ))
        })
        .unwrap_or_default()
}

fn bins(rows: &[OnlineRow], step: u32) -> Vec<(u32, usize)> {
    let floor = |pp: f64| (pp.max(0.0) as u32 / step) * step;
    let top = rows.iter().map(|row| floor(row.pp)).max().unwrap_or(0);
    let low = rows.iter().map(|row| floor(row.pp)).min().unwrap_or(0);
    (low..=top)
        .rev()
        .step_by(step as usize)
        .map(|from| {
            (
                from,
                rows.iter().filter(|row| floor(row.pp) == from).count(),
            )
        })
        .collect()
}

fn by_pp(rows: &[OnlineRow]) -> Vec<Count> {
    if rows.is_empty() {
        return Vec::new();
    }
    let step = STEPS
        .into_iter()
        .find(|step| bins(rows, *step).len() <= ROWS)
        .unwrap_or(STEPS[STEPS.len() - 1]);
    let found = bins(rows, step);
    let most = found
        .iter()
        .map(|(_, count)| *count)
        .max()
        .unwrap_or(1)
        .max(1);
    found
        .iter()
        .map(|(from, count)| Count {
            label: format!(
                "{}\u{2013}{}",
                thousands(f64::from(*from)),
                thousands(f64::from(from + step - 1))
            ),
            count: *count,
            share: *count as f32 / most as f32,
        })
        .collect()
}

fn by_year(rows: &[OnlineRow], zone: &TimeZone) -> Vec<Count> {
    let years: Vec<i16> = rows
        .iter()
        .filter(|row| row.unix_time > 0)
        .filter_map(|row| at(row.unix_time, zone))
        .map(|day| day.year())
        .collect();
    let (Some(first), Some(last)) = (years.iter().min(), years.iter().max()) else {
        return Vec::new();
    };
    let count = |year: i16| years.iter().filter(|other| **other == year).count();
    let most = (*first..=*last).map(count).max().unwrap_or(1).max(1);
    (*first..=*last)
        .map(|year| Count {
            label: year.to_string(),
            count: count(year),
            share: count(year) as f32 / most as f32,
        })
        .collect()
}

pub fn year_lane(rows: &[OnlineRow], year: &str, zone: &TimeZone) -> Option<Lane> {
    let wanted: i16 = year.parse().ok()?;
    let mixed = rows.iter().any(|row| row.lazer);
    let mut found: Vec<(&OnlineRow, Zoned)> = rows
        .iter()
        .filter(|row| row.unix_time > 0)
        .filter_map(|row| at(row.unix_time, zone).map(|day| (row, day)))
        .filter(|(_, day)| day.year() == wanted)
        .collect();
    if found.is_empty() {
        return None;
    }
    found.sort_by(|a, b| b.0.pp.total_cmp(&a.0.pp));
    let milestone = u32::try_from(wanted).ok()?;
    Some(Lane {
        milestone,
        low: milestone,
        plays: found
            .into_iter()
            .map(|(row, day)| MilestonePlay {
                ring: Ring::Again,
                cover: row.beatmapset_id.filter(|id| *id > 0).map(CoverKey::Set),
                title: row.title.clone(),
                version: row.version.clone(),
                day: day.strftime("%-d %b %Y").to_string(),
                time: day.strftime("%H:%M").to_string(),
                then: format!("{} pp", thousands(row.pp)),
                now: String::new(),
                below: false,
                mods: crate::share::milestones::with_classic(
                    mod_acronyms(&row.mods),
                    crate::share::milestones::lazer_mark(row.lazer, row.unix_time, mixed),
                ),
                beatmap_id: row.beatmap_id,
                note: String::new(),
                loved: false,
                overweighted: false,
                unranked: false,
                fair: false,
                lazer: crate::share::milestones::lazer_mark(row.lazer, row.unix_time, mixed),
                first: None,
            })
            .collect(),
    })
}

fn top_note(rows: &[OnlineRow], zone: &TimeZone) -> String {
    let times = || {
        rows.iter()
            .map(|row| row.unix_time)
            .filter(|time| *time > 0)
    };
    let day = |time: Option<i64>| {
        time.and_then(|time| at(time, zone))
            .map(|day| day.strftime("%-d %b %Y").to_string())
    };
    match (day(times().min()), day(times().max())) {
        (Some(oldest), Some(newest)) => format!(
            "{} plays \u{b7} oldest {oldest} \u{b7} newest {newest}",
            rows.len()
        ),
        _ => String::new(),
    }
}

#[cfg(test)]
pub(crate) fn sample_profile_scan() -> SavedScan {
    tests::known()
}

#[cfg(test)]
mod tests {
    use jiff::tz::TimeZone;
    use osu_scans_app::history::{RankAt, SavedProfile, SavedScan, VERSION};
    use osu_scans_app::pipeline::PotentialResult;
    use osu_scans_app::rows::{Hits, OnlineRow};
    use osu_scans_app::timeline::MonthPlays;
    use osu_scans_core::grade::Grade;

    use super::{Count, profile_view, year_lane};
    use crate::share::milestones::Ring;

    const JAN_2016: i64 = 1_451_606_400;
    const DAY: i64 = 86_400;

    fn row(place: usize, pp: f64, unix_time: i64) -> OnlineRow {
        OnlineRow {
            place,
            pp,
            weight: 1.0,
            weighted: pp,
            beatmap_id: 7,
            beatmapset_id: None,
            artist: "A".into(),
            title: "T".into(),
            version: "V".into(),
            creator: "C".into(),
            mods: String::new(),
            accuracy: 99.0,
            grade: Grade::S,
            hits: Hits {
                n300: 1,
                n100: 0,
                n50: 0,
                misses: 0,
            },
            score: 1,
            max_combo: 1,
            beatmap_md5: None,
            score_page: None,
            unix_time,
            played: String::new(),
            lazer: false,
        }
    }

    fn scan(rows: Vec<OnlineRow>, profile: Option<SavedProfile>) -> SavedScan {
        SavedScan {
            version: VERSION,
            made_at: JAN_2016 + 4000 * DAY,
            player_id: 1,
            player_name: "mrekk".into(),
            include_all: false,
            check_missing: false,
            lost: Vec::new(),
            lost_total: 0,
            lost_ranked: 0,
            before_cutoff: None,
            timeline: None,
            restored_timeline: None,
            coverage: None,
            profile,
            missing: None,
            potential: Some(PotentialResult {
                current_pp: 30_000.0,
                potential_pp: 30_000.0,
                current_accuracy: 98.0,
                potential_accuracy: 98.0,
                global_rank: Some(1),
                lost_in_top: 0,
                extras_counted: false,
                rows: Vec::new(),
                online: rows,
                extras: Vec::new(),
            }),
        }
    }

    fn month(day: i64, count: u32) -> MonthPlays {
        MonthPlays {
            time: JAN_2016 + day * DAY,
            count,
        }
    }

    pub(crate) fn known() -> SavedScan {
        scan(
            vec![
                row(1, 1_632.4, JAN_2016 + 3_000 * DAY),
                row(2, 1_540.0, JAN_2016 + 2_000 * DAY),
                row(3, 1_310.0, JAN_2016 + 3_100 * DAY),
                row(4, 1_299.6, JAN_2016 + 2_100 * DAY),
            ],
            Some(SavedProfile {
                playcounts: vec![month(0, 100), month(31, 0), month(366, 1_200)],
                rank_highest: Some(RankAt {
                    rank: 1,
                    time: JAN_2016 + 2_253 * DAY,
                }),
                rank_before: Some(3),
            }),
        )
    }

    fn counts(list: &[Count]) -> Vec<(&str, usize)> {
        list.iter()
            .map(|item| (item.label.as_str(), item.count))
            .collect()
    }

    #[test]
    fn the_profile_tells_its_numbers() {
        let view = profile_view(&known(), &TimeZone::UTC).unwrap();
        let stats: Vec<(&str, &str)> = view
            .stats
            .iter()
            .map(|(value, label)| (value.as_str(), label.as_str()))
            .collect();
        assert_eq!(
            stats,
            [
                ("2016", "playing since"),
                ("1,300", "plays"),
                ("1,632", "top play pp"),
                ("#1", "best rank, 3 Mar 2022"),
                ("#3", "rank 90 days ago"),
            ]
        );
    }

    #[test]
    fn the_top_is_counted_in_each_hundred_of_pp_with_the_empty_ones_between() {
        let view = profile_view(&known(), &TimeZone::UTC).unwrap();
        assert_eq!(
            counts(&view.by_pp),
            [
                ("1,600\u{2013}1,699", 1),
                ("1,500\u{2013}1,599", 1),
                ("1,400\u{2013}1,499", 0),
                ("1,300\u{2013}1,399", 1),
                ("1,200\u{2013}1,299", 1)
            ]
        );
        assert_eq!(view.by_pp[0].share, 1.0);
        assert_eq!(view.by_pp[2].share, 0.0);
        let wide = scan(
            (0..40)
                .map(|i| row(1, 2_000.0 - f64::from(i) * 50.0, JAN_2016))
                .collect(),
            None,
        );
        let view = profile_view(&wide, &TimeZone::UTC).unwrap();
        assert_eq!(
            counts(&view.by_pp),
            [
                ("2,000\u{2013}2,499", 1),
                ("1,500\u{2013}1,999", 10),
                ("1,000\u{2013}1,499", 10),
                ("500\u{2013}999", 10),
                ("0\u{2013}499", 9)
            ]
        );
        assert_eq!(
            view.by_pp.iter().map(|count| count.count).sum::<usize>(),
            40
        );
        assert_eq!(view.by_pp[1].share, 1.0);
    }

    #[test]
    fn a_year_opens_its_top_plays_best_first_as_cards() {
        let mut scan = known();
        scan.potential.as_mut().unwrap().online[2].mods = "HDDT".into();
        scan.potential.as_mut().unwrap().online[2].pp = 1_700.0;
        scan.potential.as_mut().unwrap().online[2].beatmapset_id = Some(42);
        scan.potential.as_mut().unwrap().online[0].beatmapset_id = Some(0);
        let lane = year_lane(scan.online(), "2024", &TimeZone::UTC).unwrap();
        assert_eq!(lane.milestone, 2024);
        let shown: Vec<(&str, &str, &[String])> = lane
            .plays
            .iter()
            .map(|play| (play.then.as_str(), play.now.as_str(), play.mods.as_slice()))
            .collect();
        assert_eq!(
            shown,
            [
                ("1,700 pp", "", &["HD".to_owned(), "DT".to_owned()][..]),
                ("1,632 pp", "", &[][..])
            ]
        );
        let first = &lane.plays[0];
        assert_eq!((first.title.as_str(), first.version.as_str()), ("T", "V"));
        assert_eq!(first.day, "27 Jun 2024");
        assert_eq!(first.beatmap_id, 7);
        assert_eq!(first.ring, Ring::Again);
        assert_eq!(first.cover, Some(crate::share::rasters::CoverKey::Set(42)));
        assert_eq!(lane.plays[1].cover, None);
        assert_eq!(year_lane(scan.online(), "2022", &TimeZone::UTC), None);
        assert_eq!(year_lane(scan.online(), "x", &TimeZone::UTC), None);
    }

    #[test]
    fn the_top_is_counted_by_year_with_the_empty_years_between() {
        let view = profile_view(&known(), &TimeZone::UTC).unwrap();
        assert_eq!(
            counts(&view.by_year),
            [("2021", 2), ("2022", 0), ("2023", 0), ("2024", 2)]
        );
        assert_eq!(view.by_year[0].share, 1.0);
        assert_eq!(view.by_year[1].share, 0.0);
        assert_eq!(
            view.top_note,
            "4 plays \u{b7} oldest 23 Jun 2021 \u{b7} newest 27 Jun 2024"
        );
    }

    #[test]
    fn the_plays_stand_in_every_month_and_name_the_busiest_one() {
        let view = profile_view(&known(), &TimeZone::UTC).unwrap();
        assert_eq!(view.plays.len(), 13);
        assert_eq!((view.plays[0], view.plays[12]), (100.0 / 1_200.0, 1.0));
        assert!(view.plays[1..12].iter().all(|share| *share == 0.0));
        assert_eq!(view.plays_note, "most in January 2017: 1,200 plays");
        assert_eq!(view.years.len(), 1);
        assert_eq!(view.years[0].1, "2017");
        assert_eq!(view.years[0].0, 12.0 / 13.0);
    }

    #[test]
    fn what_the_profile_does_not_tell_is_left_out() {
        let top = scan(vec![row(1, 250.0, JAN_2016)], None);
        let view = profile_view(&top, &TimeZone::UTC).unwrap();
        assert_eq!(view.stats.len(), 1);
        assert!(view.plays.is_empty() && view.years.is_empty());
        assert_eq!(counts(&view.by_pp), [("200\u{2013}299", 1)]);
        assert_eq!(counts(&view.by_year), [("2016", 1)]);
        let low = scan(vec![row(1, 42.0, JAN_2016)], None);
        assert_eq!(
            counts(&profile_view(&low, &TimeZone::UTC).unwrap().by_pp),
            [("0\u{2013}99", 1)]
        );
        let months = scan(
            Vec::new(),
            Some(SavedProfile {
                playcounts: vec![month(0, 5)],
                rank_highest: None,
                rank_before: None,
            }),
        );
        let view = profile_view(&months, &TimeZone::UTC).unwrap();
        assert_eq!(view.stats.len(), 2);
        assert!(view.by_pp.is_empty() && view.by_year.is_empty());
        assert_eq!(view.top_note, "");
        assert!(view.plays.is_empty());
        assert_eq!(profile_view(&scan(Vec::new(), None), &TimeZone::UTC), None);
    }
}
