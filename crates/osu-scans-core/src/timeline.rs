use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use osu_formats::ReplayHeader;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::ScannedReplay;
use crate::maps::MapCatalog;
use crate::pp::reference_mod_bits;
use crate::unranked_pp::{Extra, extra};

pub const MONTH: i64 = 2_629_746;
pub const LAZER_PP_SINCE: i64 = 1_706_616_000;
pub const LAZER_MEDALS_SINCE: i64 = 1_710_115_200;

#[derive(Clone, Debug, PartialEq)]
pub struct TimelinePlay {
    pub id: usize,
    pub md5: String,
    pub group: u32,
    pub score: u32,
    pub time: i64,
    pub pp: Vec<Option<f64>>,
    pub stars: Vec<Option<f64>>,
    pub full_combo: bool,
    pub perfect: bool,
    pub no_fail: bool,
    pub easier: bool,
    pub early: bool,
    pub online: bool,
    pub loved: bool,
    pub unranked: bool,
    pub lazer: bool,
}

impl TimelinePlay {
    pub const fn gives_pp(&self) -> bool {
        !self.loved && !self.unranked
    }

    pub const fn counted_then(&self) -> bool {
        !self.lazer || self.time >= LAZER_PP_SINCE
    }

    pub const fn medal_then(&self) -> bool {
        !self.lazer || self.time >= LAZER_MEDALS_SINCE
    }
}

#[derive(Clone, Copy)]
enum StarPlays {
    Ranked,
    WithLoved,
    Unranked,
}

pub struct Eras<'a> {
    pub starts: &'a [i64],
    pub breaks: &'a [i64],
    pub cutoff: i64,
    pub from: i64,
    pub now: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    pub points: Vec<TimelinePoint>,
    pub reworks: Vec<ReworkChange>,
    pub firsts_then: Vec<FirstPlay>,
    pub firsts_now: Vec<FirstPlay>,
    #[serde(default)]
    pub regains: Vec<FirstPlay>,
    pub totals_then: Vec<TotalMark>,
    pub totals_now: Vec<TotalMark>,
    #[serde(default)]
    pub stars_then: StarFirsts,
    #[serde(default)]
    pub stars_now: StarFirsts,
    #[serde(default)]
    pub stars_then_strict: StarFirsts,
    #[serde(default)]
    pub stars_now_strict: StarFirsts,
    #[serde(default)]
    pub loved: ExtraStars,
    #[serde(default)]
    pub unranked: ExtraStars,
    pub formulas: Vec<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StarFirsts {
    pub pass: Vec<FirstPlay>,
    pub full_combo: Vec<FirstPlay>,
    pub perfect: Vec<FirstPlay>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ExtraStars {
    pub then: StarFirsts,
    pub now: StarFirsts,
    pub then_strict: StarFirsts,
    pub now_strict: StarFirsts,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimelinePoint {
    pub time: i64,
    pub kept: f64,
    pub all: f64,
    #[serde(default)]
    pub today: f64,
}

const MOVED_SHOWN: usize = 3;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReworkChange {
    pub system: usize,
    pub time: i64,
    pub before: f64,
    pub after: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub moved: Vec<Moved>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Moved {
    #[serde(skip)]
    pub play: usize,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub creator: String,
    pub before: f64,
    pub after: f64,
}

fn moved_by(sorted: &[&TimelinePlay], cutoff: i64, system: usize, start: i64) -> Vec<Moved> {
    let value = |play: &TimelinePlay, system: usize| {
        play.pp
            .get(system)
            .copied()
            .flatten()
            .filter(|value| value.is_finite())
    };
    let Some(previous) = system.checked_sub(1) else {
        return Vec::new();
    };
    let best = |current: Option<f64>, value: Option<f64>| {
        [current, value].into_iter().flatten().reduce(f64::max)
    };
    let mut by_map: HashMap<&str, (usize, Option<f64>, Option<f64>)> = HashMap::new();
    for play in kept_at(sorted, cutoff, start) {
        let slot = by_map
            .entry(play.md5.as_str())
            .or_insert((play.id, None, None));
        slot.0 = slot.0.min(play.id);
        slot.1 = best(slot.1, value(play, previous));
        slot.2 = best(slot.2, value(play, system));
    }
    let mut moved: Vec<Moved> = by_map
        .into_values()
        .filter_map(|(play, before, after)| {
            Some(Moved {
                play,
                title: String::new(),
                version: String::new(),
                creator: String::new(),
                before: before?,
                after: after?,
            })
        })
        .filter(|change| change.after != change.before)
        .collect();
    moved.sort_by(|a, b| {
        (b.after - b.before)
            .abs()
            .total_cmp(&(a.after - a.before).abs())
            .then(a.play.cmp(&b.play))
    });
    moved.truncate(MOVED_SHOWN);
    moved
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct FirstPlay {
    pub milestone: u32,
    pub time: i64,
    pub play: usize,
    pub then: f64,
    pub now: f64,
    pub deleted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier: Option<Earlier>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub online: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub loved: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unranked: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replaced: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Earlier {
    pub time: i64,
    pub play: usize,
    pub pp: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TotalMark {
    pub milestone: u32,
    pub time: i64,
}

pub type Total<'t> = &'t dyn Fn(&[f64], i64) -> f64;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rating {
    pub pp: Vec<Option<f64>>,
    pub stars: Vec<Option<f64>>,
    pub max_combo: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub odd: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RatedPlays {
    pub formulas: String,
    pub plays: HashMap<String, Rating>,
}

pub trait Rater: Sync {
    type Map;

    fn formulas(&self) -> String;

    fn load(&self, path: &Path) -> Option<Self::Map>;

    fn rate(&self, map: &Self::Map, header: &ReplayHeader) -> Rating;
}

pub fn full_combo(header: &ReplayHeader, max_combo: u32) -> bool {
    let dropped = u32::from(header.count_100) + u32::from(header.count_50);
    header.perfect
        || (header.count_miss == 0
            && max_combo.saturating_sub(u32::from(header.max_combo)) <= dropped)
}

const NO_FAIL: u32 = 1;
const EASIER: u32 = 2 | 256;

fn finite(values: Vec<Option<f64>>) -> Vec<Option<f64>> {
    values
        .into_iter()
        .map(|value| value.filter(|found| found.is_finite()))
        .collect()
}

const PROGRESS_STEPS: usize = 40;

fn gives_pp(catalog: &MapCatalog, replay: &ScannedReplay) -> bool {
    catalog
        .get(&replay.header.beatmap_md5)
        .is_some_and(|info| info.status.gives_pp())
}

fn out_of_pp(catalog: &MapCatalog, replay: &ScannedReplay) -> Option<Extra> {
    let id = replay.beatmap.as_ref()?.metadata.beatmap_id;
    extra(catalog, &replay.header.beatmap_md5, id).filter(|found| *found != Extra::Practice)
}

pub fn plays<R: Rater>(
    osu_dir: &Path,
    replays: &[ScannedReplay],
    catalog: &MapCatalog,
    rater: &R,
    rated: &mut RatedPlays,
    progress: &mut dyn FnMut(usize, usize),
) -> Vec<TimelinePlay> {
    let formulas = rater.formulas();
    if rated.formulas != formulas {
        *rated = RatedPlays {
            formulas,
            plays: HashMap::new(),
        };
    }
    let mut by_map: HashMap<&Path, Vec<usize>> = HashMap::new();
    for (index, replay) in replays.iter().enumerate() {
        let counted = gives_pp(catalog, replay) || out_of_pp(catalog, replay).is_some();
        if let (Some(beatmap), Some(_), true) = (&replay.beatmap, replay.pp, counted) {
            by_map.entry(&beatmap.path).or_default().push(index);
        }
    }
    let known = &rated.plays;
    let rate = |(path, indices): (&Path, Vec<usize>)| {
        let needed = indices
            .iter()
            .any(|index| !known.contains_key(&replays[*index].file_name));
        let map = if needed {
            rater.load(&osu_dir.join(path))
        } else {
            None
        };
        indices
            .into_iter()
            .filter_map(|index| {
                let replay = &replays[index];
                let rating = match known.get(&replay.file_name) {
                    Some(rating) => rating.clone(),
                    None => {
                        let rating = rater.rate(map.as_ref()?, &replay.header);
                        Rating {
                            pp: finite(rating.pp),
                            stars: finite(rating.stars),
                            max_combo: rating.max_combo,
                            odd: rating.odd,
                        }
                    }
                };
                Some((index, rating))
            })
            .collect::<Vec<_>>()
    };
    let groups: Vec<(&Path, Vec<usize>)> = by_map.into_iter().collect();
    let total: usize = groups.iter().map(|(_, indices)| indices.len()).sum();
    let per_step = groups.len().div_ceil(PROGRESS_STEPS).max(1);
    let mut found: Vec<(usize, Rating)> = Vec::with_capacity(total);
    let mut done = 0;
    progress(done, total);
    let mut groups = groups.into_iter().peekable();
    while groups.peek().is_some() {
        let step: Vec<(&Path, Vec<usize>)> = groups.by_ref().take(per_step).collect();
        done += step.iter().map(|(_, indices)| indices.len()).sum::<usize>();
        found.extend(step.into_par_iter().flat_map_iter(rate).collect::<Vec<_>>());
        progress(done, total);
    }
    found.sort_unstable_by_key(|(index, _)| *index);
    rated.plays = found
        .iter()
        .map(|(index, rating)| (replays[*index].file_name.clone(), rating.clone()))
        .collect();
    found
        .into_iter()
        .filter_map(|(index, rating)| {
            let header = &replays[index].header;
            let time = header.unix_time();
            let extra = out_of_pp(catalog, &replays[index]);
            (extra.is_none() || !rating.odd).then(|| TimelinePlay {
                id: index,
                md5: header.beatmap_md5.clone(),
                group: reference_mod_bits(header.mods),
                score: header.score,
                time,
                full_combo: full_combo(header, rating.max_combo),
                perfect: header.perfect,
                no_fail: header.mods.bits() & NO_FAIL != 0,
                easier: header.mods.bits() & EASIER != 0,
                pp: rating.pp,
                stars: rating.stars,
                early: catalog
                    .get(&header.beatmap_md5)
                    .and_then(|info| info.ranked_at)
                    .is_some_and(|at| time < at),
                online: false,
                loved: extra == Some(Extra::Loved),
                unranked: extra == Some(Extra::Unranked),
                lazer: header.is_lazer(),
            })
        })
        .collect()
}

pub fn system_at(starts: &[i64], at: i64) -> Option<usize> {
    starts.iter().rposition(|start| at >= *start)
}

fn by_time(plays: &[TimelinePlay]) -> Vec<&TimelinePlay> {
    let mut sorted: Vec<&TimelinePlay> = plays.iter().filter(|play| !play.early).collect();
    sorted.sort_by_key(|play| (play.time, play.id));
    sorted
}

fn kept_at<'p>(sorted: &[&'p TimelinePlay], cutoff: i64, at: i64) -> Vec<&'p TimelinePlay> {
    let mut best: HashMap<(&str, u32), &TimelinePlay> = HashMap::new();
    let mut later = Vec::new();
    for play in sorted.iter().copied().take_while(|play| play.time <= at) {
        if play.lazer {
            if play.counted_then() {
                later.push(play);
            }
            continue;
        }
        if play.time >= cutoff {
            later.push(play);
            continue;
        }
        let slot = best.entry((play.md5.as_str(), play.group)).or_insert(play);
        if play.score > slot.score {
            *slot = play;
        }
    }
    best.into_values().chain(later).collect()
}

fn best_per_map<'p>(plays: impl Iterator<Item = &'p TimelinePlay>, system: usize) -> Vec<f64> {
    let mut best: HashMap<&str, f64> = HashMap::new();
    for play in plays {
        if let Some(Some(value)) = play
            .pp
            .get(system)
            .filter(|value| value.is_some_and(f64::is_finite))
        {
            best.entry(play.md5.as_str())
                .and_modify(|current| *current = current.max(*value))
                .or_insert(*value);
        }
    }
    best.into_values().collect()
}

pub fn profile_at(
    plays: &[TimelinePlay],
    eras: &Eras,
    at: i64,
    system: usize,
    bonus_at: i64,
    total: Total,
) -> (f64, f64) {
    profile_sorted(&by_time(plays), eras, at, system, bonus_at, total)
}

fn profile_sorted(
    sorted: &[&TimelinePlay],
    eras: &Eras,
    at: i64,
    system: usize,
    bonus_at: i64,
    total: Total,
) -> (f64, f64) {
    let kept = kept_at(sorted, eras.cutoff, at);
    let kept_total = total(&best_per_map(kept.into_iter(), system), bonus_at);
    let all_total = total(
        &best_per_map(
            sorted
                .iter()
                .copied()
                .take_while(|play| play.time <= at)
                .filter(|play| play.counted_then()),
            system,
        ),
        bonus_at,
    );
    (kept_total, all_total)
}

fn milestones_of(value: f64, next: &mut u32, step: u32) -> Vec<u32> {
    reached_by(value, next, step, 0.5)
}

fn reached_by(value: f64, next: &mut u32, step: u32, slack: f64) -> Vec<u32> {
    let mut reached = Vec::new();
    while value >= f64::from(*next) - slack {
        reached.push(*next);
        *next += step;
    }
    reached
}

fn steps_of(play: &TimelinePlay, mut reached: Vec<u32>) -> Vec<u32> {
    if play.online {
        reached.drain(..reached.len().saturating_sub(1));
    }
    reached
}

const STAR_STEPS: usize = 5;

fn star_steps_of(play: &TimelinePlay, mut reached: Vec<u32>) -> Vec<u32> {
    if reached.len() > STAR_STEPS {
        reached.drain(..reached.len() - 1);
    }
    steps_of(play, reached)
}

fn crossings(
    series: &dyn Fn(i64) -> (f64, f64),
    samples: &[i64],
    play_times: &[i64],
) -> Vec<TotalMark> {
    let values: Vec<f64> = samples.iter().map(|at| series(*at).0).collect();
    let top = values.iter().copied().fold(0.0, f64::max);
    let mut marks = Vec::new();
    let mut milestone = 1_000;
    while f64::from(milestone) - 0.5 <= top {
        let target = f64::from(milestone) - 0.5;
        if let Some(index) = values.iter().position(|value| *value >= target) {
            let from = if index == 0 {
                i64::MIN
            } else {
                samples[index - 1]
            };
            let window: Vec<i64> = play_times
                .iter()
                .copied()
                .filter(|at| *at > from && *at <= samples[index])
                .collect();
            let reachable = window.partition_point(|at| series(*at).1 < target);
            let first = window[reachable..]
                .iter()
                .position(|at| series(*at).0 >= target)
                .map_or(window.len(), |offset| reachable + offset);
            let time = window.get(first).copied().unwrap_or(samples[index]);
            marks.push(TotalMark { milestone, time });
        }
        milestone += 1_000;
    }
    marks
}

fn rated(play: &TimelinePlay, system: usize) -> Option<f64> {
    play.pp
        .get(system)
        .copied()
        .flatten()
        .filter(|value| value.is_finite())
}

struct Keeping<'p> {
    now: HashSet<usize>,
    best: HashMap<&'p str, f64>,
    live: usize,
}

impl<'p> Keeping<'p> {
    fn of(sorted: &[&'p TimelinePlay], eras: &Eras, live: usize) -> Self {
        let kept = kept_at(sorted, eras.cutoff, eras.now);
        let mut best: HashMap<&str, f64> = HashMap::new();
        for play in &kept {
            let slot = best.entry(play.md5.as_str()).or_insert(0.0);
            *slot = slot.max(rated(play, live).unwrap_or(0.0));
        }
        Self {
            now: kept.iter().map(|play| play.id).collect(),
            best,
            live,
        }
    }

    fn replaced(&self, play: &TimelinePlay) -> bool {
        !play.lazer && !self.now.contains(&play.id)
    }

    fn deleted(&self, play: &TimelinePlay) -> bool {
        self.replaced(play)
            && rated(play, self.live).unwrap_or(0.0)
                > self.best.get(play.md5.as_str()).copied().unwrap_or(0.0)
    }
}

fn events_of<'p>(sorted: &[&'p TimelinePlay], eras: &Eras, first: i64) -> Vec<Event<'p>> {
    let mut events: Vec<Event<'p>> = sorted
        .iter()
        .map(|play| (play.time, 0, Some(*play)))
        .collect();
    for start in eras.starts {
        if *start > first && *start <= eras.now {
            events.push((*start, 1, None));
        }
    }
    events.sort_by_key(|event| (event.0, event.1));
    events
}

