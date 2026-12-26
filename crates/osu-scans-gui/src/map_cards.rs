use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use osu_scans_core::files::write_atomic;
use slint::{Rgba8Pixel, SharedPixelBuffer};

use crate::share::rasters::{self, CoverKey, Fetch, cover_strip};

pub const DELAY: Duration = Duration::from_millis(300);
const LIMIT: u64 = 32 * 1024 * 1024;
type Strip = SharedPixelBuffer<Rgba8Pixel>;
pub type Source = fn() -> Box<dyn Fetch>;

fn file(dir: &Path, id: u32) -> PathBuf {
    dir.join("cards").join(format!("{id}.jpg"))
}

pub fn read<T>(dir: &Path, id: u32, load: impl Fn(&Path) -> Option<T>) -> Option<T> {
    load(&CoverKey::Set(id).file(dir)).or_else(|| load(&file(dir, id)))
}

pub fn saved_bytes(dir: &Path, id: u32) -> Option<Vec<u8>> {
    read(dir, id, rasters::read_cover)
}

pub fn saved(dir: &Path, id: u32) -> Option<Strip> {
    read(dir, id, |p| cover_strip(&fs::read(p).ok()?).ok())
}

struct Current {
    dir: PathBuf,
    updated: SystemTime,
    budget: Budget,
}

pub fn save(dir: &Path, id: u32, data: &[u8]) -> std::io::Result<()> {
    static CACHE: Mutex<Option<Current>> = Mutex::new(None);
    let cards = dir.join("cards");
    let mut slot = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    let last = fs::metadata(&cards).and_then(|m| m.modified()).ok();
    let mut budget = match slot.take() {
        Some(current) if current.dir == cards && Some(current.updated) == last => current.budget,
        _ => Budget::read(&cards)?,
    };
    budget.keep(&file(dir, id), data, LIMIT)?;
    let updated = fs::metadata(&cards)?.modified()?;
    *slot = Some(Current {
        dir: cards,
        updated,
        budget,
    });
    Ok(())
}

pub fn resolve(
    dir: &Path,
    id: u32,
    local: impl FnOnce() -> Option<Vec<u8>>,
    fetch: &mut dyn Fetch,
    offline: &mut bool,
) -> anyhow::Result<Option<Vec<u8>>> {
    static PENDING: [Mutex<()>; 64] = [const { Mutex::new(()) }; 64];
    let _guard = PENDING[id as usize % PENDING.len()]
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(bytes) = saved_bytes(dir, id) {
        return Ok(Some(bytes));
    }
    let bytes = if let Some(bytes) = local() {
        bytes
    } else {
        if *offline {
            anyhow::bail!("the network is not answering");
        }
        let result = fetch.get(&rasters::card_url(id));
        *offline = result.is_err();
        let Some(bytes) = result? else {
            return Ok(None);
        };
        image::load_from_memory(&bytes)?;
        bytes
    };
    let _ = save(dir, id, &bytes);
    Ok(Some(bytes))
}

struct Budget {
    used: u64,
    files: Vec<(SystemTime, PathBuf, u64)>,
}

impl Budget {
    fn read(dir: &Path) -> std::io::Result<Self> {
        fs::create_dir_all(dir)?;
        let mut files = Vec::new();
        let mut used = 0;
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_file()
                || path.extension().is_none_or(|ext| ext != "jpg")
                || path
                    .file_stem()
                    .and_then(|s| s.to_str()?.parse::<u32>().ok())
                    .is_none()
            {
                continue;
            }
            let meta = entry.metadata()?;
            used += meta.len();
            files.push((meta.modified()?, path, meta.len()));
        }
        files.sort_unstable_by(|a, b| b.cmp(a));
        Ok(Self { used, files })
    }

    fn keep(&mut self, path: &Path, bytes: &[u8], limit: u64) -> std::io::Result<()> {
        let size = bytes.len() as u64;
        if size > limit {
            return Ok(());
        }
        if let Some(i) = self.files.iter().position(|(_, p, _)| p == path) {
            self.used -= self.files.remove(i).2;
        }
        while self.used > limit - size {
            let Some((_, old, len)) = self.files.pop() else {
                return Ok(());
            };
            fs::remove_file(old)?;
            self.used -= len;
        }
        write_atomic(path, bytes)?;
        self.used += size;
        self.files
            .insert(0, (SystemTime::now(), path.to_path_buf(), size));
        Ok(())
    }
}

pub fn load(
    dir: &Path,
    batch: &[(usize, u32)],
    source: Option<Source>,
    library: Option<&rasters::LocalCovers>,
    stop: &AtomicBool,
    mut show: impl FnMut(usize, u32, Strip),
) {
    let mut missing = Vec::new();
    for &(index, id) in batch {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if let Some(strip) = saved(dir, id) {
            show(index, id, strip);
        } else {
            missing.push((index, id));
        }
    }
    let Some(source) = source.filter(|_| !missing.is_empty()) else {
        return;
    };
    download(dir, &missing, &mut *source(), library, stop, show);
}

