use std::cell::Cell;
use std::collections::HashMap;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use osu_api::ApiError;
use osu_scans_app::cache;
use osu_scans_app::history::{self, SavedScan};
use osu_scans_app::map_table;
use osu_scans_app::online::Player;
use osu_scans_app::pipeline::{
    self, Api, Event, PlayerLookup, Source, Step, find, load_catalog, lost, read, refresh_statuses,
};
use osu_scans_app::shared::Left;
use osu_scans_app::timeline::Profile;
use osu_scans_app::timings::Timings;
use osu_scans_core::Scan;
use osu_scans_core::maps::MapCatalog;
use osu_scans_core::missing::missing_sets;

use crate::account::lookup_failure;
use crate::share::rasters::{self, CoverKey, Fetch, HttpFetch, LocalCovers};
use crate::share::render::{FAILURE_PREFIX, panic_message};
use crate::share::{ShareOptions, cover_keys};

const API_HINT: &str = "add your own API keys";
const PROGRESS_GAP: Duration = Duration::from_millis(33);

pub struct Job {
    pub restored: Option<(u32, osu_scans_app::timeline::SavedTimeline)>,
    pub source: Source,
    pub scans_dir: PathBuf,
    pub include_all: bool,
    pub renderer: PathBuf,
    pub share_count: usize,
    pub show_lost_in_top: bool,
}

pub struct Finished {
    pub scan: SavedScan,
    pub folder: PathBuf,
}

pub enum Message {
    Event(Event),
    Queue(u64, Option<Left>),
    Saving,
    Finished(Box<Finished>),
    History(Box<Finished>),
    Refreshed(Option<Box<Finished>>),
    Failed(String),
    LoginExpired,
    Cancelled,
}

pub trait Sink {
    fn is_open(&self) -> bool;
    fn send(&self, message: Message) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Finished,
    Failed,
    Closed,
}

#[derive(Default)]
pub struct Throttle {
    last: Option<Instant>,
}

impl Throttle {
    pub fn passes(&mut self, event: &Event, now: Instant) -> bool {
        let Event::Progress { done, total, .. } = event else {
            return true;
        };
        let due = self
            .last
            .is_none_or(|last| now.duration_since(last) >= PROGRESS_GAP);
        if done >= total || due {
            self.last = Some(now);
            return true;
        }
        false
    }
}

pub fn run(job: &Job, api: &mut dyn Api, sink: &dyn Sink) -> Outcome {
    let attempt = panic::catch_unwind(AssertUnwindSafe(|| execute(job, api, sink)));
    match attempt {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(error)) if expired(&error) => end(sink, Message::LoginExpired),
        Ok(Err(error)) if cancelled(&error) => Outcome::Closed,
        Ok(Err(error)) => end(sink, Message::Failed(format!("{error:#}"))),
        Err(_) => end(
            sink,
            Message::Failed("the scan stopped unexpectedly".to_owned()),
        ),
    }
}

fn cancelled(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| matches!(cause.downcast_ref::<ApiError>(), Some(ApiError::Cancelled)))
}

fn expired(error: &anyhow::Error) -> bool {
    error
        .chain()
        .any(|cause| matches!(cause.downcast_ref(), Some(ApiError::LoginRequired)))
}

fn end(sink: &dyn Sink, message: Message) -> Outcome {
    if sink.send(message) {
        Outcome::Failed
    } else {
        Outcome::Closed
    }
}

