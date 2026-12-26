use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use osu_api::{ApiError, Score};
use osu_formats::OsuDb;
use osu_scans_core::lost::LostScore;
use osu_scans_core::maps::{self, MapCatalog, MapSource, MapStatus, Wanted};
use osu_scans_core::missing::{MissingError, OsuFiles, fetch_missing, missing_maps};
use osu_scans_core::potential::{self, Play};
use osu_scans_core::unranked_pp;
use osu_scans_core::{Folders, Scan, ScannedReplay, Stage, lost as find_lost, pp};
use serde::{Deserialize, Serialize};

use crate::history::{self, SavedScan};
use crate::online::Player;
use crate::rows::{
    LostRow, OnlineRow, PotentialRow, extra_rows, online_rows, potential_rows, printable,
    rows as lost_rows,
};
use crate::timeline::{self, Coverage, Formulas as _};
use crate::timings::Timings;
use crate::{detect, setup};

const OSU_DB_STALE_AFTER: i64 = 30 * 24 * 60 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Songs,
    Replays,
    MissingMaps,
    Pp,
    Catalog,
    Refresh,
    OnlineTop,
    Potential,
    Milestones,
    Covers,
    Images,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Log(String),
    CoversReady,
    Progress {
        step: Step,
        done: usize,
        total: usize,
    },
}

pub trait Api: MapSource<Error = ApiError> + OsuFiles<Error = ApiError> {
    fn player(&mut self, name: &str) -> Result<Player, ApiError>;
    fn top(&mut self, user_id: u32) -> Result<Vec<Score>, ApiError>;

    fn shared(&self) -> bool {
        false
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LazerFolder {
    #[default]
    Auto,
    Off,
    Dir(PathBuf),
}

pub struct Source {
    pub osu_dir: Option<PathBuf>,
    pub stable: bool,
    pub lazer: LazerFolder,
    pub player: Option<String>,
    pub songs_dir: Option<PathBuf>,
    pub check_missing: bool,
    pub maps: Option<PathBuf>,
    pub stop_on_lookup_error: bool,
    pub map_table: Option<PathBuf>,
}

#[derive(Debug)]
pub struct PlayerLookup {
    pub player: String,
    pub error: ApiError,
}

impl std::fmt::Display for PlayerLookup {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "could not look the player {} up: {}",
            printable(&self.player),
            self.error
        )
    }
}

impl std::error::Error for PlayerLookup {}

pub struct Read {
    pub osu_dir: PathBuf,
    pub songs_dir: PathBuf,
    pub lazer_dir: Option<PathBuf>,
    pub scan: Scan,
    pub pp_failed: usize,
    pub player: Option<Player>,
    pub local: MapCatalog,
    pub local_saved: Option<i64>,
}

