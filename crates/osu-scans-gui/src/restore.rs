use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use osu_api::{ApiError, RestoreCapacity};
use osu_scans_app::restore::{Archive, Progress, RestoreSource, Review, SearchIssue, SearchState};
use osu_scans_app::rows::thousands;
use osu_scans_app::session::Session;
use osu_scans_app::setup;
use osu_scans_app::shared::{RESTORE_INTERVAL, SharedRestore};
use osu_scans_core::grade::Grade;
use osu_scans_core::maps::MapStatus;
use slint::{Model, ModelNotify, ModelTracker};

use crate::{ScoreInfo, ScoreRow, table, view};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    View,
    Check { refresh: bool },
    Restore { refresh: bool },
}

pub enum Update {
    Waiting(u64),
    Reviewing(String, f32),
    Working(String, f32),
}

pub struct Task {
    pub login: Session,
    pub stable: Option<PathBuf>,
    pub lazer: Option<PathBuf>,
    pub stop: Arc<AtomicBool>,
    pub action: Action,
}

pub struct ResultView {
    pub stage: Progress,
    pub rows: Vec<SavedScore>,
    pub review: Review,
    pub status: String,
    pub estimate: String,
    pub complete: bool,
    pub run_scan: bool,
    pub retry: bool,
    pub maps_only: bool,
    pub diagnostic: Option<String>,
    pub snapshot: Option<i64>,
}

pub fn saved(owner: u32) -> bool {
    setup::data_root().is_some_and(|root| Archive::saved(&root, owner))
}