fn download(
    dir: &Path,
    missing: &[(usize, u32)],
    fetch: &mut dyn Fetch,
    library: Option<&rasters::LocalCovers>,
    stop: &AtomicBool,
    mut show: impl FnMut(usize, u32, Strip),
) {
    let local = rasters::card_lookup(library, dir);
    let mut offline = false;
    for &(index, id) in missing {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        if let Ok(Some(data)) = resolve(dir, id, || local(id), fetch, &mut offline)
            && let Ok(strip) = cover_strip(&data)
        {
            show(index, id, strip);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgb, RgbImage};
    use std::io::Cursor;

    fn image() -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        RgbImage::from_pixel(400, 140, Rgb([100, 128, 200]))
            .write_to(&mut bytes, ImageFormat::Jpeg)
            .unwrap();
        bytes.into_inner()
    }

    struct Fixture(Vec<String>);
    impl Fetch for Fixture {
        fn get(&mut self, url: &str) -> anyhow::Result<Option<Vec<u8>>> {
            self.0.push(url.into());
            if url.contains("/3/") {
                return Ok(None);
            }
            if url.contains("/4/") {
                return Ok(Some(b"invalid".to_vec()));
            }
            if url.contains("/5/") {
                anyhow::bail!("offline")
            }
            Ok(Some(image()))
        }
    }

    #[test]
    fn only_list_cards_are_downloaded_and_the_full_cover_cache_is_reused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut fixture = Fixture(vec![]);
        let stop = AtomicBool::new(false);
        let mut shown = vec![];
        download(
            root,
            &[(0, 1), (2, 3), (3, 4), (4, 5), (5, 6)],
            &mut fixture,
            None,
            &stop,
            |idx, id, _| shown.push((idx, id)),
        );
        assert_eq!(shown, [(0, 1)]);
        assert_eq!(fixture.0.len(), 4);
        assert!(fixture.0.iter().all(|u| u.ends_with("/covers/card.jpg")));
        assert_eq!(
            fixture.0[0],
            "https://assets.ppy.sh/beatmaps/1/covers/card.jpg"
        );
        assert!(!root.join("1.jpg").exists());
        assert_eq!(fs::read_dir(root.join("cards")).unwrap().count(), 1);
        fs::write(root.join("2.jpg"), image()).unwrap();
        shown.clear();
        load(
            root,
            &[(0, 1), (1, 2)],
            Some(|| panic!("cached covers were requested again")),
            None,
            &stop,
            |idx, id, _| shown.push((idx, id)),
        );
        assert_eq!(shown, [(0, 1), (1, 2)]);
        assert!(!root.join("cards/2.jpg").exists());
        assert!(crate::share::rasters::cover_url(1).ends_with("/covers/cover.jpg"));
    }

    #[test]
    fn cancelling_on_scroll_finishes_only_the_active_request() {
        let dir = tempfile::tempdir().unwrap();
        let stop = AtomicBool::new(false);
        let mut fixture = Fixture(vec![]);
        download(
            dir.path(),
            &[(0, 1), (1, 2)],
            &mut fixture,
            None,
            &stop,
            |_, _, _| stop.store(true, Ordering::Relaxed),
        );
        assert_eq!(fixture.0.len(), 1);
        assert!(dir.path().join("cards/1.jpg").exists());
        assert!(!dir.path().join("cards/2.jpg").exists());
    }

    #[test]
    fn budget_evicts_the_oldest_cards_and_leaves_other_files_alone() {
        let root = tempfile::tempdir().unwrap();
        let cards = root.path().join("cards");
        fs::create_dir(&cards).unwrap();
        fs::write(root.path().join("1.jpg"), b"full cover").unwrap();
        fs::write(cards.join("other.jpg"), b"untouched").unwrap();
        fs::write(cards.join("1.jpg"), [0; 6]).unwrap();
        fs::write(cards.join("2.jpg"), [0; 3]).unwrap();
        fs::File::options()
            .write(true)
            .open(cards.join("2.jpg"))
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000))
            .unwrap();
        let mut budget = Budget::read(&cards).unwrap();
        assert_eq!(budget.used, 9);
        budget.keep(&cards.join("3.jpg"), &[0; 4], 10).unwrap();
        assert_eq!(budget.used, 10);
        assert!(!cards.join("2.jpg").exists());
        assert!(cards.join("1.jpg").exists());
        assert_eq!(fs::read(root.path().join("1.jpg")).unwrap(), b"full cover");
        assert_eq!(fs::read(cards.join("other.jpg")).unwrap(), b"untouched");
        budget.keep(&cards.join("4.jpg"), &[0; 11], 10).unwrap();
        assert!(!cards.join("4.jpg").exists());
        assert_eq!(Budget::read(&cards).unwrap().used, 10);
        assert_eq!(LIMIT, 33_554_432);
    }
}
