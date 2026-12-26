use std::collections::HashSet;
use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::Result;
use osu_scans_core::map_table::MapTable;
use osu_scans_core::missing::{MissingSet, md5_hex};
use sha2::{Digest, Sha256};

pub const MIRRORS: [&str; 5] = [
    "https://catboy.best/d/",
    "https://mirror.hinamizawa.ai/api/v1/hinai/d/",
    "https://osu.direct/api/d/",
    "https://beatconnect.io/b/",
    "https://dl.sayobot.cn/beatmaps/download/full/",
];

const ARCHIVE_LIMIT: u64 = 512 * 1024 * 1024;
const MAX_MAP_TEXT: u64 = 1024 * 1024;
const MAP_LIMIT: u64 = 32 * 1024 * 1024;
const LONGEST_WAIT: u64 = 120;
const FAILURE_LIMIT: usize = 3;
const DEFAULT_WAIT: u64 = 60;
const NAME_LIMIT: usize = 120;
const UNPACKED_LIMIT: u64 = 1024 * 1024 * 1024;
const ENTRY_LIMIT: usize = 5_000;

#[derive(Clone, Copy, Debug)]
struct Limits {
    bytes: u64,
    entries: usize,
}

pub fn host(base: &'static str) -> &'static str {
    let rest = base.strip_prefix("https://").unwrap_or(base);
    let name = rest.split('/').next().unwrap_or(rest);
    name.strip_prefix("mirror.")
        .or_else(|| name.strip_prefix("dl."))
        .unwrap_or(name)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skip {
    NotThere,
    OtherVersions,
    NoAnswer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    Trying {
        host: &'static str,
        after: Option<(&'static str, Skip)>,
    },
    Busy {
        host: &'static str,
        seconds: u64,
    },
    Done(Fetched),
}

#[derive(Debug)]
pub enum Answer {
    Archive(Vec<u8>),
    Wait(u64),
    Gone,
}

pub trait Mirror {
    fn fetch(&mut self, url: &str) -> Result<Answer>;
}

impl Mirror for ureq::Agent {
    fn fetch(&mut self, url: &str) -> Result<Answer> {
        let mut response = self
            .get(url)
            .config()
            .http_status_as_error(false)
            .build()
            .call()?;
        let status = response.status().as_u16();
        if status == 429 || status == 503 {
            let wait = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse().ok())
                .unwrap_or(DEFAULT_WAIT);
            return Ok(Answer::Wait(wait));
        }
        if !(200..300).contains(&status) {
            return Ok(Answer::Gone);
        }
        Ok(Answer::Archive(
            response
                .body_mut()
                .with_config()
                .limit(ARCHIVE_LIMIT)
                .read_to_vec()?,
        ))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fetched {
    Saved(PathBuf),
    Present,
    Stopped,
    NotOnMirrors,
    WrongMaps,
    Failed(String),
}

pub fn sets_in(folder: &Path) -> HashSet<u32> {
    let Ok(entries) = fs::read_dir(folder) else {
        return HashSet::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let digits = name.len() - name.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            let rest = &name[digits..];
            (digits > 0 && (rest.is_empty() || rest.starts_with([' ', '_', '.'])))
                .then(|| name[..digits].parse().ok())
                .flatten()
        })
        .collect()
}

type LocalTable = LazyLock<Option<MapTable>>;

fn local_table() -> LocalTable {
    LazyLock::new(|| crate::map_table::table_file().and_then(|path| crate::map_table::load(&path)))
}

fn holds_any(osz: &[u8], set: &MissingSet, table: &LocalTable) -> bool {
    let Ok(mut archive) = zip::ZipArchive::new(Cursor::new(osz)) else {
        return false;
    };
    if archive.len() > ENTRY_LIMIT {
        return false;
    }
    (0..archive.len()).any(|index| {
        let Ok(entry) = archive.by_index(index) else {
            return false;
        };
        let map = entry
            .name()
            .is_ok_and(|name| name.to_ascii_lowercase().ends_with(".osu"));
        if !map || entry.size() > MAP_LIMIT {
            return false;
        }
        let mut bytes = Vec::new();
        if entry.take(MAP_LIMIT + 1).read_to_end(&mut bytes).is_err()
            || bytes.len() as u64 > MAP_LIMIT
        {
            return false;
        }
        if !set.md5s.is_empty() && set.md5s.contains(&md5_hex(&bytes)) {
            return true;
        }
        if set.beatmap_ids.is_empty() {
            return false;
        }
        let meta = osu_formats::BeatmapMetadata::parse(&bytes);
        let group = meta.beatmapset_id.filter(|id| *id != 0);
        let difficulty = meta.beatmap_id.filter(|id| *id != 0);
        if group.is_some_and(|id| id != set.set_id)
            || difficulty.is_some_and(|id| !set.beatmap_ids.contains(&id))
        {
            return false;
        }
        if group.is_some() && difficulty.is_some() {
            return true;
        }
        table
            .as_ref()
            .and_then(|index| index.get(&md5_hex(&bytes)))
            .is_some_and(|map| {
                map.beatmapset_id == set.set_id
                    && set.beatmap_ids.contains(&map.beatmap_id)
                    && difficulty.is_none_or(|id| id == map.beatmap_id)
            })
    })
}

pub fn background_name(map: &str) -> Option<String> {
    let mut events = false;
    for line in map.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            events = line.eq_ignore_ascii_case("[Events]");
            continue;
        }
        if !events || line.starts_with("//") {
            continue;
        }
        let mut fields = line.splitn(4, ',');
        let kind = fields.next().unwrap_or_default().trim();
        if !(kind == "0" || kind.eq_ignore_ascii_case("Background")) {
            continue;
        }
        if fields.next().map(str::trim) != Some("0") {
            continue;
        }
        let name = fields
            .next()
            .unwrap_or_default()
            .trim()
            .trim_matches('"')
            .trim();
        if !name.is_empty() {
            return Some(name.to_owned());
        }
    }
    None
}

fn archive_background(archive: &mut zip::ZipArchive<Cursor<&[u8]>>) -> Option<String> {
    let mut left = MAX_MAP_TEXT;
    for i in 0..archive.len() {
        let entry = archive.by_index(i).ok()?;
        let path = entry.enclosed_name()?;
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("osu"))
        {
            continue;
        }
        let mut bytes = Vec::new();
        let size = entry.take(left).read_to_end(&mut bytes).ok()? as u64;
        if let Some(name) = background_name(&String::from_utf8_lossy(&bytes)) {
            return Some(
                path.parent()?
                    .join(name)
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
        left -= size;
        if left == 0 {
            break;
        }
    }
    None
}

fn remember_background(cache: &Path, id: u32, hash: &str) -> std::io::Result<()> {
    let dir = cache.join("lazer");
    fs::create_dir_all(&dir)?;
    osu_scans_core::files::write_atomic(&dir.join(id.to_string()), hash.as_bytes())
}

pub fn lazer_background(cache: &Path, library: &Path, id: u32) -> Option<PathBuf> {
    let digest = fs::read_to_string(cache.join("lazer").join(id.to_string())).ok()?;
    osu_scans_core::lazer_store::file_path(library, &digest)
}

fn read_background(mut reader: impl Read) -> std::io::Result<(u64, String)> {
    let mut digest = Sha256::new();
    let mut size = 0;
    let mut buffer = [0; 16384];
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
        size += n as u64;
    }
    let hash = digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok((size, hash))
}

fn map_metadata(archive: &mut zip::ZipArchive<Cursor<&[u8]>>) -> Option<(String, String)> {
    for index in 0..archive.len() {
        let Ok(entry) = archive.by_index(index) else {
            continue;
        };
        let map = entry
            .name()
            .is_ok_and(|name| name.to_ascii_lowercase().ends_with(".osu"));
        if !map || entry.size() > MAP_LIMIT {
            continue;
        }
        let mut bytes = Vec::new();
        if entry.take(MAP_LIMIT).read_to_end(&mut bytes).is_err() {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let value = |key: &str| {
            text.lines()
                .find_map(|line| line.strip_prefix(key))
                .map(|value| value.trim().to_owned())
                .unwrap_or_default()
        };
        return Some((value("Artist:"), value("Title:")));
    }
    None
}

fn clean(name: &str) -> String {
    let kept: String = name
        .chars()
        .filter(|c| !c.is_control() && !"<>:\"/\\|?*".contains(*c))
        .collect();
    let squeezed = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = squeezed
        .trim_end_matches(['.', ' '])
        .chars()
        .take(NAME_LIMIT)
        .collect();
    short.trim_end_matches(['.', ' ']).to_owned()
}

fn folder_name(set_id: u32, archive: &mut zip::ZipArchive<Cursor<&[u8]>>) -> String {
    match map_metadata(archive) {
        Some((artist, title)) if !(artist.is_empty() && title.is_empty()) => {
            clean(&format!("{set_id} {artist} - {title}"))
        }
        _ => set_id.to_string(),
    }
}

fn extract(
    archive: &mut zip::ZipArchive<Cursor<&[u8]>>,
    part: &Path,
    limits: Limits,
) -> Result<()> {
    if archive.len() > limits.entries {
        anyhow::bail!(
            "the archive holds {} files, more than {}",
            archive.len(),
            limits.entries
        );
    }
    fs::create_dir_all(part)?;
    let mut left = limits.bytes;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let Some(relative) = entry.enclosed_name() else {
            continue;
        };
        let path = part.join(relative);
        if entry.is_dir() {
            fs::create_dir_all(&path)?;
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut file = fs::File::create(&path)?;
        let copied = std::io::copy(&mut (&mut entry).take(left + 1), &mut file)?;
        if copied > left {
            anyhow::bail!(
                "the archive unpacks to more than {} MB",
                limits.bytes / (1024 * 1024)
            );
        }
        left -= copied;
    }
    Ok(())
}

fn unpack_within(bytes: &[u8], folder: &Path, set_id: u32, limits: Limits) -> Result<PathBuf> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    let target = folder.join(folder_name(set_id, &mut archive));
    let part = tempfile::Builder::new()
        .prefix(&format!(".{set_id}-"))
        .tempdir_in(folder)?;
    extract(&mut archive, part.path(), limits)?;
    anyhow::ensure!(!target.try_exists()?, "the destination already exists");
    fs::rename(part.path(), &target)?;
    Ok(target)
}

fn unpack(bytes: &[u8], folder: &Path, set_id: u32) -> Result<PathBuf> {
    unpack_within(
        bytes,
        folder,
        set_id,
        Limits {
            bytes: UNPACKED_LIMIT,
            entries: ENTRY_LIMIT,
        },
    )
}

pub fn fetch_set(
    set: &MissingSet,
    folder: &Path,
    mirror: &mut dyn Mirror,
    stop: &AtomicBool,
    wait: &mut dyn FnMut(u64),
    progress: &mut dyn FnMut(Progress),
) -> Fetched {
    fetch_set_with(
        set,
        Destination::Songs(folder),
        mirror,
        stop,
        wait,
        progress,
        &local_table(),
    )
}

#[derive(Clone, Copy)]
pub enum Destination<'a> {
    Songs(&'a Path),
    Lazer(&'a Path),
}

impl Destination<'_> {
    fn install(self, bytes: &[u8], id: u32) -> Result<PathBuf> {
        match self {
            Self::Songs(dir) => unpack(bytes, dir, id),
            Self::Lazer(dir) => {
                use std::io::Write;
                let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
                let background = archive_background(&mut archive);
                let mut hash = None;
                let mut remaining = UNPACKED_LIMIT;
                for i in 0..archive.len() {
                    let mut entry = archive.by_index(i)?;
                    anyhow::ensure!(
                        entry.enclosed_name().is_some() && !entry.is_symlink(),
                        "Unsafe archive entry"
                    );
                    let matches = hash.is_none()
                        && background.as_ref().is_some_and(|bg| {
                            entry
                                .name()
                                .is_ok_and(|name| name.replace('\\', "/").eq_ignore_ascii_case(bg))
                        });
                    let mut reader = (&mut entry).take(remaining + 1);
                    let size = if matches {
                        let (size, digest) = read_background(reader)?;
                        hash = Some(digest);
                        size
                    } else {
                        std::io::copy(&mut reader, &mut std::io::sink())?
                    };
                    remaining = remaining
                        .checked_sub(size)
                        .ok_or_else(|| anyhow::anyhow!("Archive too large"))?;
                }
                let path = dir.join(format!("{id}.osz"));
                let mut file = tempfile::NamedTempFile::new_in(dir)?;
                file.write_all(bytes)?;
                file.persist_noclobber(&path)?;
                if let Some(hash) = hash
                    && let Some(cache) = crate::cache::covers_dir()
                {
                    let _ = remember_background(&cache, id, &hash);
                }
                Ok(path)
            }
        }
    }
}

fn fetch_set_with(
    set: &MissingSet,
    destination: Destination<'_>,
    mirror: &mut dyn Mirror,
    stop: &AtomicBool,
    wait: &mut dyn FnMut(u64),
    progress: &mut dyn FnMut(Progress),
    table: &LocalTable,
) -> Fetched {
    let mut wrong = false;
    let mut failure = None;
    let mut after = None;
    for base in MIRRORS {
        if stop.load(Ordering::Relaxed) {
            return Fetched::Stopped;
        }
        let host = host(base);
        progress(Progress::Trying {
            host,
            after: after.take(),
        });
        let url = format!("{base}{}", set.set_id);
        let mut waited = false;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Fetched::Stopped;
            }
            match mirror.fetch(&url) {
                Ok(Answer::Archive(bytes)) => {
                    if !holds_any(&bytes, set, table) {
                        wrong = true;
                        after = Some((host, Skip::OtherVersions));
                        break;
                    }
                    return match destination.install(&bytes, set.set_id) {
                        Ok(path) => Fetched::Saved(path),
                        Err(error) => {
                            Fetched::Failed(format!("cannot save set {}: {error}", set.set_id))
                        }
                    };
                }
                Ok(Answer::Wait(seconds)) if !waited => {
                    let seconds = seconds.min(LONGEST_WAIT);
                    progress(Progress::Busy { host, seconds });
                    wait(seconds);
                    waited = true;
                }
                Ok(Answer::Wait(_) | Answer::Gone) => {
                    after = Some((host, Skip::NotThere));
                    break;
                }
                Err(error) => {
                    failure = Some(error.to_string());
                    after = Some((host, Skip::NoAnswer));
                    break;
                }
            }
        }
    }
    match (wrong, failure) {
        (true, _) => Fetched::WrongMaps,
        (false, Some(reason)) => Fetched::Failed(reason),
        (false, None) => Fetched::NotOnMirrors,
    }
}