struct Early<'p>(Vec<&'p TimelinePlay>);

impl<'p> Early<'p> {
    fn of(plays: &'p [TimelinePlay]) -> Self {
        let mut early: Vec<&TimelinePlay> = plays
            .iter()
            .filter(|play| play.early && play.gives_pp())
            .collect();
        early.sort_by_key(|play| (play.time, play.id));
        Self(early)
    }

    fn before(
        &self,
        time: i64,
        milestone: u32,
        value: &dyn Fn(&TimelinePlay) -> Option<f64>,
    ) -> Option<Earlier> {
        self.0
            .iter()
            .take_while(|play| play.time < time)
            .find_map(|play| {
                value(play)
                    .filter(|pp| *pp >= f64::from(milestone))
                    .map(|pp| Earlier {
                        time: play.time,
                        play: play.id,
                        pp,
                    })
            })
    }
}

fn firsts_of(
    events: &[Event<'_>],
    eras: &Eras,
    keeping: &Keeping,
    early: &Early,
) -> Vec<FirstPlay> {
    let then_pp = |play: &TimelinePlay| rated(play, system_at(eras.starts, play.time)?);
    let mut firsts = Vec::new();
    let mut seen: Vec<&TimelinePlay> = Vec::new();
    let mut next = 100;
    for &(at, _, play) in events {
        if let Some(play) = play {
            if !play.counted_then() {
                continue;
            }
            seen.push(play);
        }
        let Some(system) = system_at(eras.starts, at) else {
            continue;
        };
        let candidates: Vec<&TimelinePlay> = match play {
            Some(play) => vec![play],
            None => seen.clone(),
        };
        let best = candidates
            .into_iter()
            .filter_map(|play| rated(play, system).map(|value| (play, value)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((play, value)) = best {
            for milestone in steps_of(play, milestones_of(value, &mut next, 100)) {
                firsts.push(FirstPlay {
                    milestone,
                    time: at,
                    play: play.id,
                    then: value,
                    now: rated(play, keeping.live).unwrap_or(0.0),
                    deleted: keeping.deleted(play),
                    earlier: early.before(at, milestone, &then_pp),
                    online: play.online,
                    loved: play.loved,
                    unranked: play.unranked,
                    replaced: keeping.replaced(play),
                });
            }
        }
    }
    firsts
}

pub fn firsts_without(
    plays: &[TimelinePlay],
    eras: &Eras,
    skip: &dyn Fn(&TimelinePlay) -> bool,
) -> Vec<FirstPlay> {
    let sorted: Vec<&TimelinePlay> = by_time(plays)
        .into_iter()
        .filter(|play| play.gives_pp() && !skip(play))
        .collect();
    let (Some(first), Some(live)) = (sorted.first(), eras.starts.len().checked_sub(1)) else {
        return Vec::new();
    };
    let events = events_of(&sorted, eras, first.time.max(eras.from));
    let keeping = Keeping::of(&by_time(plays), eras, live);
    firsts_of(&events, eras, &keeping, &Early::of(plays))
}

pub fn build(plays: &[TimelinePlay], eras: &Eras, total: Total) -> Timeline {
    let (unranked, every): (Vec<&TimelinePlay>, Vec<&TimelinePlay>) =
        by_time(plays).into_iter().partition(|play| play.unranked);
    let sorted: Vec<&TimelinePlay> = every
        .iter()
        .copied()
        .filter(|play| play.gives_pp())
        .collect();
    let (Some(first), Some(live)) = (sorted.first(), eras.starts.len().checked_sub(1)) else {
        return Timeline::default();
    };
    let latest = sorted.last().map_or(eras.now, |play| play.time);
    let eras = &Eras {
        now: eras.now.max(latest),
        ..*eras
    };
    let first = first.time.max(eras.from);
    let mut times: BTreeSet<i64> = BTreeSet::new();
    let mut at = first;
    while at < eras.now {
        times.insert(at);
        at += MONTH;
    }
    times.insert(eras.now);
    for border in eras.starts.iter().chain(eras.breaks) {
        for at in [border - 1, *border] {
            if (first..=eras.now).contains(&at) {
                times.insert(at);
            }
        }
    }
    let samples: Vec<i64> = times
        .into_iter()
        .filter(|at| system_at(eras.starts, *at).is_some())
        .collect();
    let then = |at: i64| match system_at(eras.starts, at) {
        Some(system) => profile_sorted(&sorted, eras, at, system, at, total),
        None => (0.0, 0.0),
    };
    let points = samples
        .iter()
        .map(|at| {
            let (kept, all) = then(*at);
            TimelinePoint {
                time: *at,
                kept,
                all,
                today: profile_sorted(&sorted, eras, *at, live, eras.now, total).0,
            }
        })
        .collect();
    let reworks = eras
        .starts
        .iter()
        .enumerate()
        .skip(1)
        .filter(|(_, start)| **start > first && **start <= eras.now)
        .map(|(system, start)| ReworkChange {
            system,
            time: *start,
            before: profile_sorted(&sorted, eras, start - 1, system - 1, start - 1, total).0,
            after: profile_sorted(&sorted, eras, *start, system, *start, total).0,
            moved: moved_by(&sorted, eras.cutoff, system, *start),
        })
        .collect();
    let live_pp = |play: &TimelinePlay| rated(play, live).unwrap_or(0.0);
    let early = Early::of(plays);
    let keeping = Keeping::of(&every, eras, live);
    let deleted = |play: &TimelinePlay| keeping.deleted(play);
    let events = events_of(&sorted, eras, first);
    let firsts_then = firsts_of(&events, eras, &keeping, &early);
    let mut regains = Vec::new();
    let mut gained: Vec<bool> = Vec::new();
    let mut held: Vec<bool> = Vec::new();
    let mut seen: Vec<&TimelinePlay> = Vec::new();
    let mut best: Option<(&TimelinePlay, f64)> = None;
    let mut counted_in: Option<usize> = None;
    for &(at, _, play) in &events {
        if let Some(play) = play {
            if !play.counted_then() {
                continue;
            }
            seen.push(play);
        }
        let Some(system) = system_at(eras.starts, at) else {
            continue;
        };
        if counted_in != Some(system) {
            counted_in = Some(system);
            best = seen
                .iter()
                .filter_map(|play| rated(play, system).map(|value| (*play, value)))
                .max_by(|a, b| a.1.total_cmp(&b.1));
        } else if let Some(play) = play
            && let Some(value) = rated(play, system)
            && best.is_none_or(|(_, top)| value > top)
        {
            best = Some((play, value));
        }
        let reached = best.map_or(0, |(_, value)| {
            ((value + 0.5) / 100.0).floor().max(0.0) as usize
        });
        if reached > gained.len() {
            gained.resize(reached, false);
            held.resize(reached, false);
        }
        for index in 0..gained.len() {
            let now_held = index < reached;
            if now_held
                && !held[index]
                && gained[index]
                && let Some((play, value)) = best
                && (!play.online || index + 1 == reached)
            {
                regains.push(FirstPlay {
                    milestone: (index as u32 + 1) * 100,
                    time: at,
                    play: play.id,
                    then: value,
                    now: live_pp(play),
                    deleted: deleted(play),
                    earlier: None,
                    online: play.online,
                    loved: play.loved,
                    unranked: play.unranked,
                    replaced: keeping.replaced(play),
                });
            }
            gained[index] |= now_held;
            held[index] = now_held;
        }
    }
    let mut firsts_now = Vec::new();
    let mut next = 100;
    for play in &sorted {
        let value = live_pp(play);
        for milestone in steps_of(play, milestones_of(value, &mut next, 100)) {
            let then = if play.counted_then() {
                rated(play, system_at(eras.starts, play.time).unwrap_or(0)).unwrap_or(0.0)
            } else {
                0.0
            };
            firsts_now.push(FirstPlay {
                milestone,
                time: play.time,
                play: play.id,
                then,
                now: value,
                deleted: deleted(play),
                earlier: early.before(play.time, milestone, &|play| rated(play, live)),
                online: play.online,
                loved: play.loved,
                unranked: play.unranked,
                replaced: keeping.replaced(play),
            });
        }
    }
    let every_event = events_of(&every, eras, first);
    let unranked_events = unranked
        .first()
        .map(|play| events_of(&unranked, eras, play.time.max(eras.from)))
        .unwrap_or_default();
    let star_firsts = |keep: fn(&TimelinePlay) -> bool, of: StarPlays, medals: bool| {
        let (plays, events) = match of {
            StarPlays::Ranked => (&sorted, &events),
            StarPlays::WithLoved => (&every, &every_event),
            StarPlays::Unranked => (&unranked, &unranked_events),
        };
        star_firsts(plays, events, eras, (keep, medals), &keeping)
    };
    let kinds = |of: StarPlays,
                 medals: bool,
                 pass: fn(&TimelinePlay) -> bool,
                 full_combo: fn(&TimelinePlay) -> bool,
                 perfect: fn(&TimelinePlay) -> bool| {
        let (pass_then, pass_now) = star_firsts(pass, of, medals);
        let (full_combo_then, full_combo_now) = star_firsts(full_combo, of, medals);
        let (perfect_then, perfect_now) = star_firsts(perfect, of, medals);
        (
            StarFirsts {
                pass: pass_then,
                full_combo: full_combo_then,
                perfect: perfect_then,
            },
            StarFirsts {
                pass: pass_now,
                full_combo: full_combo_now,
                perfect: perfect_now,
            },
        )
    };
    let every_kind = |of: StarPlays| {
        kinds(
            of,
            false,
            |play| !play.no_fail,
            |play| play.full_combo,
            |play| play.perfect,
        )
    };
    let strict_kinds = |of: StarPlays| {
        kinds(
            of,
            true,
            |play| !play.no_fail && !play.easier,
            |play| play.full_combo && !play.no_fail && !play.easier,
            |play| play.perfect && !play.no_fail && !play.easier,
        )
    };
    let (stars_then, stars_now) = every_kind(StarPlays::Ranked);
    let (stars_then_strict, stars_now_strict) = strict_kinds(StarPlays::Ranked);
    let extra_stars = |of: StarPlays| {
        let (then, now) = every_kind(of);
        let (then_strict, now_strict) = strict_kinds(of);
        ExtraStars {
            then,
            now,
            then_strict,
            now_strict,
        }
    };
    let loved = if every.len() > sorted.len() {
        extra_stars(StarPlays::WithLoved)
    } else {
        ExtraStars::default()
    };
    let play_times: Vec<i64> = sorted
        .iter()
        .map(|play| play.time)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let totals_then = crossings(&then, &samples, &play_times);
    let totals_now = crossings(
        &|at| profile_sorted(&sorted, eras, at, live, eras.now, total),
        &samples,
        &play_times,
    );
    let formulas = (0..eras.starts.len())
        .map(|system| {
            let bonus_at = eras
                .starts
                .get(system + 1)
                .map_or(eras.now, |next| next - 1);
            total(&best_per_map(sorted.iter().copied(), system), bonus_at)
        })
        .collect();
    Timeline {
        points,
        reworks,
        firsts_then,
        firsts_now,
        regains,
        totals_then,
        totals_now,
        stars_then,
        stars_now,
        stars_then_strict,
        stars_now_strict,
        loved,
        unranked: extra_stars(StarPlays::Unranked),
        formulas,
    }
}

const STAR_SLACK: f64 = 0.0;

type Event<'p> = (i64, u8, Option<&'p TimelinePlay>);

fn star_firsts(
    sorted: &[&TimelinePlay],
    events: &[Event<'_>],
    eras: &Eras,
    (keep, medals): (fn(&TimelinePlay) -> bool, bool),
    keeping: &Keeping,
) -> (Vec<FirstPlay>, Vec<FirstPlay>) {
    let live = keeping.live;
    let stars = |play: &TimelinePlay, system: usize| play.stars.get(system).copied().flatten();
    let first = |milestone: u32, time: i64, play: &TimelinePlay, then: f64, now: f64| FirstPlay {
        milestone,
        time,
        play: play.id,
        then,
        now,
        deleted: !play.unranked && keeping.deleted(play),
        earlier: None,
        online: play.online,
        loved: play.loved,
        unranked: play.unranked,
        replaced: !play.unranked && keeping.replaced(play),
    };
    let mut then = Vec::new();
    let mut seen: Vec<&TimelinePlay> = Vec::new();
    let mut next = 1;
    for &(at, _, play) in events {
        let candidates: Vec<&TimelinePlay> = match play {
            Some(play) if keep(play) && (!medals || play.medal_then()) => {
                seen.push(play);
                vec![play]
            }
            Some(_) => continue,
            None => seen.clone(),
        };
        let Some(system) = system_at(eras.starts, at) else {
            continue;
        };
        let best = candidates
            .into_iter()
            .filter_map(|play| stars(play, system).map(|value| (play, value)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((play, value)) = best {
            for milestone in star_steps_of(play, reached_by(value, &mut next, 1, STAR_SLACK)) {
                then.push(first(
                    milestone,
                    at,
                    play,
                    value,
                    stars(play, live).unwrap_or(0.0),
                ));
            }
        }
    }
    let mut now = Vec::new();
    let mut next = 1;
    for play in sorted.iter().copied().filter(|play| keep(play)) {
        let Some(value) = stars(play, live) else {
            continue;
        };
        let then = system_at(eras.starts, play.time)
            .and_then(|system| stars(play, system))
            .unwrap_or(0.0);
        for milestone in star_steps_of(play, reached_by(value, &mut next, 1, STAR_SLACK)) {
            now.push(first(milestone, play.time, play, then, value));
        }
    }
    (then, now)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use osu_formats::{BeatmapMetadata, Mods, ReplayHeader};

    use super::{
        Earlier, Eras, FirstPlay, LAZER_PP_SINCE, Moved, RatedPlays, Rater, Rating, ReworkChange,
        TimelinePlay, TotalMark, build, full_combo, plays, profile_at,
    };
    use crate::maps::{MapCatalog, MapInfo, MapStatus};
    use crate::{LocalBeatmap, ScannedReplay};

    struct Thousandths {
        loads: AtomicUsize,
    }

    impl Rater for Thousandths {
        type Map = ();

        fn formulas(&self) -> String {
            "thousandths".to_owned()
        }

        fn load(&self, path: &Path) -> Option<()> {
            self.loads.fetch_add(1, Ordering::Relaxed);
            (path.file_name()? != "broken").then_some(())
        }

        fn rate(&self, _: &(), header: &ReplayHeader) -> Rating {
            Rating {
                pp: vec![Some(f64::from(header.score) / 1_000.0)],
                stars: vec![Some(f64::from(header.score) / 100_000.0)],
                max_combo: 100,
                ..Rating::default()
            }
        }
    }

    fn replay(md5: &str, mods: u32, score: u32, pp: Option<f64>, unix_time: i64) -> ScannedReplay {
        ScannedReplay {
            file_name: format!("{md5}-{score}.osr"),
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

    fn catalog(maps: &[(&str, MapStatus, i64)]) -> MapCatalog {
        let mut catalog = MapCatalog::default();
        for (md5, status, ranked_at) in maps {
            catalog.insert(
                (*md5).to_owned(),
                MapInfo {
                    beatmap_id: Some(1),
                    beatmapset_id: Some(2),
                    status: *status,
                    ranked_at: Some(*ranked_at),
                    outdated: false,
                    checked_at: None,
                },
            );
        }
        catalog
    }

    #[test]
    fn finished_plays_on_ranked_and_loved_maps_are_rated_and_plays_before_ranking_flagged() {
        let catalog = catalog(&[
            ("ranked", MapStatus::Ranked, 1_000),
            ("loved", MapStatus::Loved, 1_000),
            ("late", MapStatus::Approved, 5_000),
        ]);
        let replays = [
            replay("ranked", 0, 100_000, Some(1.0), 2_000),
            replay("ranked", 0, 200_000, None, 2_000),
            replay("loved", 0, 300_000, Some(1.0), 2_000),
            replay("late", 0, 400_000, Some(1.0), 2_000),
            replay("unknown", 0, 500_000, Some(1.0), 2_000),
            replay("ranked", 0, 600_000, Some(1.0), 3_000),
        ];
        let rater = Thousandths {
            loads: AtomicUsize::new(0),
        };
        let rated = plays(
            Path::new("/osu"),
            &replays,
            &catalog,
            &rater,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        );
        assert_eq!(
            rated.iter().map(|play| play.id).collect::<Vec<_>>(),
            [0, 2, 3, 5]
        );
        assert_eq!(
            rated.iter().map(|play| play.early).collect::<Vec<_>>(),
            [false, false, true, false]
        );
        assert_eq!(
            rated.iter().map(|play| play.loved).collect::<Vec<_>>(),
            [false, true, false, false]
        );
        assert_eq!(rated[3].pp, [Some(600.0)]);
        assert_eq!((rated[3].score, rated[3].time), (600_000, 3_000));
        assert_eq!(rated[3].md5, "ranked");
        assert_eq!(rater.loads.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn a_play_is_a_full_combo_with_no_misses_when_only_dropped_slider_ends_cost_combo() {
        let header = |misses: u16, combo: u16, n100: u16, n50: u16, perfect: bool| ReplayHeader {
            count_miss: misses,
            max_combo: combo,
            count_100: n100,
            count_50: n50,
            perfect,
            ..replay("m", 0, 1, Some(1.0), 2_000).header
        };
        assert!(full_combo(&header(0, 500, 0, 0, true), 500));
        assert!(full_combo(&header(0, 498, 2, 0, false), 500));
        assert!(full_combo(&header(0, 498, 1, 1, false), 500));
        assert!(!full_combo(&header(0, 497, 1, 1, false), 500));
        assert!(full_combo(&header(0, 501, 0, 0, false), 500));
        assert!(!full_combo(&header(0, 450, 3, 0, false), 500));
        assert!(!full_combo(&header(1, 500, 0, 0, false), 500));
    }

    #[test]
    fn a_rated_play_carries_its_stars_and_whether_it_was_a_full_combo_or_perfect() {
        let catalog = catalog(&[("ranked", MapStatus::Ranked, 0)]);
        let mut perfect = replay("ranked", 0, 300_000, Some(1.0), 2_000);
        perfect.header.perfect = true;
        let mut broken = replay("ranked", 1, 200_000, Some(1.0), 3_000);
        broken.header.max_combo = 40;
        broken.header.count_100 = 2;
        let replays = [
            perfect,
            broken,
            replay("ranked", 256, 100_000, Some(1.0), 4_000),
        ];
        let rated = plays(
            Path::new("/osu"),
            &replays,
            &catalog,
            &Thousandths {
                loads: AtomicUsize::new(0),
            },
            &mut RatedPlays::default(),
            &mut |_, _| {},
        );
        let found: Vec<_> = rated
            .iter()
            .map(|play| {
                (
                    play.stars.clone(),
                    play.full_combo,
                    play.perfect,
                    play.no_fail,
                    play.easier,
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                (vec![Some(3.0)], true, true, false, false),
                (vec![Some(2.0)], false, false, true, false),
                (vec![Some(1.0)], true, false, false, true),
            ]
        );
    }

    #[test]
    fn touch_device_keeps_the_mod_group_and_an_unreadable_map_drops_its_plays() {
        let catalog = catalog(&[
            ("ranked", MapStatus::Ranked, 0),
            ("broken", MapStatus::Ranked, 0),
        ]);
        let replays = [
            replay("ranked", 8 | 4, 100_000, Some(1.0), 2_000),
            replay("broken", 0, 100_000, Some(1.0), 2_000),
        ];
        let rater = Thousandths {
            loads: AtomicUsize::new(0),
        };
        let rated = plays(
            Path::new("/osu"),
            &replays,
            &catalog,
            &rater,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        );
        assert_eq!(rated.len(), 1);
        assert_eq!(rated[0].group, 8);
    }

    #[test]
    fn rating_tells_how_far_it_got_map_by_map() {
        let names: Vec<String> = (0..60).map(|index| format!("map{index}")).collect();
        let maps: Vec<(&str, MapStatus, i64)> = names
            .iter()
            .map(|name| (name.as_str(), MapStatus::Ranked, 0))
            .collect();
        let catalog = catalog(&maps);
        let replays: Vec<ScannedReplay> = names
            .iter()
            .flat_map(|name| {
                [
                    replay(name, 0, 100_000, Some(1.0), 2_000),
                    replay(name, 0, 200_000, Some(1.0), 3_000),
                ]
            })
            .collect();
        let rater = Thousandths {
            loads: AtomicUsize::new(0),
        };
        let mut seen = Vec::new();
        let rated = plays(
            Path::new("/osu"),
            &replays,
            &catalog,
            &rater,
            &mut RatedPlays::default(),
            &mut |done, total| seen.push((done, total)),
        );
        assert_eq!(rated.len(), 120);
        assert!(seen.len() >= 3, "{seen:?}");
        assert_eq!(seen.first(), Some(&(0, 120)));
        assert_eq!(seen.last(), Some(&(120, 120)));
        assert!(seen.windows(2).all(|two| two[0].0 < two[1].0), "{seen:?}");
        let mut none = Vec::new();
        plays(
            Path::new("/osu"),
            &[],
            &catalog,
            &rater,
            &mut RatedPlays::default(),
            &mut |done, total| none.push((done, total)),
        );
        assert_eq!(none, [(0, 0)]);
    }

    #[test]
    fn a_second_scan_rates_only_the_new_replays() {
        let catalog = catalog(&[("one", MapStatus::Ranked, 0), ("two", MapStatus::Ranked, 0)]);
        let first = [
            replay("one", 0, 100_000, Some(1.0), 2_000),
            replay("one", 0, 200_000, Some(1.0), 3_000),
        ];
        let rater = Thousandths {
            loads: AtomicUsize::new(0),
        };
        let mut cache = RatedPlays::default();
        let before = plays(
            Path::new("/osu"),
            &first,
            &catalog,
            &rater,
            &mut cache,
            &mut |_, _| {},
        );
        assert_eq!(rater.loads.load(Ordering::Relaxed), 1);
        assert_eq!(cache.plays.len(), 2);
        let again = plays(
            Path::new("/osu"),
            &first,
            &catalog,
            &rater,
            &mut cache,
            &mut |_, _| {},
        );
        assert_eq!(again, before);
        assert_eq!(rater.loads.load(Ordering::Relaxed), 1);
        let more = [
            replay("one", 0, 100_000, Some(1.0), 2_000),
            replay("one", 0, 200_000, Some(1.0), 3_000),
            replay("two", 0, 300_000, Some(1.0), 4_000),
        ];
        let grown = plays(
            Path::new("/osu"),
            &more,
            &catalog,
            &rater,
            &mut cache,
            &mut |_, _| {},
        );
        assert_eq!(rater.loads.load(Ordering::Relaxed), 2);
        assert_eq!(grown[2].pp, [Some(300.0)]);
        assert_eq!(cache.plays.len(), 3);
    }

    #[test]
    fn plays_on_odd_loved_maps_are_left_out_and_stay_in_the_cache() {
        struct TwoB(AtomicUsize);

        impl Rater for TwoB {
            type Map = ();

            fn formulas(&self) -> String {
                "two b".to_owned()
            }

            fn load(&self, _: &Path) -> Option<()> {
                self.0.fetch_add(1, Ordering::Relaxed);
                Some(())
            }

            fn rate(&self, _: &(), header: &ReplayHeader) -> Rating {
                Rating {
                    pp: vec![Some(1.0)],
                    stars: vec![Some(12.0)],
                    max_combo: 100,
                    odd: header.beatmap_md5.starts_with("two"),
                }
            }
        }

        let catalog = catalog(&[
            ("two-loved", MapStatus::Loved, 0),
            ("one-loved", MapStatus::Loved, 0),
            ("two-ranked", MapStatus::Ranked, 0),
        ]);
        let replays = [
            replay("two-loved", 0, 100_000, Some(1.0), 2_000),
            replay("one-loved", 0, 200_000, Some(1.0), 2_000),
            replay("two-ranked", 0, 300_000, Some(1.0), 2_000),
        ];
        let rater = TwoB(AtomicUsize::new(0));
        let mut cache = RatedPlays::default();
        for _ in 0..2 {
            let rated = plays(
                Path::new("/osu"),
                &replays,
                &catalog,
                &rater,
                &mut cache,
                &mut |_, _| {},
            );
            assert_eq!(rated.iter().map(|play| play.id).collect::<Vec<_>>(), [1, 2]);
        }
        assert_eq!(cache.plays.len(), 3);
        assert_eq!(rater.0.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn new_formulas_or_a_gone_replay_clear_their_cached_pp() {
        let catalog = catalog(&[("one", MapStatus::Ranked, 0)]);
        let replays = [replay("one", 0, 100_000, Some(1.0), 2_000)];
        let rater = Thousandths {
            loads: AtomicUsize::new(0),
        };
        let mut cache = RatedPlays {
            formulas: "older".to_owned(),
            plays: [(
                replays[0].file_name.clone(),
                Rating {
                    pp: vec![Some(5.0)],
                    ..Rating::default()
                },
            )]
            .into(),
        };
        let rated = plays(
            Path::new("/osu"),
            &replays,
            &catalog,
            &rater,
            &mut cache,
            &mut |_, _| {},
        );
        assert_eq!(rated[0].pp, [Some(100.0)]);
        assert_eq!(cache.formulas, "thousandths");
        cache.plays.insert("gone.osr".to_owned(), Rating::default());
        plays(
            Path::new("/osu"),
            &replays,
            &catalog,
            &rater,
            &mut cache,
            &mut |_, _| {},
        );
        assert!(!cache.plays.contains_key("gone.osr"));
        assert_eq!(cache.plays.len(), 1);
    }

    fn play(id: usize, md5: &str, group: u32, score: u32, time: i64, pp: &[f64]) -> TimelinePlay {
        TimelinePlay {
            id,
            md5: md5.to_owned(),
            group,
            score,
            time,
            pp: pp.iter().copied().map(Some).collect(),
            stars: Vec::new(),
            full_combo: false,
            perfect: false,
            no_fail: false,
            easier: false,
            early: false,
            online: false,
            loved: false,
            unranked: false,
            lazer: false,
        }
    }

    fn unranked(play: TimelinePlay) -> TimelinePlay {
        TimelinePlay {
            unranked: true,
            ..play
        }
    }

    fn loved(play: TimelinePlay) -> TimelinePlay {
        TimelinePlay {
            loved: true,
            ..play
        }
    }

    fn from_profile(play: TimelinePlay) -> TimelinePlay {
        TimelinePlay {
            online: true,
            ..play
        }
    }

    fn before_ranking(play: TimelinePlay) -> TimelinePlay {
        TimelinePlay {
            early: true,
            ..play
        }
    }

    fn sum(values: &[f64], _: i64) -> f64 {
        values.iter().sum()
    }

    const ONE: Eras = Eras {
        starts: &[0],
        breaks: &[],
        cutoff: 5_000,
        from: 0,
        now: 10_000,
    };

    const TWO: Eras = Eras {
        starts: &[0, 1_000],
        breaks: &[],
        cutoff: 5_000,
        from: 0,
        now: 10_000,
    };

    fn set_in_lazer(play: TimelinePlay) -> TimelinePlay {
        TimelinePlay {
            lazer: true,
            ..play
        }
    }

    const LAZER_ERA: Eras = Eras {
        starts: &[0],
        breaks: &[],
        cutoff: LAZER_PP_SINCE + 1_000_000,
        from: 0,
        now: LAZER_PP_SINCE + 10_000,
    };

    #[test]
    fn a_lazer_play_counts_once_lazer_gives_pp_and_no_higher_score_pushes_it_out() {
        let before = LAZER_PP_SINCE - 100;
        let after = LAZER_PP_SINCE + 100;
        let plays = [
            set_in_lazer(play(0, "a", 0, 900, before, &[400.0])),
            play(1, "m", 0, 200, before + 10, &[300.0]),
            set_in_lazer(play(2, "m", 0, 100, after, &[350.0])),
        ];
        assert_eq!(
            profile_at(&plays, &LAZER_ERA, before + 20, 0, before + 20, &sum),
            (300.0, 300.0)
        );
        assert_eq!(
            profile_at(&plays, &LAZER_ERA, after + 1, 0, after + 1, &sum),
            (350.0, 350.0)
        );
        let timeline = build(&plays, &LAZER_ERA, &sum);
        let then: Vec<(u32, usize)> = timeline
            .firsts_then
            .iter()
            .map(|first| (first.milestone, first.play))
            .collect();
        assert_eq!(then, [(100, 1), (200, 1), (300, 1)]);
        let now = &timeline.firsts_now[0];
        assert_eq!(
            (now.play, now.then, now.replaced, now.deleted),
            (0, 0.0, false, false)
        );
    }

    #[test]
    fn a_play_counts_until_a_higher_score_replaces_it() {
        let plays = [
            play(0, "m", 0, 100, 100, &[300.0]),
            play(1, "m", 0, 200, 200, &[250.0]),
        ];
        assert_eq!(profile_at(&plays, &ONE, 150, 0, 150, &sum), (300.0, 300.0));
        assert_eq!(profile_at(&plays, &ONE, 250, 0, 250, &sum), (250.0, 300.0));
    }

    #[test]
    fn a_pp_value_that_is_not_a_number_does_not_spoil_the_total() {
        let plays = [
            play(0, "a", 0, 100, 100, &[300.0]),
            play(1, "b", 0, 100, 200, &[f64::NAN]),
        ];
        assert_eq!(profile_at(&plays, &ONE, 300, 0, 300, &sum), (300.0, 300.0));
    }

    #[test]
    fn nothing_is_replaced_after_the_cutoff() {
        let plays = [
            play(0, "m", 0, 100, 100, &[300.0]),
            play(1, "m", 0, 200, 6_000, &[250.0]),
        ];
        assert_eq!(
            profile_at(&plays, &ONE, 7_000, 0, 7_000, &sum),
            (300.0, 300.0)
        );
    }

    #[test]
    fn plays_with_other_mods_do_not_replace_each_other() {
        let plays = [
            play(0, "m", 0, 100, 100, &[300.0]),
            play(1, "m", 8, 200, 200, &[250.0]),
        ];
        assert_eq!(profile_at(&plays, &ONE, 300, 0, 300, &sum), (300.0, 300.0));
    }

    #[test]
    fn the_total_uses_the_date_it_is_asked_for() {
        let plays = [play(0, "m", 0, 100, 100, &[300.0])];
        let dated = |values: &[f64], at: i64| {
            values.iter().sum::<f64>() + if at >= 5_000 { 1_000.0 } else { 0.0 }
        };
        assert_eq!(profile_at(&plays, &ONE, 4_000, 0, 4_000, &dated).0, 300.0);
        assert_eq!(profile_at(&plays, &ONE, 6_000, 0, 6_000, &dated).0, 1_300.0);
    }

    #[test]
    fn a_rework_can_make_an_old_play_the_first_of_its_milestone() {
        let plays = [play(0, "m", 0, 100, 100, &[95.0, 105.0])];
        let timeline = build(&plays, &TWO, &sum);
        assert_eq!(
            timeline.firsts_then,
            [FirstPlay {
                milestone: 100,
                time: 1_000,
                play: 0,
                then: 105.0,
                now: 105.0,
                deleted: false,
                earlier: None,
                online: false,
                loved: false,
                unranked: false,
                replaced: false,
            }]
        );
    }

    fn regain(milestone: u32, time: i64, play: usize, then: f64, now: f64) -> FirstPlay {
        FirstPlay {
            milestone,
            time,
            play,
            then,
            now,
            deleted: false,
            earlier: None,
            online: false,
            loved: false,
            unranked: false,
            replaced: false,
        }
    }

    #[test]
    fn a_milestone_a_rework_took_and_a_new_play_gave_back_is_a_regain() {
        let plays = [
            play(0, "a", 0, 100, 100, &[550.0, 400.0]),
            play(1, "b", 0, 100, 2_000, &[0.0, 510.0]),
        ];
        let timeline = build(&plays, &TWO, &sum);
        assert_eq!(
            timeline
                .firsts_then
                .iter()
                .map(|first| first.milestone)
                .collect::<Vec<_>>(),
            [100, 200, 300, 400, 500]
        );
        assert_eq!(timeline.regains, [regain(500, 2_000, 1, 510.0, 510.0)]);
    }

    #[test]
    fn a_rework_that_lifts_an_old_play_back_over_a_milestone_is_a_regain_at_the_rework() {
        let eras = Eras {
            starts: &[0, 1_000, 2_000],
            breaks: &[],
            cutoff: 5_000,
            from: 0,
            now: 10_000,
        };
        let plays = [play(0, "a", 0, 100, 100, &[550.0, 400.0, 520.0])];
        let timeline = build(&plays, &eras, &sum);
        assert_eq!(timeline.regains, [regain(500, 2_000, 0, 520.0, 520.0)]);
    }

    #[test]
    fn a_milestone_reached_by_rounding_is_lost_and_won_back_by_the_same_rounding() {
        let plays = [
            play(0, "a", 0, 100, 100, &[499.6, 450.0]),
            play(1, "b", 0, 100, 2_000, &[0.0, 499.7]),
        ];
        let timeline = build(&plays, &TWO, &sum);
        assert_eq!(
            timeline.firsts_then.last().map(|first| first.milestone),
            Some(500)
        );
        assert_eq!(timeline.regains, [regain(500, 2_000, 1, 499.7, 499.7)]);
    }

    #[test]
    fn every_loss_and_return_of_a_milestone_counts_and_held_ones_have_none() {
        let eras = Eras {
            starts: &[0, 1_000, 2_000, 3_000],
            breaks: &[],
            cutoff: 5_000,
            from: 0,
            now: 10_000,
        };
        let plays = [
            play(0, "a", 0, 100, 100, &[550.0, 450.0, 450.0, 450.0]),
            play(1, "b", 0, 100, 1_500, &[0.0, 505.0, 480.0, 480.0]),
            play(2, "c", 0, 100, 3_500, &[0.0, 0.0, 0.0, 530.0]),
        ];
        let timeline = build(&plays, &eras, &sum);
        assert_eq!(
            timeline.regains,
            [
                regain(500, 1_500, 1, 505.0, 480.0),
                regain(500, 3_500, 2, 530.0, 530.0),
            ]
        );
    }

    #[test]
    fn loved_plays_reach_stars_of_their_own_and_nothing_else() {
        let star = |play, stars| starred(play, &[stars], false, false);
        let plays = [
            star(play(0, "a", 0, 100, 100, &[150.0]), 3.4),
            loved(star(play(1, "b", 0, 100, 200, &[900.0]), 6.2)),
            star(play(2, "c", 0, 100, 300, &[250.0]), 4.1),
        ];
        let timeline = build(&plays, &ONE, &sum);
        let without = build(&[plays[0].clone(), plays[2].clone()], &ONE, &sum);
        let shown = |firsts: &[FirstPlay]| -> Vec<(u32, usize, bool)> {
            firsts
                .iter()
                .map(|first| (first.milestone, first.play, first.loved))
                .collect()
        };
        assert_eq!(timeline.points, without.points);
        assert_eq!(timeline.firsts_then, without.firsts_then);
        assert_eq!(timeline.firsts_now, without.firsts_now);
        assert_eq!(timeline.formulas, without.formulas);
        assert_eq!(timeline.stars_then, without.stars_then);
        assert_eq!(timeline.stars_now_strict, without.stars_now_strict);
        let both = [
            (1, 0, false),
            (2, 0, false),
            (3, 0, false),
            (4, 1, true),
            (5, 1, true),
            (6, 1, true),
        ];
        for stars in [
            &timeline.loved.then,
            &timeline.loved.now,
            &timeline.loved.then_strict,
            &timeline.loved.now_strict,
        ] {
            assert_eq!(shown(&stars.pass), both);
        }
        assert_eq!(without.loved, super::ExtraStars::default());
    }

    #[test]
    fn unranked_plays_reach_stars_of_their_own_and_nothing_else() {
        let star = |play, stars| starred(play, &[stars], false, false);
        let grave =
            |id, score, time, stars| unranked(star(play(id, "g", 0, score, time, &[900.0]), stars));
        let plays = [
            grave(0, 300, 50, 2.2),
            star(play(1, "a", 0, 100, 100, &[150.0]), 3.4),
            loved(star(play(2, "b", 0, 100, 200, &[900.0]), 4.2)),
            grave(3, 100, 250, 5.2),
            star(play(4, "c", 0, 100, 300, &[250.0]), 4.1),
        ];
        let timeline = build(&plays, &ONE, &sum);
        let known = [plays[1].clone(), plays[2].clone(), plays[4].clone()];
        let without = build(&known, &ONE, &sum);
        let shown = |firsts: &[FirstPlay]| -> Vec<(u32, usize, bool)> {
            firsts
                .iter()
                .map(|first| (first.milestone, first.play, first.unranked))
                .collect()
        };
        for stars in [
            &timeline.unranked.then,
            &timeline.unranked.now,
            &timeline.unranked.then_strict,
            &timeline.unranked.now_strict,
        ] {
            assert_eq!(
                shown(&stars.pass),
                [
                    (1, 0, true),
                    (2, 0, true),
                    (3, 3, true),
                    (4, 3, true),
                    (5, 3, true)
                ]
            );
            assert!(
                stars
                    .pass
                    .iter()
                    .all(|first| !first.deleted && !first.replaced)
            );
        }
        assert_eq!(without.unranked, super::ExtraStars::default());
        assert_eq!(
            super::Timeline {
                unranked: super::ExtraStars::default(),
                ..timeline
            },
            without
        );
    }

    #[test]
    fn only_uploaded_maps_with_honest_stars_are_rated_as_unranked() {
        struct Odd;

        impl Rater for Odd {
            type Map = ();

            fn formulas(&self) -> String {
                "odd".to_owned()
            }

            fn load(&self, _: &Path) -> Option<()> {
                Some(())
            }

            fn rate(&self, _: &(), header: &ReplayHeader) -> Rating {
                Rating {
                    pp: vec![Some(1.0)],
                    stars: vec![Some(12.0)],
                    max_combo: 100,
                    odd: header.beatmap_md5.starts_with("odd"),
                }
            }
        }

        let catalog = catalog(&[
            ("ranked", MapStatus::Ranked, 0),
            ("odd-grave", MapStatus::Graveyard, 0),
            ("grave", MapStatus::Graveyard, 0),
            ("own", MapStatus::Unknown, 0),
            ("qualified", MapStatus::Qualified, 0),
            ("loved", MapStatus::Loved, 0),
        ]);
        let replays = ["ranked", "odd-grave", "grave", "own", "qualified", "loved"]
            .map(|md5| replay(md5, 0, 100_000, Some(1.0), 2_000));
        let rated = plays(
            Path::new("/osu"),
            &replays,
            &catalog,
            &Odd,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        );
        let kinds: Vec<(usize, bool, bool)> = rated
            .iter()
            .map(|play| (play.id, play.loved, play.unranked))
            .collect();
        assert_eq!(
            kinds,
            [(0, false, false), (2, false, true), (5, true, false)]
        );
    }

    #[test]
    fn a_play_that_jumps_many_stars_shows_only_the_top_one() {
        let star = |play, stars| starred(play, &[stars], false, false);
        let five = build(
            &[star(play(0, "a", 0, 100, 100, &[150.0]), 5.2)],
            &ONE,
            &sum,
        );
        assert_eq!(reached(&five.stars_then.pass).len(), 5);
        let plays = [
            star(play(0, "a", 0, 100, 100, &[150.0]), 2.2),
            star(play(1, "b", 0, 100, 200, &[150.0]), 8.2),
            star(play(2, "c", 0, 100, 300, &[150.0]), 262.5),
            star(play(3, "d", 0, 100, 400, &[150.0]), 263.5),
        ];
        let shown = [
            (1, 0, 100),
            (2, 0, 100),
            (8, 1, 200),
            (262, 2, 300),
            (263, 3, 400),
        ];
        let timeline = build(&plays, &ONE, &sum);
        assert_eq!(reached(&timeline.stars_then.pass), shown);
        assert_eq!(reached(&timeline.stars_now.pass), shown);
    }

    #[test]
    fn a_first_tells_whether_a_higher_score_replaced_it() {
        let plays = [
            play(0, "m", 0, 100, 100, &[150.0]),
            play(1, "m", 0, 200, 200, &[140.0]),
            play(2, "b", 0, 100, 300, &[250.0]),
        ];
        let timeline = build(&plays, &ONE, &sum);
        let replaced: Vec<(u32, bool)> = timeline
            .firsts_then
            .iter()
            .map(|first| (first.milestone, first.replaced))
            .collect();
        assert_eq!(replaced, [(100, true), (200, false)]);
    }

    #[test]
    fn the_firsts_can_be_counted_again_without_some_plays() {
        let plays = [
            play(0, "a", 0, 100, 100, &[527.0]),
            play(1, "b", 0, 100, 100 + 60, &[512.0]),
            play(2, "c", 0, 100, 300, &[620.0]),
        ];
        let firsts = super::firsts_without(&plays, &ONE, &|play| play.id == 0);
        let shown: Vec<(u32, usize, i64)> = firsts
            .iter()
            .map(|first| (first.milestone, first.play, first.time))
            .collect();
        assert_eq!(shown[4], (500, 1, 160));
        assert_eq!(shown[5], (600, 2, 300));
        assert_eq!(
            super::firsts_without(&plays, &ONE, &|_| false),
            build(&plays, &ONE, &sum).firsts_then
        );
        let without_pp = [
            loved(play(3, "l", 0, 100, 10, &[910.0])),
            unranked(play(4, "g", 0, 100, 20, &[920.0])),
        ];
        let every: Vec<_> = plays.iter().chain(&without_pp).cloned().collect();
        assert_eq!(
            super::firsts_without(&every, &ONE, &|_| false),
            super::firsts_without(&plays, &ONE, &|_| false)
        );
    }

    #[test]
    fn a_history_that_starts_late_shows_nothing_from_before_its_start() {
        let late = Eras { from: 2_000, ..TWO };
        let plays = [
            from_profile(play(0, "a", 0, 100, 100, &[350.0, 300.0])),
            play(1, "b", 0, 100, 2_500, &[0.0, 420.0]),
        ];
        let timeline = build(&plays, &late, &sum);
        assert_eq!(timeline.points[0].time, 2_000);
        assert_eq!(timeline.points[0].kept, 300.0);
        assert!(timeline.reworks.is_empty(), "the rework came before");
        let whole = build(&plays, &TWO, &sum);
        assert_eq!(whole.points[0].time, 100);
        assert_eq!(whole.reworks.len(), 1);
    }

    #[test]
    fn a_play_from_the_profile_fills_only_the_highest_milestone_it_reaches() {
        let plays = [
            from_profile(play(0, "a", 0, 100, 100, &[350.0])),
            play(1, "b", 0, 100, 200, &[620.0]),
        ];
        let timeline = build(&plays, &ONE, &sum);
        let filled = |firsts: &[FirstPlay]| -> Vec<(u32, usize)> {
            firsts
                .iter()
                .map(|first| (first.milestone, first.play))
                .collect()
        };
        assert_eq!(
            filled(&timeline.firsts_then),
            [(300, 0), (400, 1), (500, 1), (600, 1)]
        );
        assert_eq!(
            filled(&timeline.firsts_now),
            [(300, 0), (400, 1), (500, 1), (600, 1)]
        );
    }

    #[test]
    fn a_play_from_the_profile_wins_back_only_the_highest_milestone_it_reaches() {
        let plays = [
            play(0, "a", 0, 100, 100, &[550.0, 250.0]),
            from_profile(play(1, "b", 0, 100, 2_000, &[0.0, 510.0])),
        ];
        let timeline = build(&plays, &TWO, &sum);
        let won_back: Vec<u32> = timeline
            .regains
            .iter()
            .map(|first| first.milestone)
            .collect();
        assert_eq!(won_back, [500]);
    }

    #[test]
    fn a_play_from_the_profile_fills_only_the_highest_star_it_reaches() {
        let plays = [
            from_profile(starred(
                play(0, "a", 0, 100, 100, &[100.0]),
                &[4.2],
                true,
                false,
            )),
            starred(play(1, "b", 0, 100, 200, &[200.0]), &[6.1], true, false),
        ];
        let timeline = build(&plays, &ONE, &sum);
        let filled = |firsts: &[FirstPlay]| -> Vec<(u32, usize)> {
            firsts
                .iter()
                .map(|first| (first.milestone, first.play))
                .collect()
        };
        for stars in [
            &timeline.stars_then,
            &timeline.stars_now,
            &timeline.stars_then_strict,
        ] {
            assert_eq!(filled(&stars.pass), [(4, 0), (5, 1), (6, 1)]);
            assert_eq!(filled(&stars.full_combo), [(4, 0), (5, 1), (6, 1)]);
        }
    }

    fn starred(play: TimelinePlay, stars: &[f64], full_combo: bool, perfect: bool) -> TimelinePlay {
        TimelinePlay {
            stars: stars.iter().copied().map(Some).collect(),
            full_combo,
            perfect,
            ..play
        }
    }

    fn reached(firsts: &[FirstPlay]) -> Vec<(u32, usize, i64)> {
        firsts
            .iter()
            .map(|first| (first.milestone, first.play, first.time))
            .collect()
    }

    #[test]
    fn star_milestones_count_passes_full_combos_and_perfect_plays_apart() {
        let plays = [
            starred(
                play(0, "a", 0, 100, 100, &[100.0, 100.0]),
                &[3.2, 2.9],
                false,
                false,
            ),
            starred(
                play(1, "b", 0, 100, 200, &[100.0, 100.0]),
                &[2.4, 2.6],
                true,
                false,
            ),
            starred(
                play(2, "c", 0, 100, 300, &[100.0, 100.0]),
                &[1.5, 1.7],
                true,
                true,
            ),
        ];
        let timeline = build(&plays, &TWO, &sum);
        assert_eq!(
            reached(&timeline.stars_then.pass),
            [(1, 0, 100), (2, 0, 100), (3, 0, 100)]
        );
        assert_eq!(
            reached(&timeline.stars_then.full_combo),
            [(1, 1, 200), (2, 1, 200)]
        );
        assert_eq!(reached(&timeline.stars_then.perfect), [(1, 2, 300)]);
        assert_eq!(
            reached(&timeline.stars_now.pass),
            [(1, 0, 100), (2, 0, 100)]
        );
        assert_eq!(
            reached(&timeline.stars_now.full_combo),
            [(1, 1, 200), (2, 1, 200)]
        );
        let first = &timeline.stars_then.pass[2];
        assert_eq!((first.then, first.now), (3.2, 2.9));
    }

    fn with_mods(play: TimelinePlay, no_fail: bool, easier: bool) -> TimelinePlay {
        TimelinePlay {
            no_fail,
            easier,
            ..play
        }
    }

    #[test]
    fn a_play_finished_with_no_fail_is_no_pass_but_its_full_combo_still_counts() {
        let plays = [
            with_mods(
                starred(play(0, "a", 0, 100, 100, &[100.0]), &[8.06], false, false),
                true,
                false,
            ),
            with_mods(
                starred(play(1, "b", 0, 100, 200, &[100.0]), &[4.2], true, false),
                true,
                false,
            ),
            starred(play(2, "c", 0, 100, 300, &[100.0]), &[5.5], false, false),
        ];
        let timeline = build(&plays, &ONE, &sum);
        assert_eq!(
            reached(&timeline.stars_then.pass),
            [
                (1, 2, 300),
                (2, 2, 300),
                (3, 2, 300),
                (4, 2, 300),
                (5, 2, 300)
            ]
        );
        assert_eq!(
            reached(&timeline.stars_then.full_combo),
            [(1, 1, 200), (2, 1, 200), (3, 1, 200), (4, 1, 200)]
        );
    }

    #[test]
    fn the_strict_milestones_leave_out_plays_with_easier_mods_or_no_fail() {
        let plays = [
            with_mods(
                starred(play(0, "a", 0, 100, 100, &[100.0]), &[3.4], true, true),
                false,
                true,
            ),
            with_mods(
                starred(play(1, "b", 0, 100, 200, &[100.0]), &[2.3], true, false),
                true,
                false,
            ),
            starred(play(2, "c", 0, 100, 300, &[100.0]), &[1.2], true, true),
        ];
        let timeline = build(&plays, &ONE, &sum);
        assert_eq!(
            reached(&timeline.stars_then.perfect),
            [(1, 0, 100), (2, 0, 100), (3, 0, 100)]
        );
        assert_eq!(reached(&timeline.stars_then_strict.perfect), [(1, 2, 300)]);
        assert_eq!(
            reached(&timeline.stars_then_strict.full_combo),
            [(1, 2, 300)]
        );
        assert_eq!(reached(&timeline.stars_now_strict.pass), [(1, 2, 300)]);
    }

    #[test]
    fn the_medal_milestones_take_lazer_plays_only_once_lazer_gave_medals() {
        let early = super::LAZER_MEDALS_SINCE - 10;
        let late = super::LAZER_MEDALS_SINCE + 10;
        let plays = [
            TimelinePlay {
                lazer: true,
                ..starred(play(0, "a", 0, 100, early, &[100.0]), &[3.4], false, false)
            },
            starred(play(1, "b", 0, 100, late, &[100.0]), &[2.3], false, false),
        ];
        let timeline = build(&plays, &ONE, &sum);
        assert_eq!(
            reached(&timeline.stars_then.pass),
            [(1, 0, early), (2, 0, early), (3, 0, early)]
        );
        assert_eq!(
            reached(&timeline.stars_then_strict.pass),
            [(1, 1, late), (2, 1, late)]
        );
        assert_eq!(
            reached(&timeline.stars_now_strict.pass),
            [(1, 0, early), (2, 0, early), (3, 0, early)]
        );
    }

    #[test]
    fn a_rework_that_raises_the_stars_of_an_old_pass_gives_the_milestone_at_the_rework() {
        let plays = [starred(
            play(0, "a", 0, 100, 100, &[100.0, 100.0]),
            &[4.9, 5.1],
            false,
            false,
        )];
        let timeline = build(&plays, &TWO, &sum);
        assert_eq!(
            timeline
                .stars_then
                .pass
                .last()
                .map(|first| (first.milestone, first.time)),
            Some((5, 1_000))
        );
        assert_eq!(
            timeline
                .stars_now
                .pass
                .last()
                .map(|first| (first.milestone, first.time)),
            Some((5, 100))
        );
    }

    #[test]
    fn stars_count_the_way_osu_shows_them_cut_to_two_decimals() {
        let plays = [
            starred(play(0, "a", 0, 100, 100, &[100.0]), &[6.999], false, false),
            starred(play(1, "b", 0, 100, 200, &[100.0]), &[7.0], false, false),
        ];
        let timeline = build(&plays, &ONE, &sum);
        assert_eq!(
            timeline
                .stars_then
                .pass
                .last()
                .map(|first| (first.milestone, first.play)),
            Some((7, 1))
        );
        assert_eq!(
            timeline.stars_now.pass.last().map(|first| first.play),
            Some(1)
        );
    }

    #[test]
    fn plays_without_stars_give_no_star_milestones() {
        let plays = [from_profile(play(0, "a", 0, 100, 100, &[150.0]))];
        let timeline = build(&plays, &ONE, &sum);
        assert!(timeline.stars_then.pass.is_empty());
        assert!(timeline.stars_now.pass.is_empty());
    }

    #[test]
    fn every_point_also_counts_the_total_by_todays_formula() {
        let plays = [
            play(0, "a", 0, 100, 100, &[300.0, 200.0]),
            play(1, "b", 0, 100, 2_000, &[0.0, 150.0]),
        ];
        let timeline = build(&plays, &TWO, &sum);
        let today_at = |time: i64| {
            timeline
                .points
                .iter()
                .find(|point| point.time == time)
                .map(|point| (point.kept, point.today))
        };
        assert_eq!(today_at(999), Some((300.0, 200.0)));
        assert_eq!(today_at(10_000), Some((350.0, 350.0)));
    }

    #[test]
    fn firsts_by_todays_formula_follow_the_live_system() {
        let plays = [
            play(0, "a", 0, 100, 100, &[120.0, 90.0]),
            play(1, "b", 0, 100, 200, &[80.0, 110.0]),
        ];
        let timeline = build(&plays, &TWO, &sum);
        assert_eq!(
            timeline.firsts_now,
            [FirstPlay {
                milestone: 100,
                time: 200,
                play: 1,
                then: 80.0,
                now: 110.0,
                deleted: false,
                earlier: None,
                online: false,
                loved: false,
                unranked: false,
                replaced: false,
            }]
        );
    }

    #[test]
    fn a_play_before_ranking_counts_nowhere_but_marks_the_first_it_came_before() {
        let plays = [
            before_ranking(play(0, "q", 0, 100, 100, &[150.0])),
            play(1, "m", 0, 100, 200, &[120.0]),
            before_ranking(play(2, "r", 0, 100, 300, &[170.0])),
        ];
        let timeline = build(&plays, &ONE, &sum);
        let earlier = Some(Earlier {
            time: 100,
            play: 0,
            pp: 150.0,
        });
        assert_eq!(timeline.firsts_now.len(), 1);
        assert_eq!(
            (timeline.firsts_now[0].play, timeline.firsts_now[0].time),
            (1, 200)
        );
        assert_eq!(timeline.firsts_now[0].earlier, earlier);
        assert_eq!(timeline.firsts_then.len(), 1);
        assert_eq!(timeline.firsts_then[0].earlier, earlier);
        assert!(timeline.points.iter().all(|point| point.all <= 120.0));
        assert_eq!(timeline.formulas, [120.0]);
        assert_eq!(profile_at(&plays, &ONE, 400, 0, 400, &sum), (120.0, 120.0));
        let late_only = build(&plays[1..], &ONE, &sum);
        assert_eq!(late_only.firsts_now[0].earlier, None);
        assert!(build(&plays[2..], &ONE, &sum).points.is_empty());
    }

    #[test]
    fn a_rework_names_the_kept_plays_it_moved_most() {
        let plays = [
            play(0, "a", 0, 100, 100, &[300.0, 200.0]),
            play(1, "b", 0, 100, 200, &[100.0, 150.0]),
            play(2, "c", 0, 100, 300, &[50.0, 49.0]),
            play(3, "d", 0, 100, 400, &[80.0, 70.0]),
            play(4, "a", 0, 50, 500, &[310.0, 210.0]),
        ];
        let timeline = build(&plays, &TWO, &sum);
        let moved: Vec<(usize, f64, f64)> = timeline.reworks[0]
            .moved
            .iter()
            .map(|change| (change.play, change.before, change.after))
            .collect();
        assert_eq!(
            moved,
            [(0, 300.0, 200.0), (1, 100.0, 150.0), (3, 80.0, 70.0)]
        );
    }

    #[test]
    fn a_rework_names_each_map_it_moved_once_with_its_best_play_before_and_after() {
        let plays = [
            play(0, "a", 0, 100, 100, &[300.0, 200.0]),
            play(1, "a", 1, 90, 200, &[250.0, 220.0]),
            play(2, "b", 0, 100, 300, &[100.0, 90.0]),
        ];
        let timeline = build(&plays, &TWO, &sum);
        let moved: Vec<(usize, f64, f64)> = timeline.reworks[0]
            .moved
            .iter()
            .map(|change| (change.play, change.before, change.after))
            .collect();
        assert_eq!(moved, [(0, 300.0, 220.0), (2, 100.0, 90.0)]);
    }

    #[test]
    fn a_play_dated_after_now_is_counted_and_not_called_deleted() {
        let plays = [
            play(0, "m", 0, 100, 100, &[150.0]),
            play(1, "n", 0, 100, ONE.now + 500, &[250.0]),
        ];
        let timeline = build(&plays, &ONE, &sum);
        let marks: Vec<(u32, bool)> = timeline
            .firsts_now
            .iter()
            .map(|first| (first.milestone, first.deleted))
            .collect();
        assert_eq!(marks, [(100, false), (200, false)]);
        let last = timeline.points.last().unwrap();
        assert_eq!((last.time, last.kept), (ONE.now + 500, 400.0));
    }

    #[test]
    fn a_first_set_by_a_play_from_the_profile_says_so() {
        let plays = [
            play(0, "m", 0, 100, 100, &[150.0]),
            from_profile(play(1, "n", 0, 100, 200, &[250.0])),
        ];
        let timeline = build(&plays, &ONE, &sum);
        let marks: Vec<(u32, bool)> = timeline
            .firsts_now
            .iter()
            .map(|first| (first.milestone, first.online))
            .collect();
        assert_eq!(marks, [(100, false), (200, true)]);
        assert!(timeline.firsts_then.iter().any(|first| first.online));
    }

    #[test]
    fn a_first_that_osu_deleted_later_is_marked() {
        let plays = [
            play(0, "m", 0, 100, 100, &[150.0]),
            play(1, "m", 0, 200, 200, &[90.0]),
        ];
        let timeline = build(&plays, &ONE, &sum);
        assert_eq!(timeline.firsts_then.len(), 1);
        assert!(timeline.firsts_then[0].deleted);
        assert_eq!(timeline.firsts_then[0].play, 0);
    }

    #[test]
    fn a_first_beaten_by_a_better_play_of_the_player_is_not_marked() {
        let plays = [
            play(0, "m", 0, 100, 100, &[150.0]),
            play(1, "m", 0, 200, 200, &[170.0]),
        ];
        let timeline = build(&plays, &ONE, &sum);
        assert_eq!(timeline.firsts_then[0].play, 0);
        assert!(!timeline.firsts_then[0].deleted);
    }

    #[test]
    fn a_lost_first_stays_marked_when_another_mod_play_keeps_less() {
        let plays = [
            play(0, "m", 0, 100, 100, &[150.0]),
            play(1, "m", 0, 200, 200, &[90.0]),
            play(2, "m", 8, 300, 300, &[120.0]),
        ];
        let timeline = build(&plays, &ONE, &sum);
        assert_eq!(timeline.firsts_then[0].play, 0);
        assert!(timeline.firsts_then[0].deleted);
    }

    #[test]
    fn plays_from_before_ppv2_count_at_its_launch() {
        let eras = Eras {
            starts: &[1_000, 5_000],
            breaks: &[],
            cutoff: 10_000,
            from: 0,
            now: 20_000,
        };
        let plays = [
            play(0, "a", 0, 100, 500, &[250.0, 240.0]),
            play(1, "b", 0, 100, 2_000, &[120.0, 110.0]),
        ];
        let tenfold = |values: &[f64], _: i64| values.iter().sum::<f64>() * 10.0;
        let timeline = build(&plays, &eras, &tenfold);
        assert_eq!(
            timeline
                .firsts_then
                .iter()
                .map(|first| (first.milestone, first.time, first.play, first.then))
                .collect::<Vec<_>>(),
            [(100, 1_000, 0, 250.0), (200, 1_000, 0, 250.0)]
        );
        assert_eq!(
            timeline
                .totals_then
                .iter()
                .map(|mark| (mark.milestone, mark.time))
                .collect::<Vec<_>>(),
            [(1_000, 1_000), (2_000, 1_000), (3_000, 2_000)]
        );
        assert_eq!(timeline.points[0].time, 1_000);
        assert_eq!(timeline.firsts_now[0].time, 500);
        assert_eq!(timeline.firsts_now[0].then, 250.0);
    }

    #[test]
    fn pp_that_is_not_a_number_never_reaches_a_first_or_a_total() {
        let plays = [
            play(0, "a", 0, 100, 100, &[f64::NAN]),
            play(1, "b", 0, 100, 200, &[f64::INFINITY]),
            play(2, "c", 0, 100, 300, &[120.0]),
        ];
        let timeline = build(&plays, &ONE, &sum);
        assert_eq!(
            timeline
                .firsts_then
                .iter()
                .map(|first| (first.milestone, first.play))
                .collect::<Vec<_>>(),
            [(100, 2)]
        );
        assert!(
            timeline
                .firsts_now
                .iter()
                .all(|first| first.now.is_finite())
        );
        assert_eq!(timeline.points.last().unwrap().all, 120.0);
    }

    #[test]
    fn a_rater_that_returns_no_number_leaves_a_gap() {
        struct Odd;

        impl Rater for Odd {
            type Map = ();

            fn formulas(&self) -> String {
                "odd".to_owned()
            }

            fn load(&self, _: &Path) -> Option<()> {
                Some(())
            }

            fn rate(&self, _: &(), _: &ReplayHeader) -> Rating {
                Rating {
                    pp: vec![Some(f64::NAN), Some(f64::NEG_INFINITY), Some(80.0)],
                    stars: vec![Some(f64::INFINITY), Some(4.0), None],
                    max_combo: 100,
                    ..Rating::default()
                }
            }
        }

        let catalog = catalog(&[("ranked", MapStatus::Ranked, 0)]);
        let replays = [replay("ranked", 0, 100_000, Some(1.0), 2_000)];
        let mut cache = RatedPlays::default();
        let rated = plays(
            Path::new("/osu"),
            &replays,
            &catalog,
            &Odd,
            &mut cache,
            &mut |_, _| {},
        );
        assert_eq!(rated[0].pp, [None, None, Some(80.0)]);
        assert_eq!(rated[0].stars, [None, Some(4.0), None]);
        assert_eq!(
            cache.plays[&replays[0].file_name].pp,
            [None, None, Some(80.0)]
        );
    }

    #[test]
    fn a_total_that_dips_back_is_dated_where_it_first_crosses() {
        let plays = [
            play(0, "a", 0, 100, 100, &[600.0]),
            play(1, "b", 0, 100, 200, &[401.0]),
            play(2, "b", 0, 200, 300, &[390.0]),
            play(3, "c", 0, 100, 400, &[20.0]),
        ];
        let timeline = build(&plays, &ONE, &sum);
        assert_eq!(
            timeline.totals_then,
            [TotalMark {
                milestone: 1_000,
                time: 200
            }]
        );
    }

    #[test]
    fn a_total_is_dated_when_the_kept_plays_reach_it_not_the_deleted_ones() {
        let plays = [
            play(0, "a", 0, 100, 100, &[600.0]),
            play(1, "b", 0, 300, 150, &[100.0]),
            play(2, "b", 0, 200, 200, &[401.0]),
            play(3, "c", 0, 100, 300, &[320.0]),
        ];
        let timeline = build(&plays, &ONE, &sum);
        assert_eq!(
            timeline.totals_then,
            [TotalMark {
                milestone: 1_000,
                time: 300
            }]
        );
    }

    #[test]
    fn totals_are_reached_at_the_play_that_reaches_them() {
        let plays = [
            play(0, "a", 0, 100, 100, &[600.0]),
            play(1, "b", 0, 100, 200, &[500.0]),
        ];
        let timeline = build(&plays, &ONE, &sum);
        assert_eq!(
            timeline.totals_then,
            [TotalMark {
                milestone: 1_000,
                time: 200
            }]
        );
        assert_eq!(
            timeline.totals_now,
            [TotalMark {
                milestone: 1_000,
                time: 200
            }]
        );
    }

    #[test]
    fn reworks_report_the_profile_before_and_after() {
        let plays = [play(0, "m", 0, 100, 100, &[300.0, 250.0])];
        let timeline = build(&plays, &TWO, &sum);
        assert_eq!(
            timeline.reworks,
            [ReworkChange {
                system: 1,
                time: 1_000,
                before: 300.0,
                after: 250.0,
                moved: vec![Moved {
                    play: 0,
                    title: String::new(),
                    version: String::new(),
                    creator: String::new(),
                    before: 300.0,
                    after: 250.0,
                }],
            }]
        );
    }

    #[test]
    fn every_formula_rates_all_plays() {
        let plays = [
            play(0, "a", 0, 100, 100, &[300.0, 250.0]),
            play(1, "b", 0, 100, 2_000, &[100.0, 200.0]),
        ];
        let timeline = build(&plays, &TWO, &sum);
        assert_eq!(timeline.formulas, [400.0, 450.0]);
    }

    fn bonus_from_5000(values: &[f64], at: i64) -> f64 {
        values.iter().sum::<f64>() + if at >= 5_000 { 1_000.0 } else { 0.0 }
    }

    #[test]
    fn each_formula_counts_the_bonus_of_its_own_time() {
        let plays = [
            play(0, "a", 0, 100, 100, &[300.0, 250.0]),
            play(1, "b", 0, 100, 2_000, &[100.0, 200.0]),
        ];
        let timeline = build(&plays, &TWO, &bonus_from_5000);
        assert_eq!(timeline.formulas, [400.0, 1_450.0]);
    }

    #[test]
    fn the_bonus_change_gets_points_on_both_sides() {
        let plays = [play(0, "m", 0, 100, 100, &[300.0])];
        let eras = Eras {
            starts: &[0],
            breaks: &[5_000],
            cutoff: 5_000,
            from: 0,
            now: 10_000,
        };
        let timeline = build(&plays, &eras, &bonus_from_5000);
        let kept_at = |time: i64| {
            timeline
                .points
                .iter()
                .find(|point| point.time == time)
                .map(|point| point.kept)
        };
        assert_eq!(kept_at(4_999), Some(300.0));
        assert_eq!(kept_at(5_000), Some(1_300.0));
    }

    #[test]
    fn points_run_from_the_first_play_to_now_through_every_rework() {
        let plays = [play(0, "m", 0, 100, 100, &[300.0, 250.0])];
        let timeline = build(&plays, &TWO, &sum);
        let times: Vec<i64> = timeline.points.iter().map(|point| point.time).collect();
        assert_eq!(times.first(), Some(&100));
        assert_eq!(times.last(), Some(&10_000));
        assert!(times.contains(&999) && times.contains(&1_000));
        assert!(times.windows(2).all(|pair| pair[0] < pair[1]));
    }
}
