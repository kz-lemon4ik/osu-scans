use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use walkdir::WalkDir;

use crate::ScanError;

pub const PREFIX: &str = "lazer/";
const FILES: &str = "files";
const SNIFFED: usize = 40;
const PARALLEL_FROM: usize = 256;
const BEATMAP: &[u8] = b"osu file format v";
const BOM: &[u8] = b"\xef\xbb\xbf";
const OLDEST_REPLAY: i32 = 20_000_000;
const NEWEST_REPLAY: i32 = 39_999_999;
const HASH_LEN: usize = 64;

#[derive(Debug, Default)]
pub(crate) struct LazerFiles {
    pub(crate) replays: Vec<PathBuf>,
    pub(crate) beatmaps: Vec<PathBuf>,
    pub(crate) unreadable: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Replay,
    Beatmap,
    Other,
}

pub fn is_lazer_dir(dir: &Path) -> bool {
    dir.join(FILES).is_dir() && dir.join("client.realm").is_file()
}

pub fn replay_name(path: &Path) -> String {
    let hash = path.file_name().unwrap_or_default().to_string_lossy();
    format!("{PREFIX}{hash}")
}

pub fn replay_path(lazer_dir: &Path, name: &str) -> Option<PathBuf> {
    file_path(lazer_dir, name.strip_prefix(PREFIX)?)
}

pub fn file_path(lazer_dir: &Path, hash: &str) -> Option<PathBuf> {
    if hash.len() != HASH_LEN || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(
        lazer_dir
            .join(FILES)
            .join(&hash[..1])
            .join(&hash[..2])
            .join(hash),
    )
}

pub(crate) fn list(dir: &Path) -> Result<LazerFiles, ScanError> {
    let files = dir.join(FILES);
    let mut paths = Vec::new();
    let mut unreadable = 0;
    for entry in WalkDir::new(&files).min_depth(3).max_depth(3) {
        match entry {
            Ok(entry) if entry.file_type().is_file() => paths.push(entry.into_path()),
            Ok(_) => {}
            Err(error) if error.depth() == 0 => {
                return Err(ScanError {
                    path: files,
                    source: error.into(),
                });
            }
            Err(_) => unreadable += 1,
        }
    }
    let sniffed = |path: PathBuf| {
        let kind = sniff(&path);
        (path, kind)
    };
    let sorted: Vec<(PathBuf, Option<Kind>)> = if paths.len() < PARALLEL_FROM {
        paths.into_iter().map(sniffed).collect()
    } else {
        paths.into_par_iter().map(sniffed).collect()
    };
    let mut found = LazerFiles {
        unreadable,
        ..LazerFiles::default()
    };
    for (path, kind) in sorted {
        match kind {
            Some(Kind::Replay) => found.replays.push(path),
            Some(Kind::Beatmap) => found.beatmaps.push(path),
            Some(Kind::Other) => {}
            None => found.unreadable += 1,
        }
    }
    found.replays.sort();
    found.beatmaps.sort();
    Ok(found)
}

fn sniff(path: &Path) -> Option<Kind> {
    let mut head = [0u8; SNIFFED];
    let mut file = File::open(path).ok()?;
    let mut read = 0;
    while read < SNIFFED {
        match file.read(&mut head[read..]) {
            Ok(0) => break,
            Ok(count) => read += count,
            Err(_) => return None,
        }
    }
    Some(kind_of(&head[..read]))
}

fn kind_of(head: &[u8]) -> Kind {
    let text = head.strip_prefix(BOM).unwrap_or(head);
    if text.starts_with(BEATMAP) {
        return Kind::Beatmap;
    }
    if head.len() >= 7 && head[0] <= 3 && head[5] == 0x0b && head[6] == 32 {
        let version = i32::from_le_bytes([head[1], head[2], head[3], head[4]]);
        if (OLDEST_REPLAY..=NEWEST_REPLAY).contains(&version) {
            return Kind::Replay;
        }
    }
    Kind::Other
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{Kind, is_lazer_dir, kind_of, list, replay_name, replay_path};

    const HASH: &str = "35a277c4a9561b2cbe4cd0de3b3da9b6c6f97a1b2f0a2c9e3a1f7d4c2b8e6f01";

    fn replay_head(version: i32) -> Vec<u8> {
        let mut head = vec![0];
        head.extend(version.to_le_bytes());
        head.extend([0x0b, 32]);
        head.extend(b"0123456789abcdef0123456789abcdef");
        head
    }

    fn store(dir: &std::path::Path, hash: &str, data: &[u8]) {
        let folder = dir.join("files").join(&hash[..1]).join(&hash[..2]);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(hash), data).unwrap();
    }

    #[test]
    fn replays_and_beatmaps_are_told_apart_by_their_first_bytes() {
        assert!(kind_of(&replay_head(30_000_019)) == Kind::Replay);
        assert!(kind_of(&replay_head(20_190_906)) == Kind::Replay);
        assert!(kind_of(b"osu file format v14\r\n") == Kind::Beatmap);
        assert!(kind_of(b"\xef\xbb\xbfosu file format v5\n") == Kind::Beatmap);
        for other in [
            &b"ID3\x03\x00\x00\x00\x00\x00\x00\x00"[..],
            b"\x89PNG\r\n\x1a\n",
            b"[General]\nName: skin",
            &replay_head(1_000)[..],
            &replay_head(40_000_000)[..],
            b"",
        ] {
            assert!(kind_of(other) == Kind::Other);
        }
        let mut taiko = replay_head(30_000_019);
        taiko[0] = 1;
        assert!(kind_of(&taiko) == Kind::Replay);
    }

    #[test]
    fn the_store_is_walked_three_levels_deep() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("files")).unwrap();
        fs::write(dir.path().join("client.realm"), b"realm").unwrap();
        assert!(is_lazer_dir(dir.path()));
        store(dir.path(), HASH, &replay_head(30_000_019));
        let map = format!("b{}", &HASH[1..]);
        store(dir.path(), &map, b"osu file format v14\n[General]\n");
        let audio = format!("c{}", &HASH[1..]);
        store(dir.path(), &audio, b"ID3\x03 music");
        fs::write(
            dir.path().join("files").join("stray.osr"),
            replay_head(30_000_019),
        )
        .unwrap();
        let found = list(dir.path()).unwrap();
        assert_eq!(found.replays.len(), 1);
        assert_eq!(found.beatmaps.len(), 1);
        assert_eq!(found.unreadable, 0);
        assert_eq!(replay_name(&found.replays[0]), format!("lazer/{HASH}"));
        assert_eq!(
            replay_path(dir.path(), &format!("lazer/{HASH}")).unwrap(),
            found.replays[0]
        );
    }

    #[test]
    fn only_names_of_the_store_lead_into_it() {
        let dir = std::path::Path::new("/data/osu");
        for name in [
            "lazer/../../etc/passwd",
            "lazer/abc",
            "lazer/",
            &format!("{HASH}.osr"),
            &format!("lazer/{}", HASH.to_uppercase().replace('3', "/")),
        ] {
            assert_eq!(replay_path(dir, name), None, "{name}");
        }
    }

    #[test]
    fn a_folder_without_files_and_the_database_is_not_lazer() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_lazer_dir(dir.path()));
        fs::create_dir_all(dir.path().join("files")).unwrap();
        assert!(!is_lazer_dir(dir.path()));
    }
}
