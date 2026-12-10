use std::cmp::Reverse;
use std::collections::{BTreeSet, HashSet};

use jiff::Timestamp;
use jiff::civil::date;
use jiff::tz::TimeZone;
use osu_scans_app::rows::thousands;
use osu_scans_app::timeline::{MonthPlays, SavedFirst, SavedSystem, SavedTimeline};
use osu_scans_core::timeline::LAZER_PP_SINCE;

use crate::share::rasters::CoverKey;
use crate::table::mod_acronyms;
use crate::timeline_view::{about, approximate_at};

pub const CHART_WIDTH: f32 = 924.0;
pub const CHART_HEIGHT: f32 = 176.0;
pub const PER_ROW: usize = 3;
const LEFT: f64 = 50.0;
const RIGHT: f64 = 22.0;
const TOP: f64 = 30.0;
const BOTTOM: f64 = 6.0;
const MONTH: i64 = 31 * 86_400;
const MONTH_MIDDLE: i64 = 15 * 86_400;
const LABEL_GAP: f64 = 6.0;
const LABEL_UNDER: f64 = 26.0;
const LABEL_ASIDE: f64 = 8.0;
const LABEL_HEIGHT: f64 = 11.0;
const LINE_STEP: f64 = 2.0;
const LINE_ROOM: f64 = 3.0;
const DOT_ROOM: f64 = 8.0;
const FIRST_LETTER: f64 = 9.0;
const AGAIN_LETTER: f64 = 8.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub x: f32,
    pub y: f32,
    pub label: String,
    pub side: Side,
    pub at: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Above,
    Below,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ring {
    First,
    Again,
    Today,
    #[default]
    Missing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Up,
    Down,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MilestonePlay {
    pub ring: Ring,
    pub cover: Option<CoverKey>,
    pub title: String,
    pub version: String,
    pub day: String,
    pub time: String,
    pub then: String,
    pub now: String,
    pub below: bool,
    pub mods: Vec<String>,
    pub beatmap_id: u32,
    pub note: String,
    pub loved: bool,
    pub overweighted: bool,
    pub unranked: bool,
    pub fair: bool,
    pub lazer: i32,
    pub first: Option<Box<SavedFirst>>,
}

pub const CLASSIC: i32 = 3;

pub fn lazer_mark(lazer: bool, time: i64, mixed: bool) -> i32 {
    match (lazer, time < LAZER_PP_SINCE) {
        (false, _) if mixed => CLASSIC,
        (false, _) => 0,
        (true, false) => 1,
        (true, true) => 2,
    }
}

pub fn with_classic(mut mods: Vec<String>, mark: i32) -> Vec<String> {
    if mark == CLASSIC {
        mods.push("CL".to_owned());
    }
    mods
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lane {
    pub milestone: u32,
    pub low: u32,
    pub plays: Vec<MilestonePlay>,
}

impl Lane {
    pub fn label(&self, label: &dyn Fn(u32) -> String) -> String {
        if self.low == self.milestone {
            label(self.milestone)
        } else {
            format!("{}\n\u{2013}\n{}", label(self.low), label(self.milestone))
        }
    }
}

fn same_cards(a: &[MilestonePlay], b: &[MilestonePlay]) -> bool {
    let key = |play: &MilestonePlay| {
        (
            play.ring,
            play.cover.clone(),
            play.title.clone(),
            play.version.clone(),
            play.day.clone(),
            play.time.clone(),
            play.then.clone(),
            play.now.clone(),
            play.below,
            play.mods.clone(),
            (play.beatmap_id, play.note.clone(), play.lazer),
            (play.loved, play.overweighted, play.unranked, play.fair),
        )
    };
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| key(a) == key(b))
}

fn merged(lanes: Vec<Lane>) -> Vec<Lane> {
    let mut merged: Vec<Lane> = Vec::new();
    for lane in lanes {
        match merged.last_mut() {
            Some(last) if same_cards(&last.plays, &lane.plays) => last.low = lane.milestone,
            _ => merged.push(lane),
        }
    }
    merged
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    pub subtitle: String,
    pub path: String,
    pub plays_path: String,
    pub ticks: Vec<Mark>,
    pub firsts: Vec<Mark>,
    pub again: Vec<Mark>,
    pub years: Vec<Mark>,
    pub lazer: Vec<Mark>,
    pub lazer_early: bool,
    pub since: String,
    pub lazer_since: String,
    pub now: String,
    pub peak: String,
    pub earned: String,
    pub reworks: String,
    pub reworks_tone: Tone,
    pub start: i64,
    pub end: i64,
    pub width: f64,
    pub height: f64,
    curve: Curve,
}

impl Chart {
    pub fn x_at(&self, time: i64) -> f64 {
        LEFT + (time - self.start) as f64 / (self.end - self.start).max(1) as f64
            * (self.width - LEFT - RIGHT)
    }

    pub fn time_at(&self, x: f64) -> i64 {
        let share = ((x - LEFT) / (self.width - LEFT - RIGHT).max(1.0)).clamp(0.0, 1.0);
        self.start + (share * (self.end - self.start) as f64).round() as i64
    }

    pub fn on_line(&self, time: i64) -> (f64, f64) {
        let x = self.x_at(time);
        (x, self.curve.y_at(x))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MilestonesCard {
    pub chart: Chart,
    pub lanes: Vec<Lane>,
}

impl MilestonesCard {
    pub fn rows(&self) -> usize {
        self.lanes
            .iter()
            .map(|lane| lane.plays.len().div_ceil(PER_ROW))
            .sum()
    }

    pub fn extra_lines(&self) -> usize {
        extra_lines(&self.lanes)
    }
}

impl Lane {
    pub fn lines(&self) -> usize {
        usize::from(self.plays.iter().any(|play| !play.note.is_empty()))
    }
}

pub fn extra_lines<'a>(lanes: impl IntoIterator<Item = &'a Lane>) -> usize {
    lanes
        .into_iter()
        .map(|lane| lane.plays.len().div_ceil(PER_ROW) * lane.lines())
        .sum()
}

pub fn cover_keys(timeline: &SavedTimeline) -> Vec<CoverKey> {
    let stars = &timeline.stars;
    let stars = [
        &stars.then,
        &stars.now,
        &stars.then_strict,
        &stars.now_strict,
        &stars.then_loved,
        &stars.now_loved,
        &stars.then_loved_strict,
        &stars.now_loved_strict,
        &stars.then_unranked,
        &stars.now_unranked,
        &stars.then_unranked_strict,
        &stars.now_unranked_strict,
    ]
    .into_iter()
    .flat_map(|kind| {
        kind.pass
            .iter()
            .chain(&kind.full_combo)
            .chain(&kind.perfect)
    });
    let mut keys: Vec<CoverKey> = timeline
        .firsts_then
        .iter()
        .chain(&timeline.firsts_now)
        .chain(&timeline.regains)
        .chain(timeline.firsts_then.iter().filter_map(fair))
        .chain(stars)
        .filter(|first| first.beatmapset_id > 0)
        .map(|first| CoverKey::Set(first.beatmapset_id))
        .collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

#[derive(Clone, Debug, PartialEq)]
struct Curve {
    points: Vec<(f64, f64)>,
    tangents: Vec<f64>,
}

impl Curve {
    fn through(points: Vec<(f64, f64)>) -> Curve {
        let n = points.len();
        let slopes: Vec<f64> = points
            .windows(2)
            .map(|pair| {
                let dx = pair[1].0 - pair[0].0;
                if dx > 0.0 {
                    (pair[1].1 - pair[0].1) / dx
                } else {
                    0.0
                }
            })
            .collect();
        let mut tangents = vec![0.0; n];
        if n >= 2 {
            tangents[0] = slopes[0];
            tangents[n - 1] = slopes[n - 2];
            for index in 1..n - 1 {
                let (before, after) = (slopes[index - 1], slopes[index]);
                tangents[index] = if before * after <= 0.0 {
                    0.0
                } else {
                    (before + after) / 2.0
                };
            }
            for (index, slope) in slopes.iter().enumerate() {
                if *slope == 0.0 {
                    tangents[index] = 0.0;
                    tangents[index + 1] = 0.0;
                    continue;
                }
                let a = tangents[index] / slope;
                let b = tangents[index + 1] / slope;
                let size = a * a + b * b;
                if size > 9.0 {
                    let scale = 3.0 / size.sqrt();
                    tangents[index] = scale * a * slope;
                    tangents[index + 1] = scale * b * slope;
                }
            }
        }
        Curve { points, tangents }
    }

    fn path(&self) -> String {
        let Some((x, y)) = self.points.first() else {
            return String::new();
        };
        let mut path = format!("M {x:.1} {y:.1}");
        for (index, pair) in self.points.windows(2).enumerate() {
            let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
            let third = (x1 - x0) / 3.0;
            path.push_str(&format!(
                " C {:.1} {:.1} {:.1} {:.1} {x1:.1} {y1:.1}",
                x0 + third,
                y0 + self.tangents[index] * third,
                x1 - third,
                y1 - self.tangents[index + 1] * third,
            ));
        }
        path
    }

    fn y_at(&self, x: f64) -> f64 {
        let after = self.points.partition_point(|point| point.0 < x);
        match (after.checked_sub(1), self.points.get(after)) {
            (Some(index), Some(&(x1, y1))) => {
                let (x0, y0) = self.points[index];
                let dx = x1 - x0;
                if dx <= 0.0 {
                    return y1;
                }
                let s = (x - x0) / dx;
                let (s2, s3) = (s * s, s * s * s);
                (2.0 * s3 - 3.0 * s2 + 1.0) * y0
                    + (s3 - 2.0 * s2 + s) * dx * self.tangents[index]
                    + (3.0 * s2 - 2.0 * s3) * y1
                    + (s3 - s2) * dx * self.tangents[index + 1]
            }
            (None, Some(&(_, y))) => y,
            (_, None) => self.points.last().map_or(0.0, |point| point.1),
        }
    }
}

fn year_of(unix: i64) -> i16 {
    Timestamp::from_second(unix)
        .map(|time| time.to_zoned(TimeZone::UTC).year())
        .unwrap_or_default()
}

fn stamp(unix: i64, zone: &TimeZone, pattern: &str) -> String {
    Timestamp::from_second(unix)
        .map(|time| time.to_zoned(zone.clone()).strftime(pattern).to_string())
        .unwrap_or_default()
}

fn step(high: f64) -> f64 {
    let raw = high / 4.0;
    let power = 10f64.powf(raw.log10().floor());
    [5.0, 2.0, 1.0]
        .into_iter()
        .map(|times| times * power)
        .find(|size| *size <= raw)
        .unwrap_or(power)
}

fn tick_label(value: f64) -> String {
    if value < 1_000.0 {
        return thousands(value);
    }
    let kilo = value / 1_000.0;
    if (kilo - kilo.round()).abs() < 1e-9 {
        format!("{}k", kilo.round())
    } else {
        format!("{kilo:.1}k")
    }
}

fn signed(value: f64) -> (String, Tone) {
    if value.abs() < 0.5 {
        ("0".to_owned(), Tone::Plain)
    } else if value < 0.0 {
        (format!("\u{2212}{}", thousands(-value)), Tone::Down)
    } else {
        (format!("+{}", thousands(value)), Tone::Up)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stats {
    pub since: String,
    pub lazer_since: String,
    pub first_lazer: String,
    pub now: String,
    pub peak: String,
    pub earned: String,
    pub reworks: String,
    pub reworks_tone: Tone,
}

fn utc(time: i64, format: &str) -> String {
    Timestamp::from_second(time)
        .map(|stamp| stamp.to_zoned(TimeZone::UTC).strftime(format).to_string())
        .unwrap_or_default()
}

pub fn stats(timeline: &SavedTimeline) -> Option<Stats> {
    let points = &timeline.points;
    let (first, last) = (points.first()?, points.last()?);
    let peak = points.iter().fold(
        first,
        |best, point| if point.kept > best.kept { point } else { best },
    );
    let estimated = timeline.reworks.iter().any(|rework| {
        (rework.after - rework.before).abs() >= 0.5
            && rework
                .system
                .checked_sub(1)
                .and_then(|before| timeline.systems.get(before))
                .is_some_and(|system| system.approximate)
    });
    let change: f64 = timeline
        .reworks
        .iter()
        .map(|rework| rework.after - rework.before)
        .sum();
    let (reworks, reworks_tone) = signed(change);
    let started = timeline.playcounts.first().map(|month| month.time);
    let since = started
        .filter(|_| timeline.partial)
        .or(timeline.first_play)
        .unwrap_or(first.time);
    Some(Stats {
        since: year_of(since).to_string(),
        lazer_since: timeline
            .lazer_since
            .map_or_else(String::new, |time| utc(time, "%b %Y")),
        first_lazer: timeline
            .first_lazer
            .map_or_else(String::new, |time| utc(time, "%-d %b %Y")),
        now: thousands(last.kept),
        peak: format!(
            "{}{}",
            about(timeline.partial || approximate_at(&timeline.systems, peak.time)),
            thousands(peak.kept)
        ),
        earned: format!(
            "{}{}",
            about(estimated || timeline.partial),
            thousands(last.kept.round() - change.round())
        ),
        reworks: format!(
            "{}{reworks}",
            about((estimated || timeline.partial) && reworks_tone != Tone::Plain)
        ),
        reworks_tone,
    })
}

fn same_play(a: &SavedFirst, b: &SavedFirst) -> bool {
    a.beatmap_id == b.beatmap_id && a.title == b.title && a.version == b.version && a.now == b.now
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scale {
    Pp,
    Stars,
}

impl Scale {
    pub fn show(self, value: f64) -> String {
        match self {
            Scale::Pp => thousands(value),
            Scale::Stars => format!("{:.2}", cut_stars(value)),
        }
    }

    fn below(self, value: f64, milestone: u32) -> bool {
        match self {
            Scale::Pp => value + 0.5 < f64::from(milestone),
            Scale::Stars => cut_stars(value) < f64::from(milestone),
        }
    }
}

fn cut_stars(value: f64) -> f64 {
    (value * 100.0 + 1e-9).floor() / 100.0
}

fn card(
    play: &SavedFirst,
    ring: Ring,
    milestone: u32,
    (scale, systems, mixed): (Scale, &[SavedSystem], bool),
    zone: &TimeZone,
) -> MilestonePlay {
    let mark = lazer_mark(play.lazer, play.time, mixed);
    MilestonePlay {
        ring,
        cover: (play.beatmapset_id > 0).then_some(CoverKey::Set(play.beatmapset_id)),
        title: play.title.clone(),
        version: play.version.clone(),
        day: stamp(play.time, zone, "%-d %b %Y"),
        time: stamp(play.time, zone, "%H:%M"),
        then: if mark == 2 && matches!(scale, Scale::Pp) {
            "\u{2014}".to_owned()
        } else {
            format!(
                "{}{}",
                about(approximate_at(systems, play.time)),
                scale.show(play.then)
            )
        },
        now: scale.show(play.now),
        below: scale.below(play.now, milestone),
        mods: with_classic(
            mod_acronyms(&play.mods)
                .into_iter()
                .map(str::to_owned)
                .collect(),
            mark,
        ),
        beatmap_id: play.beatmap_id,
        note: note(play, zone),
        loved: play.details.as_ref().is_some_and(|details| details.loved),
        overweighted: play.overweighted,
        unranked: play
            .details
            .as_ref()
            .is_some_and(|details| details.unranked),
        fair: false,
        lazer: mark,
        first: Some(Box::new(play.clone())),
    }
}

fn fair(play: &SavedFirst) -> Option<&SavedFirst> {
    play.details.as_ref()?.without.as_ref()
}

fn note(play: &SavedFirst, zone: &TimeZone) -> String {
    let earlier = play
        .earlier
        .as_ref()
        .map(|earlier| format!("earlier: {}", stamp(earlier.time, zone, "%-d %b %Y")));
    [
        play.deleted.then(|| "deleted by osu!".to_owned()),
        play.from_profile
            .then(|| "from the osu! profile".to_owned()),
        earlier,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" \u{b7} ")
}

fn reached(list: &[SavedFirst], milestone: u32) -> impl Iterator<Item = &SavedFirst> {
    list.iter()
        .filter(move |first| first.milestone == milestone)
}

fn lanes(timeline: &SavedTimeline, zone: &TimeZone) -> Vec<Lane> {
    lanes_of(
        &timeline.firsts_then,
        &timeline.regains,
        &timeline.firsts_now,
        (Scale::Pp, &timeline.systems, timeline.first_lazer.is_some()),
        zone,
    )
}

pub fn lanes_of(
    firsts_then: &[SavedFirst],
    regains: &[SavedFirst],
    firsts_now: &[SavedFirst],
    (scale, systems, mixed): (Scale, &[SavedSystem], bool),
    zone: &TimeZone,
) -> Vec<Lane> {
    let milestones: BTreeSet<u32> = firsts_then
        .iter()
        .chain(regains)
        .chain(firsts_now)
        .map(|first| first.milestone)
        .collect();
    merged(
        milestones
            .into_iter()
            .rev()
            .map(|milestone| {
                let mut again: Vec<&SavedFirst> = reached(regains, milestone).collect();
                again.sort_by_key(|first| first.time);
                let mut plays: Vec<(&SavedFirst, Ring)> = reached(firsts_then, milestone)
                    .take(1)
                    .map(|first| (first, Ring::First))
                    .chain(again.into_iter().map(|first| (first, Ring::Again)))
                    .collect();
                let fair = plays
                    .first()
                    .filter(|(_, ring)| *ring == Ring::First)
                    .and_then(|(first, _)| fair(first));
                let fair = fair.map(|fair| {
                    let known = plays.iter().position(|(play, _)| same_play(play, fair));
                    known.unwrap_or_else(|| {
                        let place = plays
                            .iter()
                            .skip(1)
                            .take_while(|(play, _)| play.time <= fair.time)
                            .count()
                            + 1;
                        plays.insert(place, (fair, Ring::First));
                        place
                    })
                });
                let today = reached(firsts_now, milestone).next();
                if let Some(today) = today {
                    match plays.iter().rposition(|(play, _)| same_play(play, today)) {
                        Some(index) if plays[index].1 != Ring::First => {
                            plays[index].1 = Ring::Today
                        }
                        Some(_) => {}
                        None => plays.push((today, Ring::Today)),
                    }
                }
                let mut cards: Vec<MilestonePlay> = plays
                    .into_iter()
                    .map(|(play, ring)| card(play, ring, milestone, (scale, systems, mixed), zone))
                    .collect();
                if let Some(index) = fair {
                    cards[index].fair = true;
                }
                if today.is_none() {
                    cards.push(MilestonePlay::default());
                }
                Lane {
                    milestone,
                    low: milestone,
                    plays: cards,
                }
            })
            .collect(),
    )
}

struct Taken<'a> {
    above: Vec<(f64, f64)>,
    below: Vec<(f64, f64)>,
    boxes: Vec<LabelBox>,
    dots: Vec<(f64, f64)>,
    line: &'a dyn Fn(f64) -> f64,
    start: f64,
    end: f64,
}

type LabelBox = (f64, f64, f64, f64);

fn fits(taken: &[(f64, f64)], x: f64, width: f64) -> bool {
    taken
        .iter()
        .all(|(other, size)| (other - x).abs() >= (size + width) / 2.0 + LABEL_GAP)
}

fn dots(
    firsts: &[(i64, u32)],
    again: &[(i64, u32)],
    at: &dyn Fn(i64) -> (f64, f64),
) -> Vec<(f64, f64)> {
    firsts
        .iter()
        .chain(again)
        .map(|(time, _)| at(*time))
        .collect()
}

fn lazer_box(x: f64, height: f64) -> LabelBox {
    (x + 2.0, height - 21.0, x + 66.0, height - 3.0)
}

fn label_box(center: f64, top: f64, width: f64) -> LabelBox {
    (
        center - width / 2.0,
        top,
        center + width / 2.0,
        top + LABEL_HEIGHT,
    )
}

fn grown(label: LabelBox, room: f64) -> LabelBox {
    let (left, top, right, bottom) = label;
    (left - room, top - room, right + room, bottom + room)
}

fn overlap(a: LabelBox, b: LabelBox) -> bool {
    a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
}

fn crossed(label: LabelBox, line: &dyn Fn(f64) -> f64) -> bool {
    let (left, top, right, bottom) = grown(label, LINE_ROOM);
    let steps = ((right - left) / LINE_STEP) as usize;
    (0..=steps).any(|step| {
        let y = line(left + step as f64 * LINE_STEP);
        y > top && y < bottom
    })
}

impl Taken<'_> {
    fn clear(&self, label: LabelBox) -> bool {
        let boxes = self.boxes.iter().map(|other| grown(*other, LINE_ROOM));
        let dots = self
            .dots
            .iter()
            .map(|(x, y)| grown((*x, *y, *x, *y), DOT_ROOM));
        boxes.chain(dots).all(|other| !overlap(label, other))
    }
}

fn place(taken: &mut Taken, (x, y): (f64, f64), width: f64, floor: f64) -> Option<Side> {
    let aside = LABEL_ASIDE + width / 2.0;
    let free: Vec<(Side, LabelBox)> = [
        (
            Side::Above,
            label_box(x, y - 22.0, width),
            fits(&taken.above, x, width),
        ),
        (
            Side::Below,
            label_box(x, y + 12.0, width),
            y + LABEL_UNDER <= floor && fits(&taken.below, x, width),
        ),
        (
            Side::Left,
            label_box(x - aside, y - 6.0, width),
            x - LABEL_ASIDE - width >= taken.start,
        ),
        (
            Side::Right,
            label_box(x + aside, y - 6.0, width),
            x + LABEL_ASIDE + width <= taken.end,
        ),
    ]
    .into_iter()
    .filter(|(_, label, room)| *room && taken.clear(*label))
    .map(|(side, label, _)| (side, label))
    .collect();
    let (side, label) = *free
        .iter()
        .find(|(_, label)| !crossed(*label, taken.line))
        .or_else(|| free.first())?;
    taken.boxes.push(label);
    match side {
        Side::Above => taken.above.push((x, width)),
        Side::Below => taken.below.push((x, width)),
        Side::Left | Side::Right => {}
    }
    Some(side)
}

fn marks(
    reached: &[(i64, u32)],
    name: &dyn Fn(u32) -> String,
    letter: f64,
    at: &impl Fn(i64) -> (f64, f64),
    (taken, floor): (&mut Taken, f64),
) -> Vec<Mark> {
    let mut sorted: Vec<(i64, u32)> = reached.to_vec();
    sorted.sort_by_key(|(_, milestone)| Reverse(*milestone));
    let mut moments = HashSet::new();
    let mut marks = Vec::new();
    for (time, milestone) in sorted {
        if !moments.insert(time) {
            continue;
        }
        let (x, y) = at(time);
        let text = name(milestone);
        let width = letter * text.chars().count() as f64;
        let (label, side) = match place(taken, (x, y), width, floor) {
            Some(side) => (text, side),
            None => (String::new(), Side::Above),
        };
        marks.push(Mark {
            x: x as f32,
            y: y as f32,
            label,
            side,
            at: time,
        });
    }
    marks.sort_by(|a, b| a.x.total_cmp(&b.x));
    marks
}

fn shown_months(months: &[MonthPlays], (start, end): (i64, i64)) -> Vec<&MonthPlays> {
    months
        .iter()
        .filter(|month| month.time + MONTH > start && month.time <= end)
        .collect()
}

fn plays(
    months: &[&MonthPlays],
    (start, end): (i64, i64),
    vx: &dyn Fn(i64) -> f64,
    vy: &dyn Fn(f64) -> f64,
) -> String {
    if !months.iter().any(|month| month.count > 0) {
        return String::new();
    }
    let floor = vy(0.0);
    let spots: Vec<(f64, f64)> = months
        .iter()
        .map(|month| {
            (
                vx((month.time + MONTH_MIDDLE).clamp(start, end)),
                vy(f64::from(month.count)),
            )
        })
        .collect();
    let (first, last) = (spots[0].0, spots[spots.len() - 1].0);
    format!(
        "{} L {last:.1} {floor:.1} L {first:.1} {floor:.1} Z",
        Curve::through(spots).path()
    )
}

pub fn size_for(width: f64, ratio: f64) -> (f64, f64) {
    (width, (width - LEFT - RIGHT) * ratio + TOP + BOTTOM)
}

pub fn moments(firsts: &[SavedFirst]) -> Vec<(i64, u32)> {
    firsts
        .iter()
        .map(|first| (first.time, first.milestone))
        .collect()
}

pub fn milestones_card(timeline: &SavedTimeline, zone: &TimeZone) -> Option<MilestonesCard> {
    let lanes = lanes(timeline, zone);
    if lanes.is_empty() {
        return None;
    }
    let chart = chart(
        timeline,
        &moments(&timeline.firsts_then),
        &|milestone| milestone.to_string(),
        &moments(&timeline.regains),
    )?;
    Some(MilestonesCard { chart, lanes })
}

pub fn chart(
    timeline: &SavedTimeline,
    firsts: &[(i64, u32)],
    first_name: &dyn Fn(u32) -> String,
    again: &[(i64, u32)],
) -> Option<Chart> {
    chart_in(
        timeline,
        firsts,
        first_name,
        again,
        (f64::from(CHART_WIDTH), f64::from(CHART_HEIGHT)),
    )
}

pub fn chart_in(
    timeline: &SavedTimeline,
    firsts: &[(i64, u32)],
    first_name: &dyn Fn(u32) -> String,
    again: &[(i64, u32)],
    (width, height): (f64, f64),
) -> Option<Chart> {
    let points = &timeline.points;
    let (first, last) = (points.first()?, points.last()?);
    if points.len() < 2 {
        return None;
    }
    let (start, end) = (first.time, last.time);
    let peak = points.iter().map(|point| point.kept).fold(0.0, f64::max);
    let months = shown_months(&timeline.playcounts, (first.time, last.time));
    let busiest = months
        .iter()
        .map(|month| f64::from(month.count))
        .fold(0.0, f64::max);
    let high = peak.max(busiest).max(100.0) * 1.08;
    let vx =
        |at: i64| LEFT + (at - start) as f64 / (end - start).max(1) as f64 * (width - LEFT - RIGHT);
    let vy = |pp: f64| TOP + (1.0 - pp / high) * (height - TOP - BOTTOM);
    let curve = Curve::through(
        points
            .iter()
            .map(|point| (vx(point.time), vy(point.kept)))
            .collect(),
    );
    let plays_path = plays(&months, (start, end), &vx, &vy);
    let at = |time: i64| {
        let x = vx(time);
        (x, curve.y_at(x))
    };
    let inside = |moments: &[(i64, u32)]| -> Vec<(i64, u32)> {
        moments
            .iter()
            .copied()
            .filter(|(time, _)| (start..=end).contains(time))
            .collect()
    };
    let (firsts, again) = (&inside(firsts), &inside(again));
    let line = |x: f64| curve.y_at(x);
    let first_lazer = timeline
        .first_lazer
        .filter(|time| (start..=end).contains(time));
    let mut taken = Taken {
        above: Vec::new(),
        below: Vec::new(),
        boxes: first_lazer
            .map(|time| lazer_box(vx(time), height))
            .into_iter()
            .collect(),
        dots: dots(firsts, again, &at),
        line: &line,
        start: LEFT,
        end: width,
    };
    let firsts = marks(firsts, first_name, FIRST_LETTER, &at, (&mut taken, height));
    let again = marks(
        again,
        &|milestone| format!("{milestone} again"),
        AGAIN_LETTER,
        &at,
        (&mut taken, height),
    );
    let gap = step(high);
    let ticks = (1..)
        .map(|index| f64::from(index) * gap)
        .take_while(|value| *value < high)
        .map(|value| Mark {
            x: 0.0,
            y: vy(value) as f32,
            label: tick_label(value),
            side: Side::Above,
            at: 0,
        })
        .collect();
    let years = (year_of(start) + 1..=year_of(end))
        .filter_map(|year| {
            let at = date(year, 1, 1).to_zoned(TimeZone::UTC).ok()?.timestamp();
            Some(Mark {
                x: vx(at.as_second()) as f32,
                y: 0.0,
                label: year.to_string(),
                side: Side::Above,
                at: at.as_second(),
            })
        })
        .collect();
    let shown = stats(timeline)?;
    let lazer = first_lazer
        .map(|time| Mark {
            x: vx(time) as f32,
            y: 0.0,
            label: "osu!lazer".to_owned(),
            side: Side::Above,
            at: time,
        })
        .into_iter()
        .collect();
    Some(Chart {
        subtitle: format!(
            "pp plays and total pp, {} to {}",
            year_of(start),
            year_of(end)
        ),
        path: curve.path(),
        plays_path,
        ticks,
        firsts,
        again,
        years,
        lazer,
        lazer_early: first_lazer.is_some_and(|time| time < LAZER_PP_SINCE),
        since: shown.since,
        lazer_since: shown.lazer_since,
        now: shown.now,
        peak: shown.peak,
        earned: shown.earned,
        reworks: shown.reworks,
        reworks_tone: shown.reworks_tone,
        start,
        end,
        width,
        height,
        curve,
    })
}

#[cfg(test)]
mod tests {
    use jiff::tz::{TimeZone, offset};
    use osu_scans_app::rows::Hits;
    use osu_scans_app::timeline::{
        FirstDetails, MonthPlays, SavedFirst, SavedSystem, SavedTimeline,
    };
    use osu_scans_core::grade::Grade;
    use osu_scans_core::timeline::{ReworkChange, TimelinePoint};

    use super::{
        BOTTOM, CHART_HEIGHT, CHART_WIDTH, Lane, Ring, Side, TOP, Tone, chart, chart_in,
        milestones_card, moments, note,
    };
    use crate::share::rasters::CoverKey;

    const JAN_2017: i64 = 1_483_228_800;
    const JAN_2018: i64 = 1_514_764_800;
    const JAN_2019: i64 = 1_546_300_800;
    const DAY: i64 = 86_400;

    fn play(id: u32, milestone: u32, time: i64, then: f64, now: f64) -> SavedFirst {
        SavedFirst {
            milestone,
            time,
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

    fn timeline() -> SavedTimeline {
        SavedTimeline {
            made_at: JAN_2019,
            first_play: Some(JAN_2017 - 100),
            systems: vec![
                SavedSystem {
                    start: 0,
                    name: "Old".to_owned(),
                    approximate: false,
                },
                SavedSystem {
                    start: JAN_2018,
                    name: "New".to_owned(),
                    approximate: false,
                },
            ],
            points: vec![
                TimelinePoint {
                    time: JAN_2017,
                    kept: 100.0,
                    all: 120.0,
                    today: 0.0,
                },
                TimelinePoint {
                    time: JAN_2018 - 1,
                    kept: 3_000.0,
                    all: 3_100.0,
                    today: 0.0,
                },
                TimelinePoint {
                    time: JAN_2018,
                    kept: 2_600.0,
                    all: 2_700.0,
                    today: 0.0,
                },
                TimelinePoint {
                    time: JAN_2019,
                    kept: 4_000.0,
                    all: 4_100.0,
                    today: 0.0,
                },
            ],
            reworks: vec![ReworkChange {
                system: 1,
                time: JAN_2018,
                before: 3_000.0,
                after: 2_600.0,
                moved: Vec::new(),
            }],
            firsts_then: vec![
                play(1, 100, JAN_2017 + 30 * DAY, 105.0, 98.0),
                play(2, 200, JAN_2017 + 120 * DAY, 210.0, 190.0),
                play(3, 300, JAN_2017 + 300 * DAY, 318.0, 246.0),
                play(6, 400, JAN_2017 + 340 * DAY, 410.0, 350.0),
            ],
            firsts_now: vec![
                play(5, 100, JAN_2017 + 60 * DAY, 90.0, 102.0),
                play(3, 200, JAN_2017 + 300 * DAY, 318.0, 246.0),
                play(4, 300, JAN_2018 + 100 * DAY, 305.0, 301.0),
            ],
            regains: vec![play(4, 300, JAN_2018 + 100 * DAY, 305.0, 301.0)],
            totals_then: Vec::new(),
            totals_now: Vec::new(),
            stars: Default::default(),
            formulas: vec![3_000.0, 4_000.0],
            playcounts: Vec::new(),
            partial: false,
            first_lazer: None,
            lazer_since: None,
        }
    }

    fn rings(lane: &Lane) -> (u32, Vec<(Ring, &str)>) {
        (
            lane.milestone,
            lane.plays
                .iter()
                .map(|play| (play.ring, play.title.as_str()))
                .collect(),
        )
    }

    fn labels(marks: &[super::Mark]) -> Vec<&str> {
        marks.iter().map(|mark| mark.label.as_str()).collect()
    }

    fn detailed(mut first: SavedFirst) -> SavedFirst {
        first.details = Some(Box::new(FirstDetails {
            artist: "Artist".to_owned(),
            creator: "Mapper".to_owned(),
            accuracy: 98.65,
            hits: Hits {
                n300: 500,
                n100: 5,
                n50: 0,
                misses: 1,
            },
            max_combo: 700,
            score: 4_100_000,
            grade: Grade::S,
            score_page: Some("osu/77".to_owned()),
            loved: false,
            unranked: false,
            without: None,
        }));
        first
    }

    fn overweighted_first(fair: SavedFirst) -> SavedFirst {
        let mut first = detailed(play(1, 500, JAN_2017 + DAY, 527.0, 219.0));
        first.overweighted = true;
        first.details.as_mut().unwrap().without = Some(fair);
        first
    }

    fn lane_of(first: SavedFirst, again: &[SavedFirst], now: &[SavedFirst]) -> Lane {
        super::lanes_of(
            &[first],
            again,
            now,
            (super::Scale::Pp, &[], false),
            &TimeZone::UTC,
        )
        .remove(0)
    }

    fn marked(lane: &Lane) -> Vec<(Ring, &str, bool)> {
        lane.plays
            .iter()
            .map(|play| (play.ring, play.title.as_str(), play.fair))
            .collect()
    }

    #[test]
    fn a_first_play_that_is_also_todays_first_keeps_the_first_ring() {
        let first = detailed(play(1, 1_100, JAN_2017, 1_137.0, 1_130.0));
        let lane = lane_of(first.clone(), &[], &[first]);
        assert_eq!(marked(&lane), [(Ring::First, "Song 1", false)]);
    }

    #[test]
    fn the_first_play_without_overweighted_maps_gets_a_card_of_its_own() {
        let fair = detailed(play(2, 500, JAN_2017 + 615 * DAY, 503.4, 492.0));
        let lane = lane_of(overweighted_first(fair.clone()), &[], &[]);
        assert_eq!(
            marked(&lane),
            [
                (Ring::First, "Song 1", false),
                (Ring::First, "Song 2", true),
                (Ring::Missing, "", false),
            ]
        );
        assert!(lane.plays[0].overweighted && !lane.plays[1].overweighted);
        let card = &lane.plays[1];
        assert_eq!((card.then.as_str(), card.now.as_str()), ("503", "492"));
        assert_eq!(card.day, "8 Sep 2018");
        assert_eq!(card.first.as_deref(), Some(&fair));
        assert_eq!((lane.lines(), super::extra_lines([&lane])), (0, 0));
        assert!(card.note.is_empty());
    }

    #[test]
    fn a_first_play_without_overweighted_maps_that_is_already_there_is_only_marked() {
        let later =
            |index: u32, days: i64| detailed(play(index, 500, JAN_2017 + days * DAY, 503.4, 492.0));
        let lane = lane_of(
            overweighted_first(later(2, 10)),
            &[later(3, 5), later(2, 10)],
            &[],
        );
        assert_eq!(
            marked(&lane),
            [
                (Ring::First, "Song 1", false),
                (Ring::Again, "Song 3", false),
                (Ring::Again, "Song 2", true),
                (Ring::Missing, "", false),
            ]
        );
        let lane = lane_of(overweighted_first(later(2, 10)), &[], &[later(2, 10)]);
        assert_eq!(
            marked(&lane),
            [
                (Ring::First, "Song 1", false),
                (Ring::First, "Song 2", true),
            ]
        );
    }

    #[test]
    fn the_first_play_without_overweighted_maps_stands_in_its_place_in_time() {
        let later =
            |index: u32, days: i64| detailed(play(index, 500, JAN_2017 + days * DAY, 503.4, 492.0));
        let lane = lane_of(
            overweighted_first(later(2, 10)),
            &[later(4, 20), later(3, 5)],
            &[later(5, 1)],
        );
        let titles: Vec<&str> = lane.plays.iter().map(|play| play.title.as_str()).collect();
        assert_eq!(titles, ["Song 1", "Song 3", "Song 2", "Song 4", "Song 5"]);
        let mut deleted = later(2, 10);
        deleted.deleted = true;
        let lane = lane_of(overweighted_first(deleted), &[], &[]);
        assert_eq!(
            (lane.plays[1].note.as_str(), lane.plays[1].fair),
            ("deleted by osu!", true)
        );
    }

    #[test]
    fn the_covers_of_every_list_of_stars_are_asked_for() {
        let mut shown = timeline();
        let stars = &mut shown.stars;
        let lists = [
            &mut stars.then,
            &mut stars.now,
            &mut stars.then_strict,
            &mut stars.now_strict,
            &mut stars.then_loved,
            &mut stars.now_loved,
            &mut stars.then_loved_strict,
            &mut stars.now_loved_strict,
            &mut stars.then_unranked,
            &mut stars.now_unranked,
            &mut stars.then_unranked_strict,
            &mut stars.now_unranked_strict,
        ];
        let mut asked = Vec::new();
        for (list, first) in lists.into_iter().zip(1u32..) {
            list.pass = vec![play(900 + first, 6, JAN_2017, 6.1, 6.2)];
            asked.push(CoverKey::Set((900 + first) * 10));
        }
        let keys = super::cover_keys(&shown);
        for key in asked {
            assert!(keys.contains(&key), "{key:?}");
        }
    }

    #[test]
    fn the_cover_of_the_first_play_without_overweighted_maps_is_asked_for() {
        let mut shown = timeline();
        let before = super::cover_keys(&shown);
        shown
            .firsts_then
            .push(overweighted_first(play(77, 500, JAN_2017, 503.4, 492.0)));
        let keys = super::cover_keys(&shown);
        assert!(!before.contains(&CoverKey::Set(770)));
        assert!(keys.contains(&CoverKey::Set(770)), "{keys:?}");
    }

    #[test]
    fn loved_and_overweighted_maps_are_marks_of_the_card_and_take_no_line() {
        let shown = |first: &SavedFirst| {
            let lane = lane_of(first.clone(), &[], &[]);
            let card = &lane.plays[0];
            (
                card.loved,
                card.overweighted,
                card.note.clone(),
                lane.lines(),
            )
        };
        let mut first = detailed(play(1, 8, JAN_2017, 8.25, 8.6));
        assert_eq!(shown(&first), (false, false, String::new(), 0));
        first.details.as_mut().unwrap().loved = true;
        assert_eq!(shown(&first), (true, false, String::new(), 0));
        first.overweighted = true;
        assert_eq!(shown(&first), (true, true, String::new(), 0));
        first.deleted = true;
        assert_eq!(shown(&first), (true, true, "deleted by osu!".to_owned(), 1));
        assert!(!lane_of(first.clone(), &[], &[]).plays[0].unranked);
        first.details.as_mut().unwrap().unranked = true;
        assert!(lane_of(first, &[], &[]).plays[0].unranked);
    }

    #[test]
    fn milestones_in_a_row_held_by_the_same_play_share_one_lane() {
        let firsts = [
            play(1, 600, JAN_2017, 1_024.0, 943.0),
            play(1, 700, JAN_2017, 1_024.0, 943.0),
            play(1, 800, JAN_2017, 1_024.0, 943.0),
            play(2, 900, JAN_2017 + 86_400, 1_100.0, 990.0),
        ];
        let lanes = super::lanes_of(
            &firsts,
            &[],
            &[],
            (super::Scale::Pp, &[], false),
            &TimeZone::UTC,
        );
        let labels: Vec<String> = lanes
            .iter()
            .map(|lane| lane.label(&|value| value.to_string()))
            .collect();
        assert_eq!(labels, ["900", "600\n\u{2013}\n800"]);
        assert_eq!(lanes[1].plays.len(), 2);
    }

    #[test]
    fn a_lazer_card_is_marked_and_greyed_when_lazer_gave_no_pp_yet() {
        let mark = |lazer: bool, time: i64| {
            let mut first = detailed(play(1, 8, time, 8.25, 8.6));
            first.lazer = lazer;
            let lane = lane_of(first, &[], &[]);
            (
                lane.plays[0].lazer,
                lane.lines(),
                lane.plays[0].then.clone(),
            )
        };
        assert_eq!(mark(false, JAN_2017), (0, 0, "8".to_owned()));
        assert_eq!(mark(true, super::LAZER_PP_SINCE), (1, 0, "8".to_owned()));
        assert_eq!(
            mark(true, super::LAZER_PP_SINCE - 1),
            (2, 0, "\u{2014}".to_owned())
        );
        let mut stable = detailed(play(1, 8, JAN_2017, 8.25, 8.6));
        stable.mods = "HD".to_owned();
        let mixed = super::lanes_of(
            &[stable],
            &[],
            &[],
            (super::Scale::Pp, &[], true),
            &TimeZone::UTC,
        )
        .remove(0);
        assert_eq!(mixed.plays[0].lazer, super::CLASSIC);
        assert_eq!(mixed.plays[0].mods, ["HD", "CL"]);
        let mut early = detailed(play(1, 8, super::LAZER_PP_SINCE - 1, 8.25, 8.6));
        early.lazer = true;
        let stars = super::lanes_of(
            &[early],
            &[],
            &[],
            (super::Scale::Stars, &[], false),
            &TimeZone::UTC,
        )
        .remove(0);
        assert_eq!(stars.plays[0].lazer, 2);
        assert_eq!(stars.plays[0].then, "8.25");
    }

    #[test]
    fn the_chart_marks_the_first_lazer_play_and_the_stats_tell_since_when_lazer_leads() {
        let mut shown = timeline();
        let stable = milestones_card(&shown, &TimeZone::UTC).unwrap();
        assert!(stable.chart.lazer.is_empty());
        assert_eq!(stable.chart.lazer_since, "");
        let (start, end) = (shown.points[0].time, shown.points.last().unwrap().time);
        let first = start + (end - start) / 2;
        shown.first_lazer = Some(first);
        shown.lazer_since = Some(first);
        let card = milestones_card(&shown, &TimeZone::UTC).unwrap();
        assert_eq!(labels(&card.chart.lazer), ["osu!lazer"]);
        assert_eq!(card.chart.lazer_early, first < super::LAZER_PP_SINCE);
        let x = f64::from(card.chart.lazer[0].x);
        assert!((x - card.chart.x_at(first)).abs() < 0.5);
        assert!(!card.chart.lazer_since.is_empty());
        let stats = super::stats(&shown).unwrap();
        assert_eq!(stats.lazer_since, card.chart.lazer_since);
        assert!(stats.first_lazer.ends_with(&card.chart.lazer_since[4..]));
        shown.first_lazer = Some(end + 86_400 * 400);
        assert!(
            milestones_card(&shown, &TimeZone::UTC)
                .unwrap()
                .chart
                .lazer
                .is_empty()
        );
    }

    #[test]
    fn a_label_that_would_lie_on_the_lazer_label_goes_to_another_side() {
        let (x, height, width) = (300.0, 220.0, 45.0);
        let line = |_: f64| 0.0;
        let placed = |boxes: Vec<super::LabelBox>| {
            let mut taken = super::Taken {
                above: vec![(x, width)],
                below: Vec::new(),
                boxes,
                dots: Vec::new(),
                line: &line,
                start: super::LEFT,
                end: 900.0,
            };
            super::place(&mut taken, (x, height - 30.0), width, height)
        };
        assert_eq!(placed(Vec::new()), Some(Side::Below));
        let side = placed(vec![super::lazer_box(x, height)]).unwrap();
        assert_ne!(side, Side::Below);
    }

    #[test]
    fn a_milestone_from_before_the_chart_starts_gets_no_mark_on_it() {
        let shown = timeline();
        let start = shown.points[0].time;
        let drawn = |firsts: &[(i64, u32)]| {
            let size = (f64::from(CHART_WIDTH), f64::from(CHART_HEIGHT));
            let chart = chart_in(&shown, firsts, &|m| m.to_string(), firsts, size).unwrap();
            (chart.firsts.len(), chart.again.len())
        };
        assert_eq!(drawn(&[(start - 86_400, 300)]), (0, 0));
        assert_eq!(drawn(&[(start - 86_400, 300), (start, 400)]), (1, 1));
    }

    #[test]
    fn a_play_of_the_profile_is_named_without_calling_the_reader_its_player() {
        let mut play = play(1, 500, 1_500_000_000, 510.0, 500.0);
        play.from_profile = true;
        assert_eq!(note(&play, &TimeZone::UTC), "from the osu! profile");
    }

    #[test]
    fn a_chart_drawn_wider_keeps_its_dots_on_the_line_and_inside_the_frame() {
        let shown = timeline();
        let reached = moments(&shown.firsts_then);
        let name = |milestone: u32| milestone.to_string();
        let picture = chart(&shown, &reached, &name, &[]).unwrap();
        let wide = chart_in(&shown, &reached, &name, &[], (1_400.0, 250.0)).unwrap();
        assert_eq!(
            (picture.width, picture.height),
            (f64::from(CHART_WIDTH), f64::from(CHART_HEIGHT))
        );
        assert_eq!(wide.firsts.len(), picture.firsts.len());
        for mark in &wide.firsts {
            let (x, y) = wide.on_line(mark.at);
            assert!((f64::from(mark.x) - x).abs() < 0.01, "{mark:?}");
            assert!((f64::from(mark.y) - y).abs() < 0.01, "{mark:?}");
            assert!(mark.x > 0.0 && f64::from(mark.x) < 1_400.0, "{mark:?}");
            assert!(mark.y > 0.0 && f64::from(mark.y) < 250.0, "{mark:?}");
        }
        assert!(wide.years.last().unwrap().x > picture.years.last().unwrap().x);
        assert!(wide.ticks[0].y > picture.ticks[0].y);
    }

    #[test]
    fn each_milestone_gets_a_lane_of_its_first_its_returns_and_todays_play_from_the_top_down() {
        let card = milestones_card(&timeline(), &TimeZone::UTC).unwrap();
        let lanes: Vec<_> = card.lanes.iter().map(rings).collect();
        assert_eq!(
            lanes,
            [
                (400, vec![(Ring::First, "Song 6"), (Ring::Missing, "")]),
                (300, vec![(Ring::First, "Song 3"), (Ring::Today, "Song 4")]),
                (200, vec![(Ring::First, "Song 2"), (Ring::Today, "Song 3")]),
                (100, vec![(Ring::First, "Song 1"), (Ring::Today, "Song 5")]),
            ]
        );
    }

    #[test]
    fn todays_play_already_in_the_lane_takes_the_today_ring_instead_of_a_second_card() {
        let mut history = timeline();
        history.regains = vec![
            play(8, 300, JAN_2018 + 200 * DAY, 302.0, 296.0),
            play(4, 300, JAN_2018 + 100 * DAY, 305.0, 301.0),
        ];
        let card = milestones_card(&history, &TimeZone::UTC).unwrap();
        assert_eq!(
            rings(&card.lanes[1]),
            (
                300,
                vec![
                    (Ring::First, "Song 3"),
                    (Ring::Today, "Song 4"),
                    (Ring::Again, "Song 8")
                ]
            )
        );
    }

    #[test]
    fn a_milestone_held_only_by_todays_formula_has_only_todays_card() {
        let mut history = timeline();
        history
            .firsts_now
            .push(play(9, 400, JAN_2018 + 300 * DAY, 390.0, 505.0));
        history
            .firsts_now
            .push(play(9, 500, JAN_2018 + 300 * DAY, 390.0, 505.0));
        let card = milestones_card(&history, &TimeZone::UTC).unwrap();
        let lanes: Vec<_> = card.lanes.iter().take(2).map(rings).collect();
        assert_eq!(
            lanes,
            [
                (500, vec![(Ring::Today, "Song 9")]),
                (400, vec![(Ring::First, "Song 6"), (Ring::Today, "Song 9")]),
            ]
        );
    }

    #[test]
    fn a_card_tells_the_day_and_time_in_the_players_zone_and_marks_pp_under_the_milestone_today() {
        let card = milestones_card(&timeline(), &TimeZone::fixed(offset(5))).unwrap();
        let first = &card.lanes[1].plays[0];
        assert_eq!(
            (first.day.as_str(), first.time.as_str()),
            ("28 Oct 2017", "05:00")
        );
        assert_eq!(
            (first.then.as_str(), first.now.as_str(), first.below),
            ("318", "246", true)
        );
        assert_eq!(first.version, "Insane");
        assert_eq!(first.cover, Some(CoverKey::Set(30)));
        let today = &card.lanes[1].plays[1];
        assert_eq!((today.now.as_str(), today.below), ("301", false));
        assert_eq!(card.lanes[0].plays[1].cover, None);
    }

    #[test]
    fn a_card_from_an_estimated_formula_marks_its_pp_of_that_day() {
        let mut estimated = timeline();
        estimated.systems[0].approximate = true;
        let card = milestones_card(&estimated, &TimeZone::UTC).unwrap();
        let values: Vec<(&str, &str, &str)> = card
            .lanes
            .iter()
            .flat_map(|lane| &lane.plays)
            .map(|play| (play.title.as_str(), play.then.as_str(), play.now.as_str()))
            .collect();
        assert!(
            values.contains(&("Song 3", "\u{2248}318", "246")),
            "{values:?}"
        );
        assert!(values.contains(&("Song 4", "305", "301")), "{values:?}");
        let account = crate::share::account::account_card(
            &SavedTimeline {
                totals_then: vec![
                    osu_scans_core::timeline::TotalMark {
                        milestone: 1_000,
                        time: JAN_2017 + DAY,
                    },
                    osu_scans_core::timeline::TotalMark {
                        milestone: 2_000,
                        time: JAN_2018 + DAY,
                    },
                ],
                ..estimated
            },
            &TimeZone::UTC,
        )
        .unwrap();
        let dates: Vec<&str> = account
            .rows
            .iter()
            .map(|row| row.then_text.as_str())
            .collect();
        assert_eq!(dates, ["2 Jan 2018  00:00", "\u{2248}2 Jan 2017  00:00"]);
    }

    #[test]
    fn a_lane_wraps_after_three_plays_into_another_row() {
        let mut history = timeline();
        history.regains = (0..4)
            .map(|n| {
                play(
                    20 + n,
                    300,
                    JAN_2018 + i64::from(10 + n) * DAY,
                    301.0,
                    280.0,
                )
            })
            .collect();
        history.firsts_now.retain(|first| first.milestone != 300);
        let card = milestones_card(&history, &TimeZone::UTC).unwrap();
        assert_eq!(card.lanes[1].plays.len(), 6);
        assert_eq!(card.lanes[1].plays[5].ring, Ring::Missing);
        assert_eq!(card.rows(), 5);
        history.regains.truncate(1);
        let card = milestones_card(&history, &TimeZone::UTC).unwrap();
        assert_eq!(card.lanes[1].plays.len(), 3);
        assert_eq!(card.rows(), 4);
    }

    #[test]
    fn a_card_shows_the_mods_of_its_play() {
        let mut history = timeline();
        history.firsts_then[2].mods = "HDDT".to_owned();
        let card = milestones_card(&history, &TimeZone::UTC).unwrap();
        assert_eq!(card.lanes[1].plays[0].mods, ["HD", "DT"]);
        assert!(card.lanes[1].plays[1].mods.is_empty());
    }

    #[test]
    fn the_chart_draws_one_smooth_line_with_pp_ticks_and_years() {
        let card = milestones_card(&timeline(), &TimeZone::UTC).unwrap();
        assert!(
            card.chart.path.starts_with("M 50.0 "),
            "{}",
            card.chart.path
        );
        assert_eq!(card.chart.path.matches(" C ").count(), 3);
        assert_eq!(labels(&card.chart.ticks), ["1k", "2k", "3k", "4k"]);
        assert!(
            card.chart
                .ticks
                .windows(2)
                .all(|pair| pair[0].y > pair[1].y)
        );
        assert_eq!(labels(&card.chart.years), ["2018", "2019"]);
        assert_eq!(card.chart.subtitle, "pp plays and total pp, 2017 to 2019");
    }

    fn path_ys(path: &str) -> Vec<f64> {
        let numbers: Vec<f64> = path
            .split(|c: char| c == ' ' || c.is_ascii_alphabetic())
            .filter_map(|number| number.parse().ok())
            .collect();
        numbers.chunks(2).map(|pair| pair[1]).collect()
    }

    #[test]
    fn plays_a_month_share_the_pp_scale_so_one_axis_reads_both() {
        let mut timeline = timeline();
        for point in &mut timeline.points {
            point.today = point.kept + 500.0;
        }
        timeline.playcounts = vec![
            MonthPlays {
                time: JAN_2017 - 31 * DAY,
                count: 9_000,
            },
            MonthPlays {
                time: JAN_2017,
                count: 300,
            },
            MonthPlays {
                time: JAN_2017 + 31 * DAY,
                count: 6_000,
            },
            MonthPlays {
                time: JAN_2018,
                count: 450,
            },
        ];
        let card = milestones_card(&timeline, &TimeZone::UTC).unwrap();
        assert_eq!(
            labels(&card.chart.ticks),
            ["1k", "2k", "3k", "4k", "5k", "6k"]
        );
        let six = card.chart.ticks[5].y;
        let ys = path_ys(&card.chart.plays_path);
        let floor = f64::from(CHART_HEIGHT) - BOTTOM;
        let top = ys.iter().copied().fold(floor, f64::min);
        assert!((top - f64::from(six)).abs() < 0.5, "{top} {six}");
        assert!(ys.iter().all(|y| *y <= floor + 0.5), "{ys:?}");
    }

    #[test]
    fn an_old_history_draws_only_the_line_of_that_day_without_plays() {
        let card = milestones_card(&timeline(), &TimeZone::UTC).unwrap();
        assert!(card.chart.plays_path.is_empty());
    }

    #[test]
    fn the_covers_of_star_milestones_are_fetched_with_the_rest() {
        let mut timeline = timeline();
        timeline.stars.then.full_combo = vec![play(77, 5, JAN_2017, 5.2, 5.4)];
        timeline.stars.now.perfect = vec![play(88, 4, JAN_2017, 4.1, 4.3)];
        timeline.stars.then_strict.pass = vec![play(99, 4, JAN_2017, 4.1, 4.3)];
        timeline.stars.now_loved.pass = vec![play(66, 4, JAN_2017, 4.1, 4.3)];
        let keys = super::cover_keys(&timeline);
        assert!(keys.contains(&CoverKey::Set(770)), "{keys:?}");
        assert!(keys.contains(&CoverKey::Set(880)), "{keys:?}");
        assert!(keys.contains(&CoverKey::Set(990)), "{keys:?}");
        assert!(keys.contains(&CoverKey::Set(660)), "{keys:?}");
        assert!(keys.contains(&CoverKey::Set(10)), "{keys:?}");
    }

    #[test]
    fn small_totals_get_ticks_in_plain_and_half_thousands() {
        let mut history = timeline();
        for point in &mut history.points {
            point.kept *= 0.5;
        }
        let card = milestones_card(&history, &TimeZone::UTC).unwrap();
        assert_eq!(labels(&card.chart.ticks), ["500", "1k", "1.5k", "2k"]);
    }

    #[test]
    fn firsts_and_returns_get_dots_on_the_line_named_by_their_milestone() {
        let card = milestones_card(&timeline(), &TimeZone::UTC).unwrap();
        assert_eq!(labels(&card.chart.firsts), ["100", "200", "300", "400"]);
        assert_eq!(labels(&card.chart.again), ["300 again"]);
        let inside = |mark: &super::Mark| {
            (0.0..=CHART_WIDTH).contains(&mark.x) && (0.0..=CHART_HEIGHT).contains(&mark.y)
        };
        assert!(
            card.chart
                .firsts
                .iter()
                .chain(&card.chart.again)
                .all(inside)
        );
    }

    #[test]
    fn a_dot_sits_on_the_line_at_its_point_and_between_its_neighbours() {
        let mut history = timeline();
        history.firsts_then = vec![
            play(1, 100, JAN_2017 + 30 * DAY, 105.0, 98.0),
            play(7, 500, JAN_2019, 505.0, 505.0),
        ];
        let card = milestones_card(&history, &TimeZone::UTC).unwrap();
        let high = 4_000.0 * 1.08;
        let y = |pp: f64| TOP + (1.0 - pp / high) * (f64::from(CHART_HEIGHT) - TOP - BOTTOM);
        let last = f64::from(card.chart.firsts[1].y);
        assert!(
            (last - y(4_000.0)).abs() < 0.01,
            "{last} against {}",
            y(4_000.0)
        );
        let early = f64::from(card.chart.firsts[0].y);
        assert!(early < y(100.0) && early > y(3_000.0), "{early}");
    }

    #[test]
    fn a_label_too_close_to_read_goes_under_the_line_or_aside_and_one_moment_gets_one_dot() {
        let mut history = timeline();
        history.firsts_then = vec![
            play(1, 100, JAN_2017 + 30 * DAY, 150.0, 98.0),
            play(2, 200, JAN_2017 + 200 * DAY, 210.0, 190.0),
            play(3, 300, JAN_2017 + 202 * DAY, 318.0, 246.0),
            play(3, 400, JAN_2017 + 202 * DAY, 418.0, 246.0),
            play(5, 500, JAN_2017 + 204 * DAY, 518.0, 246.0),
        ];
        let card = milestones_card(&history, &TimeZone::UTC).unwrap();
        assert_eq!(labels(&card.chart.firsts), ["100", "200", "400", "500"]);
        let sides: Vec<Side> = card.chart.firsts.iter().map(|mark| mark.side).collect();
        assert_eq!(sides, [Side::Above, Side::Left, Side::Below, Side::Above]);
    }

    fn placed(
        dots: &[(f64, f64)],
        line: &dyn Fn(f64) -> f64,
        start: f64,
        end: f64,
    ) -> Vec<(String, Side)> {
        let reached: Vec<(i64, u32)> = (1..=dots.len() as i64)
            .map(|index| (index, index as u32 * 100))
            .collect();
        let mut taken = super::Taken {
            dots: dots.to_vec(),
            line,
            start,
            end,
            above: Vec::new(),
            below: Vec::new(),
            boxes: Vec::new(),
        };
        super::marks(
            &reached,
            &|milestone| milestone.to_string(),
            9.0,
            &|time| dots[time as usize - 1],
            (&mut taken, 290.0),
        )
        .into_iter()
        .map(|mark| (mark.label, mark.side))
        .collect()
    }

    fn away(_: f64) -> f64 {
        -100.0
    }

    #[test]
    fn a_label_of_the_chart_keeps_off_the_other_dots_and_labels() {
        let named =
            |labels: [(&str, Side); 3]| labels.map(|(label, side)| (label.to_owned(), side));
        let steep = [(200.0, 222.0), (221.0, 201.0), (235.0, 167.0)];
        assert_eq!(
            placed(&steep, &away, 40.0, 1_000.0),
            named([
                ("100", Side::Below),
                ("200", Side::Left),
                ("300", Side::Above)
            ])
        );
        let ladder = [(120.0, 250.0), (128.0, 220.0), (136.0, 190.0)];
        assert_eq!(
            placed(&ladder, &|x| 250.0 - (x - 120.0) * 3.75, 40.0, 1_000.0),
            named([
                ("100", Side::Left),
                ("200", Side::Left),
                ("300", Side::Left)
            ])
        );
        let crowd: Vec<(f64, f64)> = [106.0, 112.0, 118.0, 124.0].map(|x| (x, 100.0)).to_vec();
        let labels: Vec<String> = placed(&crowd, &away, 40.0, 1_000.0)
            .into_iter()
            .map(|(label, _)| label)
            .collect();
        assert_eq!(labels, ["100", "", "300", "400"]);
    }

    #[test]
    fn a_label_goes_where_the_line_does_not_cross_it_if_there_is_such_a_place() {
        let side = |line: &dyn Fn(f64) -> f64, start: f64, end: f64| {
            placed(&[(200.0, 150.0)], line, start, end)[0].1
        };
        let steep = |x: f64| 150.0 - (x - 200.0) * 2.0;
        assert_eq!(side(&|_| 110.0, 40.0, 1_000.0), Side::Above);
        assert_eq!(side(&|_| 134.0, 40.0, 1_000.0), Side::Below);
        assert_eq!(side(&|_| 126.0, 40.0, 1_000.0), Side::Below);
        assert_eq!(side(&|_| 124.0, 40.0, 1_000.0), Side::Above);
        assert_eq!(side(&steep, 40.0, 1_000.0), Side::Left);
        assert_eq!(side(&steep, 190.0, 1_000.0), Side::Right);
        assert_eq!(side(&steep, 190.0, 220.0), Side::Above);
    }

    #[test]
    fn two_labels_of_the_chart_never_touch() {
        let line = |x: f64| {
            if (x / 2.0).floor() % 2.0 == 0.0 {
                134.0
            } else {
                176.0
            }
        };
        let sides: Vec<Side> = placed(&[(200.0, 150.0), (200.0, 160.0)], &line, 40.0, 1_000.0)
            .into_iter()
            .map(|(_, side)| side)
            .collect();
        assert_eq!(sides.len(), 2);
        assert!(sides.contains(&Side::Left) && sides.contains(&Side::Right));
    }

    #[test]
    fn labels_keep_off_the_dots_of_both_kinds() {
        let at = |time: i64| (time as f64, 5.0);
        assert_eq!(
            super::dots(&[(1, 100), (2, 200)], &[(3, 100)], &at),
            [(1.0, 5.0), (2.0, 5.0), (3.0, 5.0)]
        );
    }

    #[test]
    fn a_label_with_no_room_above_or_under_goes_left_of_its_dot() {
        let mut history = timeline();
        history.points[1].kept = 300.0;
        history.firsts_then = vec![
            play(1, 100, JAN_2017 + 60 * DAY, 105.0, 98.0),
            play(2, 200, JAN_2017 + 64 * DAY, 210.0, 190.0),
        ];
        let card = milestones_card(&history, &TimeZone::UTC).unwrap();
        assert_eq!(labels(&card.chart.firsts), ["100", "200"]);
        let sides: Vec<Side> = card.chart.firsts.iter().map(|mark| mark.side).collect();
        assert_eq!(sides, [Side::Left, Side::Above]);
    }

    #[test]
    fn a_label_stays_hidden_when_under_the_line_there_is_no_room_left() {
        let mut history = timeline();
        history.firsts_then = vec![
            play(1, 100, JAN_2017 + 2 * DAY, 105.0, 98.0),
            play(2, 200, JAN_2017 + 4 * DAY, 210.0, 190.0),
        ];
        let card = milestones_card(&history, &TimeZone::UTC).unwrap();
        assert_eq!(labels(&card.chart.firsts), ["", "200"]);
    }

    #[test]
    fn the_numbers_under_the_cards_tell_the_start_the_peak_the_earned_pp_the_reworks_and_the_pp_now()
     {
        let card = milestones_card(&timeline(), &TimeZone::UTC).unwrap();
        assert_eq!(
            (
                card.chart.since.as_str(),
                card.chart.now.as_str(),
                card.chart.peak.as_str(),
                card.chart.earned.as_str(),
                card.chart.reworks.as_str()
            ),
            ("2016", "4,000", "4,000", "4,400", "\u{2212}400")
        );
        assert_eq!(card.chart.reworks_tone, Tone::Down);
    }

    #[test]
    fn what_was_earned_and_the_reworks_always_add_up_to_the_pp_now() {
        let number = |text: &str| -> i64 {
            let plain = text
                .replace([',', '+', '\u{2248}'], "")
                .replace('\u{2212}', "-");
            plain.parse().unwrap()
        };
        for kept in [4_000.0, 4_000.4, 4_000.5, 4_000.6, 3_999.49] {
            for change in [-400.0, -400.4, -400.5, -400.6, 0.4, -0.4, 0.5, 250.5] {
                let mut shown = timeline();
                shown.points.last_mut().unwrap().kept = kept;
                shown.reworks[0].after = shown.reworks[0].before + change;
                let card = milestones_card(&shown, &TimeZone::UTC).unwrap().chart;
                assert_eq!(
                    number(&card.earned) + number(&card.reworks),
                    number(&card.now),
                    "{kept} {change}"
                );
            }
        }
    }

    #[test]
    fn what_was_earned_is_about_when_replays_are_missing_or_a_rework_is_an_estimate() {
        let about = |partial: bool, estimate: bool, change: f64| {
            let mut shown = timeline();
            shown.partial = partial;
            shown.systems[0].approximate = estimate;
            shown.reworks[0].after = shown.reworks[0].before + change;
            let card = milestones_card(&shown, &TimeZone::UTC).unwrap().chart;
            let marked = |text: &str| text.starts_with('\u{2248}');
            (marked(&card.earned), marked(&card.reworks))
        };
        assert_eq!(about(false, false, -400.0), (false, false));
        assert_eq!(about(true, false, -400.0), (true, true));
        assert_eq!(about(true, false, 0.0), (true, false));
        assert_eq!(about(false, true, -400.0), (true, true));
        assert_eq!(about(false, true, 0.0), (false, false));
    }

    #[test]
    fn reworks_that_cancel_out_show_a_plain_zero() {
        let mut even = timeline();
        let mut gain = even.reworks[0].clone();
        gain.after = gain.before + 99.9;
        even.reworks[0].after = even.reworks[0].before - 100.2;
        even.reworks.push(gain);
        let card = milestones_card(&even, &TimeZone::UTC).unwrap();
        assert_eq!(
            (card.chart.reworks.as_str(), card.chart.reworks_tone),
            ("0", Tone::Plain)
        );
    }

    #[test]
    fn a_history_of_one_point_or_without_milestones_has_no_picture() {
        let mut short = timeline();
        short.points.truncate(1);
        assert_eq!(milestones_card(&short, &TimeZone::UTC), None);
        let mut bare = timeline();
        bare.firsts_then.clear();
        bare.firsts_now.clear();
        bare.regains.clear();
        assert_eq!(milestones_card(&bare, &TimeZone::UTC), None);
    }
}
