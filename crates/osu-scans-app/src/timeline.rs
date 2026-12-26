use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::RangeInclusive;
use std::path::Path;
use std::sync::LazyLock;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use osu_formats::{Mods, ReplayHeader};
use osu_scans_core::grade::{Grade, grade};
use osu_scans_core::lost::SCORE_V1_END;
use osu_scans_core::maps::{MapCatalog, MapInfo, MapStatus};
use osu_scans_core::pp::accuracy;
use osu_scans_core::timeline::{
    self, Eras, FirstPlay, RatedPlays, Rater, ReworkChange, StarFirsts, TimelinePlay,
    TimelinePoint, TotalMark,
};
use osu_scans_core::{LocalBeatmap, ScannedReplay};
use serde::{Deserialize, Serialize};

use crate::rows::{Hits, OnlineRow};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedSystem {
    pub start: i64,
    pub name: String,
    pub approximate: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedFirst {
    pub milestone: u32,
    pub time: i64,
    pub then: f64,
    pub now: f64,
    pub deleted: bool,
    #[serde(alias = "abused")]
    pub overweighted: bool,
    pub title: String,
    pub version: String,
    pub beatmap_id: u32,
    pub beatmapset_id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earlier: Option<SavedEarlier>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub from_profile: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mods: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Box<FirstDetails>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lazer: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FirstDetails {
    pub artist: String,
    pub creator: String,
    pub accuracy: f64,
    pub hits: Hits,
    pub max_combo: u32,
    pub score: u64,
    pub grade: Grade,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score_page: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub loved: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unranked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub without: Option<SavedFirst>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedEarlier {
    pub time: i64,
    pub pp: f64,
    pub title: String,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedTimeline {
    pub made_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_play: Option<i64>,
    pub systems: Vec<SavedSystem>,
    pub points: Vec<TimelinePoint>,
    pub reworks: Vec<ReworkChange>,
    pub firsts_then: Vec<SavedFirst>,
    pub firsts_now: Vec<SavedFirst>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regains: Vec<SavedFirst>,
    pub totals_then: Vec<TotalMark>,
    pub totals_now: Vec<TotalMark>,
    #[serde(default, skip_serializing_if = "StarMilestones::is_empty")]
    pub stars: StarMilestones,
    pub formulas: Vec<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub playcounts: Vec<MonthPlays>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_lazer: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lazer_since: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonthPlays {
    pub time: i64,
    pub count: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedStars {
    pub pass: Vec<SavedFirst>,
    pub full_combo: Vec<SavedFirst>,
    pub perfect: Vec<SavedFirst>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StarMilestones {
    pub then: SavedStars,
    pub now: SavedStars,
    #[serde(default)]
    pub then_strict: SavedStars,
    #[serde(default)]
    pub now_strict: SavedStars,
    #[serde(default, skip_serializing_if = "SavedStars::is_empty")]
    pub then_loved: SavedStars,
    #[serde(default, skip_serializing_if = "SavedStars::is_empty")]
    pub now_loved: SavedStars,
    #[serde(default, skip_serializing_if = "SavedStars::is_empty")]
    pub then_loved_strict: SavedStars,
    #[serde(default, skip_serializing_if = "SavedStars::is_empty")]
    pub now_loved_strict: SavedStars,
    #[serde(default, skip_serializing_if = "SavedStars::is_empty")]
    pub then_unranked: SavedStars,
    #[serde(default, skip_serializing_if = "SavedStars::is_empty")]
    pub now_unranked: SavedStars,
    #[serde(default, skip_serializing_if = "SavedStars::is_empty")]
    pub then_unranked_strict: SavedStars,
    #[serde(default, skip_serializing_if = "SavedStars::is_empty")]
    pub now_unranked_strict: SavedStars,
}

impl SavedStars {
    pub fn is_empty(&self) -> bool {
        self.pass.is_empty() && self.full_combo.is_empty() && self.perfect.is_empty()
    }

    pub fn joined(&self, other: &Self) -> Self {
        Self {
            pass: earliest(&self.pass, &other.pass),
            full_combo: earliest(&self.full_combo, &other.full_combo),
            perfect: earliest(&self.perfect, &other.perfect),
        }
    }

    fn has_loved(&self) -> bool {
        [&self.pass, &self.full_combo, &self.perfect]
            .into_iter()
            .flatten()
            .any(|first| first.details.as_ref().is_some_and(|details| details.loved))
    }
}

fn earliest(base: &[SavedFirst], other: &[SavedFirst]) -> Vec<SavedFirst> {
    let reached = |first: &SavedFirst| {
        base.iter()
            .any(|known| known.milestone >= first.milestone && known.time <= first.time)
    };
    let mut found: BTreeMap<u32, &SavedFirst> =
        base.iter().map(|first| (first.milestone, first)).collect();
    found.extend(
        other
            .iter()
            .filter(|first| !reached(first))
            .map(|first| (first.milestone, first)),
    );
    found.into_values().cloned().collect()
}

impl StarMilestones {
    pub fn is_empty(&self) -> bool {
        [&self.then, &self.now, &self.then_strict, &self.now_strict]
            .iter()
            .all(|stars| {
                stars.pass.is_empty() && stars.full_combo.is_empty() && stars.perfect.is_empty()
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CoverageKind {
    None,
    Partial,
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Coverage {
    pub kind: CoverageKind,
    pub first: Option<i64>,
    pub missing: f64,
    pub late: bool,
}

impl Coverage {
    pub const NONE: Self = Self {
        kind: CoverageKind::None,
        first: None,
        missing: 1.0,
        late: false,
    };
}

const PARTIAL_FROM: f64 = 0.05;
const TOO_FEW_FROM: f64 = 0.95;
const COVERED_FROM: f64 = 0.005;

fn month_of(time: i64) -> Option<(i16, i8)> {
    let date = Timestamp::from_second(time)
        .ok()?
        .to_zoned(TimeZone::UTC)
        .date();
    Some((date.year(), date.month()))
}

pub fn coverage(
    replays: &[ScannedReplay],
    playcounts: &[MonthPlays],
    possible: &RangeInclusive<i64>,
) -> Coverage {
    let mut months: BTreeMap<(i16, i8), (f64, i64)> = BTreeMap::new();
    for time in replays.iter().map(|replay| replay.header.unix_time()) {
        if let Some(month) = month_of(time).filter(|_| possible.contains(&time)) {
            let (kept, first) = months.entry(month).or_insert((0.0, time));
            *kept += 1.0;
            *first = (*first).min(time);
        }
    }
    let earliest = months.values().map(|(_, first)| *first).min();
    let Some(earliest) = earliest else {
        return Coverage::NONE;
    };
    for month in playcounts {
        if let Some(at) = month_of(month.time)
            && let Some((kept, _)) = months.get(&at)
            && *kept < f64::from(month.count) * COVERED_FROM
        {
            months.remove(&at);
        }
    }
    let (start, end) = (months.keys().next(), months.keys().next_back());
    let (mut covered, mut missing, mut before) = (0.0, 0.0, 0.0);
    for month in playcounts {
        let at = month_of(month.time);
        let count = f64::from(month.count);
        if at.as_ref().is_some_and(|at| months.contains_key(at)) {
            covered += count;
        } else if at.as_ref() <= end {
            missing += count;
            if at.as_ref() < start {
                before += count;
            }
        }
    }
    let first = months.values().next().map(|(_, first)| *first);
    let share = if covered + missing > 0.0 {
        missing / (covered + missing)
    } else {
        0.0
    };
    if first.is_none() || share > TOO_FEW_FROM {
        return Coverage {
            first: Some(earliest),
            ..Coverage::NONE
        };
    }
    let partial = share >= PARTIAL_FROM;
    Coverage {
        kind: if partial {
            CoverageKind::Partial
        } else {
            CoverageKind::Full
        },
        first,
        missing: share,
        late: partial && before * 2.0 >= missing,
    }
}

#[derive(Clone, Copy)]
pub struct Profile<'a> {
    pub rows: &'a [OnlineRow],
    pub songs: &'a HashMap<String, LocalBeatmap>,
    pub playcounts: &'a [MonthPlays],
}

static NO_SONGS: LazyLock<HashMap<String, LocalBeatmap>> = LazyLock::new(HashMap::new);

impl Default for Profile<'_> {
    fn default() -> Self {
        Self {
            rows: &[],
            songs: &NO_SONGS,
            playcounts: &[],
        }
    }
}

fn stable_mods(acronyms: &str) -> Option<Mods> {
    let mut kept = String::new();
    for pair in acronyms.as_bytes().chunks(2) {
        if pair != b"CL" {
            kept.push_str(std::str::from_utf8(pair).ok()?);
        }
    }
    Mods::from_acronyms(&kept)
}

fn count(value: u32) -> u16 {
    u16::try_from(value).unwrap_or(u16::MAX)
}

fn profile_replays(replays: &[ScannedReplay], profile: Profile<'_>) -> Vec<(ScannedReplay, bool)> {
    let local: HashSet<(&str, u64)> = replays
        .iter()
        .map(|replay| {
            (
                replay.header.beatmap_md5.as_str(),
                u64::from(replay.header.score),
            )
        })
        .collect();
    profile
        .rows
        .iter()
        .filter(|row| row.unix_time > 0)
        .filter_map(|row| {
            let md5 = row.beatmap_md5.as_deref()?;
            if local.contains(&(md5, row.score)) {
                return None;
            }
            let beatmap = profile.songs.get(md5)?;
            let replay = ScannedReplay {
                file_name: format!("profile-{md5}-{}-{}", row.score, row.unix_time),
                score_page: row.score_page.clone(),
                header: ReplayHeader {
                    mode: 0,
                    version: 0,
                    beatmap_md5: md5.to_owned(),
                    player_name: String::new(),
                    replay_md5: String::new(),
                    count_300: count(row.hits.n300),
                    count_100: count(row.hits.n100),
                    count_50: count(row.hits.n50),
                    count_geki: 0,
                    count_katu: 0,
                    count_miss: count(row.hits.misses),
                    score: u32::try_from(row.score).unwrap_or(u32::MAX),
                    max_combo: count(row.max_combo),
                    perfect: false,
                    mods: stable_mods(&row.mods)?,
                    timestamp_ticks: ReplayHeader::ticks_at(row.unix_time),
                    lazer: None,
                },
                beatmap: Some(beatmap.clone()),
                pp: Some(row.pp),
            };
            Some((replay, row.lazer))
        })
        .collect()
}

fn with_profile_maps<'c>(catalog: &'c MapCatalog, profile: Profile<'_>) -> Cow<'c, MapCatalog> {
    let ranked: Vec<(String, MapInfo)> = profile
        .rows
        .iter()
        .filter_map(|row| {
            let md5 = row.beatmap_md5.as_deref()?;
            let known = catalog.get(md5).is_some_and(|info| info.status.gives_pp());
            (!known).then(|| {
                (
                    md5.to_owned(),
                    MapInfo {
                        beatmap_id: Some(row.beatmap_id),
                        beatmapset_id: row.beatmapset_id,
                        status: MapStatus::Ranked,
                        ranked_at: None,
                        outdated: false,
                        checked_at: None,
                    },
                )
            })
        })
        .collect();
    if ranked.is_empty() {
        return Cow::Borrowed(catalog);
    }
    let mut known = catalog.clone();
    for (md5, info) in ranked {
        known.insert(md5, info);
    }
    Cow::Owned(known)
}

pub const DAY: i64 = 86_400;

pub trait Formulas: Rater {
    fn systems(&self) -> Vec<SavedSystem>;

    fn breaks(&self) -> Vec<i64>;

    fn total(&self, best: &[f64], at: i64) -> f64;

    fn earliest(&self) -> i64;
}

#[allow(clippy::too_many_arguments)]
pub fn history<F: Formulas>(
    osu_dir: &Path,
    local: &[ScannedReplay],
    profile: Profile<'_>,
    catalog: &MapCatalog,
    formulas: &F,
    now: i64,
    rated: &mut RatedPlays,
    progress: &mut dyn FnMut(usize, usize),
) -> Option<SavedTimeline> {
    let possible = formulas.earliest()..=now + DAY;
    let covered = coverage(local, profile.playcounts, &possible);
    if covered.kind == CoverageKind::None {
        return None;
    }
    let (extra, extra_lazer): (Vec<ScannedReplay>, Vec<bool>) =
        profile_replays(local, profile).into_iter().unzip();
    let lazer_of = |index: usize| match index.checked_sub(local.len()) {
        Some(extra) => extra_lazer.get(extra).copied().unwrap_or(false),
        None => local[index].header.is_lazer(),
    };
    let replays: Cow<[ScannedReplay]> = if extra.is_empty() {
        Cow::Borrowed(local)
    } else {
        Cow::Owned(local.iter().cloned().chain(extra).collect())
    };
    let catalog = with_profile_maps(catalog, profile);
    let mut plays = timeline::plays(osu_dir, &replays, &catalog, formulas, rated, progress);
    for play in &mut plays {
        play.online = play.id >= local.len() || replays[play.id].file_name.starts_with("restore/");
        play.lazer = lazer_of(play.id);
    }
    plays.retain(|play| possible.contains(&play.time));
    if plays.iter().all(|play| play.early || !play.gives_pp()) {
        return None;
    }
    let systems = formulas.systems();
    let starts: Vec<i64> = systems.iter().map(|system| system.start).collect();
    let breaks = formulas.breaks();
    let from = covered.first.filter(|_| covered.late).unwrap_or_default();
    let eras = Eras {
        starts: &starts,
        breaks: &breaks,
        cutoff: SCORE_V1_END,
        from,
        now,
    };
    let beatmap_of = |index: usize| {
        let replay = &replays[index];
        catalog
            .get(&replay.header.beatmap_md5)
            .and_then(|found| found.beatmap_id)
            .or(replay
                .beatmap
                .as_ref()
                .and_then(|beatmap| beatmap.metadata.beatmap_id))
            .unwrap_or(0)
    };
    let total = |best: &[f64], at: i64| formulas.total(best, at);
    let mut built = timeline::build(&plays, &eras, &total);
    built.totals_then.retain(|mark| mark.time > from);
    built.totals_now.retain(|mark| mark.time > from);
    let named = |first: &FirstPlay, at: i64| {
        let replay = &replays[first.play];
        let info = catalog.get(&replay.header.beatmap_md5);
        let metadata = replay.beatmap.as_ref().map(|beatmap| &beatmap.metadata);
        let beatmap_id = beatmap_of(first.play);
        SavedFirst {
            milestone: first.milestone,
            time: first.time,
            then: first.then,
            now: first.now,
            deleted: first.deleted,
            overweighted: crate::overweighted::overweighted_at(beatmap_id, at),
            title: metadata
                .map(|found| found.title.clone())
                .unwrap_or_default(),
            version: metadata
                .map(|found| found.version.clone())
                .unwrap_or_default(),
            beatmap_id,
            beatmapset_id: info
                .and_then(|found| found.beatmapset_id)
                .or(metadata.and_then(|found| found.beatmapset_id))
                .unwrap_or(0),
            earlier: first.earlier.map(|earlier| {
                let metadata = replays[earlier.play]
                    .beatmap
                    .as_ref()
                    .map(|beatmap| &beatmap.metadata);
                SavedEarlier {
                    time: earlier.time,
                    pp: earlier.pp,
                    title: metadata
                        .map(|found| found.title.clone())
                        .unwrap_or_default(),
                    version: metadata
                        .map(|found| found.version.clone())
                        .unwrap_or_default(),
                }
            }),
            from_profile: first.online,
            mods: replay.header.mod_acronyms(),
            details: Some(Box::new(FirstDetails {
                artist: metadata
                    .map(|found| found.artist.clone())
                    .unwrap_or_default(),
                creator: metadata
                    .map(|found| found.creator.clone())
                    .unwrap_or_default(),
                accuracy: accuracy(&replay.header),
                hits: Hits::of(&replay.header),
                max_combo: replay.header.max_combo.into(),
                score: replay.header.score.into(),
                grade: grade(&replay.header),
                score_page: replay.score_page.clone().filter(|_| !first.replaced),
                loved: first.loved,
                unranked: first.unranked,
                without: None,
            })),
            lazer: lazer_of(first.play),
        }
    };
    let titled = |reworks: Vec<ReworkChange>| -> Vec<ReworkChange> {
        reworks
            .into_iter()
            .map(|mut rework| {
                for change in &mut rework.moved {
                    if let Some(metadata) = replays
                        .get(change.play)
                        .and_then(|replay| replay.beatmap.as_ref())
                        .map(|beatmap| &beatmap.metadata)
                    {
                        change.title.clone_from(&metadata.title);
                        change.version.clone_from(&metadata.version);
                        change.creator.clone_from(&metadata.creator);
                    }
                }
                rework
            })
            .collect()
    };
    let mut firsts_then: Vec<SavedFirst> = built
        .firsts_then
        .iter()
        .map(|first| named(first, first.time))
        .collect();
    if firsts_then.iter().any(|first| first.overweighted) {
        let broken = |play: &TimelinePlay| {
            crate::overweighted::overweighted_at(beatmap_of(play.id), play.time)
        };
        let fair = timeline::firsts_without(&plays, &eras, &broken);
        for first in firsts_then.iter_mut().filter(|first| first.overweighted) {
            let found = fair.iter().find(|other| other.milestone == first.milestone);
            if let (Some(details), Some(found)) = (first.details.as_mut(), found) {
                details.without = Some(named(found, found.time));
            }
        }
    }
    let with_loved = [
        saved_stars(&built.loved.then, &|first| named(first, first.time)),
        saved_stars(&built.loved.now, &|first| named(first, now)),
        saved_stars(&built.loved.then_strict, &|first| named(first, first.time)),
        saved_stars(&built.loved.now_strict, &|first| named(first, now)),
    ];
    let [then_loved, now_loved, then_loved_strict, now_loved_strict] =
        if with_loved.iter().any(SavedStars::has_loved) {
            with_loved
        } else {
            Default::default()
        };
    let mut stars = StarMilestones {
        then: saved_stars(&built.stars_then, &|first| named(first, first.time)),
        now: saved_stars(&built.stars_now, &|first| named(first, now)),
        then_strict: saved_stars(&built.stars_then_strict, &|first| named(first, first.time)),
        now_strict: saved_stars(&built.stars_now_strict, &|first| named(first, now)),
        then_loved,
        now_loved,
        then_loved_strict,
        now_loved_strict,
        ..StarMilestones::default()
    };
    let unranked = [
        saved_stars(&built.unranked.then, &|first| named(first, first.time)),
        saved_stars(&built.unranked.now, &|first| named(first, now)),
        saved_stars(&built.unranked.then_strict, &|first| {
            named(first, first.time)
        }),
        saved_stars(&built.unranked.now_strict, &|first| named(first, now)),
    ];
    let ranked = [
        &stars.then,
        &stars.now,
        &stars.then_strict,
        &stars.now_strict,
    ];
    if ranked
        .iter()
        .zip(&unranked)
        .any(|(ranked, unranked)| ranked.joined(unranked) != **ranked)
    {
        [
            stars.then_unranked,
            stars.now_unranked,
            stars.then_unranked_strict,
            stars.now_unranked_strict,
        ] = unranked;
    }
    Some(SavedTimeline {
        made_at: now,
        first_play: plays
            .iter()
            .filter(|play| !play.early && !play.unranked)
            .map(|play| play.time)
            .min(),
        systems,
        points: built.points,
        reworks: titled(built.reworks),
        firsts_then,
        firsts_now: built
            .firsts_now
            .iter()
            .map(|first| named(first, now))
            .collect(),
        regains: built
            .regains
            .iter()
            .map(|first| named(first, first.time))
            .collect(),
        totals_then: built.totals_then,
        totals_now: built.totals_now,
        stars,
        formulas: built.formulas,
        playcounts: profile.playcounts.to_vec(),
        partial: covered.kind == CoverageKind::Partial,
        first_lazer: local
            .iter()
            .filter(|replay| replay.header.is_lazer())
            .map(|replay| replay.header.unix_time())
            .chain(
                profile
                    .rows
                    .iter()
                    .filter(|row| row.lazer)
                    .map(|row| row.unix_time),
            )
            .filter(|time| possible.contains(time))
            .min(),
        lazer_since: lazer_since(local, &possible),
    })
}

fn lazer_since(replays: &[ScannedReplay], possible: &RangeInclusive<i64>) -> Option<i64> {
    let mut months: BTreeMap<(i16, i8), (i64, i64)> = BTreeMap::new();
    for replay in replays {
        let time = replay.header.unix_time();
        if let Some(month) = month_of(time).filter(|_| possible.contains(&time)) {
            let (stable, lazer) = months.entry(month).or_default();
            if replay.header.is_lazer() {
                *lazer += 1;
            } else {
                *stable += 1;
            }
        }
    }
    let counts: Vec<((i16, i8), i64, i64)> = months
        .into_iter()
        .map(|(month, (stable, lazer))| (month, stable, lazer))
        .collect();
    let switched = |from: usize| {
        let mut lead = 0;
        counts[from..].iter().all(|(_, stable, lazer)| {
            lead += lazer - stable;
            lead >= 0
        })
    };
    let (year, month) = counts
        .iter()
        .enumerate()
        .skip_while(|(_, (_, stable, _))| *stable == 0)
        .find(|(index, (_, stable, lazer))| lazer > stable && switched(*index))
        .map(|(_, (month, _, _))| *month)?;
    let start = jiff::civil::date(year, month, 1)
        .to_zoned(TimeZone::UTC)
        .ok()?;
    Some(start.timestamp().as_second())
}

fn saved_stars(stars: &StarFirsts, named: &dyn Fn(&FirstPlay) -> SavedFirst) -> SavedStars {
    let all = |firsts: &[FirstPlay]| firsts.iter().map(named).collect();
    SavedStars {
        pass: all(&stars.pass),
        full_combo: all(&stars.full_combo),
        perfect: all(&stars.perfect),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    use osu_formats::{BeatmapMetadata, Mods, ReplayHeader};
    use osu_scans_core::maps::{MapCatalog, MapInfo, MapStatus};
    use osu_scans_core::timeline::{
        RatedPlays, Rater, Rating, ReworkChange, TimelinePoint, TotalMark,
    };
    use osu_scans_core::{LocalBeatmap, ScannedReplay};

    use osu_scans_core::grade::Grade;

    use super::{
        Coverage, CoverageKind, Formulas, MonthPlays, Profile, SavedEarlier, SavedFirst,
        SavedStars, SavedSystem, SavedTimeline, coverage, history, stable_mods,
    };
    use crate::history::SavedScan;
    use crate::rows::{Hits, OnlineRow};

    pub(crate) fn sample() -> SavedTimeline {
        SavedTimeline {
            made_at: 1_795_478_400,
            first_play: None,
            systems: vec![
                SavedSystem {
                    start: 1_526_428_800,
                    name: "Hidden rework".to_owned(),
                    approximate: false,
                },
                SavedSystem {
                    start: 1_549_324_800,
                    name: "Angles and streams".to_owned(),
                    approximate: false,
                },
            ],
            points: vec![
                TimelinePoint {
                    time: 1_530_000_000,
                    kept: 4_000.0,
                    all: 4_100.0,
                    today: 0.0,
                },
                TimelinePoint {
                    time: 1_549_324_799,
                    kept: 5_078.1,
                    all: 5_200.0,
                    today: 0.0,
                },
                TimelinePoint {
                    time: 1_549_324_800,
                    kept: 5_215.5,
                    all: 5_330.0,
                    today: 0.0,
                },
            ],
            reworks: vec![ReworkChange {
                system: 1,
                time: 1_549_324_800,
                before: 5_078.1,
                after: 5_215.5,
                moved: Vec::new(),
            }],
            firsts_then: vec![SavedFirst {
                milestone: 300,
                time: 1_549_238_400,
                then: 318.2,
                now: 245.8,
                deleted: true,
                overweighted: false,
                title: "Lonely Go! (TV Size)".to_owned(),
                version: "Fiery's Extreme".to_owned(),
                beatmap_id: 1_860_433,
                beatmapset_id: 889_855,
                earlier: None,
                from_profile: false,
                mods: String::new(),
                details: None,
                lazer: false,
            }],
            firsts_now: Vec::new(),
            regains: Vec::new(),
            totals_then: vec![TotalMark {
                milestone: 5_000,
                time: 1_548_892_800,
            }],
            totals_now: Vec::new(),
            stars: Default::default(),
            formulas: vec![8_800.0, 9_053.0],
            playcounts: Vec::new(),
            partial: false,
            first_lazer: None,
            lazer_since: None,
        }
    }

    struct TwoEras;

    impl Rater for TwoEras {
        type Map = ();

        fn formulas(&self) -> String {
            "two eras".to_owned()
        }

        fn load(&self, _: &Path) -> Option<()> {
            Some(())
        }

        fn rate(&self, _: &(), header: &ReplayHeader) -> Rating {
            let pp = f64::from(header.score) / 1_000.0;
            Rating {
                pp: vec![Some(pp), Some(pp / 2.0)],
                stars: vec![Some(pp / 100.0), Some(pp / 50.0)],
                max_combo: u32::from(header.max_combo) + 10,
                odd: false,
            }
        }
    }

    impl Formulas for TwoEras {
        fn earliest(&self) -> i64 {
            1_000
        }

        fn systems(&self) -> Vec<SavedSystem> {
            vec![
                SavedSystem {
                    start: 0,
                    name: "Old".to_owned(),
                    approximate: true,
                },
                SavedSystem {
                    start: 10_000,
                    name: "New".to_owned(),
                    approximate: false,
                },
            ]
        }

        fn breaks(&self) -> Vec<i64> {
            Vec::new()
        }

        fn total(&self, best: &[f64], _: i64) -> f64 {
            best.iter().sum()
        }
    }

    fn played(md5: &str, score: u32, unix_time: i64, title: &str) -> ScannedReplay {
        ScannedReplay {
            file_name: format!("{md5}.osr"),
            score_page: None,
            header: ReplayHeader {
                mode: 0,
                version: 20190906,
                beatmap_md5: md5.into(),
                player_name: "Someone".into(),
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
                mods: Mods::from_bits(0),
                timestamp_ticks: unix_time * 10_000_000 + 621_355_968_000_000_000,
                lazer: None,
            },
            beatmap: Some(LocalBeatmap {
                path: PathBuf::from("Songs").join(md5),
                metadata: BeatmapMetadata {
                    title: title.to_owned(),
                    version: "Insane".to_owned(),
                    creator: "Mapper".to_owned(),
                    ..BeatmapMetadata::default()
                },
            }),
            pp: Some(1.0),
        }
    }

    #[test]
    fn a_milestone_won_back_after_a_rework_is_saved_with_its_map() {
        let replays = [
            played("a", 500_000, 5_000, "Hidamari no Uta"),
            played("b", 1_100_000, 15_000, "Congrathalations"),
        ];
        let mut catalog = ranked("a", 11, 21);
        catalog.insert(
            "b".to_owned(),
            MapInfo {
                beatmap_id: Some(12),
                beatmapset_id: Some(22),
                status: MapStatus::Ranked,
                ranked_at: Some(0),
                outdated: false,
                checked_at: None,
            },
        );
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile::default(),
            &catalog,
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        let regains: Vec<_> = saved
            .regains
            .iter()
            .map(|first| {
                (
                    first.milestone,
                    first.time,
                    first.title.as_str(),
                    first.then,
                    first.beatmapset_id,
                )
            })
            .collect();
        assert_eq!(
            regains,
            [
                (300, 15_000, "Congrathalations", 550.0, 22),
                (400, 15_000, "Congrathalations", 550.0, 22),
                (500, 15_000, "Congrathalations", 550.0, 22),
            ]
        );
    }

    #[test]
    fn star_milestones_are_saved_with_their_maps_then_and_by_todays_formula() {
        let replays = [
            played("a", 150_000, 5_000, "Hidamari no Uta"),
            played("b", 300_000, 15_000, "Congrathalations"),
        ];
        let mut catalog = ranked("a", 11, 21);
        catalog.insert(
            "b".to_owned(),
            MapInfo {
                beatmap_id: Some(12),
                beatmapset_id: Some(22),
                status: MapStatus::Ranked,
                ranked_at: Some(0),
                outdated: false,
                checked_at: None,
            },
        );
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile::default(),
            &catalog,
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        let named = |firsts: &[SavedFirst]| -> Vec<(u32, String, i64)> {
            firsts
                .iter()
                .map(|first| (first.milestone, first.title.clone(), first.time))
                .collect()
        };
        assert_eq!(
            named(&saved.stars.then.pass),
            [
                (1, "Hidamari no Uta".to_owned(), 5_000),
                (2, "Hidamari no Uta".to_owned(), 10_000),
                (3, "Hidamari no Uta".to_owned(), 10_000),
                (4, "Congrathalations".to_owned(), 15_000),
                (5, "Congrathalations".to_owned(), 15_000),
                (6, "Congrathalations".to_owned(), 15_000),
            ]
        );
        assert_eq!(named(&saved.stars.now.pass).len(), 6);
        assert!(saved.stars.then.full_combo.is_empty());
        assert_eq!(saved.stars.now.pass[0].beatmapset_id, 21);
    }

    #[test]
    fn a_no_fail_play_is_no_pass_and_easier_mods_stay_out_of_the_strict_milestones() {
        let mut easy = played("a", 150_000, 5_000, "Hidamari no Uta");
        easy.header.mods = osu_formats::Mods::from_bits(2);
        let mut no_fail = played("b", 300_000, 15_000, "Remote Control");
        no_fail.header.mods = osu_formats::Mods::from_bits(1);
        let mut catalog = ranked("a", 11, 21);
        catalog.insert(
            "b".to_owned(),
            MapInfo {
                beatmap_id: Some(12),
                beatmapset_id: Some(22),
                status: MapStatus::Ranked,
                ranked_at: Some(0),
                outdated: false,
                checked_at: None,
            },
        );
        let saved = history(
            Path::new("/osu"),
            &[easy, no_fail],
            Profile::default(),
            &catalog,
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        let titles = |firsts: &[SavedFirst]| -> Vec<(u32, String)> {
            firsts
                .iter()
                .map(|first| (first.milestone, first.title.clone()))
                .collect()
        };
        assert_eq!(
            titles(&saved.stars.then.pass),
            [
                (1, "Hidamari no Uta".to_owned()),
                (2, "Hidamari no Uta".to_owned()),
                (3, "Hidamari no Uta".to_owned()),
            ]
        );
        assert!(saved.stars.then_strict.pass.is_empty());
        assert!(saved.stars.now_strict.pass.is_empty());
    }

    #[test]
    fn a_milestone_keeps_the_mods_its_play_was_set_with() {
        let mut fast = played("a", 300_000, 5_000, "Hidamari no Uta");
        fast.header.mods = osu_formats::Mods::from_bits(8 | 64);
        let saved = history(
            Path::new("/osu"),
            &[fast],
            Profile::default(),
            &ranked("a", 11, 21),
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(saved.firsts_then[0].mods, "HDDT");
        assert_eq!(saved.firsts_now[0].mods, "HDDT");
        assert_eq!(saved.stars.then.pass[0].mods, "HDDT");
    }

    fn on_maps(maps: &[(&str, u32, MapStatus)]) -> MapCatalog {
        let mut catalog = MapCatalog::default();
        for (md5, id, status) in maps {
            let mut info = ranked(md5, *id, *id + 100).get(md5).unwrap().clone();
            info.status = *status;
            catalog.insert((*md5).to_owned(), info);
        }
        catalog
    }

    fn told(replays: &[ScannedReplay], catalog: &MapCatalog) -> SavedTimeline {
        history(
            Path::new("/osu"),
            replays,
            Profile::default(),
            catalog,
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap()
    }

    #[test]
    fn a_milestone_keeps_what_its_score_sheet_shows() {
        let mut replay = played("m", 150_000, 5_000, "Kimi no Shiranai Monogatari");
        replay.score_page = Some("osu/3456789012".to_owned());
        replay.header.count_300 = 95;
        replay.header.count_100 = 5;
        replay.beatmap.as_mut().unwrap().metadata.artist = "supercell".to_owned();
        let saved = told(&[replay], &on_maps(&[("m", 11, MapStatus::Ranked)]));
        let details = saved.firsts_then[0].details.as_deref().unwrap();
        assert_eq!(details.artist, "supercell");
        assert_eq!(details.creator, "Mapper");
        assert_eq!((details.hits.n300, details.hits.n100), (95, 5));
        assert_eq!((details.max_combo, details.score), (100, 150_000));
        assert_eq!(details.grade, Grade::S);
        assert!((details.accuracy - 96.666_666).abs() < 1e-3);
        assert_eq!(details.score_page.as_deref(), Some("osu/3456789012"));
        assert_eq!(details.without, None);
        assert!(!details.loved);
    }

    #[test]
    fn a_play_osu_replaced_or_never_kept_has_no_score_page() {
        let mut beaten = played("m", 150_000, 5_000, "Song");
        beaten.score_page = Some("osu/11".to_owned());
        let mut better = played("m", 190_000, 6_000, "Song");
        better.score_page = Some("osu/12".to_owned());
        let mut local = played("b", 250_000, 7_000, "Offline");
        local.score_page = None;
        let catalog = on_maps(&[("m", 11, MapStatus::Ranked), ("b", 12, MapStatus::Ranked)]);
        let saved = told(&[beaten, better, local], &catalog);
        let ids: Vec<Option<String>> = saved
            .firsts_then
            .iter()
            .map(|first| first.details.as_ref().unwrap().score_page.clone())
            .collect();
        assert_eq!(ids, [None, None]);
        assert!(saved.firsts_then.iter().all(|first| first.milestone <= 200));
    }

    #[test]
    fn loved_plays_are_kept_in_stars_of_their_own() {
        let replays = [
            played("a", 150_000, 5_000, "Ranked"),
            played("l", 400_000, 6_000, "Loved"),
        ];
        let catalog = on_maps(&[("a", 11, MapStatus::Ranked), ("l", 12, MapStatus::Loved)]);
        let saved = told(&replays, &catalog);
        let named = |stars: &SavedStars| -> Vec<(u32, String, bool)> {
            stars
                .pass
                .iter()
                .map(|first| {
                    (
                        first.milestone,
                        first.title.clone(),
                        first.details.as_ref().unwrap().loved,
                    )
                })
                .collect()
        };
        assert_eq!(named(&saved.stars.now).last().unwrap().1, "Ranked");
        assert!(
            saved
                .firsts_then
                .iter()
                .all(|first| first.title == "Ranked")
        );
        let with_loved = named(&saved.stars.now_loved);
        assert!(
            with_loved.contains(&(5, "Loved".to_owned(), true)),
            "{with_loved:?}"
        );
        assert!(
            with_loved.contains(&(1, "Ranked".to_owned(), false)),
            "{with_loved:?}"
        );
        assert!(!saved.stars.then_loved.is_empty());
        assert!(!saved.stars.then_loved_strict.is_empty());
        let without = told(&replays[..1], &catalog);
        assert!(without.stars.now_loved.is_empty() && without.stars.then_loved.is_empty());
    }

    fn titles(stars: &SavedStars) -> Vec<(u32, String)> {
        stars
            .pass
            .iter()
            .map(|first| (first.milestone, first.title.clone()))
            .collect()
    }

    #[test]
    fn unranked_plays_are_kept_in_stars_of_their_own() {
        let replays = [
            played("a", 150_000, 5_000, "Ranked"),
            played("g", 600_000, 4_000, "Grave"),
        ];
        let catalog = on_maps(&[
            ("a", 11, MapStatus::Ranked),
            ("g", 12, MapStatus::Graveyard),
        ]);
        let saved = told(&replays, &catalog);
        let alone = told(&replays[..1], &catalog);
        let stars = &saved.stars;
        for side in [
            &stars.then_unranked,
            &stars.now_unranked,
            &stars.then_unranked_strict,
            &stars.now_unranked_strict,
        ] {
            assert!(!side.pass.is_empty());
            for first in &side.pass {
                let details = first.details.as_ref().unwrap();
                assert_eq!((first.title.as_str(), details.unranked), ("Grave", true));
                assert!(!details.loved);
            }
        }
        assert!(stars.now_loved.is_empty());
        assert_eq!(
            super::SavedTimeline {
                stars: super::StarMilestones {
                    then_unranked: SavedStars::default(),
                    now_unranked: SavedStars::default(),
                    then_unranked_strict: SavedStars::default(),
                    now_unranked_strict: SavedStars::default(),
                    ..stars.clone()
                },
                ..saved.clone()
            },
            alone
        );
    }

    #[test]
    fn unranked_plays_that_are_first_nowhere_leave_the_choice_out() {
        let replays = [
            played("a", 600_000, 4_000, "Ranked"),
            played("g", 150_000, 5_000, "Grave"),
        ];
        let catalog = on_maps(&[
            ("a", 11, MapStatus::Ranked),
            ("g", 12, MapStatus::Graveyard),
        ]);
        let stars = told(&replays, &catalog).stars;
        for side in [
            &stars.then_unranked,
            &stars.now_unranked,
            &stars.then_unranked_strict,
            &stars.now_unranked_strict,
        ] {
            assert!(side.is_empty());
        }
    }

    #[test]
    fn joined_stars_take_the_earlier_play_and_lose_none() {
        let catalog = on_maps(&[("a", 11, MapStatus::Ranked)]);
        let saved = told(&[played("a", 150_000, 5_000, "Ranked")], &catalog);
        let sample = saved.stars.now.pass[0].clone();
        let first = |milestone: u32, time: i64, title: &str| super::SavedFirst {
            milestone,
            time,
            title: title.to_owned(),
            ..sample.clone()
        };
        let side = |pass: Vec<super::SavedFirst>| SavedStars {
            full_combo: pass.clone(),
            perfect: pass.clone(),
            pass,
        };
        let ranked = side(vec![
            first(6, 100, "R6"),
            first(7, 300, "R7"),
            first(8, 400, "R8"),
            first(9, 900, "R9"),
        ]);
        let grave = side(vec![
            first(6, 50, "G6"),
            first(7, 300, "G7"),
            first(8, 500, "G8"),
            first(30, 600, "G30"),
        ]);
        let expected = [(6, "G6"), (7, "R7"), (8, "R8"), (9, "R9"), (30, "G30")]
            .map(|(milestone, title)| (milestone, title.to_owned()));
        let both = ranked.joined(&grave);
        assert_eq!(titles(&both), expected);
        assert_eq!((&both.full_combo, &both.perfect), (&both.pass, &both.pass));
        assert_eq!(ranked.joined(&SavedStars::default()), ranked);
        let jump = side(vec![first(6, 400, "R6")]);
        let late = side(vec![first(1, 500, "G1"), first(5, 400, "G5")]);
        assert_eq!(jump.joined(&late), jump);
        let soon = side(vec![first(1, 300, "G1")]);
        assert_eq!(
            titles(&jump.joined(&soon)),
            [(1, "G1".to_owned()), (6, "R6".to_owned())]
        );
    }

    #[test]
    fn plays_on_unranked_maps_alone_make_no_history() {
        let replays = [played("g", 600_000, 6_000, "Grave")];
        let built = history(
            Path::new("/osu"),
            &replays,
            Profile::default(),
            &on_maps(&[("g", 12, MapStatus::Graveyard)]),
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        );
        assert_eq!(built, None);
    }

    #[test]
    fn plays_on_loved_maps_alone_make_no_history() {
        let replays = [played("l", 600_000, 6_000, "Loved")];
        let built = history(
            Path::new("/osu"),
            &replays,
            Profile::default(),
            &on_maps(&[("l", 12, MapStatus::Loved)]),
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        );
        assert_eq!(built, None);
    }

    #[test]
    fn a_loved_play_that_reaches_no_new_star_leaves_the_choice_out() {
        let replays = [
            played("a", 600_000, 5_000, "Ranked"),
            played("l", 150_000, 6_000, "Loved"),
        ];
        let catalog = on_maps(&[("a", 11, MapStatus::Ranked), ("l", 12, MapStatus::Loved)]);
        let saved = told(&replays, &catalog);
        assert!(saved.stars.then_loved.is_empty() && saved.stars.now_loved_strict.is_empty());
    }

    #[test]
    fn an_overweighted_first_names_the_first_without_such_maps() {
        let replays = [
            played("o", 527_000, 5_000, "Hidamari no Uta"),
            played("b", 512_000, 5_060, "Another Song"),
        ];
        let catalog = on_maps(&[
            ("o", 1_945_175, MapStatus::Ranked),
            ("b", 12, MapStatus::Ranked),
        ]);
        let saved = told(&replays, &catalog);
        let first = saved
            .firsts_then
            .iter()
            .find(|first| first.milestone == 500)
            .unwrap();
        assert!(first.overweighted);
        let without = first.details.as_ref().unwrap().without.as_ref().unwrap();
        assert_eq!(
            (without.title.as_str(), without.time),
            ("Another Song", 5_060)
        );
        assert_eq!(without.then, 512.0);
        assert_eq!(without.milestone, 500);
        let sheet = without.details.as_ref().unwrap();
        assert_eq!(sheet.score, 512_000);
        assert_eq!(sheet.without, None);
        let alone = told(&replays[..1], &catalog);
        let first = alone.firsts_then.last().unwrap();
        assert!(first.overweighted);
        assert_eq!(first.details.as_ref().unwrap().without, None);
    }

    #[test]
    fn plays_dated_before_osu_or_days_ahead_stay_out_of_the_history() {
        let replays = [
            played("m", 150_000, 5_000, "Kimi no Shiranai Monogatari"),
            played("r", 300_000, 500, "Clock Reset"),
            played("f", 300_000, 20_000 + 3 * 86_400, "Clock Ahead"),
        ];
        let mut catalog = ranked("m", 11, 22);
        for (md5, beatmap_id) in [("r", 12), ("f", 13)] {
            catalog.insert(
                md5.to_owned(),
                MapInfo {
                    beatmap_id: Some(beatmap_id),
                    beatmapset_id: Some(beatmap_id + 10),
                    status: MapStatus::Ranked,
                    ranked_at: Some(0),
                    outdated: false,
                    checked_at: None,
                },
            );
        }
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile::default(),
            &catalog,
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(saved.first_play, Some(5_000));
        assert!(
            saved
                .firsts_then
                .iter()
                .chain(&saved.firsts_now)
                .all(|first| first.title == "Kimi no Shiranai Monogatari")
        );
        assert!(
            saved
                .points
                .iter()
                .all(|point| point.time <= 20_000 + 86_400)
        );
    }

    fn ranked(md5: &str, beatmap_id: u32, beatmapset_id: u32) -> MapCatalog {
        let mut catalog = MapCatalog::default();
        catalog.insert(
            md5.to_owned(),
            MapInfo {
                beatmap_id: Some(beatmap_id),
                beatmapset_id: Some(beatmapset_id),
                status: MapStatus::Ranked,
                ranked_at: Some(0),
                outdated: false,
                checked_at: None,
            },
        );
        catalog
    }

    #[test]
    fn a_scan_becomes_a_history_that_names_its_maps() {
        let replays = [played("m", 150_000, 5_000, "Kimi no Shiranai Monogatari")];
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile::default(),
            &ranked("m", 11, 22),
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(saved.made_at, 20_000);
        assert_eq!(saved.first_play, Some(5_000));
        assert_eq!(saved.systems, TwoEras.systems());
        assert_eq!(saved.firsts_then.len(), 1);
        let first = &saved.firsts_then[0];
        assert_eq!((first.milestone, first.time), (100, 5_000));
        assert_eq!((first.then, first.now), (150.0, 75.0));
        assert_eq!(first.title, "Kimi no Shiranai Monogatari");
        assert_eq!(first.version, "Insane");
        assert_eq!((first.beatmap_id, first.beatmapset_id), (11, 22));
        assert!(!first.deleted && !first.overweighted);
        assert!(saved.firsts_now.is_empty());
        assert_eq!(saved.formulas, [150.0, 75.0]);
        assert_eq!(saved.reworks.len(), 1);
    }

    #[test]
    fn a_milestone_names_the_earlier_play_made_before_its_map_was_ranked() {
        let replays = [
            played("q", 180_000, 4_000, "Qualified Song"),
            played("m", 150_000, 5_000, "Kimi no Shiranai Monogatari"),
        ];
        let mut catalog = ranked("m", 11, 22);
        catalog.insert(
            "q".to_owned(),
            MapInfo {
                beatmap_id: Some(33),
                beatmapset_id: Some(44),
                status: MapStatus::Ranked,
                ranked_at: Some(4_500),
                outdated: false,
                checked_at: None,
            },
        );
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile::default(),
            &catalog,
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(saved.first_play, Some(5_000));
        assert_eq!(saved.formulas, [150.0, 75.0]);
        assert_eq!(saved.firsts_then.len(), 1);
        let first = &saved.firsts_then[0];
        assert_eq!((first.milestone, first.time), (100, 5_000));
        assert_eq!(first.title, "Kimi no Shiranai Monogatari");
        assert_eq!(
            first.earlier,
            Some(SavedEarlier {
                time: 4_000,
                pp: 180.0,
                title: "Qualified Song".to_owned(),
                version: "Insane".to_owned(),
            })
        );
        assert!(
            history(
                Path::new("/osu"),
                &replays[..1],
                Profile::default(),
                &catalog,
                &TwoEras,
                20_000,
                &mut RatedPlays::default(),
                &mut |_, _| {},
            )
            .is_none()
        );
    }

    fn profile_row(md5: &str, score: u64, unix_time: i64, mods: &str) -> OnlineRow {
        OnlineRow {
            place: 1,
            pp: score as f64 / 1_000.0,
            weight: 1.0,
            weighted: score as f64 / 1_000.0,
            beatmap_id: 99,
            beatmapset_id: Some(98),
            artist: "Artist".to_owned(),
            title: "Profile Song".to_owned(),
            version: "Extra".to_owned(),
            creator: "Mapper".to_owned(),
            mods: mods.to_owned(),
            accuracy: 99.0,
            grade: Grade::S,
            hits: Hits {
                n300: 100,
                n100: 0,
                n50: 0,
                misses: 0,
            },
            score,
            max_combo: 120,
            beatmap_md5: Some(md5.to_owned()),
            score_page: Some("77".to_owned()),
            unix_time,
            played: String::new(),
            lazer: false,
        }
    }

    fn song(md5: &str, title: &str) -> (String, LocalBeatmap) {
        (
            md5.to_owned(),
            LocalBeatmap {
                path: PathBuf::from("Songs").join(md5),
                metadata: BeatmapMetadata {
                    title: title.to_owned(),
                    version: "Extra".to_owned(),
                    ..BeatmapMetadata::default()
                },
            },
        )
    }

    const JULY_2020: i64 = 1_593_561_600;
    const NOW: i64 = 1_700_000_000;
    const POSSIBLE: std::ops::RangeInclusive<i64> = 1_167_609_600..=NOW + 86_400;

    fn year_of_plays(each: u32) -> Vec<MonthPlays> {
        [0, 2_678_400, 5_356_800, 7_948_800, 10_627_200, 13_219_200]
            .into_iter()
            .map(|after| MonthPlays {
                time: JULY_2020 + after,
                count: each,
            })
            .collect()
    }

    fn replays_in(months: &[usize], counts: &[MonthPlays]) -> Vec<ScannedReplay> {
        months
            .iter()
            .map(|month| played("m", 150_000, counts[*month].time + 86_400, "Song"))
            .collect()
    }

    #[test]
    fn a_folder_without_replays_of_the_player_covers_nothing() {
        let counts = year_of_plays(100);
        assert_eq!(
            coverage(&[], &counts, &POSSIBLE),
            Coverage {
                kind: CoverageKind::None,
                first: None,
                missing: 1.0,
                late: false,
            }
        );
    }

    #[test]
    fn replays_that_start_late_cover_a_part_and_tell_when_they_start() {
        let counts = year_of_plays(100);
        let found = coverage(&replays_in(&[3, 4, 5], &counts), &counts, &POSSIBLE);
        assert_eq!(found.kind, CoverageKind::Partial);
        assert_eq!(found.first, Some(counts[3].time + 86_400));
        assert_eq!(found.missing, 0.5);
        assert!(found.late);
    }

    #[test]
    fn a_hole_in_the_middle_is_a_part_that_does_not_start_late() {
        let counts = year_of_plays(100);
        let found = coverage(&replays_in(&[0, 1, 4, 5], &counts), &counts, &POSSIBLE);
        assert_eq!(found.kind, CoverageKind::Partial);
        assert!((found.missing - 1.0 / 3.0).abs() < 1e-9);
        assert!(!found.late);
    }

    #[test]
    fn a_few_replays_saved_from_another_player_cover_nothing() {
        let counts = year_of_plays(9_000);
        let replays = replays_in(&[3, 5], &counts);
        let found = coverage(&replays, &counts, &POSSIBLE);
        assert_eq!(found.kind, CoverageKind::None);
        assert_eq!(found.first, Some(counts[3].time + 86_400));
        let rows = [profile_row("m", 1_212_000, counts[0].time, "HDDT")];
        let songs: HashMap<String, LocalBeatmap> = [song("m", "Euphorium")].into();
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile {
                rows: &rows,
                songs: &songs,
                playcounts: &counts,
            },
            &ranked("m", 11, 21),
            &TwoEras,
            NOW,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        );
        assert_eq!(saved, None);
    }

    #[test]
    fn one_covered_month_among_thousands_of_missing_plays_is_too_few() {
        let mut counts = year_of_plays(2_000);
        counts[5].count = 20;
        let found = coverage(&replays_in(&[5], &counts), &counts, &POSSIBLE);
        assert_eq!(found.kind, CoverageKind::None);
        assert_eq!(found.first, Some(counts[5].time + 86_400));
        counts[5].count = 190;
        let enough: Vec<ScannedReplay> = replays_in(&[5; 8], &counts);
        counts.truncate(6);
        counts[0].count = 1_000;
        counts[1].count = 0;
        counts[2].count = 0;
        counts[3].count = 0;
        counts[4].count = 0;
        assert_eq!(
            coverage(&enough, &counts, &POSSIBLE).kind,
            CoverageKind::Partial
        );
    }

    #[test]
    fn a_month_with_one_replay_for_thousands_of_plays_is_not_covered() {
        let mut counts = year_of_plays(100);
        counts[0].count = 2_000;
        let found = coverage(&replays_in(&[0, 2, 3, 4, 5], &counts), &counts, &POSSIBLE);
        assert_eq!(found.kind, CoverageKind::Partial);
        assert_eq!(found.first, Some(counts[2].time + 86_400));
        assert!(found.late);
    }

    #[test]
    fn a_few_months_with_hardly_any_plays_leave_the_coverage_full() {
        let mut counts = year_of_plays(200);
        counts[2].count = 10;
        counts[4].count = 1;
        let found = coverage(&replays_in(&[0, 1, 3, 5], &counts), &counts, &POSSIBLE);
        assert_eq!(found.kind, CoverageKind::Full);
        assert!(found.missing > 0.0 && found.missing < 0.05);
    }

    #[test]
    fn plays_after_the_last_replay_are_not_missed() {
        let counts = year_of_plays(100);
        let found = coverage(&replays_in(&[0, 1, 2], &counts), &counts, &POSSIBLE);
        assert_eq!((found.kind, found.missing), (CoverageKind::Full, 0.0));
    }

    #[test]
    fn replays_with_impossible_dates_say_nothing_about_the_coverage() {
        let counts = year_of_plays(100);
        let mut replays = replays_in(&[0, 1, 2], &counts);
        replays.push(played("m", 150_000, NOW + 900_000_000, "Song"));
        replays.push(played("m", 150_000, 1_000_000_000, "Song"));
        let found = coverage(&replays, &counts, &POSSIBLE);
        assert_eq!((found.kind, found.missing), (CoverageKind::Full, 0.0));
        assert_eq!(found.first, Some(counts[0].time + 86_400));
        let none = coverage(&replays[3..], &counts, &POSSIBLE);
        assert_eq!(none.kind, CoverageKind::None);
    }

    #[test]
    fn replays_of_a_player_whose_play_counts_are_hidden_count_as_all_of_them() {
        let counts = year_of_plays(100);
        let found = coverage(&replays_in(&[4], &counts), &[], &POSSIBLE);
        assert_eq!((found.kind, found.missing), (CoverageKind::Full, 0.0));
    }

    #[test]
    fn a_part_of_the_replays_dates_nothing_to_the_moment_they_start() {
        let counts = year_of_plays(100);
        let mut replays = replays_in(&[3, 4, 5], &counts);
        replays[1].header.score = 2_100_000;
        replays[1].header.beatmap_md5 = "b".into();
        replays[2].header.score = 3_400_000;
        replays[2].header.beatmap_md5 = "c".into();
        let rows = [profile_row("p", 4_300_000, counts[0].time, "HDDT")];
        let songs: HashMap<String, LocalBeatmap> = [song("p", "Euphorium")].into();
        let mut catalog = ranked("m", 11, 21);
        for (md5, id) in [("b", 12), ("c", 13), ("p", 14)] {
            catalog.insert(
                md5.to_owned(),
                ranked(md5, id, id).get(md5).unwrap().clone(),
            );
        }
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile {
                rows: &rows,
                songs: &songs,
                playcounts: &counts,
            },
            &catalog,
            &TwoEras,
            NOW,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        let start = counts[3].time + 86_400;
        assert!(saved.partial);
        assert_eq!(saved.points[0].time, start);
        assert!(!saved.totals_then.is_empty());
        for mark in saved.totals_then.iter().chain(&saved.totals_now) {
            assert!(
                mark.time > start,
                "{} is dated to the start",
                mark.milestone
            );
        }
    }

    const MONTH: i64 = 31 * 86_400;
    const MARCH_1970: i64 = 59 * 86_400;

    fn lazer_played(md5: &str, score: u32, unix_time: i64) -> ScannedReplay {
        let mut replay = played(md5, score, unix_time, "Lazer Song");
        replay.header.version = 30_000_016;
        replay
    }

    fn switching_player() -> Vec<ScannedReplay> {
        vec![
            played("a", 150_000, 5_000, "Stable Song"),
            played("b", 120_000, 6_000, "Stable Song"),
            played("c", 130_000, MONTH + 5_000, "Stable Song"),
            played("d", 110_000, MONTH + 6_000, "Stable Song"),
            lazer_played("e", 140_000, MONTH + 7_000),
            played("f", 100_000, 2 * MONTH + 5_000, "Stable Song"),
            lazer_played("g", 260_000, 2 * MONTH + 6_000),
            lazer_played("h", 120_000, 2 * MONTH + 7_000),
            lazer_played("i", 330_000, 3 * MONTH + 5_000),
        ]
    }

    fn told_at_the_end(replays: &[ScannedReplay]) -> SavedTimeline {
        let maps: Vec<(&str, u32, MapStatus)> = replays
            .iter()
            .zip(1..)
            .map(|(replay, id)| (replay.header.beatmap_md5.as_str(), id, MapStatus::Ranked))
            .collect();
        history(
            Path::new("/osu"),
            replays,
            Profile::default(),
            &on_maps(&maps),
            &TwoEras,
            4 * MONTH,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap()
    }

    #[test]
    fn lazer_plays_are_marked_and_tell_when_lazer_began_and_took_over() {
        let replays = switching_player();
        let saved = told_at_the_end(&replays);
        assert_eq!(saved.first_lazer, Some(MONTH + 7_000));
        assert_eq!(saved.lazer_since, Some(MARCH_1970));
        let now: Vec<(u32, bool, &str)> = saved
            .firsts_now
            .iter()
            .map(|first| (first.milestone, first.lazer, first.title.as_str()))
            .collect();
        assert!(now.contains(&(100, true, "Lazer Song")), "{now:?}");
        assert!(saved.firsts_then.iter().all(|first| !first.lazer));
        assert!(
            saved
                .firsts_now
                .iter()
                .chain(&saved.firsts_then)
                .all(|first| first.lazer == (first.title == "Lazer Song"))
        );
    }

    #[test]
    fn a_stable_history_has_no_lazer_marks_or_dates() {
        let replays: Vec<ScannedReplay> = switching_player()
            .into_iter()
            .filter(|replay| !replay.header.is_lazer())
            .collect();
        let saved = told_at_the_end(&replays);
        assert_eq!((saved.first_lazer, saved.lazer_since), (None, None));
        assert!(
            saved
                .firsts_then
                .iter()
                .chain(&saved.firsts_now)
                .all(|first| !first.lazer)
        );
        let sent = serde_json::to_value(&saved).unwrap();
        assert!(sent.get("first_lazer").is_none() && sent.get("lazer_since").is_none());
    }

    #[test]
    fn lazer_plays_that_never_outnumber_stable_ones_set_no_switch() {
        let replays = vec![
            played("a", 150_000, 5_000, "Stable Song"),
            played("b", 120_000, MONTH + 5_000, "Stable Song"),
            played("c", 125_000, MONTH + 6_000, "Stable Song"),
            lazer_played("d", 130_000, MONTH + 7_000),
            played("e", 110_000, 2 * MONTH + 5_000, "Stable Song"),
        ];
        let saved = told_at_the_end(&replays);
        assert_eq!(saved.first_lazer, Some(MONTH + 7_000));
        assert_eq!(saved.lazer_since, None);
    }

    #[test]
    fn a_month_of_trying_lazer_long_before_the_move_is_not_the_switch() {
        let mut replays = vec![
            lazer_played("t", 140_000, 5_000),
            lazer_played("u", 150_000, 6_000),
        ];
        for month in 1..4 {
            for play in 0..3 {
                replays.push(played(
                    &format!("s{month}{play}"),
                    120_000,
                    month * MONTH + 5_000 + i64::from(play),
                    "Stable Song",
                ));
            }
        }
        for play in 0..20 {
            replays.push(lazer_played(
                &format!("l{play}"),
                130_000,
                4 * MONTH + 5_000 + play,
            ));
        }
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile::default(),
            &on_maps(
                &replays
                    .iter()
                    .zip(1..)
                    .map(|(replay, id)| (replay.header.beatmap_md5.as_str(), id, MapStatus::Ranked))
                    .collect::<Vec<_>>(),
            ),
            &TwoEras,
            5 * MONTH,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(saved.first_lazer, Some(5_000));
        let may = 120 * 86_400;
        assert_eq!(saved.lazer_since, Some(may));
    }

    #[test]
    fn a_lazer_only_player_has_no_switch() {
        let replays: Vec<ScannedReplay> = (0..6)
            .map(|play| {
                lazer_played(
                    &format!("l{play}"),
                    130_000 + play as u32 * 1_000,
                    MONTH * play + 5_000,
                )
            })
            .collect();
        let saved = told_at_the_end(&replays);
        assert_eq!(saved.first_lazer, Some(5_000));
        assert_eq!(saved.lazer_since, None);
    }

    #[test]
    fn a_lazer_score_from_the_profile_is_marked_and_dates_the_first_lazer_play() {
        let replays = [played("m", 150_000, 5_000, "Kimi no Shiranai Monogatari")];
        let songs: HashMap<String, LocalBeatmap> = [
            song("m", "Kimi no Shiranai Monogatari"),
            song("p", "Profile Song"),
        ]
        .into();
        let mut row = profile_row("p", 260_000, 6_000, "HD");
        row.lazer = true;
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile {
                rows: &[row],
                songs: &songs,
                playcounts: &[],
            },
            &ranked("m", 11, 22),
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(saved.first_lazer, Some(6_000));
        assert_eq!(saved.lazer_since, None);
        let profile: Vec<(bool, bool)> = saved
            .firsts_now
            .iter()
            .filter(|first| first.title == "Profile Song")
            .map(|first| (first.from_profile, first.lazer))
            .collect();
        assert_eq!(profile, [(true, true)]);
        assert!(
            saved
                .firsts_then
                .iter()
                .all(|first| first.title != "Profile Song"),
            "a lazer score from before lazer gave pp is not a first of its time"
        );
    }

    #[test]
    fn a_profile_alone_makes_no_history() {
        let songs: HashMap<String, LocalBeatmap> = [song("m", "Euphorium")].into();
        let rows = [profile_row("m", 1_212_000, 5_000, "HDDT")];
        let saved = history(
            Path::new("/osu"),
            &[],
            Profile {
                rows: &rows,
                songs: &songs,
                playcounts: &[],
            },
            &ranked("m", 11, 21),
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        );
        assert_eq!(saved, None);
    }

    #[test]
    fn plays_from_the_profile_fill_the_history_when_their_replay_is_gone() {
        let replays = [played("m", 150_000, 5_000, "Kimi no Shiranai Monogatari")];
        let songs: HashMap<String, LocalBeatmap> = [
            song("m", "Kimi no Shiranai Monogatari"),
            song("p", "Profile Song"),
            song("l", "Lazer Song"),
        ]
        .into();
        let rows = [
            profile_row("p", 260_000, 6_000, "HDCL"),
            profile_row("m", 150_000, 5_000, ""),
            profile_row("q", 400_000, 7_000, ""),
            profile_row("l", 500_000, 8_000, "HDDA"),
            profile_row("l", 600_000, 0, ""),
        ];
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile {
                rows: &rows,
                songs: &songs,
                playcounts: &[],
            },
            &ranked("m", 11, 22),
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        let marks: Vec<(u32, bool, &str)> = saved
            .firsts_then
            .iter()
            .map(|first| (first.milestone, first.from_profile, first.title.as_str()))
            .collect();
        assert_eq!(
            marks,
            [
                (100, false, "Kimi no Shiranai Monogatari"),
                (200, true, "Profile Song")
            ]
        );
        assert_eq!(saved.formulas, [410.0, 205.0]);
        assert_eq!(saved.first_play, Some(5_000));
    }

    #[test]
    fn the_history_keeps_the_players_plays_a_month() {
        let replays = [played("m", 150_000, 5_000, "Kimi no Shiranai Monogatari")];
        let months = [
            MonthPlays {
                time: 1_467_331_200,
                count: 12,
            },
            MonthPlays {
                time: 1_470_009_600,
                count: 340,
            },
        ];
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile {
                playcounts: &months,
                ..Profile::default()
            },
            &ranked("m", 11, 22),
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(saved.playcounts, months);
    }

    #[test]
    fn a_rework_names_the_maps_of_the_plays_it_moved() {
        let replays = [played("m", 150_000, 5_000, "Kimi no Shiranai Monogatari")];
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile::default(),
            &ranked("m", 11, 22),
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        let moved: Vec<(&str, &str, &str, f64, f64)> = saved.reworks[0]
            .moved
            .iter()
            .map(|change| {
                (
                    change.title.as_str(),
                    change.version.as_str(),
                    change.creator.as_str(),
                    change.before,
                    change.after,
                )
            })
            .collect();
        assert_eq!(
            moved,
            [(
                "Kimi no Shiranai Monogatari",
                "Insane",
                "Mapper",
                150.0,
                75.0
            )]
        );
    }

    #[test]
    fn a_history_keeps_plays_on_overweighted_maps_and_marks_them() {
        let replays = [
            played("m", 150_000, 5_000, "Kimi no Shiranai Monogatari"),
            played("h", 300_000, 6_000, "Hidamari no Uta"),
        ];
        let mut catalog = ranked("m", 11, 22);
        catalog.insert(
            "h".to_owned(),
            MapInfo {
                beatmap_id: Some(1_945_175),
                beatmapset_id: Some(9),
                status: MapStatus::Ranked,
                ranked_at: Some(0),
                outdated: false,
                checked_at: None,
            },
        );
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile::default(),
            &catalog,
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        let marked: Vec<(u32, bool)> = saved
            .firsts_then
            .iter()
            .map(|first| (first.milestone, first.overweighted))
            .collect();
        assert_eq!(marked, [(100, false), (200, true), (300, true)]);
        let stored = serde_json::to_value(&saved).unwrap();
        assert!(stored.get("fair").is_none(), "{}", stored["fair"]);
    }

    #[test]
    fn mods_from_the_profile_drop_classic_and_refuse_lazer_only_mods() {
        assert_eq!(stable_mods("HDDTCL"), Some(Mods::from_bits(8 | 64)));
        assert_eq!(stable_mods("CL"), Some(Mods::from_bits(0)));
        assert_eq!(stable_mods("HDDA"), None);
        assert_eq!(stable_mods("HDC"), None);
    }

    #[test]
    fn a_first_on_a_listed_map_is_marked_while_the_map_was_broken() {
        let replays = [played("h", 300_000, 1_593_302_400, "Hidamari no Uta")];
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile::default(),
            &ranked("h", 1_945_175, 931_596),
            &TwoEras,
            1_795_000_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        )
        .unwrap();
        assert!(saved.firsts_then[0].overweighted);
        assert!(!saved.firsts_now[0].overweighted);
    }

    #[test]
    fn firsts_saved_with_the_old_mark_still_read_as_overweighted() {
        let old = r#"{"milestone":500,"time":1593302400,"then":510.0,"now":300.0,"deleted":false,"abused":true,"title":"Hidamari no Uta","version":"Expert","beatmap_id":1945175,"beatmapset_id":931596}"#;
        let first: SavedFirst = serde_json::from_str(old).unwrap();
        assert!(first.overweighted);
        assert_eq!(first.earlier, None);
        let saved = serde_json::to_value(&first).unwrap();
        assert_eq!(saved["overweighted"], true);
        assert!(saved.get("abused").is_none());
        assert!(saved.get("earlier").is_none());
    }

    #[test]
    fn a_scan_without_rated_plays_has_no_history() {
        let replays = [played("m", 150_000, 5_000, "Song")];
        let saved = history(
            Path::new("/osu"),
            &replays,
            Profile::default(),
            &MapCatalog::default(),
            &TwoEras,
            20_000,
            &mut RatedPlays::default(),
            &mut |_, _| {},
        );
        assert_eq!(saved, None);
    }

    #[test]
    fn a_scan_keeps_its_timeline() {
        let mut scan: SavedScan = serde_json::from_str(OLD_SCAN).unwrap();
        scan.timeline = Some(sample());
        let text = serde_json::to_string(&scan).unwrap();
        let back: SavedScan = serde_json::from_str(&text).unwrap();
        assert_eq!(back.timeline, Some(sample()));
    }

    #[test]
    fn an_old_scan_without_a_timeline_still_loads() {
        let scan: SavedScan = serde_json::from_str(OLD_SCAN).unwrap();
        assert_eq!(scan.timeline, None);
    }

    const OLD_SCAN: &str = r#"{"version":1,"made_at":1795478400,"player_id":7,"player_name":"Someone","include_all":false,"check_missing":false,"lost":[],"lost_total":0,"lost_ranked":0,"potential":null}"#;
}
