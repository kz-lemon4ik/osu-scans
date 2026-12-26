use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use md5::{Digest, Md5};
use osu_formats::BeatmapMetadata;
use rayon::prelude::*;
use walkdir::WalkDir;

use crate::ScanError;
use crate::ticker::Ticker;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalBeatmap {
    pub path: PathBuf,
    pub metadata: BeatmapMetadata,
}

pub(crate) struct SongsIndex {
    pub(crate) beatmaps: HashMap<String, LocalBeatmap>,
    pub(crate) files: usize,
    pub(crate) unreadable: usize,
}

pub(crate) fn index_songs(
    osu_dir: &Path,
    songs_dir: &Path,
    lazer: LazerMaps,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> Result<SongsIndex, ScanError> {
    let mut paths = Vec::new();
    let mut unreadable = lazer.unreadable;
    for entry in WalkDir::new(songs_dir) {
        match entry {
            Ok(entry) => {
                if !entry.file_type().is_dir()
                    && entry.path().extension() == Some(OsStr::new("osu"))
                {
                    paths.push(entry.into_path());
                }
            }
            Err(error) if error.depth() == 0 => {
                return Err(ScanError {
                    path: songs_dir.to_path_buf(),
                    source: error.into(),
                });
            }
            Err(_) => unreadable += 1,
        }
    }
    Ok(index_paths(
        paths,
        lazer.paths,
        unreadable,
        Some(osu_dir),
        progress,
    ))
}

#[derive(Default)]
pub(crate) struct LazerMaps {
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) unreadable: usize,
}

pub(crate) fn index_paths(
    stable: Vec<PathBuf>,
    lazer: Vec<PathBuf>,
    mut unreadable: usize,
    base: Option<&Path>,
    progress: &(dyn Fn(usize, usize) + Sync),
) -> SongsIndex {
    let files = stable.len() + lazer.len();
    let ticker = Ticker::new(files, progress);
    let paths: Vec<(bool, PathBuf)> = stable
        .into_iter()
        .map(|path| (false, path))
        .chain(lazer.into_iter().map(|path| (true, path)))
        .collect();
    let mut hashed: Vec<_> = paths
        .into_par_iter()
        .filter_map(|(in_lazer, path)| {
            let hashed = fs::read(&path).ok().map(|data| {
                let md5 = hex(Md5::digest(&data).as_slice());
                (md5, BeatmapMetadata::parse(&data))
            });
            ticker.tick();
            hashed.map(|(md5, metadata)| (in_lazer, path, md5, metadata))
        })
        .collect();
    unreadable += files - hashed.len();
    hashed.sort_unstable_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    let mut beatmaps = HashMap::with_capacity(hashed.len());
    for (_, path, md5, metadata) in hashed {
        let path = match base.and_then(|base| path.strip_prefix(base).ok()) {
            Some(inside) => inside.to_path_buf(),
            None => path,
        };
        beatmaps
            .entry(md5)
            .or_insert(LocalBeatmap { path, metadata });
    }
    SongsIndex {
        beatmaps,
        files,
        unreadable,
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    bytes
        .iter()
        .flat_map(|&byte| {
            [
                DIGITS[usize::from(byte >> 4)],
                DIGITS[usize::from(byte & 0x0f)],
            ]
        })
        .map(char::from)
        .collect()
}

pub fn installed_maps(
    osu: &Path,
    songs: &Path,
) -> Result<HashMap<String, LocalBeatmap>, ScanError> {
    Ok(index_songs(osu, songs, LazerMaps::default(), &|_, _| {})?.beatmaps)
}
