use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use osu_formats::scores::{ClassicScore, merge};
use osu_scans_core::missing::md5_hex;

#[derive(Clone, Debug)]
pub struct Candidate {
    pub map: PathBuf,
    pub score: ClassicScore,
}

const LIMIT: u64 = 256 * 1024 * 1024;

fn database(path: &Path) -> Result<Option<Vec<u8>>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.is_file() && meta.len() <= LIMIT,
        "Expected a regular scores.db under 256 MB"
    );
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == meta.len(),
        "scores.db changed. Close osu! and retry"
    );
    Ok(Some(bytes))
}

fn checked(rows: &[Candidate]) -> Result<Vec<ClassicScore>> {
    let mut checked = std::collections::HashSet::new();
    let mut scores = Vec::new();
    for row in rows {
        if checked.insert(&row.map) {
            let data = fs::read(&row.map).context("Map missing. Recheck the folder")?;
            ensure!(
                md5_hex(&data) == row.score.header.beatmap_md5,
                "Map changed. Recheck the folder"
            );
        }
        scores.push(row.score.clone());
    }
    Ok(scores)
}

pub fn stable(root: &Path, rows: &[Candidate]) -> Result<(usize, Option<PathBuf>)> {
    ensure!(
        root.join("osu!.db").is_file() || root.join("osu!.exe").is_file(),
        "Select a valid osu!stable installation"
    );
    ensure!(!stable_open(), "Close osu!stable before importing scores");
    let path = root.join("scores.db");
    let before = database(&path)?;
    let scores = checked(rows)?;
    let (merged, added) = merge(before.as_deref(), &scores)?;
    if added == 0 {
        return Ok((0, None));
    }
    ensure!(
        merged.len() as u64 <= LIMIT,
        "Updated scores.db would exceed 256 MB"
    );
    ensure!(
        merge(Some(&merged), &scores)?.1 == 0,
        "Could not verify the new scores.db"
    );
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(&merged)?;
    temp.as_file().sync_all()?;
    let backup = if let Some(original) = &before {
        let mut backup = tempfile::Builder::new()
            .prefix("scores.db.")
            .suffix(".bak")
            .tempfile_in(root)?;
        backup.write_all(original)?;
        backup.as_file().sync_all()?;
        ensure!(
            fs::read(backup.path())? == *original,
            "Backup verification failed"
        );
        Some(backup.keep()?.1)
    } else {
        None
    };
    ensure!(
        database(&path)? == before,
        "scores.db changed. Close osu! and retry"
    );
    if before.is_some() {
        temp.persist(path)?;
    } else {
        temp.persist_noclobber(path)?;
    }
    Ok((added, backup))
}

pub fn lazer(dir: &Path, rows: &[Candidate]) -> Result<Vec<PathBuf>> {
    let scores = checked(rows)?;
    let mut files = Vec::new();
    for row in scores {
        let path = dir.join(format!("restored-{}.osr", row.legacy_id));
        let mut file = fs::File::create_new(&path)?;
        file.write_all(&row.for_lazer())?;
        files.push(path);
    }
    Ok(files)
}

pub fn staging() -> Result<PathBuf> {
    let dir = crate::setup::cache_root()
        .context("Cannot locate cache")?
        .join("lazer-imports");
    fs::create_dir_all(&dir)?;
    for item in fs::read_dir(&dir)?.flatten() {
        if item.file_name().to_string_lossy().starts_with("batch-")
            && item.file_type().is_ok_and(|t| t.is_dir())
            && item
                .metadata()?
                .modified()?
                .elapsed()
                .is_ok_and(|age| age.as_secs() > 48 * 60 * 60)
        {
            let _ = fs::remove_dir_all(item.path());
        }
    }
    Ok(tempfile::Builder::new()
        .prefix("batch-")
        .tempdir_in(dir)?
        .keep())
}

#[cfg(target_os = "linux")]
fn stable_open() -> bool {
    fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            entry.file_name().to_string_lossy().parse::<u32>().is_ok()
                && fs::read_to_string(entry.path().join("comm"))
                    .is_ok_and(|name| name.trim().eq_ignore_ascii_case("osu!.exe"))
        })
}