fn execute(job: &Job, api: &mut dyn Api, sink: &dyn Sink) -> Result<Outcome> {
    let open = Cell::new(sink.is_open());
    let mut throttle = Throttle::default();
    let mut events = |event: Event| {
        if throttle.passes(&event, Instant::now()) && !sink.send(Message::Event(event)) {
            open.set(false);
        }
    };
    let mut timings = Timings::new();
    if let Some(path) = &job.source.map_table {
        let refreshed = timings.time("map table update", || {
            map_table::update(path, pipeline::unix_now())
        });
        if let Some(line) = map_table::note(&refreshed) {
            events(Event::Log(line));
        }
    }
    macro_rules! proceed {
        () => {
            if !open.get() || !sink.is_open() {
                return Ok(Outcome::Closed);
            }
        };
    }
    proceed!();
    let mut read = read(
        &job.source,
        Some(&mut *api),
        API_HINT,
        &mut timings,
        &mut events,
    )
    .map_err(|error| match error.downcast::<PlayerLookup>() {
        Ok(PlayerLookup {
            error: ApiError::LoginRequired,
            ..
        }) => anyhow::Error::new(ApiError::LoginRequired),
        Ok(lookup) => anyhow!(lookup_failure(&lookup.player, &lookup.error)),
        Err(other) => other,
    })?;
    proceed!();
    let player = read
        .player
        .take()
        .ok_or_else(|| anyhow!("the osu! API did not return the player"))?;
    let mut catalog = load_catalog(
        job.source.maps.as_deref(),
        &read,
        Some(&mut *api),
        API_HINT,
        pipeline::unix_now(),
        &mut timings,
        &mut events,
    )?;
    proceed!();
    let scores = find(&read.scan, &catalog, &mut timings);
    let mut found = lost(&read.scan, &scores, &catalog);
    pipeline::fill_set_ids(
        job.source.maps.as_deref(),
        &mut found,
        &mut catalog,
        &mut *api,
        &mut events,
    )?;
    let known = catalog.with_fallback(&read.local);
    let result = pipeline::potential_top(
        api,
        &player,
        (&read.osu_dir, &read.scan.replays),
        &scores,
        &known,
        &mut timings,
        &mut events,
    )?;
    proceed!();
    sink.send(Message::Saving);
    let mut scan = pipeline::saved(&job.source, job.include_all, &player, found, result);
    if let Some((owner, timeline)) = &job.restored {
        anyhow::ensure!(
            *owner == scan.player_id,
            "Restore belongs to a different player"
        );
        scan.restored_timeline = Some(timeline.clone());
    }
    scan.coverage = pipeline::coverage(&read.scan.replays, &player);
    let mut missing = missing_sets(&read.scan.replays, &known, &read.osu_dir, &read.songs_dir);
    map_table::name_sets(&mut missing, job.source.map_table.as_deref());
    scan.missing = Some(missing);
    let folder = history::save(&job.scans_dir, &scan)?;
    if !sink.send(Message::Finished(Box::new(Finished {
        scan: scan.clone(),
        folder: folder.clone(),
    }))) {
        return Ok(Outcome::Closed);
    }
    proceed!();
    scan.timeline = pipeline::history(
        &read.osu_dir,
        &read.scan.replays,
        Profile {
            rows: scan.online(),
            songs: &read.scan.beatmaps,
            playcounts: &player.playcounts,
        },
        &known,
        &mut timings,
        &mut events,
    );
    if scan.timeline.is_some()
        && let Err(error) = history::replace(&folder, &scan)
    {
        events(Event::Log(format!("could not save the history: {error:#}")));
    }
    if !sink.send(Message::History(Box::new(Finished {
        scan: scan.clone(),
        folder: folder.clone(),
    }))) {
        return Ok(Outcome::Closed);
    }
    proceed!();
    let local = local_covers(job, &read.osu_dir, &read.songs_dir, &read.scan, &scan);
    create_images(
        job,
        &scan,
        &folder,
        Some(&local),
        &mut events,
        &mut HttpFetch::new(),
    );
    proceed!();
    let finished = Completed {
        job,
        scan: &read.scan,
        local: &read.local,
        osu: &read.osu_dir,
        songs: &read.songs_dir,
        player: &player,
        folder: &folder,
    };
    let refreshed = refresh(&finished, api, &mut catalog, &mut timings, &mut events)?;
    proceed!();
    sink.send(Message::Refreshed(refreshed));
    Ok(Outcome::Finished)
}

struct Completed<'a> {
    job: &'a Job,
    scan: &'a Scan,
    local: &'a MapCatalog,
    osu: &'a Path,
    songs: &'a Path,
    player: &'a Player,
    folder: &'a Path,
}