pub struct Lost {
    pub rows: Vec<LostRow>,
    pub total: usize,
    pub ranked: usize,
    pub before_cutoff: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PotentialResult {
    pub current_pp: f64,
    pub potential_pp: f64,
    pub current_accuracy: f64,
    pub potential_accuracy: f64,
    pub global_rank: Option<u32>,
    pub lost_in_top: usize,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub extras_counted: bool,
    pub rows: Vec<PotentialRow>,
    pub online: Vec<OnlineRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extras: Vec<PotentialRow>,
}

fn finished(events: &mut dyn FnMut(Event), step: Step) {
    events(Event::Progress {
        step,
        done: 1,
        total: 1,
    });
}

fn forwarded<T: Send>(
    events: &mut dyn FnMut(Event),
    work: impl FnOnce(mpsc::Sender<(Step, usize, usize)>) -> T + Send,
) -> T {
    let (sender, receiver) = mpsc::channel();
    thread::scope(|scope| {
        let worker = scope.spawn(move || work(sender));
        for (step, done, total) in receiver {
            events(Event::Progress { step, done, total });
        }
        worker
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

fn catalog_file(maps: Option<&Path>) -> Option<PathBuf> {
    maps.map(Path::to_path_buf).or_else(setup::maps_file)
}

fn open_catalog(path: Option<&Path>) -> Result<MapCatalog> {
    Ok(match path {
        Some(path) if path.is_file() => MapCatalog::load(path)?,
        _ => MapCatalog::default(),
    })
}

pub fn read(
    source: &Source,
    mut api: Option<&mut dyn Api>,
    api_hint: &str,
    timings: &mut Timings,
    events: &mut dyn FnMut(Event),
) -> Result<Read> {
    let lazer_dir = match &source.lazer {
        LazerFolder::Off => None,
        LazerFolder::Auto => setup::resolve_lazer_dir(None).ok().flatten(),
        LazerFolder::Dir(dir) => setup::resolve_lazer_dir(Some(dir))?,
    };
    let stable_dir = if source.stable {
        match setup::resolve_osu_dir(source.osu_dir.as_deref()) {
            Ok(dir) => Some(dir),
            Err(_) if source.osu_dir.is_none() && lazer_dir.is_some() => None,
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    if stable_dir.is_none() && lazer_dir.is_none() {
        anyhow::bail!("no osu!lazer folder found: pass it with --lazer-dir");
    }
    let config = stable_dir
        .as_deref()
        .map(setup::read_user_config)
        .unwrap_or_default();
    let lazer_player = lazer_dir.as_deref().and_then(detect::lazer_player);
    let player = match (&source.player, setup::player(&config), lazer_player) {
        (Some(player), _, _) => player.clone(),
        (None, Ok(player), _) => player,
        (None, Err(_), Some(player)) if stable_dir.is_none() || config.usernames.is_empty() => {
            player
        }
        (None, Err(_), None) if stable_dir.is_none() => {
            anyhow::bail!("no player name in the osu!lazer settings, pass --player <name>")
        }
        (None, Err(error), _) => return Err(error),
    };
    let songs_dir = match (&source.songs_dir, &stable_dir) {
        (Some(dir), _) => dir.clone(),
        (None, Some(osu_dir)) => setup::songs_dir(osu_dir, &config)?,
        (None, None) => lazer_dir.clone().unwrap_or_default(),
    };
    let osu_dir = stable_dir
        .clone()
        .or_else(|| lazer_dir.clone())
        .unwrap_or_default();
    let (names, found_player) = match api.as_deref_mut() {
        Some(api) => match timings.time("player lookup", || api.player(&player)) {
            Ok(found) => (found.names.clone(), Some(found)),
            Err(error) if source.stop_on_lookup_error => {
                return Err(PlayerLookup { player, error }.into());
            }
            Err(error) => {
                events(Event::Log(format!(
                    "could not look the player up: {}",
                    printable(&error.to_string())
                )));
                (vec![player.clone()], None)
            }
        },
        None => (vec![player.clone()], None),
    };
    if let Some(dir) = &stable_dir {
        events(Event::Log(format!(
            "osu!: {}",
            printable(&dir.display().to_string())
        )));
    }
    if let Some(dir) = &lazer_dir {
        events(Event::Log(format!(
            "osu!lazer: {}",
            printable(&dir.display().to_string())
        )));
    }
    events(Event::Log(format!(
        "player: {}",
        printable(&names.join(", "))
    )));
    let started = Instant::now();
    let mut scan = forwarded(events, |sender| {
        let folders = Folders {
            osu: stable_dir.as_deref().map(|dir| (dir, songs_dir.as_path())),
            lazer: lazer_dir.as_deref(),
            player_id: found_player.as_ref().map(|player| player.id),
        };
        osu_scans_core::scan_folders(folders, &names, &|stage, done, total| {
            let step = match stage {
                Stage::Songs => Step::Songs,
                Stage::Replays => Step::Replays,
            };
            let _ = sender.send((step, done, total));
        })
    })?;
    timings.add("songs index", scan.timings.songs);
    timings.add("replays", scan.timings.replays);
    let mut checking = Duration::ZERO;
    if source.check_missing {
        match api {
            Some(api) => {
                let started = Instant::now();
                add_missing_maps(&mut scan, source.maps.as_deref(), api, timings, events)?;
                checking = started.elapsed();
            }
            None => events(Event::Log(format!(
                "Checking maps missing from Songs needs the osu! API: {api_hint}; continuing without it"
            ))),
        }
    }
    let pp_failed = timings.time("pp", || {
        forwarded(events, |sender| {
            pp::fill_with(&osu_dir, &mut scan.replays, &|done, total| {
                let _ = sender.send((Step::Pp, done, total));
            })
        })
    });
    let with_pp = scan.replays.iter().filter(|r| r.pp.is_some()).count();
    events(Event::Log(format!(
        "{} replays read in {:.1} s, {with_pp} of the player's have a local beatmap and pp",
        scan.replay_files,
        (started.elapsed() - checking).as_secs_f64()
    )));
    if pp_failed > 0 {
        events(Event::Log(format!(
            "{pp_failed} beatmaps could not be loaded for pp"
        )));
    }
    if scan.replays.is_empty() && scan.other_player > 0 {
        events(Event::Log(format!(
            "none of the {} replays of osu!standard here are by {}: if you play under another name, pass it with --player",
            scan.other_player,
            printable(&player)
        )));
    }
    let mut local = timings.time("osu!.db", || local_maps(&osu_dir, events));
    if let Some(note) = stale_osu_db(&osu_dir, &scan) {
        events(Event::Log(note));
    }
    if let Some(path) = &source.map_table {
        local = timings.time("map table", || with_table(path, &scan, local, events));
    }
    let local_saved = osu_db_saved(&osu_dir).filter(|_| !local.is_empty());
    Ok(Read {
        local_saved,
        osu_dir,
        songs_dir,
        lazer_dir,
        scan,
        pp_failed,
        player: found_player,
        local,
    })
}

fn osu_db_saved(osu_dir: &Path) -> Option<i64> {
    let saved = std::fs::metadata(osu_dir.join("osu!.db"))
        .and_then(|meta| meta.modified())
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?;
    i64::try_from(saved.as_secs()).ok()
}

fn newest_stable_play(replays: &[osu_scans_core::ScannedReplay]) -> Option<i64> {
    replays
        .iter()
        .filter(|replay| !replay.header.is_lazer())
        .map(|replay| replay.header.unix_time())
        .max()
}

fn stale_osu_db(osu_dir: &Path, scan: &Scan) -> Option<String> {
    let saved_at = osu_db_saved(osu_dir)?;
    let newest = newest_stable_play(&scan.replays)?;
    if newest - saved_at <= OSU_DB_STALE_AFTER {
        return None;
    }
    let day = |at: i64| {
        jiff::Timestamp::from_second(at)
            .map(|time| time.strftime("%Y-%m-%d").to_string())
            .unwrap_or_default()
    };
    Some(format!(
        "osu!.db was last saved on {}, long before your newest replay from {}: osu! may not be saving it (old Wine versions do this), so statuses of unranked maps may be out of date",
        day(saved_at),
        day(newest)
    ))
}

fn with_table(
    path: &Path,
    scan: &Scan,
    local: MapCatalog,
    events: &mut dyn FnMut(Event),
) -> MapCatalog {
    let Some(table) = crate::map_table::load(path) else {
        return local;
    };
    let played = MapCatalog::from_table(
        &table,
        scan.replays
            .iter()
            .map(|replay| replay.header.beatmap_md5.as_str()),
    );
    events(Event::Log(format!(
        "the map table knows {} of the maps you played",
        played.len()
    )));
    played.with_fallback(&local)
}

pub(crate) fn local_maps(osu_dir: &Path, events: &mut dyn FnMut(Event)) -> MapCatalog {
    let path = osu_dir.join("osu!.db");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return MapCatalog::default(),
        Err(error) => {
            events(Event::Log(format!(
                "could not read osu!.db, so map statuses come only from the osu! API: {error}"
            )));
            return MapCatalog::default();
        }
    };
    match OsuDb::parse(&bytes) {
        Ok(db) => {
            let local = MapCatalog::from_osu_db(&db);
            events(Event::Log(format!(
                "osu!.db knows the status of {} maps",
                local.len()
            )));
            local
        }
        Err(error) => {
            events(Event::Log(format!(
                "could not read osu!.db, so map statuses come only from the osu! API: {error}"
            )));
            MapCatalog::default()
        }
    }
}

fn add_missing_maps(
    scan: &mut Scan,
    maps: Option<&Path>,
    api: &mut dyn Api,
    timings: &mut Timings,
    events: &mut dyn FnMut(Event),
) -> Result<()> {
    let cache_dir = setup::osu_cache_dir().context("cannot find a folder for the map cache")?;
    let catalog_path = catalog_file(maps);
    let mut catalog = open_catalog(catalog_path.as_deref())?;
    let md5s = missing_maps(&scan.replays, &catalog);
    if md5s.is_empty() {
        return Ok(());
    }
    let before = catalog.clone();
    events(Event::Log(format!(
        "{} maps missing from Songs could hold a lost play; each one not in the cache takes two requests at one per second",
        md5s.len()
    )));
    let report = timings.time("missing maps", || {
        fetch_missing(
            &md5s,
            &mut scan.replays,
            &mut catalog,
            &cache_dir,
            api,
            unix_now(),
            |done, total| {
                events(Event::Progress {
                    step: Step::MissingMaps,
                    done,
                    total,
                });
            },
        )
    });
    if let Some(path) = catalog_path.as_ref().filter(|_| catalog != before) {
        keep_catalog(&mut catalog, path)?;
    }
    let report = report.map_err(|error| match error {
        MissingError::Source(error) => anyhow::Error::new(error),
        other => anyhow::Error::new(other),
    })?;
    events(Event::Log(format!(
        "{} maps missing from Songs looked up: {} from the cache, {} downloaded, {} not on the server, {} changed since the replay",
        report.maps, report.cached, report.downloaded, report.not_found, report.mismatched
    )));
    Ok(())
}

pub fn load_catalog(
    maps: Option<&Path>,
    read: &Read,
    api: Option<&mut dyn Api>,
    api_hint: &str,
    now: i64,
    timings: &mut Timings,
    events: &mut dyn FnMut(Event),
) -> Result<MapCatalog> {
    let started = Instant::now();
    let catalog_path = catalog_file(maps);
    let mut catalog = open_catalog(catalog_path.as_deref())?;
    let wanted = maps::wanted(&read.scan.replays, &catalog, &read.local, read.local_saved);
    if !wanted.is_empty() {
        match api {
            Some(api) => {
                update_catalog(
                    &mut catalog,
                    catalog_path.as_deref(),
                    &wanted,
                    api,
                    now,
                    events,
                )?;
            }
            None => events(Event::Log(format!(
                "{} maps have no status yet; to fetch them from the osu! API, {api_hint}",
                wanted.len()
            ))),
        }
    }
    timings.add("map catalog", started.elapsed());
    Ok(catalog)
}

fn update_catalog(
    catalog: &mut MapCatalog,
    path: Option<&Path>,
    wanted: &[Wanted],
    api: &mut dyn Api,
    now: i64,
    events: &mut dyn FnMut(Event),
) -> Result<()> {
    let with_id = wanted.iter().filter(|w| w.beatmap_id.is_some()).count();
    let requests =
        with_id.div_ceil(api.batch_size()) + (wanted.len() - with_id).div_ceil(api.lookup_size());
    events(Event::Log(if api.shared() {
        format!(
            "asking the osu!Scans server about {} maps, about {requests} requests; maps it has not seen yet wait in its shared queue",
            wanted.len()
        )
    } else {
        format!(
            "asking the osu! API about {} maps, about {requests} requests at one per second",
            wanted.len()
        )
    }));
    let result = maps::fill(catalog, wanted, api, now, |done, total| {
        events(Event::Progress {
            step: Step::Catalog,
            done,
            total,
        });
    });
    if let Some(path) = path {
        keep_catalog(catalog, path)?;
    }
    let report = result?;
    events(Event::Log(format!(
        "{} maps found by id, {} by md5, {} played on an older version, {} not on the server",
        report.by_id, report.by_md5, report.outdated, report.not_found
    )));
    Ok(())
}

fn keep_catalog(catalog: &mut MapCatalog, path: &Path) -> Result<()> {
    if let Ok(saved) = MapCatalog::load(path) {
        catalog.merge_saved(saved);
    }
    catalog.save(path)?;
    Ok(())
}

pub fn refresh_statuses(
    maps: Option<&Path>,
    catalog: &mut MapCatalog,
    api: &mut dyn Api,
    now: i64,
    timings: &mut Timings,
    events: &mut dyn FnMut(Event),
) -> Result<usize> {
    let ids = maps::stale(catalog, now);
    if ids.is_empty() {
        return Ok(0);
    }
    let refreshed = timings.time("status refresh", || {
        maps::refresh(catalog, &ids, api, now, |done, total| {
            events(Event::Progress {
                step: Step::Refresh,
                done,
                total,
            });
        })
    });
    let changed = match refreshed {
        Ok(changed) => changed,
        Err(ApiError::LoginRequired) => return Err(ApiError::LoginRequired.into()),
        Err(error) => {
            events(Event::Log(format!(
                "Could not refresh map statuses: {}",
                printable(&error.to_string())
            )));
            return Ok(0);
        }
    };
    if let Some(path) = catalog_file(maps) {
        keep_catalog(catalog, &path)?;
    }
    events(Event::Log(format!(
        "asked again about {} maps whose status can change, {changed} changed",
        ids.len()
    )));
    Ok(changed)
}

pub fn find<'a>(scan: &'a Scan, catalog: &MapCatalog, timings: &mut Timings) -> Vec<LostScore<'a>> {
    timings.time("lost scores", || find_lost::find(&scan.replays, catalog))
}

pub fn lost(scan: &Scan, found: &[LostScore<'_>], catalog: &MapCatalog) -> Lost {
    Lost {
        total: found.len(),
        ranked: found.iter().filter(|l| l.status.gives_pp()).count(),
        rows: lost_rows(found, catalog),
        before_cutoff: scan
            .replays
            .iter()
            .filter(|replay| {
                replay.header.unix_time() < find_lost::SCORE_V1_END && !replay.header.is_lazer()
            })
            .count(),
    }
}

pub fn fill_set_ids(
    maps: Option<&Path>,
    found: &mut Lost,
    catalog: &mut MapCatalog,
    api: &mut dyn Api,
    events: &mut dyn FnMut(Event),
) -> Result<()> {
    let mut ids: Vec<u32> = found
        .rows
        .iter()
        .filter(|row| row.beatmapset_id.is_none())
        .filter(|row| {
            catalog
                .get(&row.beatmap_md5)
                .is_some_and(|info| info.status != MapStatus::Unknown)
        })
        .filter_map(|row| row.beatmap_id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(());
    }
    let sets = match maps::fill_set_ids(catalog, &ids, api) {
        Ok(sets) => sets,
        Err(ApiError::LoginRequired) => return Err(ApiError::LoginRequired.into()),
        Err(error) => {
            events(Event::Log(format!(
                "Could not get the beatmap sets of {} maps: {}",
                ids.len(),
                printable(&error.to_string())
            )));
            return Ok(());
        }
    };
    if sets.is_empty() {
        return Ok(());
    }
    if let Some(path) = catalog_file(maps) {
        keep_catalog(catalog, &path)?;
    }
    for row in &mut found.rows {
        if row.beatmapset_id.is_none() {
            row.beatmapset_id = row.beatmap_id.and_then(|id| sets.get(&id).copied());
        }
    }
    Ok(())
}

const NO_STATISTICS: &str =
    "The osu! API sent no statistics for this player; the Potential Top is left out";

pub fn coverage(replays: &[ScannedReplay], player: &Player) -> Option<Coverage> {
    let possible = crate::formulas::Losu.earliest()..=unix_now() + timeline::DAY;
    Some(timeline::coverage(replays, &player.playcounts, &possible))
}

pub fn history(
    osu_dir: &Path,
    replays: &[ScannedReplay],
    profile: crate::timeline::Profile<'_>,
    catalog: &MapCatalog,
    timings: &mut Timings,
    events: &mut dyn FnMut(Event),
) -> Option<crate::timeline::SavedTimeline> {
    let path = crate::cache::rated_file();
    let mut rated = path
        .as_deref()
        .map(crate::cache::load_rated)
        .unwrap_or_default();
    let built = timings.time("history", || {
        crate::timeline::history(
            osu_dir,
            replays,
            profile,
            catalog,
            &crate::formulas::Losu,
            unix_now(),
            &mut rated,
            &mut |done, total| {
                events(Event::Progress {
                    step: Step::Milestones,
                    done,
                    total,
                })
            },
        )
    });
    if let Some(path) = path
        && let Err(error) = crate::cache::save_rated(&path, &rated)
    {
        events(Event::Log(format!(
            "could not keep the rated pp for the next scan: {error:#}"
        )));
    }
    built
}

fn valid_loved(path: &Path) -> bool {
    losu_pp::Map::from_path(path).is_ok_and(|map| !map.two_b() && !map.broken_timing())
}

pub fn potential_top(
    api: &mut dyn Api,
    player: &Player,
    source: (&Path, &[ScannedReplay]),
    found: &[LostScore<'_>],
    catalog: &MapCatalog,
    timings: &mut Timings,
    events: &mut dyn FnMut(Event),
) -> Result<Option<PotentialResult>> {
    if player.pp.is_none() || player.accuracy.is_none() {
        events(Event::Log(NO_STATISTICS.to_owned()));
        return Ok(None);
    }
    potential(api, player, source, found, catalog, timings, events).map(Some)
}

pub fn saved(
    source: &Source,
    include_all: bool,
    player: &Player,
    mut found: Lost,
    mut top: Option<PotentialResult>,
) -> SavedScan {
    if let Some(top) = &top {
        let online: HashMap<u32, f64> = top
            .online
            .iter()
            .map(|row| (row.beatmap_id, row.pp))
            .collect();
        for row in &mut found.rows {
            if let Some(pp) = row.beatmap_id.and_then(|id| online.get(&id)) {
                row.counted_pp = Some(*pp);
            }
        }
    }
    if let Some(top) = top.as_mut() {
        crate::rows::mark_lost(&mut top.extras, &found.rows);
    }
    SavedScan {
        version: history::VERSION,
        made_at: unix_now(),
        player_id: player.id,
        player_name: player.names.first().cloned().unwrap_or_default(),
        include_all,
        check_missing: source.check_missing,
        lost: found.rows,
        lost_total: found.total,
        lost_ranked: found.ranked,
        potential: top,
        before_cutoff: Some(found.before_cutoff),
        timeline: None,
        restored_timeline: None,
        coverage: None,
        profile: crate::history::SavedProfile::of(player),
        missing: None,
    }
}

pub fn potential(
    api: &mut dyn Api,
    player: &Player,
    source: (&Path, &[ScannedReplay]),
    found: &[LostScore<'_>],
    catalog: &MapCatalog,
    timings: &mut Timings,
    events: &mut dyn FnMut(Event),
) -> Result<PotentialResult> {
    let (root, replays) = source;
    let (current_pp, current_accuracy) = player
        .pp
        .zip(player.accuracy)
        .context("the osu! API returned no statistics for this player")?;
    let lost = potential::lost_plays(found, catalog);
    let scores: Vec<Score> = timings
        .time("online top", || api.top(player.id))?
        .into_iter()
        .filter(|score| score.pp.is_some())
        .collect();
    finished(events, Step::OnlineTop);
    let online: Vec<Play> = scores
        .iter()
        .map(|score| Play {
            beatmap_id: score.beatmap.id,
            pp: score.pp.unwrap_or_default(),
            accuracy: score.accuracy * 100.0,
        })
        .collect();
    let lost_only: Vec<Play> = lost.iter().map(|(_, play)| *play).collect();
    let result = timings.time("potential top", || {
        potential::potential(&online, &lost_only, current_pp)
    });
    let extras = timings.time("unranked pp", || {
        let mut plays = unranked_pp::extra_plays(replays, catalog);
        plays.retain(|play| {
            play.extra != unranked_pp::Extra::Loved
                || replays[play.replay]
                    .beatmap
                    .as_ref()
                    .is_some_and(|map| valid_loved(&root.join(&map.path)))
        });
        let kept = unranked_pp::kept_plays(&plays, replays, catalog, found);
        extra_rows(&plays, &kept, replays, catalog, unix_now())
    });
    finished(events, Step::Potential);
    Ok(PotentialResult {
        current_pp,
        potential_pp: result.pp,
        current_accuracy,
        potential_accuracy: result.accuracy,
        global_rank: player.global_rank,
        lost_in_top: result.lost_in_top,
        extras_counted: true,
        rows: potential_rows(&result, &scores, found, &lost, catalog),
        online: online_rows(&scores),
        extras,
    })
}

#[cfg(test)]
mod tests {
    use osu_formats::{Mods, ReplayHeader};
    use osu_scans_core::ScannedReplay;

    #[test]
    fn loved_uses_the_same_odd_map_filter_as_stars() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("loved.osu");
        let sample = include_str!("../tests/fixtures/sample.osu");
        std::fs::write(&file, sample).unwrap();
        assert!(super::valid_loved(&file));
        std::fs::write(&file, sample.replace("333.333333333333", "0.1")).unwrap();
        assert!(!super::valid_loved(&file));
        std::fs::write(&file, sample.replace(",1333,", ",1000,")).unwrap();
        assert!(!super::valid_loved(&file));
    }

    fn played(version: i32, unix_time: i64) -> ScannedReplay {
        ScannedReplay {
            file_name: format!("{version}-{unix_time}.osr"),
            score_page: None,
            header: ReplayHeader {
                mode: 0,
                version,
                beatmap_md5: String::new(),
                player_name: String::new(),
                replay_md5: String::new(),
                count_300: 1,
                count_100: 0,
                count_50: 0,
                count_geki: 0,
                count_katu: 0,
                count_miss: 0,
                score: 1,
                max_combo: 1,
                perfect: false,
                mods: Mods::from_bits(0),
                timestamp_ticks: ReplayHeader::ticks_at(unix_time),
                lazer: None,
            },
            beatmap: None,
            pp: None,
        }
    }

    #[test]
    fn only_osu_stable_plays_tell_whether_osu_db_is_kept_up_to_date() {
        let replays = [
            played(20190906, 1_600_000_000),
            played(30_000_016, 1_800_000_000),
        ];
        assert_eq!(super::newest_stable_play(&replays), Some(1_600_000_000));
        assert_eq!(super::newest_stable_play(&replays[1..]), None);
    }
}