#[cfg(windows)]
fn stable_open() -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("tasklist.exe")
        .args(["/FI", "IMAGENAME eq osu!.exe", "/NH"])
        .creation_flags(0x08000000)
        .output()
        .map_or(true, |out| {
            !out.status.success()
                || String::from_utf8_lossy(&out.stdout)
                    .to_ascii_lowercase()
                    .contains("osu!.exe")
        })
}

#[cfg(not(any(windows, target_os = "linux")))]
fn stable_open() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use osu_formats::{Mods, ReplayHeader};

    fn sample(root: &Path) -> Candidate {
        let map = root.join("sample.osu");
        let data = include_bytes!("../tests/fixtures/sample.osu");
        fs::write(&map, data).unwrap();
        fs::write(root.join("osu!.db"), []).unwrap();
        Candidate {
            map,
            score: ClassicScore {
                legacy_id: 12345,
                header: ReplayHeader {
                    mode: 0,
                    version: 0,
                    beatmap_md5: md5_hex(data),
                    player_name: "Synthetic".into(),
                    replay_md5: String::new(),
                    count_300: 7,
                    count_100: 0,
                    count_50: 0,
                    count_geki: 1,
                    count_katu: 0,
                    count_miss: 0,
                    score: 1234,
                    max_combo: 8,
                    perfect: true,
                    mods: Mods::from_bits(8),
                    timestamp_ticks: ReplayHeader::ticks_at(1_600_000_000),
                    lazer: None,
                },
            },
        }
    }

    #[test]
    fn stable_keeps_original_rows_and_only_backs_up_before_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let first = sample(root);
        let path = root.join("scores.db");
        assert_eq!(
            stable(root, std::slice::from_ref(&first)).unwrap(),
            (1, None)
        );
        let original = fs::read(&path).unwrap();
        let mut second = first.clone();
        second.score.legacy_id += 1;
        second.score.header.score += 100;
        let batch = [first, second];
        let (added, backup) = stable(root, &batch).unwrap();
        assert_eq!(added, 1);
        assert_eq!(fs::read(backup.unwrap()).unwrap(), original);
        let updated = fs::read(&path).unwrap();
        assert_eq!(&updated[46..original.len()], &original[46..]);
        assert_eq!(stable(root, &batch).unwrap(), (0, None));
        assert_eq!(fs::read(&path).unwrap(), updated);
        assert!(!root.join("Data/r").exists());
    }

    #[test]
    fn invalid_database_or_changed_map_leaves_the_original_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let rows = [sample(root)];
        let path = root.join("scores.db");
        let bytes = merge(None, std::slice::from_ref(&rows[0].score)).unwrap().0;
        for i in 0..bytes.len() {
            assert!(merge(Some(&bytes[..i]), &[]).is_err());
        }
        fs::write(&path, b"broken").unwrap();
        assert!(stable(root, &rows).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"broken");
        fs::write(&path, &bytes).unwrap();
        fs::write(&rows[0].map, b"changed").unwrap();
        assert!(stable(root, &rows).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn imported_lazer_headers_never_become_local_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let row = sample(root);
        let files = lazer(root, std::slice::from_ref(&row)).unwrap();
        let bytes = fs::read(&files[0]).unwrap();
        let (header, outcome) = ReplayHeader::parse_with_outcome(&bytes).unwrap();
        assert_eq!(outcome.online_id, row.score.legacy_id);
        assert_eq!(header.score, row.score.header.score);
        assert_eq!(header.player_name, "Synthetic");
        assert!(ReplayHeader::check(&bytes).is_err());
        let target = root.join("files/b/bb");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("b".repeat(64)), bytes).unwrap();
        let scan = osu_scans_core::scan_folders(
            osu_scans_core::Folders {
                lazer: Some(root),
                ..Default::default()
            },
            &["Synthetic".into()],
            &|_, _, _| {},
        )
        .unwrap();
        assert_eq!(scan.replay_files, 1);
        assert!(scan.replays.is_empty());
    }
}
