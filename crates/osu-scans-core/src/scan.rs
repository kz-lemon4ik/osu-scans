use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::hash::{BuildHasherDefault, DefaultHasher, Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use osu_formats::{Outcome, ReplayError, ReplayHeader};
use rayon::prelude::*;
use thiserror::Error;

use crate::LocalBeatmap;
use crate::lazer_store;
use crate::score_id;
use crate::songs::{LazerMaps, index_paths, index_songs};
use crate::ticker::Ticker;

const STANDARD_MODE: u8 = 0;

#[derive(Debug)]
pub struct Scan {
    pub replay_files: usize,
    pub unreadable_replays: Vec<UnreadableReplay>,
    pub other_mode: usize,
    pub other_player: usize,
    pub unranked_mods: usize,
    pub failed: usize,
    pub other_server: usize,
    pub duplicates: usize,
    pub beatmap_files: usize,
    pub unreadable_beatmaps: usize,
    pub replays: Vec<ScannedReplay>,
    pub beatmaps: HashMap<String, LocalBeatmap>,
    pub timings: ScanTimings,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct ScanTimings {
    pub songs: Duration,
    pub replays: Duration,
}

#[derive(Clone, Debug)]
pub struct ScannedReplay {
    pub file_name: String,
    pub score_page: Option<String>,
    pub header: ReplayHeader,
    pub beatmap: Option<LocalBeatmap>,
    pub pp: Option<f64>,
}

#[derive(Debug)]
pub struct UnreadableReplay {
    pub file_name: String,
    pub error: ReplayReadError,
}

#[derive(Debug, Error)]
pub enum ReplayReadError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Format(#[from] ReplayError),
}

#[derive(Debug, Error)]
#[error("cannot read {}", .path.display())]
pub struct ScanError {
    pub path: PathBuf,
    pub source: io::Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Songs,
    Replays,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Folders<'a> {
    pub osu: Option<(&'a Path, &'a Path)>,
    pub lazer: Option<&'a Path>,
    pub player_id: Option<u32>,
}

pub fn scan(osu_dir: &Path, songs_dir: &Path, players: &[String]) -> Result<Scan, ScanError> {
    scan_with(osu_dir, songs_dir, players, &|_, _, _| {})
}

pub fn scan_with(
    osu_dir: &Path,
    songs_dir: &Path,
    players: &[String],
    progress: &(dyn Fn(Stage, usize, usize) + Sync),
) -> Result<Scan, ScanError> {
    let folders = Folders {
        osu: Some((osu_dir, songs_dir)),
        ..Folders::default()
    };
    scan_folders(folders, players, progress)
}

pub fn scan_folders(
    folders: Folders<'_>,
    players: &[String],
    progress: &(dyn Fn(Stage, usize, usize) + Sync),
) -> Result<Scan, ScanError> {
    let started = Instant::now();
    let mut replay_paths: Vec<(bool, PathBuf)> = Vec::new();
    if let Some((osu_dir, _)) = folders.osu {
        replay_paths.extend(
            list_replays(&osu_dir.join("Data").join("r"))?
                .into_iter()
                .map(|path| (false, path)),
        );
    }
    let lazer_dir = folders
        .lazer
        .map(|dir| std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf()));
    let lazer_files = lazer_dir.as_deref().map(lazer_store::list).transpose()?;
    if let Some(found) = &lazer_files {
        replay_paths.extend(found.replays.iter().map(|path| (true, path.clone())));
    }
    let listed = started.elapsed();
    let started = Instant::now();
    let report_songs = |done, total| progress(Stage::Songs, done, total);
    let lazer_maps = lazer_files.map_or_else(LazerMaps::default, |found| LazerMaps {
        paths: found.beatmaps,
        unreadable: found.unreadable,
    });
    let songs = match folders.osu {
        Some((osu_dir, songs_dir)) => index_songs(osu_dir, songs_dir, lazer_maps, &report_songs)?,
        None => index_paths(
            Vec::new(),
            lazer_maps.paths,
            lazer_maps.unreadable,
            None,
            &report_songs,
        ),
    };
    let songs_took = started.elapsed();
    let started = Instant::now();
    let report_replays = |done, total| progress(Stage::Replays, done, total);
    let replay_paths_len = replay_paths.len();
    let replay_ticker = Ticker::new(replay_paths_len, &report_replays);
    let parsed: Vec<_> = replay_paths
        .into_par_iter()
        .map(|(in_lazer, path)| {
            let file_name = if in_lazer {
                lazer_store::replay_name(&path)
            } else {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            };
            let header = read_header(&path);
            let key = header
                .as_ref()
                .ok()
                .filter(|(h, _)| h.replay_md5 != osu_formats::scores::RESTORED)
                .map(|(header, _)| key_of(header));
            replay_ticker.tick();
            (file_name, header, key, in_lazer)
        })
        .collect();
    let mut kept: HashMap<u64, usize, BuildHasherDefault<PlayKeyHasher>> =
        HashMap::with_capacity_and_hasher(replay_paths_len, BuildHasherDefault::default());
    for (index, (file_name, _, key, in_lazer)) in parsed.iter().enumerate() {
        let Some(key) = key else {
            continue;
        };
        kept.entry(*key)
            .and_modify(|best| {
                let (best_name, _, _, best_in_lazer) = &parsed[*best];
                if (in_lazer, file_name) < (best_in_lazer, best_name) {
                    *best = index;
                }
            })
            .or_insert(index);
    }

    let wanted: Vec<String> = players
        .iter()
        .map(|name| name.trim().to_lowercase())
        .collect();
    let mut report = Scan {
        replay_files: parsed.len(),
        unreadable_replays: Vec::new(),
        other_mode: 0,
        other_player: 0,
        unranked_mods: 0,
        failed: 0,
        other_server: 0,
        duplicates: 0,
        beatmap_files: songs.files,
        unreadable_beatmaps: songs.unreadable,
        replays: Vec::new(),
        beatmaps: HashMap::new(),
        timings: ScanTimings::default(),
    };
    for (index, (file_name, header, key, _)) in parsed.into_iter().enumerate() {
        match header {
            Err(error) => report
                .unreadable_replays
                .push(UnreadableReplay { file_name, error }),
            Ok(_) if key.is_some_and(|key| kept.get(&key) != Some(&index)) => {
                report.duplicates += 1
            }
            Ok((header, _)) if header.replay_md5 == osu_formats::scores::RESTORED => continue,
            Ok((header, _)) if header.mode != STANDARD_MODE => report.other_mode += 1,
            Ok((header, _)) if !belongs(&header, &wanted, folders.player_id) => {
                report.other_player += 1
            }
            Ok((header, _)) if !ranked(&header) => report.unranked_mods += 1,
            Ok((header, outcome))
                if score_id::from_another_server(outcome.online_id, header.unix_time()) =>
            {
                report.other_server += 1
            }
            Ok((header, outcome)) if failed(&header, outcome) => report.failed += 1,
            Ok((header, outcome)) => {
                let beatmap = songs.beatmaps.get(&header.beatmap_md5).cloned();
                report.replays.push(ScannedReplay {
                    file_name,
                    score_page: page_of(&header, outcome),
                    header,
                    beatmap,
                    pp: None,
                });
            }
        }
    }
    report.beatmaps = songs.beatmaps;
    report.replays.sort_unstable_by(|a, b| {
        (a.header.timestamp_ticks, &a.file_name).cmp(&(b.header.timestamp_ticks, &b.file_name))
    });
    report
        .unreadable_replays
        .sort_unstable_by(|a, b| a.file_name.cmp(&b.file_name));
    report.timings = ScanTimings {
        songs: songs_took,
        replays: listed + started.elapsed(),
    };
    Ok(report)
}

#[derive(Default)]
struct PlayKeyHasher(u64);

impl Hasher for PlayKeyHasher {
    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(*byte);
        }
    }

    fn write_u64(&mut self, key: u64) {
        self.0 = key;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

fn key_of(header: &ReplayHeader) -> u64 {
    let mut hasher = DefaultHasher::new();
    (
        &header.beatmap_md5,
        header.timestamp_ticks,
        header.score,
        &header.player_name,
        header.mode,
        header.mods.bits(),
        header.max_combo,
    )
        .hash(&mut hasher);
    hasher.finish()
}

fn belongs(header: &ReplayHeader, wanted: &[String], player_id: Option<u32>) -> bool {
    let set_by = header
        .lazer
        .as_ref()
        .and_then(|info| info.user_id)
        .filter(|id| *id > 1);
    match (set_by, player_id) {
        (Some(set_by), Some(player)) => set_by == player,
        _ => wanted.contains(&header.player_name.trim().to_lowercase()),
    }
}

fn ranked(header: &ReplayHeader) -> bool {
    header.mods.is_ranked_in_standard() && header.lazer.as_ref().is_none_or(|info| info.is_ranked())
}

fn page_of(header: &ReplayHeader, outcome: Outcome) -> Option<String> {
    match &header.lazer {
        Some(info) if info.online_id > 0 => Some(info.online_id.to_string()),
        Some(_) => None,
        None => score_id::page(outcome.online_id, header.unix_time()),
    }
}

fn list_replays(dir: &Path) -> Result<Vec<PathBuf>, ScanError> {
    let error = |source| ScanError {
        path: dir.to_path_buf(),
        source,
    };
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir).map_err(error)? {
        let path = entry.map_err(error)?.path();
        if path.extension() == Some(OsStr::new("osr")) {
            paths.push(path);
        }
    }
    Ok(paths)
}

fn read_header(path: &Path) -> Result<(ReplayHeader, Outcome), ReplayReadError> {
    Ok(ReplayHeader::parse_with_outcome(&fs::read(path)?)?)
}

const NO_FAIL: u32 = 1;

fn failed(header: &ReplayHeader, outcome: Outcome) -> bool {
    match &header.lazer {
        Some(info) => info.failed(),
        None => outcome.life_ran_out && outcome.online_id == 0 && header.mods.bits() & NO_FAIL == 0,
    }
}