fn duration(seconds: f64) -> String {
    if seconds < 60.0 {
        return format!("{} s", seconds.ceil().max(1.0) as u64);
    }
    let minutes = (seconds / 60.0).ceil() as u64;
    match (minutes / 60, minutes % 60) {
        (0, 0 | 1) => "1 min".to_owned(),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

pub fn first_estimate(entries: u32, maps_only: bool) -> String {
    let calls = entries / 100 + 1 + if maps_only { 0 } else { entries };
    let seconds = (f64::from(calls) * RESTORE_INTERVAL.as_secs_f64()).ceil();
    let time = if (60.0..600.0).contains(&seconds) && !(seconds as u64).is_multiple_of(60) {
        format!("{} min {} s", seconds as u64 / 60, seconds as u64 % 60)
    } else {
        duration(seconds)
    };
    format!("~{time}")
}

pub fn long_search(entries: u32) -> bool {
    f64::from(entries) * RESTORE_INTERVAL.as_secs_f64() >= 600.0
}

fn seconds_per_map(capacity: RestoreCapacity) -> f64 {
    let shared = 60.0 * f64::from(capacity.players.max(1)) / f64::from(capacity.per_minute.max(1));
    shared.max(RESTORE_INTERVAL.as_secs_f64())
}

fn estimate(left: usize, capacity: RestoreCapacity) -> String {
    let time = duration(left as f64 * seconds_per_map(capacity));
    let maps = if left == 1 {
        "1 map".into()
    } else {
        format!("{} maps", thousands(left as f64))
    };
    let mut text = format!("{maps} to check · About {time} of active time");
    if left > capacity.remaining_today as usize {
        text.push_str("\nThe daily limit may pause this search. Continue after 00:00 UTC.");
    }
    text
}

fn progress(stage: Progress) -> String {
    match stage {
        Progress::Maps(count) => {
            format!(
                "{} entries checked · Finding maps you played",
                thousands(count as f64)
            )
        }
        Progress::Scores { done, total, found } => format!(
            "{} of {} {} checked · {} {} saved",
            thousands(done as f64),
            thousands(total as f64),
            if total == 1 { "map" } else { "maps" },
            thousands(found as f64),
            if found == 1 { "score" } else { "scores" },
        ),
    }
}

struct Pace {
    start: Instant,
    initial: usize,
    seconds: f64,
}

impl Pace {
    fn update(&self, stage: Progress, elapsed: Duration) -> Update {
        let Progress::Scores { done, total, .. } = stage else {
            return Update::Working(progress(stage), -1.0);
        };
        let completed = done.saturating_sub(self.initial);
        let mut line = progress(stage);
        if done < total {
            let average = if elapsed.as_secs() >= 60 && completed > 1 {
                (elapsed.as_secs_f64() / completed as f64).max(RESTORE_INTERVAL.as_secs_f64())
            } else {
                self.seconds
            };
            line.push_str(&format!(
                " · {} left",
                duration((total - done) as f64 * average)
            ));
        }
        Update::Working(line, done as f32 / total.max(1) as f32)
    }
}

fn search(
    archive: &mut Archive,
    source: &mut impl RestoreSource,
    action: Action,
    notice: impl Fn(Update),
) -> Result<String> {
    let refresh = match action {
        Action::View => return Ok(String::new()),
        Action::Check { refresh } | Action::Restore { refresh } => refresh,
    };
    let capacity = archive.prepare(source, refresh, |stage| {
        if matches!(stage, Progress::Maps(_)) {
            notice(Update::Working(progress(stage), -1.0));
        }
    })?;
    let (Some(budget), Progress::Scores { done, total, .. }) = (capacity, archive.progress())
    else {
        return Ok(String::new());
    };
    let plan = estimate(total - done, budget);
    if matches!(action, Action::Check { .. }) {
        return Ok(plan);
    }
    if budget.remaining_today == 0 {
        return Err(ApiError::BusyToday.into());
    }
    let pace = Pace {
        start: Instant::now(),
        initial: done,
        seconds: seconds_per_map(budget),
    };
    let limited = total - done > budget.remaining_today as usize;
    archive.recover(source, |stage| {
        let mut update = pace.update(stage, pace.start.elapsed());
        if limited && let Update::Working(line, _) = &mut update {
            line.push_str(" · May pause until 00:00 UTC");
        }
        notice(update);
    })?;
    Ok(String::new())
}

fn review_progress(stage: &str, done: usize, total: usize) -> f32 {
    let fraction = if total == 0 {
        0.0
    } else {
        (done as f32 / total as f32).min(1.0)
    };
    match stage {
        "Reading maps" => fraction * 0.25,
        "Reading replays" => 0.25 + fraction * 0.25,
        "Matching saved scores" => 0.5,
        "Calculating pp" => 0.5 + fraction * 0.25,
        "Rebuilding milestones" => 0.75 + fraction * 0.25,
        _ => 0.0,
    }
}

pub fn review_bar(current: f32, step: f32, local: bool, paused: bool) -> f32 {
    if paused {
        return current;
    }
    current.max(if local { step } else { 0.85 + 0.15 * step })
}

impl Task {
    pub fn saved_view(&self) -> Result<Option<ResultView>> {
        let root = setup::data_root().context("Cannot find the data folder")?;
        self.saved_at(&root)
    }

    fn saved_at(&self, root: &std::path::Path) -> Result<Option<ResultView>> {
        let Some(view) = osu_scans_app::restore::Snapshot::load(
            root,
            &self.login,
            self.stable.as_deref(),
            self.lazer.as_deref(),
        )?
        else {
            return Ok(None);
        };
        let rows = display_rows(view.scores(), &view.review);
        let stage = view.stage;
        let retry = view
            .search
            .issue
            .is_some_and(|reason| reason != SearchIssue::MapsOnly);
        let complete = !retry && matches!(stage, Progress::Scores {done,total,..} if done == total);
        Ok(Some(ResultView {
            stage,
            rows,
            review: view.review,
            status: if retry {
                "The last search was interrupted. You can retry it.".into()
            } else {
                progress(stage)
            },
            estimate: view.estimate,
            complete,
            run_scan: false,
            retry,
            maps_only: view.search.maps_only || view.search.issue == Some(SearchIssue::MapsOnly),
            diagnostic: None,
            snapshot: Some(view.time),
        }))
    }

    pub fn run(self, notice: impl Fn(Update) + Clone + Send + 'static) -> Result<ResultView> {
        let root = setup::data_root().context("Cannot find the data folder")?;
        self.run_at(&root, notice)
    }

    fn run_at(
        self,
        root: &std::path::Path,
        notice: impl Fn(Update) + Clone + Send + 'static,
    ) -> Result<ResultView> {
        let owner = self.login.osu_id;
        let mut archive = Archive::open(root, owner)?;
        let mut message = String::new();
        let mut estimate = String::new();
        let mut search_finished = false;
        let mut diagnostic = None;
        let SearchState {
            mut maps_only,
            mut issue,
        } = archive.last_search()?;
        if self.action != Action::View {
            issue = None;
            maps_only = matches!(self.action, Action::Check { .. });
            archive.remember_search(&SearchState { maps_only, issue })?;
            let wait = notice.clone();
            let mut source = SharedRestore::new(&self.login, self.stop.clone(), move |left| {
                wait(Update::Waiting(left))
            });
            match search(&mut archive, &mut source, self.action, notice.clone()) {
                Ok(plan) if !self.stop.load(Ordering::Relaxed) => {
                    search_finished = true;
                    maps_only = false;
                    if !plan.is_empty() {
                        estimate = plan;
                        issue = Some(SearchIssue::MapsOnly);
                    }
                }
                Ok(_) => message = "Paused. ".into(),
                Err(error) => {
                    issue = match error.downcast_ref::<ApiError>() {
                        Some(ApiError::Cancelled) => None,
                        Some(ApiError::BusyToday) => Some(SearchIssue::Limit),
                        Some(ApiError::LoginRequired) => Some(SearchIssue::Login),
                        Some(ApiError::Network(_) | ApiError::Server(_)) => {
                            Some(SearchIssue::Connection)
                        }
                        Some(
                            ApiError::Busy { .. }
                            | ApiError::Status { .. }
                            | ApiError::ServerStatus { .. },
                        ) => Some(SearchIssue::Service),
                        _ if error.is::<std::io::Error>() => Some(SearchIssue::Storage),
                        _ => Some(SearchIssue::Invalid),
                    };
                    if issue.is_some() {
                        diagnostic = Some(error.to_string());
                    } else {
                        message = "Paused. ".into();
                    }
                }
            }
            if let Err(error) = archive.remember_search(&SearchState { maps_only, issue }) {
                diagnostic = Some(format!("Could not save search status: {error}"));
            }
        }
        if let Some(reason) = issue {
            message = match reason {
                SearchIssue::Service => "Service unavailable. Try again later. ",
                SearchIssue::Connection => "Check your connection and retry. ",
                SearchIssue::Limit => "Daily limit reached. Resume after 00:00 UTC. ",
                SearchIssue::Login => "Sign in again to resume. ",
                SearchIssue::Storage => "Check free space and folder permissions. ",
                SearchIssue::Invalid => "Unexpected response. Try again later. ",
                SearchIssue::MapsOnly => "Map search complete. ",
            }
            .into();
            if reason == SearchIssue::MapsOnly && estimate.is_empty() {
                estimate = "You can also look up scores for these maps.".into();
            }
        }
        notice(Update::Reviewing("Reading local files…".to_owned(), 0.0));
        let notifier = std::sync::Mutex::new(notice);
        let review = archive.review_with(
            &self.login,
            self.stable.as_deref(),
            self.lazer.as_deref(),
            &|stage, done, total| {
                let line = if total > 0 {
                    format!(
                        "{stage} · {} of {}",
                        thousands(done as f64),
                        thousands(total as f64)
                    )
                } else {
                    format!("{stage}…")
                };
                if let Ok(notify) = notifier.lock() {
                    notify(Update::Reviewing(line, review_progress(stage, done, total)));
                }
            },
        )?;
        let stage = archive.progress();
        let retry = issue.is_some_and(|reason| reason != SearchIssue::MapsOnly);
        let complete = !retry && matches!(stage, Progress::Scores {done,total,..} if done == total);
        if message.is_empty()
            && !complete
            && (self.action == Action::View || matches!(stage, Progress::Scores { done: 1.., .. }))
        {
            message = "Paused. ".into();
        }
        let status = match stage {
            Progress::Scores { done, total, found } if found > 0 => format!(
                "{message}{} of {} maps checked",
                thousands(done as f64),
                thousands(total as f64)
            ),
            _ => format!("{message}{}", progress(stage)),
        };
        let run_scan = search_finished
            && !retry
            && !self.stop.load(Ordering::Relaxed)
            && (complete || issue == Some(SearchIssue::MapsOnly));
        if let Err(error) = archive.save_snapshot(
            self.stable.as_deref(),
            self.lazer.as_deref(),
            &review,
            SearchState { maps_only, issue },
            &estimate,
        ) {
            diagnostic = Some(format!("Could not save folder comparison: {error}"));
        }
        Ok(ResultView {
            snapshot: None,
            run_scan,
            stage,
            rows: score_rows(&archive, &review),
            review,
            status,
            estimate,
            complete,
            retry,
            maps_only: maps_only || issue == Some(SearchIssue::MapsOnly),
            diagnostic,
        })
    }
}

pub struct SavedScore {
    timestamp: Option<i64>,
    acc_value: Option<f64>,
    search: String,
    title: String,
    artist: String,
    version: String,
    grade: Grade,
    status: Option<MapStatus>,
    set: Option<u32>,
    map: u32,
    page: String,
    mods: String,
    accuracy: String,
    combo: String,
    points: String,
    pp: Option<f64>,
    calculated: bool,
    date: String,
    short: String,
    hits: [u32; 3],
}

impl SavedScore {
    pub fn mod_count(&self) -> usize {
        table::mod_acronyms(&self.mods).len()
    }

    pub fn has_page(&self, page: &str) -> bool {
        self.page == page
    }

    pub fn row(&self) -> ScoreRow {
        let (grade, rank) = view::grade_mark(self.grade);
        let (icon, tip) = view::status_mark(self.status);
        ScoreRow {
            grade,
            rank: rank.into(),
            status_icon: icon,
            status_tip: tip.into(),
            title: self.title.as_str().into(),
            artist: self.artist.as_str().into(),
            version: self.version.as_str().into(),
            mods: view::mod_pills(&self.mods, 0),
            beatmap_id: self.map as i32,
            acc: self.accuracy.as_str().into(),
            date: self.date.as_str().into(),
            date_short: self.short.as_str().into(),
            pp: self
                .pp
                .map_or_else(|| "—".to_owned(), |v| format!("{v:.0}"))
                .into(),
            pp_tip: self
                .pp
                .map_or_else(
                    || "No pp reported by osu!".to_owned(),
                    |v| {
                        if self.calculated {
                            format!("{v:.2} pp · Calculated locally")
                        } else {
                            format!("{v:.2} pp")
                        }
                    },
                )
                .into(),
            ..Default::default()
        }
    }

    pub fn details(&self) -> (ScoreInfo, Option<u32>) {
        let row = self.row();
        (
            ScoreInfo {
                grade: row.grade,
                rank: row.rank,
                status_icon: row.status_icon,
                status_tip: row.status_tip,
                title: row.title,
                byline: row.artist,
                version: row.version,
                mods: row.mods,
                beatmap_id: row.beatmap_id,
                accuracy: row.acc,
                combo: self.combo.as_str().into(),
                score: self.points.as_str().into(),
                pp: self
                    .pp
                    .map_or_else(|| "—".to_owned(), |v| format!("{v:.2}"))
                    .into(),
                unit: if self.pp.is_some() { "pp" } else { "" }.into(),
                date: row.date,
                page: self.page.as_str().into(),
                kept: if self.calculated {
                    "Local pp · No matching replay"
                } else {
                    "Saved in osu!Scans · No matching local replay"
                }
                .into(),
                n100: self.hits[0].to_string().into(),
                n50: self.hits[1].to_string().into(),
                misses: self.hits[2].to_string().into(),
                ..Default::default()
            },
            self.set,
        )
    }

    pub fn copy_text(&self) -> String {
        let mods = if self.mods.is_empty() {
            "NM"
        } else {
            &self.mods
        };
        let pp = self
            .pp
            .map_or_else(|| "—".to_owned(), |v| format!("{v:.2} pp"));
        format!(
            "{} - {} [{}] +{mods} | {} | {pp} | {}",
            self.artist, self.title, self.version, self.accuracy, self.date
        )
    }
}

#[derive(Default)]
pub struct SavedRows {
    pub items: Vec<SavedScore>,
    pub notify: ModelNotify,
    pub visible: std::cell::RefCell<Vec<usize>>,
}

fn compare_optional<T: PartialOrd>(a: Option<T>, b: Option<T>, desc: bool) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (Some(a), Some(b)) => {
            let order = a.partial_cmp(&b).unwrap_or(Ordering::Equal);
            if desc { order.reverse() } else { order }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        _ => Ordering::Equal,
    }
}

impl SavedRows {
    pub fn show(&self, query: &str, column: i32, desc: bool) {
        let query = query.trim().to_lowercase();
        let mut visible: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, row)| row.search.contains(&query).then_some(i))
            .collect();
        visible.sort_by(|&left, &right| {
            let (a, b) = (&self.items[left], &self.items[right]);
            match column {
                0 => compare_optional(Some(&a.title), Some(&b.title), desc),
                1 => compare_optional(a.timestamp, b.timestamp, desc),
                2 => compare_optional(a.acc_value, b.acc_value, desc),
                _ if a.pp.is_none() && b.pp.is_none() => a
                    .title
                    .cmp(&b.title)
                    .then_with(|| a.version.cmp(&b.version)),
                _ => compare_optional(a.pp, b.pp, desc),
            }
            .then_with(|| b.timestamp.cmp(&a.timestamp))
            .then(left.cmp(&right))
        });
        self.visible.replace(visible);
        self.notify.reset();
    }

    pub fn index(&self, index: usize) -> Option<usize> {
        self.visible.borrow().get(index).copied()
    }
}