pub fn fetch_sets(
    sets: &[MissingSet],
    folder: &Path,
    workers: usize,
    stop: &AtomicBool,
    mirror: &(dyn Fn() -> Box<dyn Mirror> + Sync),
    report: &(dyn Fn(usize, Progress) + Sync),
) -> Vec<Fetched> {
    deliver(
        sets,
        Destination::Songs(folder),
        workers,
        stop,
        mirror,
        report,
    )
}

pub fn deliver(
    sets: &[MissingSet],
    destination: Destination<'_>,
    workers: usize,
    stop: &AtomicBool,
    mirror: &(dyn Fn() -> Box<dyn Mirror> + Sync),
    report: &(dyn Fn(usize, Progress) + Sync),
) -> Vec<Fetched> {
    let table = local_table();
    let kept = match destination {
        Destination::Songs(dir) => sets_in(dir),
        Destination::Lazer(_) => HashSet::new(),
    };
    let results: Mutex<Vec<Option<Fetched>>> = Mutex::new(vec![None; sets.len()]);
    let next = AtomicUsize::new(0);
    let failures = AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..workers.max(1) {
            scope.spawn(|| {
                let mut source = mirror();
                while !stop.load(Ordering::Relaxed) {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(set) = sets.get(index) else {
                        break;
                    };
                    let fetched = if kept.contains(&set.set_id) {
                        Fetched::Present
                    } else {
                        fetch_set_with(
                            set,
                            destination,
                            source.as_mut(),
                            stop,
                            &mut |seconds| {
                                for _ in 0..seconds {
                                    if stop.load(Ordering::Relaxed) {
                                        break;
                                    }
                                    thread::sleep(Duration::from_secs(1));
                                }
                            },
                            &mut |progress| report(index, progress),
                            &table,
                        )
                    };
                    match &fetched {
                        Fetched::Failed(_) => {
                            if failures.fetch_add(1, Ordering::Relaxed) + 1 >= FAILURE_LIMIT {
                                stop.store(true, Ordering::Relaxed);
                            }
                        }
                        Fetched::Saved(_) | Fetched::NotOnMirrors | Fetched::WrongMaps => {
                            failures.store(0, Ordering::Relaxed)
                        }
                        Fetched::Present | Fetched::Stopped => (),
                    }
                    report(index, Progress::Done(fetched.clone()));
                    if let Ok(mut results) = results.lock() {
                        results[index] = Some(fetched);
                    }
                }
            });
        }
    });
    results
        .into_inner()
        .unwrap_or_default()
        .into_iter()
        .map(|fetched| fetched.unwrap_or(Fetched::Stopped))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io::{Cursor, Write};
    use std::sync::atomic::{AtomicBool, Ordering};

    use anyhow::{Result, bail};
    use osu_scans_core::missing::{MissingSet, md5_hex};
    use zip::write::SimpleFileOptions;

    use super::{
        Answer, Fetched, Limits, MIRRORS, Mirror, Progress, Skip, fetch_set, fetch_sets, host,
        sets_in, unpack_within,
    };

    const MAP: &[u8] = b"osu file format v14\n\n[Metadata]\nTitle:Title\nArtist:Artist\nCreator:Mapper\nVersion:Insane\n";

    fn osz(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in files {
            writer
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(bytes).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn played(set_id: u32, map: &[u8]) -> MissingSet {
        MissingSet {
            set_id,
            beatmap_ids: Vec::new(),
            md5s: vec![md5_hex(map)],
            plays: 1,
        }
    }

    struct Answers {
        asked: RefCell<Vec<String>>,
        answers: RefCell<Vec<Result<Answer>>>,
    }

    impl Answers {
        fn new(answers: Vec<Result<Answer>>) -> Self {
            Self {
                asked: RefCell::new(Vec::new()),
                answers: RefCell::new(answers.into_iter().rev().collect()),
            }
        }
    }

    impl Mirror for &Answers {
        fn fetch(&mut self, url: &str) -> Result<Answer> {
            self.asked.borrow_mut().push(url.to_owned());
            self.answers.borrow_mut().pop().unwrap_or(Ok(Answer::Gone))
        }
    }

    fn url(mirror: usize, set_id: u32) -> String {
        format!("{}{set_id}", MIRRORS[mirror])
    }

    fn quietly(set: &MissingSet, folder: &std::path::Path, answers: &Answers) -> Fetched {
        fetch_set(
            set,
            folder,
            &mut &*answers,
            &AtomicBool::new(false),
            &mut |_| {},
            &mut |_| {},
        )
    }

    #[test]
    fn lazer_receives_the_checked_archive_without_touching_its_library() {
        let folder = tempfile::tempdir().unwrap();
        let target = super::Destination::Lazer(folder.path());
        let bytes = osz(&[("test.osu", MAP)]);
        let path = target.install(&bytes, 77).unwrap();
        assert_eq!(path, folder.path().join("77.osz"));
        assert_eq!(std::fs::read(path).unwrap(), bytes);
        assert!(target.install(&bytes, 77).is_err());
        let unsafe_path = osz(&[("test.osu", MAP), ("../other", b"data")]);
        assert!(target.install(&unsafe_path, 78).is_err());
        assert!(!folder.path().join("78.osz").exists());
    }

    fn names_in(folder: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_profile_set_needs_a_matching_set_and_difficulty_even_without_a_replay() {
        let folder = tempfile::tempdir().unwrap();
        let wanted = MissingSet {
            set_id: 10,
            beatmap_ids: vec![120, 122],
            md5s: vec![],
            plays: 28,
        };
        let map = |set, id| {
            format!(
                "osu file format v14\n[Metadata]\nTitle:Track\nArtist:Artist\nBeatmapID:{id}\nBeatmapSetID:{set}\n"
            )
        };
        let archive = |set, id| {
            Ok(Answer::Archive(osz(&[(
                "song.osu",
                map(set, id).as_bytes(),
            )])))
        };
        let answers = Answers::new(vec![archive(11, 122), archive(10, 121), archive(10, 122)]);
        let got = quietly(&wanted, folder.path(), &answers);
        assert_eq!(answers.asked.borrow().len(), 3);
        assert_eq!(got, Fetched::Saved(folder.path().join("10 Artist - Track")));
        assert_eq!(
            std::fs::read_to_string(folder.path().join("10 Artist - Track/song.osu")).unwrap(),
            map(10, 122)
        );
        let bad = Answers::new(vec![archive(10, 122)]);
        assert_eq!(
            quietly(
                &MissingSet {
                    beatmap_ids: Vec::new(),
                    ..wanted
                },
                folder.path(),
                &bad
            ),
            Fetched::WrongMaps
        );
    }

    #[test]
    fn old_difficulties_require_the_exact_catalog_entry_when_ids_are_missing() {
        use osu_scans_core::map_table::{MapTable, TableMap, parse_md5};
        use osu_scans_core::maps::MapStatus;
        let table: super::LocalTable = std::sync::LazyLock::new(|| {
            Some(MapTable::new(
                1,
                [
                    MAP,
                    b"[Metadata]\nBeatmapID:121",
                    b"[Metadata]\nBeatmapSetID:11",
                ]
                .map(|bytes| TableMap {
                    md5: parse_md5(&md5_hex(bytes)).unwrap(),
                    beatmap_id: 120,
                    beatmapset_id: 10,
                    status: MapStatus::Ranked,
                    ranked_at: None,
                })
                .into(),
            ))
        });
        let accepts = |bytes, set_id, id| {
            super::holds_any(
                &osz(&[("song.osu", bytes)]),
                &MissingSet {
                    set_id,
                    beatmap_ids: vec![id],
                    md5s: vec![],
                    plays: 1,
                },
                &table,
            )
        };
        assert!(accepts(MAP, 10, 120));
        assert!(!accepts(MAP, 11, 120));
        assert!(!accepts(MAP, 10, 121));
        assert!(!accepts(b"unknown", 10, 120));
        assert!(!accepts(b"[Metadata]\nBeatmapID:121", 10, 121));
        assert!(!accepts(b"[Metadata]\nBeatmapSetID:11", 10, 120));
    }

    #[test]
    fn an_existing_destination_or_unrelated_part_folder_survives() {
        let folder = tempfile::tempdir().unwrap();
        let other = folder.path().join(".10.part");
        std::fs::create_dir(&other).unwrap();
        std::fs::write(other.join("other.txt"), b"keep").unwrap();
        let target = folder.path().join("10 Artist - Title");
        std::fs::create_dir(&target).unwrap();
        let archive = osz(&[("song.osu", MAP)]);
        let answers = Answers::new(vec![Ok(Answer::Archive(archive))]);
        assert!(matches!(
            quietly(&played(10, MAP), folder.path(), &answers),
            Fetched::Failed(_)
        ));
        assert!(names_in(&target).is_empty());
        assert_eq!(names_in(&other), ["other.txt"]);
    }

    #[test]
    fn the_set_is_unpacked_into_a_folder_named_like_osu_does() {
        let folder = tempfile::tempdir().unwrap();
        let archive = osz(&[
            ("Artist - Title (Mapper) [Insane].osu", MAP),
            ("audio.mp3", b"mp3"),
            ("sb/star.png", b"png"),
        ]);
        let answers = Answers::new(vec![Ok(Answer::Archive(archive))]);
        let fetched = quietly(&played(10, MAP), folder.path(), &answers);
        let set = folder.path().join("10 Artist - Title");
        assert_eq!(fetched, Fetched::Saved(set.clone()));
        assert_eq!(names_in(folder.path()), ["10 Artist - Title"]);
        assert_eq!(
            std::fs::read(set.join("Artist - Title (Mapper) [Insane].osu")).unwrap(),
            MAP
        );
        assert_eq!(std::fs::read(set.join("audio.mp3")).unwrap(), b"mp3");
        assert_eq!(
            std::fs::read(set.join("sb").join("star.png")).unwrap(),
            b"png"
        );
        assert_eq!(*answers.asked.borrow(), [url(0, 10)]);
    }

    #[test]
    fn names_that_windows_refuses_are_cleaned() {
        let folder = tempfile::tempdir().unwrap();
        let map = b"[Metadata]\nTitle:What? <Live>.\nArtist:AC/DC\n";
        let answers = Answers::new(vec![Ok(Answer::Archive(osz(&[("map.osu", map)])))]);
        let fetched = quietly(&played(10, map), folder.path(), &answers);
        assert_eq!(
            fetched,
            Fetched::Saved(folder.path().join("10 ACDC - What Live"))
        );
    }

    #[test]
    fn paths_outside_the_set_folder_are_never_written() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("Songs");
        std::fs::create_dir(&folder).unwrap();
        let archive = osz(&[
            ("map.osu", MAP),
            ("../escape.txt", b"no"),
            ("/absolute.txt", b"no"),
        ]);
        let answers = Answers::new(vec![Ok(Answer::Archive(archive))]);
        let fetched = quietly(&played(10, MAP), &folder, &answers);
        let set = folder.join("10 Artist - Title");
        assert_eq!(fetched, Fetched::Saved(set.clone()));
        assert_eq!(names_in(root.path()), ["Songs"]);
        assert_eq!(names_in(&folder), ["10 Artist - Title"]);
        assert_eq!(names_in(&set), ["absolute.txt", "map.osu"]);
    }

    #[test]
    fn a_set_that_unpacks_too_big_or_into_too_many_files_is_refused_and_leaves_nothing() {
        let folder = tempfile::tempdir().unwrap();
        let archive = osz(&[("map.osu", MAP), ("a.png", &[0; 400]), ("b.png", &[0; 400])]);
        let roomy = Limits {
            bytes: 10_000,
            entries: 10,
        };
        assert!(unpack_within(&archive, folder.path(), 10, roomy).is_ok());
        for (limits, set_id) in [
            (
                Limits {
                    bytes: 700,
                    entries: 10,
                },
                11,
            ),
            (
                Limits {
                    bytes: 10_000,
                    entries: 2,
                },
                12,
            ),
        ] {
            assert!(unpack_within(&archive, folder.path(), set_id, limits).is_err());
        }
        assert_eq!(names_in(folder.path()), ["10 Artist - Title"]);
    }

    #[test]
    fn the_user_hears_which_mirror_is_tried_and_why_the_next_one_is() {
        let folder = tempfile::tempdir().unwrap();
        let answers = Answers::new(vec![
            Ok(Answer::Gone),
            Ok(Answer::Archive(osz(&[("other.osu", b"another version")]))),
            Err(anyhow::anyhow!("connection reset")),
            Ok(Answer::Wait(30)),
            Ok(Answer::Archive(osz(&[("map.osu", MAP)]))),
        ]);
        let mut heard = Vec::new();
        let fetched = fetch_set(
            &played(10, MAP),
            folder.path(),
            &mut &answers,
            &AtomicBool::new(false),
            &mut |_| {},
            &mut |progress| heard.push(progress),
        );
        assert!(matches!(fetched, Fetched::Saved(_)));
        let hosts: Vec<&str> = MIRRORS.iter().map(|base| host(base)).collect();
        assert_eq!(
            heard,
            [
                Progress::Trying {
                    host: hosts[0],
                    after: None
                },
                Progress::Trying {
                    host: hosts[1],
                    after: Some((hosts[0], Skip::NotThere))
                },
                Progress::Trying {
                    host: hosts[2],
                    after: Some((hosts[1], Skip::OtherVersions))
                },
                Progress::Trying {
                    host: hosts[3],
                    after: Some((hosts[2], Skip::NoAnswer))
                },
                Progress::Busy {
                    host: hosts[3],
                    seconds: 30
                },
            ]
        );
    }

    #[test]
    fn every_mirror_has_a_host_name() {
        for base in MIRRORS {
            let name = host(base);
            assert!(name.contains('.') && !name.contains('/'), "{base}");
        }
        assert!(MIRRORS.len() >= 4);
    }

    #[test]
    fn a_busy_mirror_is_waited_for_once_and_never_for_long() {
        let folder = tempfile::tempdir().unwrap();
        let answers = Answers::new(vec![
            Ok(Answer::Wait(10_000)),
            Ok(Answer::Wait(30)),
            Ok(Answer::Wait(5)),
            Ok(Answer::Archive(osz(&[("map.osu", MAP)]))),
        ]);
        let mut waits = Vec::new();
        let fetched = fetch_set(
            &played(10, MAP),
            folder.path(),
            &mut &answers,
            &AtomicBool::new(false),
            &mut |seconds| waits.push(seconds),
            &mut |_| {},
        );
        assert_eq!(
            fetched,
            Fetched::Saved(folder.path().join("10 Artist - Title"))
        );
        assert_eq!(waits, [120, 5]);
        assert_eq!(
            *answers.asked.borrow(),
            [url(0, 10), url(0, 10), url(1, 10), url(1, 10)]
        );
    }

    #[test]
    fn a_set_no_mirror_can_give_is_reported_and_nothing_is_written() {
        let folder = tempfile::tempdir().unwrap();
        let set = played(10, MAP);
        let gone = Answers::new(vec![Ok(Answer::Gone), Ok(Answer::Gone)]);
        assert_eq!(quietly(&set, folder.path(), &gone), Fetched::NotOnMirrors);
        assert_eq!(gone.asked.borrow().len(), MIRRORS.len());
        let wrong = Answers::new(vec![
            Ok(Answer::Archive(b"not a zip".to_vec())),
            Ok(Answer::Archive(osz(&[("map.osu", b"another version")]))),
        ]);
        assert_eq!(quietly(&set, folder.path(), &wrong), Fetched::WrongMaps);
        let failing = Answers::new(vec![
            Err(anyhow::anyhow!("connection reset")),
            Err(anyhow::anyhow!("timed out")),
        ]);
        assert_eq!(
            quietly(&set, folder.path(), &failing),
            Fetched::Failed("timed out".into())
        );
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    #[test]
    fn sets_already_in_the_folder_are_found_by_folder_and_archive_names() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("10 Artist - Title")).unwrap();
        std::fs::create_dir(folder.path().join("11")).unwrap();
        std::fs::write(folder.path().join("12.osz"), b"zip").unwrap();
        std::fs::write(folder.path().join("13 Artist - Title.osz"), b"zip").unwrap();
        std::fs::create_dir(folder.path().join("140 Other")).unwrap();
        std::fs::create_dir(folder.path().join("15abc")).unwrap();
        std::fs::create_dir(folder.path().join(".16.part")).unwrap();
        let found = sets_in(folder.path());
        assert_eq!(
            found.into_iter().collect::<std::collections::BTreeSet<_>>(),
            [10, 11, 12, 13, 140].into()
        );
    }

    struct Shelf;

    impl Mirror for Shelf {
        fn fetch(&mut self, url: &str) -> Result<Answer> {
            if !url.starts_with(MIRRORS[0]) {
                bail!("only the first mirror is used here");
            }
            let set_id = url.trim_start_matches(MIRRORS[0]);
            Ok(Answer::Archive(osz(&[(
                "map.osu",
                format!("map of set {set_id}").as_bytes(),
            )])))
        }
    }

    #[test]
    fn repeated_failures_stop_a_batch_but_missing_sets_do_not() {
        struct Offline(bool);
        impl Mirror for Offline {
            fn fetch(&mut self, _: &str) -> Result<Answer> {
                if self.0 {
                    bail!("offline");
                }
                Ok(Answer::Gone)
            }
        }
        let folder = tempfile::tempdir().unwrap();
        let sets: Vec<_> = (1..=12).map(|id| played(id, MAP)).collect();
        let run = |offline| {
            fetch_sets(
                &sets,
                folder.path(),
                1,
                &AtomicBool::new(false),
                &|| Box::new(Offline(offline)),
                &|_, _| {},
            )
        };
        let failed = run(true);
        assert!(failed[..3].iter().all(|f| matches!(f, Fetched::Failed(_))));
        assert!(failed[3..].iter().all(|f| matches!(f, Fetched::Stopped)));
        assert!(
            run(false)
                .iter()
                .all(|f| matches!(f, Fetched::NotOnMirrors))
        );
    }

    #[test]
    fn stop_during_backoff_skips_retries_and_the_rest_of_the_queue() {
        struct Busy;
        impl Mirror for Busy {
            fn fetch(&mut self, _: &str) -> Result<Answer> {
                Ok(Answer::Wait(120))
            }
        }
        let folder = tempfile::tempdir().unwrap();
        let stop = AtomicBool::new(false);
        let sets = [played(10, MAP), played(11, MAP)];
        let fetched = fetch_sets(
            &sets,
            folder.path(),
            1,
            &stop,
            &|| Box::new(Busy),
            &|index, progress| {
                assert_eq!(index, 0);
                if matches!(progress, Progress::Busy { .. }) {
                    stop.store(true, Ordering::Relaxed);
                }
            },
        );
        assert_eq!(fetched, [Fetched::Stopped, Fetched::Stopped]);
        assert_eq!(folder.path().read_dir().unwrap().count(), 0);
    }

    #[test]
    fn several_sets_are_fetched_in_parallel_and_kept_sets_are_skipped() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::create_dir(folder.path().join("20 Already Here")).unwrap();
        let sets: Vec<MissingSet> = (20..26)
            .map(|set_id| played(set_id, format!("map of set {set_id}").as_bytes()))
            .collect();
        let seen = std::sync::Mutex::new(Vec::new());
        let fetched = fetch_sets(
            &sets,
            folder.path(),
            2,
            &AtomicBool::new(false),
            &|| Box::new(Shelf),
            &|index, progress| {
                if let Progress::Done(fetched) = progress {
                    seen.lock().unwrap().push((index, fetched));
                }
            },
        );
        assert_eq!(fetched[0], Fetched::Present);
        for (index, set_id) in (20..26).enumerate().skip(1) {
            assert_eq!(
                fetched[index],
                Fetched::Saved(folder.path().join(set_id.to_string()))
            );
        }
        let mut reported: Vec<usize> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|(index, _)| *index)
            .collect();
        reported.sort_unstable();
        assert_eq!(reported, (0..6).collect::<Vec<_>>());
    }
}