fn refresh(
    finished: &Completed<'_>,
    api: &mut dyn Api,
    catalog: &mut MapCatalog,
    timings: &mut Timings,
    events: &mut dyn FnMut(Event),
) -> Result<Option<Box<Finished>>> {
    let Completed {
        job,
        scan,
        local,
        osu,
        songs,
        player,
        folder,
    } = *finished;
    let changed = match refresh_statuses(
        job.source.maps.as_deref(),
        catalog,
        api,
        pipeline::unix_now(),
        timings,
        events,
    ) {
        Ok(changed) => changed,
        Err(error) if expired(&error) => return Err(error),
        Err(error) => {
            events(Event::Log(format!(
                "could not refresh map statuses: {error:#}"
            )));
            return Ok(None);
        }
    };
    if changed == 0 {
        return Ok(None);
    }
    let scores = find(scan, catalog, timings);
    let found = lost(scan, &scores, catalog);
    let known = catalog.with_fallback(local);
    let result = match pipeline::potential_top(
        api,
        player,
        (osu, &scan.replays),
        &scores,
        &known,
        timings,
        events,
    ) {
        Ok(result) => result,
        Err(error) if expired(&error) => return Err(error),
        Err(error) => {
            events(Event::Log(format!(
                "could not rebuild the potential top: {error:#}"
            )));
            return Ok(None);
        }
    };
    let mut updated = pipeline::saved(&job.source, job.include_all, player, found, result);
    if let Some((owner, timeline)) = &job.restored {
        anyhow::ensure!(
            *owner == updated.player_id,
            "Restore belongs to a different player"
        );
        updated.restored_timeline = Some(timeline.clone());
    }
    updated.coverage = pipeline::coverage(&scan.replays, player);
    let mut missing = missing_sets(&scan.replays, &known, osu, songs);
    map_table::name_sets(&mut missing, job.source.map_table.as_deref());
    updated.missing = Some(missing);
    updated.timeline = pipeline::history(
        osu,
        &scan.replays,
        Profile {
            rows: updated.online(),
            songs: &scan.beatmaps,
            playcounts: &player.playcounts,
        },
        &known,
        timings,
        events,
    );
    match history::replace(folder, &updated) {
        Ok(()) => {
            let images = local_covers(job, osu, songs, scan, &updated);
            create_images(
                job,
                &updated,
                folder,
                Some(&images),
                events,
                &mut HttpFetch::new(),
            );
            Ok(Some(Box::new(Finished {
                scan: updated,
                folder: folder.to_path_buf(),
            })))
        }
        Err(error) => {
            events(Event::Log(format!(
                "could not save the updated scan: {error:#}"
            )));
            Ok(None)
        }
    }
}

pub fn render_command(
    renderer: &Path,
    folder: &Path,
    count: usize,
    show_lost_in_top: bool,
) -> Command {
    let mut command = Command::new(renderer);
    command
        .arg("render-images")
        .arg("--cached")
        .arg("--count")
        .arg(count.to_string());
    if show_lost_in_top {
        command.arg("--show-lost-in-top");
    }
    command.arg(folder);
    command
}

fn local_covers(
    job: &Job,
    osu: &Path,
    songs: &Path,
    scan: &Scan,
    saved: &SavedScan,
) -> LocalCovers {
    let mut local = LocalCovers {
        songs: job.source.stable.then(|| songs.to_owned()),
        lazer: match &job.source.lazer {
            pipeline::LazerFolder::Dir(dir) => osu_scans_app::detect::lazer_dir_of(dir),
            pipeline::LazerFolder::Auto if !job.source.stable => Some(osu.to_owned()),
            _ => None,
        },
        maps: HashMap::new(),
    };
    let stable = |file: &Path| {
        let path = osu.join(file);
        (path.starts_with(songs)
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("osu")))
        .then_some(path)
    };
    for map in scan.beatmaps.values() {
        if let Some(id) = map.metadata.beatmapset_id.filter(|id| *id > 0)
            && let Some(path) = stable(&map.path)
        {
            local
                .maps
                .entry(CoverKey::Set(id))
                .and_modify(|old| {
                    if path < *old {
                        old.clone_from(&path)
                    }
                })
                .or_insert(path);
        }
    }
    for row in &saved.lost {
        if let Some(key) = CoverKey::of(row.beatmapset_id, &row.beatmap_md5)
            && let Some(map) = scan.beatmaps.get(&row.beatmap_md5)
            && let Some(path) = stable(&map.path)
        {
            local.maps.insert(key, path);
        }
    }
    local
}