impl Model for SavedRows {
    type Data = ScoreRow;
    fn row_count(&self) -> usize {
        self.visible.borrow().len()
    }
    fn row_data(&self, index: usize) -> Option<Self::Data> {
        self.items.get(self.index(index)?).map(SavedScore::row)
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

fn saved_score(
    score: &osu_scans_app::restore::Score,
    name: &str,
    version: &str,
    meta: Option<(u32, MapStatus)>,
    zone: &jiff::tz::TimeZone,
) -> SavedScore {
    let (artist, title) = name.split_once(" - ").unwrap_or(("", name));
    let time = score
        .ended_at
        .parse::<jiff::Timestamp>()
        .ok()
        .map(|t| t.as_second());
    SavedScore {
        timestamp: time,
        acc_value: score.accuracy_percent(),
        search: format!("{name} {version} {} {}", score.beatmap_id, score.mods()).to_lowercase(),
        title: title.into(),
        artist: artist.into(),
        version: version.into(),
        grade: Grade::from_rank(&score.rank).unwrap_or(Grade::D),
        map: score.beatmap_id,
        set: meta.map(|m| m.0),
        status: meta.map(|m| m.1),
        page: score.id.to_string(),
        mods: score.mods(),
        accuracy: score
            .accuracy_percent()
            .map_or_else(|| "—".into(), |n| format!("{n:.2}%")),
        points: thousands(f64::from(score.points())),
        combo: format!("{}x", thousands(f64::from(score.max_combo))),
        calculated: false,
        pp: score.pp.filter(|pp| pp.is_finite() && *pp >= 0.0),
        date: time.map_or_else(String::new, |t| table::when(t, zone)),
        short: time.map_or_else(String::new, |t| {
            let time = table::when(t, zone);
            let short = table::when_short(t, zone);
            match time.rsplit_once(" · ") {
                Some((_, clock)) => format!("{short} · {clock}"),
                None => short,
            }
        }),
        hits: ["ok", "meh", "miss"].map(|key| score.hit_count(key)),
    }
}

fn score_rows(archive: &Archive, review: &Review) -> Vec<SavedScore> {
    let scores = archive
        .scores()
        .into_iter()
        .filter(|(score, _, _)| !review.local_pages.contains(&score.id.to_string()))
        .map(|(score, name, version)| {
            (score, name, version, archive.map_details(score.beatmap_id))
        });
    display_rows(scores, review)
}

fn display_rows<'a>(
    scores: impl Iterator<
        Item = (
            &'a osu_scans_app::restore::Score,
            &'a str,
            &'a str,
            Option<(u32, MapStatus)>,
        ),
    >,
    review: &Review,
) -> Vec<SavedScore> {
    let zone = jiff::tz::TimeZone::system();
    scores
        .map(|(score, name, version, meta)| {
            let mut row = saved_score(score, name, version, meta, &zone);
            if row.pp.is_none()
                && let Some(&pp) = review.local_pp.get(&row.page).filter(|v| v.is_finite())
            {
                row.pp = Some(pp);
                row.calculated = true;
            }
            row
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use osu_api::RestoreRequest;

    fn capacity(players: u32) -> RestoreCapacity {
        RestoreCapacity {
            players,
            per_minute: 45,
            remaining_today: 4500,
        }
    }

    #[test]
    fn initial_estimates_use_index_pages_and_one_lookup_per_difficulty() {
        assert_eq!(first_estimate(5184, true), "~1 min 18 s");
        assert_eq!(first_estimate(5184, false), "~2 h 11 min");
        assert_eq!(first_estimate(100, true), "~3 s");
        assert_eq!(first_estimate(5, false), "~9 s");
        assert_eq!(first_estimate(5228, false), "~2 h 13 min");
        assert_eq!(first_estimate(5228, true), "~1 min 20 s");
        assert!(!long_search(5));
        assert!(long_search(5228));
    }

    #[test]
    fn estimate_includes_shared_capacity_and_the_daily_boundary() {
        assert_eq!(
            estimate(4000, capacity(1)),
            "4,000 maps to check · About 1 h 40 min of active time"
        );
        assert!(estimate(4000, capacity(2)).contains("2 h 58 min"));
        assert!(!estimate(4500, capacity(1)).contains("UTC"));
        assert!(estimate(4501, capacity(1)).contains("00:00 UTC"));
        assert_eq!(
            estimate(1, capacity(1)),
            "1 map to check · About 2 s of active time"
        );
    }

    #[test]
    fn measured_pace_ignores_maps_already_cached_when_resuming() {
        let pace = Pace {
            start: Instant::now(),
            initial: 3500,
            seconds: 1.5,
        };
        let check = |seconds: u64| {
            let Update::Working(label, bar) = pace.update(
                Progress::Scores {
                    done: 3520,
                    total: 4000,
                    found: 272,
                },
                Duration::from_secs(seconds),
            ) else {
                panic!()
            };
            assert_eq!(bar, 0.88);
            assert!(label.contains("272 scores saved"));
            label
        };
        assert!(check(35).ends_with("12 min left"));
        assert!(check(100).ends_with("40 min left"));
    }

    struct Pilot {
        remaining: u32,
        received: Vec<RestoreRequest>,
    }

    impl RestoreSource for Pilot {
        fn player_id(&self) -> u32 {
            4
        }

        fn capacity(&mut self) -> Result<RestoreCapacity, ApiError> {
            Ok(RestoreCapacity {
                remaining_today: self.remaining,
                ..capacity(2)
            })
        }

        fn fetch(&mut self, query: RestoreRequest) -> Result<Vec<u8>, ApiError> {
            self.received.push(query);
            match query {
                RestoreRequest::Maps(0)=>Ok(br#"[{"beatmap_id":10,"count":20,"beatmap":{"id":10,"beatmapset_id":1,"mode":"osu","status":"ranked","version":"Hard"}}]"#.to_vec()),
                RestoreRequest::Scores(10)=>Ok(br#"{"scores":[]}"#.to_vec()),
                _=>panic!()
            }
        }
    }

    #[test]
    fn the_desktop_can_choose_maps_only_then_pause_and_resume_a_restore() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let backend = std::thread::spawn(move || {
            let capacity = r#"{"players":2,"per_minute":45,"remaining_today":10}"#;
            let index = r#"[{"beatmap_id":10,"count":20,"beatmap":{"id":10,"beatmapset_id":1,"mode":"osu","status":"ranked","version":"Hard"}}]"#;
            let scores = r#"{"scores":[{"id":99,"user_id":4,"beatmap_id":10,"ruleset_id":0,"passed":true,"legacy_total_score":1234,"total_score":1000000,"ended_at":"2021-01-01T00:00:00Z","pp":12.5,"rank":"X","max_combo":8,"mods":[],"statistics":{"great":7}}]}"#;
            for (route, status, body) in [
                ("maps/0", 200, index),
                ("estimate", 200, capacity),
                ("estimate", 200, capacity),
                ("scores/10", 503, "{}"),
                ("estimate", 200, capacity),
                ("scores/10", 429, r#"{"retry_after":2}"#),
                ("estimate", 200, capacity),
                ("scores/10", 200, scores),
            ] {
                let (mut client, _) = listener.accept().unwrap();
                client
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&client);
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                assert!(line.starts_with(&format!("POST /api/v1/restore/4/{route} HTTP/")));
                let mut bearer = false;
                loop {
                    line.clear();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if line.trim().is_empty() {
                        break;
                    }
                    bearer |= line
                        .trim()
                        .eq_ignore_ascii_case("authorization: Bearer sample");
                }
                assert!(bearer);
                let mut payload = [0; 2];
                reader.read_exact(&mut payload).unwrap();
                assert_eq!(&payload, b"{}");
                write!(client,"HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            }
        });
        let task = |action| Task {
            login: Session {
                token: "sample".into(),
                osu_id: 4,
                username: "Synthetic".into(),
                server: server.clone(),
            },
            stable: None,
            lazer: None,
            stop: Arc::new(AtomicBool::new(false)),
            action,
        };
        let stopped = task(Action::Check { refresh: false });
        stopped.stop.store(true, Ordering::Relaxed);
        stopped.run_at(dir.path(), |_| {}).unwrap();
        assert!(Archive::saved(dir.path(), 4));
        let reopened = task(Action::View).run_at(dir.path(), |_| {}).unwrap();
        assert!(reopened.maps_only);
        let checked = task(Action::Check { refresh: false })
            .run_at(dir.path(), |_| {})
            .unwrap();
        assert_eq!(checked.review.missing.sets.len(), 1);
        assert!(checked.estimate.contains("1 map to check"));
        assert!(checked.run_scan);
        assert!(checked.rows.is_empty());
        let reopened = task(Action::View).run_at(dir.path(), |_| {}).unwrap();
        assert!(!reopened.estimate.is_empty());
        assert!(reopened.maps_only);
        let interrupted = task(Action::Restore { refresh: false })
            .run_at(dir.path(), |_| {})
            .unwrap();
        assert!(interrupted.retry && !interrupted.complete);
        assert!(!interrupted.run_scan);
        assert!(interrupted.status.starts_with("Service unavailable."));
        assert!(!interrupted.status.contains("http"));
        assert!(interrupted.diagnostic.unwrap().contains("503"));
        let reopened = task(Action::View).run_at(dir.path(), |_| {}).unwrap();
        assert!(reopened.retry);
        assert_eq!(interrupted.status, reopened.status);
        let paused = task(Action::Restore { refresh: false });
        let stop = paused.stop.clone();
        let paused = paused
            .run_at(dir.path(), move |event| {
                if let Update::Waiting(2) = event {
                    stop.store(true, Ordering::Relaxed)
                }
            })
            .unwrap();
        assert!(paused.status.starts_with("Paused."));
        assert!(!paused.complete);
        assert!(!paused.run_scan);
        let last = task(Action::View).saved_at(dir.path()).unwrap().unwrap();
        assert_eq!(last.stage, paused.stage);
        assert!(!last.complete && !last.run_scan);
        let reopened = task(Action::View).run_at(dir.path(), |_| {}).unwrap();
        assert_eq!(reopened.status, paused.status);
        assert!(reopened.estimate.is_empty());
        let completed = task(Action::Restore { refresh: false })
            .run_at(dir.path(), |_| {})
            .unwrap();
        assert!(completed.complete);
        assert!(completed.run_scan);
        let persisted = task(Action::View).saved_at(dir.path()).unwrap().unwrap();
        assert!(!persisted.run_scan);
        assert!(persisted.complete);
        assert!(persisted.snapshot.is_some());
        assert_eq!(persisted.rows.len(), 1);
        assert_eq!(persisted.rows[0].page, "99");
        let mut other = task(Action::View);
        other.stable = Some(dir.path().join("elsewhere"));
        assert!(other.saved_at(dir.path()).unwrap().is_none());
        other.stable = None;
        other.login.osu_id = 17;
        assert!(other.saved_at(dir.path()).unwrap().is_none());
        assert_eq!(completed.rows.len(), 1);
        assert_eq!(completed.rows[0].page, "99");
        backend.join().unwrap();
        let (sender, events) = std::sync::mpsc::channel();
        let local = task(Action::View)
            .run_at(dir.path(), move |event| {
                sender.send(event).unwrap();
            })
            .unwrap();
        assert!(!local.run_scan);
        let rows = &local.rows;
        assert_eq!(rows.len(), 1);
        let (info, set) = rows[0].details();
        assert_eq!(set, Some(1));
        assert_eq!(info.page, "99");
        assert_eq!(info.accuracy, "100.00%");
        assert_eq!(info.combo, "8x");
        assert_eq!(info.pp, "12.50");
        assert_eq!(info.score, "1,234");
        assert!(matches!(events.recv().unwrap(), Update::Reviewing(_, _)));
        assert_eq!(local.status, completed.status);
        let archive = Archive::open(dir.path(), 4).unwrap();
        let mut review = local.review;
        review.local_pages.insert("99".into());
        assert!(score_rows(&archive, &review).is_empty());
        assert_eq!(archive.scores().len(), 1);
    }

    #[test]
    fn missing_scores_sort_by_exact_pp_then_date_with_unknown_values_last() {
        let zone = jiff::tz::TimeZone::system();
        let row = |id, pp: Option<f64>, day, title: &str| {
            let data = serde_json::json!({"id":id,"user_id":4,"beatmap_id":10,"ruleset_id":0,
                "passed":true,"total_score":1000000,"ended_at":format!("2021-01-0{day}T00:00:00Z"),
                "pp":pp,"rank":"X","max_combo":8,"mods":[],"statistics":{"great":7}});
            saved_score(
                &serde_json::from_value(data).unwrap(),
                title,
                "Hard",
                None,
                &zone,
            )
        };
        let filtered = SavedRows {
            items: vec![
                row(1, None, 5, "Zero"),
                row(2, Some(3.0), 4, "Test"),
                row(3, Some(300.01), 3, "Map B"),
                row(4, Some(300.09), 1, "Map A"),
                row(5, Some(300.09), 2, "Map C"),
                row(6, Some(0.0), 6, "Other"),
            ],
            ..Default::default()
        };
        filtered.show("", 3, true);
        assert_eq!(*filtered.visible.borrow(), [4, 3, 2, 1, 5, 0]);
        filtered.show("mAp", 3, true);
        assert_eq!(*filtered.visible.borrow(), [4, 3, 2]);
        assert!(filtered.items[filtered.index(0).unwrap()].has_page("5"));
        filtered.show("", 3, false);
        assert_eq!(*filtered.visible.borrow(), [5, 1, 2, 4, 3, 0]);
        filtered.show("map", 0, false);
        assert_eq!(*filtered.visible.borrow(), [3, 2, 4]);
        filtered.show("map", 1, true);
        assert_eq!(*filtered.visible.borrow(), [2, 4, 3]);
        filtered.show("missing", 3, true);
        assert_eq!(filtered.row_count(), 0);
    }

    #[test]
    fn one_explicit_restore_checks_the_index_and_scores_without_a_second_start() {
        let dir = tempfile::tempdir().unwrap();
        let mut archive = Archive::open(dir.path(), 4).unwrap();
        let mut pilot = Pilot {
            remaining: 10,
            received: Vec::new(),
        };
        let action = Action::Restore { refresh: false };
        search(&mut archive, &mut pilot, action, |_| {}).unwrap();
        assert_eq!(
            pilot.received,
            [RestoreRequest::Maps(0), RestoreRequest::Scores(10)]
        );
        assert!(matches!(
            archive.progress(),
            Progress::Scores {
                done: 1,
                total: 1,
                found: 0
            }
        ));
        search(&mut archive, &mut pilot, action, |_| panic!()).unwrap();
        assert_eq!(pilot.received.len(), 2);
    }

    #[test]
    fn local_review_progress_never_restarts_between_stages() {
        let mut last = 0.0;
        assert_eq!(review_bar(0.85, 0.0, false, false), 0.85);
        assert_eq!(review_bar(0.43, 1.0, false, true), 0.43);
        assert_eq!(review_bar(0.7, 0.2, true, false), 0.7);
        for stage in [
            "Reading maps",
            "Reading replays",
            "Matching saved scores",
            "Calculating pp",
            "Rebuilding milestones",
        ] {
            for n in [0, 1, 50, 100] {
                let current = review_progress(stage, n, 100);
                assert!(current >= last && current <= 1.0);
                last = current;
            }
        }
        assert_eq!(last, 1.0);
    }

    #[test]
    fn checking_cancelling_and_viewing_are_safe_until_start_is_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let mut pilot = Pilot {
            remaining: 10,
            received: Vec::new(),
        };
        let check = Action::Check { refresh: false };
        let mut archive = Archive::open(dir.path(), 4).unwrap();
        let plan = search(&mut archive, &mut pilot, check, |_| {}).unwrap();
        assert!(plan.contains("1 map to check"));
        drop(archive);
        let mut archive = Archive::open(dir.path(), 4).unwrap();
        assert!(
            search(&mut archive, &mut pilot, Action::View, |_| panic!())
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            plan,
            search(&mut archive, &mut pilot, check, |_| {}).unwrap()
        );
        pilot.remaining = 0;
        assert!(matches!(
            search(
                &mut archive,
                &mut pilot,
                Action::Restore { refresh: false },
                |_| {}
            )
            .unwrap_err()
            .downcast_ref::<ApiError>(),
            Some(ApiError::BusyToday)
        ));
        assert_eq!(pilot.received, [RestoreRequest::Maps(0)]);
        pilot.remaining = 10;
        search(
            &mut archive,
            &mut pilot,
            Action::Restore { refresh: false },
            |_| {},
        )
        .unwrap();
        assert!(
            search(&mut archive, &mut pilot, check, |_| {})
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            pilot.received,
            [RestoreRequest::Maps(0), RestoreRequest::Scores(10)]
        );
    }
}