pub fn create_images(
    job: &Job,
    scan: &SavedScan,
    folder: &Path,
    local: Option<&LocalCovers>,
    events: &mut dyn FnMut(Event),
    fetch: &mut dyn Fetch,
) {
    let options = ShareOptions {
        count: job.share_count,
        include_all: scan.include_all,
        show_lost_in_top: job.show_lost_in_top,
        stars: Default::default(),
        unranked: osu_scans_app::setup::config_file()
            .map(|path| osu_scans_app::setup::load_settings(&path).unranked_top)
            .unwrap_or_default(),
    };
    if let Some(dir) = cache::covers_dir() {
        let keys = cover_keys(scan, &options);
        let tiles = scan
            .timeline
            .as_ref()
            .map(crate::share::milestones::cover_keys)
            .unwrap_or_default();
        let total = rasters::artwork_count(&keys, &tiles);
        let attempt = panic::catch_unwind(AssertUnwindSafe(|| {
            let mut progress = |done, total| {
                events(Event::Progress {
                    step: Step::Covers,
                    done,
                    total,
                });
            };
            rasters::artwork(&keys, &tiles, &dir, local, fetch, &mut progress)
        }));
        match attempt {
            Ok(fetched) if fetched.failed > 0 => events(Event::Log(format!(
                "{} of {} covers could not be used",
                fetched.failed, total
            ))),
            Ok(_) => {}
            Err(payload) => events(Event::Log(format!(
                "Could not fetch the covers: {}",
                panic_message(payload.as_ref())
            ))),
        }
    }
    events(Event::CoversReady);
    events(Event::Progress {
        step: Step::Images,
        done: 0,
        total: 1,
    });
    match run_renderer(job, folder) {
        Ok(warnings) => {
            for line in warnings {
                events(Event::Log(line));
            }
            events(Event::Log(format!("Images saved to {}", folder.display())));
        }
        Err(error) => events(Event::Log(format!("Could not create the images: {error}"))),
    }
}

fn run_renderer(job: &Job, folder: &Path) -> Result<Vec<String>> {
    let renderer = &job.renderer;
    let output = render_command(renderer, folder, job.share_count, job.show_lost_in_top)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()
        .map_err(|error| start_failure(renderer, &error))?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    let lines: Vec<String> = stderr
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect();
    if output.status.success() {
        return Ok(lines);
    }
    Err(anyhow!("{}", failure_line(&lines, &output.status)))
}

pub const MOVED: &str = "osu!Scans was moved or renamed after it started, so it could not draw the pictures. Start it again from its new place and press Draw pictures";

fn start_failure(renderer: &Path, error: &std::io::Error) -> anyhow::Error {
    if error.kind() == std::io::ErrorKind::NotFound && !renderer.exists() {
        anyhow!(MOVED)
    } else {
        anyhow!("cannot start {}: {error}", renderer.display())
    }
}

fn failure_line(lines: &[String], status: &std::process::ExitStatus) -> String {
    lines
        .iter()
        .rfind(|line| line.starts_with(FAILURE_PREFIX))
        .or_else(|| lines.last())
        .cloned()
        .unwrap_or_else(|| format!("the renderer stopped with {status}"))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use osu_scans_app::pipeline::{Event, Step};

    use super::{MOVED, Throttle, start_failure};

    fn progress(done: usize, total: usize) -> Event {
        Event::Progress {
            step: Step::Pp,
            done,
            total,
        }
    }

    #[test]
    fn a_renderer_that_is_gone_says_the_program_was_moved() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("osu-scans.exe");
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert_eq!(start_failure(&gone, &missing).to_string(), MOVED);
        let here = std::env::current_exe().unwrap();
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(
            start_failure(&here, &denied)
                .to_string()
                .starts_with(&format!("cannot start {}: ", here.display()))
        );
    }

    #[test]
    fn progress_is_coalesced_to_thirty_events_a_second() {
        let mut throttle = Throttle::default();
        let start = Instant::now();
        let passed = (0..1000)
            .filter(|tick| {
                let now = start + Duration::from_millis(*tick);
                throttle.passes(&progress(*tick as usize, 5000), now)
            })
            .count();
        assert!((29..=31).contains(&passed), "{passed}");
    }

    #[test]
    fn logs_and_finished_steps_always_pass() {
        let mut throttle = Throttle::default();
        let now = Instant::now();
        assert!(throttle.passes(&progress(1, 10), now));
        assert!(!throttle.passes(&progress(2, 10), now));
        assert!(throttle.passes(&progress(10, 10), now));
        assert!(throttle.passes(&Event::Log("x".into()), now));
    }
}
