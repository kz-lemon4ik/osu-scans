use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};
use image::{DynamicImage, RgbaImage};
use osu_scans_app::archives::background_name;
use osu_scans_core::files::write_atomic;
use rayon::prelude::*;
use slint::{Rgba8Pixel, SharedPixelBuffer};
use ureq::Error as UreqError;

pub const STRIP_WIDTH: u32 = 612;
pub const STRIP_HEIGHT: u32 = 116;
const STRIP_RADIUS: f32 = 16.0;
const STRIP_OPACITY: f32 = 0.35;
pub const TILE: u32 = 112;
const TILE_RADIUS: f32 = 20.0;
const TILE_BLUR: f32 = 0.6;
const TILE_SHADE: f32 = 0.85;
const TILE_BLANK: [u8; 4] = [91, 72, 147, 255];
pub(crate) const MAX_BYTES: u64 = 5_000_000;
const TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) const COVER_HOST: &str = "https://assets.ppy.sh/beatmaps/";
const COVER_WIDTH: u32 = 900;
const COVER_HEIGHT: u32 = 250;
const COVER_QUALITY: u8 = 90;
const LOCAL_CHUNK: usize = 32;
const LOCAL_THREADS: usize = 8;
const MAX_MAP_BYTES: u64 = 1024 * 1024;
const MAX_BACKGROUND_BYTES: u64 = 32 * 1024 * 1024;
const MAX_BACKGROUND_SIDE: u32 = 8192;
const MAX_BACKGROUND_ALLOC: u64 = 256 * 1024 * 1024;

pub fn cover_url(set_id: u32) -> String {
    format!("{COVER_HOST}{set_id}/covers/cover.jpg")
}

pub fn card_url(set_id: u32) -> String {
    format!("{COVER_HOST}{set_id}/covers/card.jpg")
}

fn crop_centre(image: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    let (w, h) = image.dimensions();
    let (crop_w, crop_h) = if u64::from(w) * u64::from(height) > u64::from(h) * u64::from(width) {
        (
            ((f64::from(h) * f64::from(width) / f64::from(height)).round() as u32).clamp(1, w),
            h,
        )
    } else {
        (
            w,
            ((f64::from(w) * f64::from(height) / f64::from(width)).round() as u32).clamp(1, h),
        )
    };
    imageops::crop_imm(image, (w - crop_w) / 2, (h - crop_h) / 2, crop_w, crop_h).to_image()
}

fn into_buffer(image: &RgbaImage) -> SharedPixelBuffer<Rgba8Pixel> {
    SharedPixelBuffer::clone_from_slice(image.as_raw(), image.width(), image.height())
}

pub fn fit_score_banner(source: slint::Image, width: i32, height: i32) -> slint::Image {
    if width <= 0 || height <= 0 {
        return source;
    }
    let (width, height) = (width as u32, height as u32);
    let Some(buffer) = source.to_rgba8() else {
        return source;
    };
    let (w, h) = (buffer.width(), buffer.height());
    if w == 0 || h == 0 || (w, h) == (width, height) {
        return source;
    }
    let Some(rgba) = RgbaImage::from_raw(w, h, buffer.as_bytes().to_vec()) else {
        return source;
    };
    let crop = crop_centre(&rgba, width, height);
    let resized = imageops::resize(&crop, width, height, FilterType::Lanczos3);
    slint::Image::from_rgba8(into_buffer(&resized))
}

pub fn cover_strip(jpeg: &[u8]) -> Result<SharedPixelBuffer<Rgba8Pixel>> {
    let decoded = image::load_from_memory(jpeg)
        .context("cannot decode the cover")?
        .to_rgba8();
    let cropped = crop_centre(&decoded, STRIP_WIDTH, STRIP_HEIGHT);
    let mut strip = imageops::resize(&cropped, STRIP_WIDTH, STRIP_HEIGHT, FilterType::Lanczos3);
    for (x, _, pixel) in strip.enumerate_pixels_mut() {
        let fade = STRIP_OPACITY * (1.0 - x as f32 / STRIP_WIDTH as f32);
        pixel.0[3] = (255.0 * fade).round() as u8;
    }
    round_corners(&mut strip, STRIP_RADIUS, Corners::LEFT);
    Ok(into_buffer(&strip))
}

pub fn cover_tile(jpeg: &[u8]) -> Result<SharedPixelBuffer<Rgba8Pixel>> {
    let decoded = image::load_from_memory(jpeg)
        .context("cannot decode the cover")?
        .to_rgba8();
    let side = decoded.width().min(decoded.height());
    let square = crop_centre(&decoded, side, side);
    let resized = imageops::resize(&square, TILE, TILE, FilterType::Lanczos3);
    let mut tile = imageops::blur(&resized, TILE_BLUR);
    for pixel in tile.pixels_mut() {
        for channel in &mut pixel.0[..3] {
            *channel = (f32::from(*channel) * TILE_SHADE).round() as u8;
        }
    }
    round_tile(&mut tile);
    Ok(into_buffer(&tile))
}

pub fn blank_tile() -> SharedPixelBuffer<Rgba8Pixel> {
    let mut tile = RgbaImage::from_pixel(TILE, TILE, image::Rgba(TILE_BLANK));
    round_tile(&mut tile);
    into_buffer(&tile)
}

fn round_tile(image: &mut RgbaImage) {
    let side = image.width() as f32;
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
        let cx = px.clamp(TILE_RADIUS, side - TILE_RADIUS);
        let cy = py.clamp(TILE_RADIUS, side - TILE_RADIUS);
        let distance = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
        let inside = (TILE_RADIUS - distance + 0.5).clamp(0.0, 1.0);
        pixel.0[3] = (f32::from(pixel.0[3]) * inside).round() as u8;
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Corners {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

impl Corners {
    pub const ALL: Corners = Corners {
        left: true,
        right: true,
        top: true,
        bottom: true,
    };
    pub const LEFT: Corners = Corners {
        left: true,
        right: false,
        top: true,
        bottom: true,
    };
    pub const BOTTOM: Corners = Corners {
        left: true,
        right: true,
        top: false,
        bottom: true,
    };
}

pub(crate) fn round_corners(image: &mut RgbaImage, radius: f32, corners: Corners) {
    let (width, height) = (image.width() as f32, image.height() as f32);
    let reach = |near: bool, far: bool, at: f32, size: f32| {
        let before = if near { radius - at } else { 0.0 };
        let after = if far { at - (size - radius) } else { 0.0 };
        before.max(after).max(0.0)
    };
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let dx = reach(corners.left, corners.right, x as f32 + 0.5, width);
        let dy = reach(corners.top, corners.bottom, y as f32 + 0.5, height);
        let outside = (dx * dx + dy * dy).sqrt() - radius;
        let coverage = (0.5 - outside).clamp(0.0, 1.0);
        pixel.0[3] = (f32::from(pixel.0[3]) * coverage).round() as u8;
    }
}

pub fn rounded_square(
    image: &[u8],
    size: u32,
    radius: f32,
) -> Result<SharedPixelBuffer<Rgba8Pixel>> {
    let decoded = image::load_from_memory(image)
        .context("cannot decode the avatar")?
        .to_rgba8();
    let side = decoded.width().min(decoded.height());
    let square = crop_centre(&decoded, side, side);
    let mut scaled = imageops::resize(&square, size, size, FilterType::Lanczos3);
    round_corners(&mut scaled, radius, Corners::ALL);
    Ok(into_buffer(&scaled))
}

pub trait Fetch {
    fn get(&mut self, url: &str) -> Result<Option<Vec<u8>>>;
}

pub struct HttpFetch {
    agent: ureq::Agent,
}

impl HttpFetch {
    pub fn new() -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .user_agent(osu_scans_app::online::USER_AGENT)
            .build()
            .into();
        Self { agent }
    }
}

impl Default for HttpFetch {
    fn default() -> Self {
        Self::new()
    }
}

impl Fetch for HttpFetch {
    fn get(&mut self, url: &str) -> Result<Option<Vec<u8>>> {
        match self.agent.get(url).call() {
            Ok(mut response) => Ok(Some(
                response
                    .body_mut()
                    .with_config()
                    .limit(MAX_BYTES)
                    .read_to_vec()?,
            )),
            Err(UreqError::StatusCode(404)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

pub struct CachedCovers<'a>(pub &'a mut dyn Fetch);

impl Fetch for CachedCovers<'_> {
    fn get(&mut self, url: &str) -> Result<Option<Vec<u8>>> {
        if url.starts_with(COVER_HOST) {
            return Ok(None);
        }
        self.0.get(url)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CoverKey {
    Set(u32),
    Map(String),
}

impl CoverKey {
    pub fn of(set_id: Option<u32>, md5: &str) -> Option<Self> {
        set_id.map(Self::Set).or_else(|| {
            (md5.len() == 32 && md5.bytes().all(|byte| byte.is_ascii_hexdigit()))
                .then(|| Self::Map(md5.to_ascii_lowercase()))
        })
    }

    pub fn file(&self, cache_dir: &Path) -> PathBuf {
        match self {
            Self::Set(set_id) => cache_dir.join(format!("{set_id}.jpg")),
            Self::Map(md5) => cache_dir.join(format!("map-{md5}.jpg")),
        }
    }
}

pub struct Covers {
    pub found: HashMap<CoverKey, Vec<u8>>,
    pub failed: usize,
}

#[derive(Default)]
pub struct LocalCovers {
    pub songs: Option<PathBuf>,
    pub lazer: Option<PathBuf>,
    pub maps: HashMap<CoverKey, PathBuf>,
}

pub fn artwork_count(rows: &[CoverKey], tiles: &[CoverKey]) -> usize {
    rows.len() + tiles.iter().filter(|key| !rows.contains(key)).count()
}

pub fn artwork(
    rows: &[CoverKey],
    tiles: &[CoverKey],
    cache_dir: &Path,
    local: Option<&LocalCovers>,
    fetch: &mut dyn Fetch,
    progress: &mut dyn FnMut(usize, usize),
) -> Covers {
    let mut keys: Vec<_> = rows.iter().chain(tiles).cloned().collect();
    keys.sort_unstable();
    keys.dedup();
    load_covers(&keys, rows, cache_dir, local, fetch, progress)
}

pub fn covers(
    keys: &[CoverKey],
    cache_dir: &Path,
    local: Option<&LocalCovers>,
    fetch: &mut dyn Fetch,
    progress: &mut dyn FnMut(usize, usize),
) -> Covers {
    load_covers(keys, keys, cache_dir, local, fetch, progress)
}

fn load_covers(
    keys: &[CoverKey],
    wide: &[CoverKey],
    cache_dir: &Path,
    local: Option<&LocalCovers>,
    fetch: &mut dyn Fetch,
    progress: &mut dyn FnMut(usize, usize),
) -> Covers {
    let mut covers = Covers {
        found: HashMap::new(),
        failed: 0,
    };
    let total = keys.len();
    let mut done = 0;
    let mut wanted: Vec<&CoverKey> = Vec::new();
    for key in keys {
        if covers.found.contains_key(key) || wanted.contains(&key) {
            done += 1;
            progress(done, total);
            continue;
        }
        let kept = match key {
            CoverKey::Set(id) if !wide.contains(key) => {
                crate::map_cards::saved_bytes(cache_dir, *id)
            }
            _ => read_cover(&key.file(cache_dir)),
        };
        match kept {
            Some(bytes) => {
                covers.found.insert(key.clone(), bytes);
                done += 1;
                progress(done, total);
            }
            None => wanted.push(key),
        }
    }
    if let Some(local) = local {
        let searched = wanted
            .iter()
            .any(|key| matches!(key, CoverKey::Set(_)) && !local.maps.contains_key(*key));
        let folders = match local.songs.as_deref() {
            Some(songs) if searched => indexed_folders(songs),
            _ => Arc::default(),
        };
        let cut = |key: &CoverKey| {
            let size = if wide.contains(key) { FULL } else { CARD };
            local
                .maps
                .get(key)
                .and_then(|map| map_cover(map, size))
                .or_else(|| match key {
                    CoverKey::Set(id) => local_cover(&folders, *id, size)
                        .or_else(|| lazer_cover(local, cache_dir, *id, size)),
                    CoverKey::Map(_) => None,
                })
        };
        let pool = if wanted.len() > 1 {
            rayon::ThreadPoolBuilder::new()
                .num_threads(LOCAL_THREADS.min(wanted.len()))
                .build()
                .ok()
        } else {
            None
        };
        let mut remote = Vec::new();
        for chunk in wanted.chunks(LOCAL_CHUNK) {
            let made: Vec<(&CoverKey, Option<Vec<u8>>)> = match &pool {
                Some(pool) => {
                    pool.install(|| chunk.par_iter().map(|&key| (key, cut(key))).collect())
                }
                None => chunk.iter().map(|&key| (key, cut(key))).collect(),
            };
            for (key, bytes) in made {
                match bytes {
                    Some(bytes) => {
                        let saved = match key {
                            CoverKey::Set(id) if !wide.contains(key) => {
                                crate::map_cards::save(cache_dir, *id, &bytes)
                            }
                            _ => keep(&key.file(cache_dir), &bytes),
                        };
                        if saved.is_err() {
                            covers.failed += 1;
                        }
                        covers.found.insert(key.clone(), bytes);
                        done += 1;
                        progress(done, total);
                    }
                    None => remote.push(key),
                }
            }
        }
        wanted = remote;
    }
    let mut offline = false;
    for key in wanted {
        if let CoverKey::Set(set_id) = key {
            let bytes = if wide.contains(key) {
                let download = || {
                    if offline {
                        bail!("the network is not answering");
                    }
                    let answer = fetch.get(&cover_url(*set_id));
                    offline = answer.is_err();
                    answer
                };
                cached(Some(&key.file(cache_dir)), download)
            } else {
                crate::map_cards::resolve(cache_dir, *set_id, || None, fetch, &mut offline)
            };
            match bytes {
                Ok(Some(bytes)) => {
                    covers.found.insert(key.clone(), bytes);
                }
                result => {
                    if wide.contains(key)
                        && let Some(small) = crate::map_cards::saved_bytes(cache_dir, *set_id)
                    {
                        covers.found.insert(key.clone(), small);
                    } else if result.is_err() {
                        covers.failed += 1;
                    }
                }
            }
        }
        done += 1;
        progress(done, total);
    }
    covers
}

pub(crate) fn read_cover(path: &Path) -> Option<Vec<u8>> {
    let bytes = fs::read(path).ok()?;
    image::load_from_memory(&bytes).ok()?;
    Some(bytes)
}

type Folders = HashMap<u32, Vec<PathBuf>>;

struct Index {
    root: PathBuf,
    modified: std::time::SystemTime,
    folders: Arc<Folders>,
}

fn indexed_folders(songs: &Path) -> Arc<Folders> {
    static INDEX: Mutex<Option<Index>> = Mutex::new(None);
    let Ok(modified) = fs::metadata(songs).and_then(|m| m.modified()) else {
        return Arc::default();
    };
    let mut index = INDEX.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(current) = index.as_ref()
        && current.root == songs
        && current.modified == modified
    {
        return current.folders.clone();
    }
    let folders = Arc::new(set_folders(songs));
    *index = Some(Index {
        root: songs.to_owned(),
        modified,
        folders: folders.clone(),
    });
    folders
}

fn lazer_cover(local: &LocalCovers, cache: &Path, id: u32, size: (u32, u32)) -> Option<Vec<u8>> {
    let root = local.lazer.as_ref()?;
    let file = osu_scans_app::archives::lazer_background(cache, root, id)?;
    if !file.is_file() || !inside(&root.join("files"), &file) {
        return None;
    }
    decode_cover(&file, size)
}

pub(crate) fn card_lookup<'a>(
    local: Option<&'a LocalCovers>,
    cache: &'a Path,
) -> impl Fn(u32) -> Option<Vec<u8>> + 'a {
    let folders =
        LazyLock::new(move || local.and_then(|l| l.songs.as_deref()).map(indexed_folders));
    move |id| {
        let local = local?;
        folders
            .as_ref()
            .and_then(|index| local_cover(index, id, CARD))
            .or_else(|| lazer_cover(local, cache, id, CARD))
    }
}

fn set_folders(songs: &Path) -> Folders {
    let mut folders: HashMap<u32, Vec<PathBuf>> = HashMap::new();
    let Ok(entries) = fs::read_dir(songs) else {
        return folders;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let digits = name.len() - name.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let rest = &name[digits..];
        if digits == 0 || !(rest.is_empty() || rest.starts_with([' ', '_'])) {
            continue;
        }
        if let Ok(set_id) = name[..digits].parse() {
            folders.entry(set_id).or_default().push(entry.path());
        }
    }
    folders
}

fn local_cover(folders: &Folders, set_id: u32, size: (u32, u32)) -> Option<Vec<u8>> {
    folders
        .get(&set_id)?
        .iter()
        .find_map(|folder| decode_cover(&background_in(folder)?, size))
}

fn map_cover(map: &Path, size: (u32, u32)) -> Option<Vec<u8>> {
    let folder = map.parent()?;
    let files = listing(folder)?;
    let background = background_of(folder, map, &files).or_else(|| background_in(folder))?;
    decode_cover(&background, size)
}

fn decode_cover(background: &Path, size: (u32, u32)) -> Option<Vec<u8>> {
    if fs::metadata(background).ok()?.len() > MAX_BACKGROUND_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::open(background)
        .ok()?
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_BACKGROUND_SIDE);
    limits.max_image_height = Some(MAX_BACKGROUND_SIDE);
    limits.max_alloc = Some(MAX_BACKGROUND_ALLOC);
    reader.limits(limits);
    cut_cover(&reader.decode().ok()?, size)
}

fn listing(folder: &Path) -> Option<Vec<PathBuf>> {
    Some(
        fs::read_dir(folder)
            .ok()?
            .flatten()
            .map(|entry| entry.path())
            .collect(),
    )
}

fn background_in(folder: &Path) -> Option<PathBuf> {
    let files = listing(folder)?;
    let mut maps: Vec<&PathBuf> = files
        .iter()
        .filter(|file| {
            file.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("osu"))
        })
        .collect();
    maps.sort();
    maps.into_iter()
        .find_map(|map| background_of(folder, map, &files))
}

fn background_of(folder: &Path, map: &Path, files: &[PathBuf]) -> Option<PathBuf> {
    let mut text = Vec::new();
    File::open(map)
        .ok()?
        .take(MAX_MAP_BYTES)
        .read_to_end(&mut text)
        .ok()?;
    let name = background_name(&String::from_utf8_lossy(&text))?;
    if !Path::new(&name)
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }
    let wanted = folder.join(&name);
    let found = if wanted.is_file() {
        wanted
    } else {
        files
            .iter()
            .find(|file| {
                file.file_name()
                    .is_some_and(|file| file.to_string_lossy().eq_ignore_ascii_case(&name))
            })
            .cloned()?
    };
    inside(folder, &found).then_some(found)
}

fn inside(folder: &Path, file: &Path) -> bool {
    match (fs::canonicalize(folder), fs::canonicalize(file)) {
        (Ok(folder), Ok(file)) => file.starts_with(folder),
        _ => false,
    }
}

const FULL: (u32, u32) = (COVER_WIDTH, COVER_HEIGHT);
const CARD: (u32, u32) = (400, 140);

fn cut_cover(picture: &DynamicImage, (target_w, target_h): (u32, u32)) -> Option<Vec<u8>> {
    let (width, height) = (picture.width(), picture.height());
    if width == 0 || height == 0 {
        return None;
    }
    let (crop_width, crop_height) =
        if u64::from(width) * u64::from(target_h) > u64::from(height) * u64::from(target_w) {
            (height * target_w / target_h, height)
        } else {
            (width, width * target_h / target_w)
        };
    let cover = picture
        .crop_imm(
            (width - crop_width) / 2,
            (height - crop_height) / 2,
            crop_width.max(1),
            crop_height.max(1),
        )
        .resize_exact(target_w, target_h, FilterType::Triangle)
        .to_rgb8();
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, COVER_QUALITY)
        .encode_image(&cover)
        .ok()?;
    Some(bytes)
}

pub(crate) fn cached(
    file: Option<&Path>,
    download: impl FnOnce() -> Result<Option<Vec<u8>>>,
) -> Result<Option<Vec<u8>>> {
    if let Some(file) = file
        && let Ok(bytes) = fs::read(file)
    {
        if image::load_from_memory(&bytes).is_ok() {
            return Ok(Some(bytes));
        }
        let _ = fs::remove_file(file);
    }
    let Some(bytes) = download()? else {
        return Ok(None);
    };
    if image::load_from_memory(&bytes).is_err() {
        bail!("the download is not an image");
    }
    if let Some(file) = file {
        let _ = keep(file, &bytes);
    }
    Ok(Some(bytes))
}

fn keep(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    write_atomic(file, bytes)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::fs;
    use std::io::Cursor;

    use anyhow::{Result, bail};
    use image::{ImageFormat, Rgb, RgbImage};

    use super::{
        CachedCovers, CoverKey, Fetch, LocalCovers, STRIP_HEIGHT, STRIP_WIDTH, TILE,
        background_name, blank_tile, cover_strip, cover_tile, cover_url, covers, rounded_square,
    };

    fn songs_with(
        dir: &std::path::Path,
        folder: &str,
        events: &str,
        background: Option<(&str, Vec<u8>)>,
    ) {
        let folder = dir.join(folder);
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("Artist - Title (Mapper) [Hard].osu"),
            format!("osu file format v14\n\n[General]\nAudioFilename: audio.mp3\n\n[Events]\n{events}\n\n[TimingPoints]\n0,500,4,2,0,100,1,0\n"),
        )
        .unwrap();
        if let Some((name, bytes)) = background {
            fs::write(folder.join(name), bytes).unwrap();
        }
    }

    #[test]
    fn a_background_is_found_in_the_events_of_a_map() {
        let map = |events: &str| {
            format!("osu file format v14\n[General]\nMode: 0\n[Events]\n{events}\n[TimingPoints]\n")
        };
        assert_eq!(
            background_name(&map("//Background and Video events\n0,0,\"bg.jpg\",0,0")).as_deref(),
            Some("bg.jpg")
        );
        assert_eq!(
            background_name(&map("0,0,bg 2.png")).as_deref(),
            Some("bg 2.png")
        );
        assert_eq!(
            background_name(&map("Background,0,\"wall.jpg\"")).as_deref(),
            Some("wall.jpg")
        );
        assert_eq!(
            background_name(&map("Video,0,\"clip.mp4\"\n0,0,\"bg.jpg\",0,0")).as_deref(),
            Some("bg.jpg")
        );
        assert_eq!(
            background_name(&map(
                "//0,0,\"old.jpg\"\nSprite,Foreground,Centre,\"s.png\",320,240"
            )),
            None
        );
        assert_eq!(
            background_name("osu file format v14\n[General]\n0,0,\"not-events.jpg\""),
            None
        );
    }

    #[test]
    fn a_cover_is_cut_from_the_local_background_without_the_network() {
        let songs = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        songs_with(
            songs.path(),
            "123 Artist - Title",
            "0,0,\"bg.png\",0,0",
            Some(("bg.png", png(1920, 1080))),
        );
        let mut fetch = Counting::new(jpeg(900, 250));
        let found = covers(
            &[CoverKey::Set(123)],
            cache.path(),
            Some(&LocalCovers {
                songs: Some(songs.path().to_owned()),
                ..LocalCovers::default()
            }),
            &mut fetch,
            &mut |_, _| {},
        );
        assert!(fetch.calls.is_empty(), "{:?}", fetch.calls);
        let cover = image::load_from_memory(&found.found[&CoverKey::Set(123)]).unwrap();
        assert_eq!((cover.width(), cover.height()), (900, 250));
        assert!(cache.path().join("123.jpg").is_file());
    }

    #[test]
    fn covers_cut_on_the_first_run_reach_the_image_step() {
        let songs = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let cache = root.path().join("covers");
        songs_with(
            songs.path(),
            "123 Artist - Title",
            "0,0,\"bg.jpg\",0,0",
            Some(("bg.jpg", jpeg(1920, 1080))),
        );
        let mut fetch = Counting::new(jpeg(900, 250));
        let cut = covers(
            &[CoverKey::Set(123)],
            &cache,
            Some(&LocalCovers {
                songs: Some(songs.path().to_owned()),
                ..LocalCovers::default()
            }),
            &mut fetch,
            &mut |_, _| {},
        );
        assert_eq!(cut.failed, 0);
        let mut offline = Counting::new(Vec::new());
        let drawn = covers(
            &[CoverKey::Set(123)],
            &cache,
            None,
            &mut CachedCovers(&mut offline),
            &mut |_, _| {},
        );
        assert!(
            drawn.found.contains_key(&CoverKey::Set(123)),
            "the image step got no cover"
        );
        assert!(fetch.calls.is_empty() && offline.calls.is_empty());
    }

    #[test]
    fn a_cut_cover_that_cannot_be_kept_counts_as_failed() {
        let songs = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("file"), b"x").unwrap();
        songs_with(
            songs.path(),
            "123 Artist - Title",
            "0,0,\"bg.jpg\",0,0",
            Some(("bg.jpg", jpeg(1920, 1080))),
        );
        let mut fetch = Counting::new(jpeg(900, 250));
        let cut = covers(
            &[CoverKey::Set(123)],
            &root.path().join("file").join("covers"),
            Some(&LocalCovers {
                songs: Some(songs.path().to_owned()),
                ..LocalCovers::default()
            }),
            &mut fetch,
            &mut |_, _| {},
        );
        assert_eq!(cut.failed, 1);
    }

    #[test]
    fn a_background_named_like_another_format_still_gives_a_cover() {
        let songs = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        songs_with(
            songs.path(),
            "321 Artist - Title",
            "0,0,\"BG.jpg\",0,0",
            Some(("BG.jpg", png(1366, 768))),
        );
        let mut fetch = Counting::new(jpeg(900, 250));
        let found = covers(
            &[CoverKey::Set(321)],
            cache.path(),
            Some(&LocalCovers {
                songs: Some(songs.path().to_owned()),
                ..LocalCovers::default()
            }),
            &mut fetch,
            &mut |_, _| {},
        );
        assert!(fetch.calls.is_empty(), "{:?}", fetch.calls);
        assert!(found.found.contains_key(&CoverKey::Set(321)));
    }

    #[test]
    fn a_background_outside_the_map_folder_is_never_read() {
        let songs = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        fs::write(songs.path().join("private.png"), png(1920, 1080)).unwrap();
        let outside = songs.path().join("private.png");
        songs_with(
            songs.path(),
            "111 Artist - Title",
            "0,0,\"../private.png\",0,0",
            None,
        );
        songs_with(
            songs.path(),
            "222 Artist - Title",
            &format!("0,0,\"{}\",0,0", outside.display()),
            None,
        );
        let mut fetch = Counting::new(jpeg(900, 250));
        covers(
            &[CoverKey::Set(111), CoverKey::Set(222)],
            cache.path(),
            Some(&LocalCovers {
                songs: Some(songs.path().to_owned()),
                ..LocalCovers::default()
            }),
            &mut fetch,
            &mut |_, _| {},
        );
        assert_eq!(fetch.calls, [cover_url(111), cover_url(222)]);
    }

    #[test]
    fn a_background_too_large_to_decode_safely_is_skipped() {
        let songs = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        songs_with(
            songs.path(),
            "333 Artist - Title",
            "0,0,\"wide.png\",0,0",
            Some(("wide.png", png(20_000, 4))),
        );
        let mut fetch = Counting::new(jpeg(900, 250));
        covers(
            &[CoverKey::Set(333)],
            cache.path(),
            Some(&LocalCovers {
                songs: Some(songs.path().to_owned()),
                ..LocalCovers::default()
            }),
            &mut fetch,
            &mut |_, _| {},
        );
        assert_eq!(fetch.calls, [cover_url(333)]);
    }

    #[test]
    fn a_set_without_a_local_background_is_downloaded() {
        let songs = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        songs_with(
            songs.path(),
            "456 Artist - Title",
            "0,0,\"gone.jpg\",0,0",
            None,
        );
        let mut fetch = Counting::new(jpeg(900, 250));
        let found = covers(
            &[CoverKey::Set(456), CoverKey::Set(789)],
            cache.path(),
            Some(&LocalCovers {
                songs: Some(songs.path().to_owned()),
                ..LocalCovers::default()
            }),
            &mut fetch,
            &mut |_, _| {},
        );
        assert_eq!(fetch.calls, [cover_url(456), cover_url(789)]);
        assert_eq!(found.found.len(), 2);
    }

    const OLD_MD5: &str = "0123456789ABCDEF0123456789abcdef";

    fn plain(color: [u8; 3]) -> Vec<u8> {
        let mut bytes = Vec::new();
        RgbImage::from_pixel(1600, 900, Rgb(color))
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        bytes
    }

    fn played(songs: &std::path::Path, folder: &str) -> std::path::PathBuf {
        songs
            .join(folder)
            .join("Artist - Title (Mapper) [Hard].osu")
    }

    #[test]
    fn cover_keys_take_only_a_plain_md5() {
        assert_eq!(CoverKey::of(Some(5), "../x"), Some(CoverKey::Set(5)));
        assert_eq!(
            CoverKey::of(None, OLD_MD5),
            Some(CoverKey::Map(OLD_MD5.to_ascii_lowercase()))
        );
        for bad in [
            "",
            "../../etc/passwd",
            "0123456789abcdef0123456789abcde/",
            "abc",
        ] {
            assert_eq!(CoverKey::of(None, bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_map_without_a_set_number_gets_its_cover_from_its_own_folder() {
        let songs = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        songs_with(
            songs.path(),
            "Old Artist - Old Title",
            "0,0,\"bg.jpg\",0,0",
            Some(("bg.jpg", jpeg(1920, 1080))),
        );
        let key = CoverKey::of(None, OLD_MD5).unwrap();
        let local = LocalCovers {
            songs: Some(songs.path().to_owned()),
            lazer: None,
            maps: HashMap::from([(key.clone(), played(songs.path(), "Old Artist - Old Title"))]),
        };
        let mut fetch = Counting::new(jpeg(900, 250));
        let found = covers(
            std::slice::from_ref(&key),
            cache.path(),
            Some(&local),
            &mut fetch,
            &mut |_, _| {},
        );
        assert!(fetch.calls.is_empty(), "{:?}", fetch.calls);
        assert!(found.found.contains_key(&key));
        assert!(
            cache
                .path()
                .join(format!("map-{}.jpg", OLD_MD5.to_ascii_lowercase()))
                .is_file()
        );
        let again = covers(
            std::slice::from_ref(&key),
            cache.path(),
            None,
            &mut CachedCovers(&mut fetch),
            &mut |_, _| {},
        );
        assert!(again.found.contains_key(&key));
    }

    #[test]
    fn a_set_in_a_folder_without_its_number_is_cut_from_the_played_map() {
        let songs = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        songs_with(
            songs.path(),
            "Dancing Kung Fu",
            "0,0,\"bg.png\",0,0",
            Some(("bg.png", png(1920, 1080))),
        );
        let local = LocalCovers {
            songs: Some(songs.path().to_owned()),
            lazer: None,
            maps: HashMap::from([(CoverKey::Set(77), played(songs.path(), "Dancing Kung Fu"))]),
        };
        let mut fetch = Counting::new(jpeg(900, 250));
        let found = covers(
            &[CoverKey::Set(77)],
            cache.path(),
            Some(&local),
            &mut fetch,
            &mut |_, _| {},
        );
        assert!(fetch.calls.is_empty(), "{:?}", fetch.calls);
        assert!(found.found.contains_key(&CoverKey::Set(77)));
    }

    #[test]
    fn the_played_difficulty_gives_its_own_background() {
        let songs = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let folder = songs.path().join("12 Artist - Title");
        fs::create_dir_all(&folder).unwrap();
        for (version, background, color) in [
            ("Easy", "easy.png", [200, 30, 30]),
            ("Hard", "hard.png", [30, 30, 200]),
        ] {
            fs::write(
                folder.join(format!("Artist - Title (Mapper) [{version}].osu")),
                format!("osu file format v14\n\n[Events]\n0,0,\"{background}\",0,0\n"),
            )
            .unwrap();
            fs::write(folder.join(background), plain(color)).unwrap();
        }
        let local = LocalCovers {
            songs: Some(songs.path().to_owned()),
            lazer: None,
            maps: HashMap::from([(
                CoverKey::Set(12),
                folder.join("Artist - Title (Mapper) [Hard].osu"),
            )]),
        };
        let found = covers(
            &[CoverKey::Set(12)],
            cache.path(),
            Some(&local),
            &mut Counting::new(Vec::new()),
            &mut |_, _| {},
        );
        let cover = image::load_from_memory(&found.found[&CoverKey::Set(12)])
            .unwrap()
            .to_rgb8();
        let Rgb([red, _, blue]) = *cover.get_pixel(450, 125);
        assert!(blue > 150 && red < 80, "{red} {blue}");
    }

    #[test]
    fn a_map_key_is_never_downloaded() {
        let cache = tempfile::tempdir().unwrap();
        let mut fetch = Counting::new(jpeg(900, 250));
        let key = CoverKey::of(None, OLD_MD5).unwrap();
        let found = covers(&[key], cache.path(), None, &mut fetch, &mut |_, _| {});
        assert!(fetch.calls.is_empty(), "{:?}", fetch.calls);
        assert!(found.found.is_empty());
        assert_eq!(found.failed, 0);
    }

    #[test]
    fn a_cover_tile_is_the_darkened_middle_of_the_cover_with_rounded_corners() {
        let tile = cover_tile(&png(900, 250)).unwrap();
        assert_eq!((tile.width(), tile.height()), (TILE, TILE));
        let pixels = tile.as_slice();
        let at = |x: u32, y: u32| pixels[(y * TILE + x) as usize];
        let middle = at(TILE / 2, TILE / 2);
        assert_eq!((middle.r, middle.g, middle.b, middle.a), (170, 85, 43, 255));
        for (x, y) in [(0, 0), (TILE - 1, 0), (0, TILE - 1), (TILE - 1, TILE - 1)] {
            assert_eq!(at(x, y).a, 0, "corner {x} {y}");
        }
        assert_eq!(at(TILE / 2, 0).a, 255);
        assert_eq!(at(6, 6).a, 255);
        let blank = blank_tile();
        assert_eq!(blank.as_slice()[0].a, 0);
        assert_eq!(blank.as_slice()[(6 * TILE + 6) as usize].a, 255);
        assert_eq!(
            blank.as_slice()[(TILE / 2 * TILE + TILE / 2) as usize].a,
            255
        );
    }

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let image = RgbImage::from_fn(width, height, |x, y| {
            Rgb([(x % 251) as u8, (y % 241) as u8, 128])
        });
        let mut bytes = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Jpeg)
            .unwrap();
        bytes
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let image = RgbImage::from_pixel(width, height, Rgb([200, 100, 50]));
        let mut bytes = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        bytes
    }

    struct Counting {
        calls: Vec<String>,
        missing: Vec<String>,
        failing: Vec<String>,
        body: Vec<u8>,
    }

    impl Counting {
        fn new(body: Vec<u8>) -> Self {
            Self {
                calls: Vec::new(),
                missing: Vec::new(),
                failing: Vec::new(),
                body,
            }
        }
    }

    impl Fetch for Counting {
        fn get(&mut self, url: &str) -> Result<Option<Vec<u8>>> {
            self.calls.push(url.to_string());
            if self.failing.iter().any(|u| u == url) {
                bail!("network down");
            }
            if self.missing.iter().any(|u| u == url) {
                return Ok(None);
            }
            Ok(Some(self.body.clone()))
        }
    }

    #[test]
    fn the_cover_url_points_at_the_ppy_cdn() {
        assert_eq!(
            cover_url(2190501),
            "https://assets.ppy.sh/beatmaps/2190501/covers/cover.jpg"
        );
    }

    #[test]
    fn cover_strip_is_exactly_612_by_116() {
        for (w, h) in [(900, 250), (400, 400), (1200, 200)] {
            let strip = cover_strip(&jpeg(w, h)).unwrap();
            assert_eq!((strip.width(), strip.height()), (STRIP_WIDTH, STRIP_HEIGHT));
        }
    }

    #[test]
    fn cover_fade_goes_from_35_percent_to_nothing() {
        let strip = cover_strip(&jpeg(900, 250)).unwrap();
        let pixels = strip.as_slice();
        let middle = (STRIP_HEIGHT / 2) as usize * STRIP_WIDTH as usize;
        let first = pixels[middle].a;
        let last = pixels[middle + STRIP_WIDTH as usize - 1].a;
        assert!((88..=90).contains(&first), "first alpha {first}");
        assert_eq!(last, 0);
    }

    #[test]
    fn cover_strip_rounds_only_its_left_corners() {
        let strip = cover_strip(&jpeg(900, 250)).unwrap();
        let pixels = strip.as_slice();
        let at = |x: usize, y: usize| pixels[y * STRIP_WIDTH as usize + x].a;
        assert_eq!(at(0, 0), 0);
        assert_eq!(at(0, STRIP_HEIGHT as usize - 1), 0);
        assert!(at(0, STRIP_HEIGHT as usize / 2) > 80);
    }

    #[test]
    fn avatar_corners_are_transparent() {
        let avatar = rounded_square(&png(300, 300), 128, 28.0).unwrap();
        assert_eq!((avatar.width(), avatar.height()), (128, 128));
        let pixels = avatar.as_slice();
        for (x, y) in [(0, 0), (127, 0), (0, 127), (127, 127)] {
            assert_eq!(pixels[y * 128 + x].a, 0, "corner {x},{y}");
        }
        assert_eq!(pixels[64 * 128 + 64].a, 255);
        assert_eq!(pixels[64 * 128].a, 255);
    }

    #[test]
    fn a_non_square_avatar_is_cropped_to_the_size() {
        let avatar = rounded_square(&png(300, 200), 208, 44.0).unwrap();
        assert_eq!((avatar.width(), avatar.height()), (208, 208));
    }

    #[test]
    fn cached_covers_are_not_downloaded_again() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("7.jpg"), jpeg(20, 10)).unwrap();
        let mut fetch = Counting::new(jpeg(30, 15));
        let mut seen = Vec::new();
        let found = covers(
            &[CoverKey::Set(7), CoverKey::Set(8)],
            dir.path(),
            None,
            &mut fetch,
            &mut |done, total| seen.push((done, total)),
        );
        assert_eq!(fetch.calls, vec![cover_url(8)]);
        assert_eq!(found.found.len(), 2);
        assert_eq!(found.found[&CoverKey::Set(7)], jpeg(20, 10));
        assert!(dir.path().join("8.jpg").exists());
        assert_eq!(seen.last(), Some(&(2, 2)));

        let mut again = Counting::new(Vec::new());
        let found = covers(
            &[CoverKey::Set(7), CoverKey::Set(8)],
            dir.path(),
            None,
            &mut again,
            &mut |_, _| {},
        );
        assert!(again.calls.is_empty());
        assert_eq!(found.found.len(), 2);
        assert_eq!(found.failed, 0);
    }

    #[test]
    fn a_missing_cover_is_skipped_and_the_failure_counts_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let mut fetch = Counting::new(jpeg(30, 15));
        fetch.missing.push(cover_url(1));
        fetch.failing.push(cover_url(2));
        let found = covers(
            &[CoverKey::Set(1), CoverKey::Set(2), CoverKey::Set(3)],
            dir.path(),
            None,
            &mut fetch,
            &mut |_, _| {},
        );
        assert!(found.found.is_empty());
        assert_eq!(found.failed, 2);
        assert!(!dir.path().join("1.jpg").exists());
        assert!(!dir.path().join("2.jpg").exists());
    }

    #[test]
    fn a_network_error_stops_the_downloads_and_serves_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("4.jpg"), jpeg(20, 10)).unwrap();
        let mut fetch = Counting::new(jpeg(30, 15));
        fetch.failing.push(cover_url(2));
        fetch.missing.push(cover_url(1));
        let found = covers(
            &[
                CoverKey::Set(1),
                CoverKey::Set(2),
                CoverKey::Set(3),
                CoverKey::Set(4),
                CoverKey::Set(5),
            ],
            dir.path(),
            None,
            &mut fetch,
            &mut |_, _| {},
        );
        assert_eq!(fetch.calls, vec![cover_url(1), cover_url(2)]);
        assert_eq!(found.failed, 3);
        assert_eq!(
            found.found.keys().cloned().collect::<Vec<_>>(),
            vec![CoverKey::Set(4)]
        );
    }

    #[test]
    fn cached_only_covers_never_reach_the_network() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("4.jpg"), jpeg(20, 10)).unwrap();
        let mut inner = Counting::new(jpeg(30, 15));
        let mut fetch = CachedCovers(&mut inner);
        let found = covers(
            &[CoverKey::Set(3), CoverKey::Set(4)],
            dir.path(),
            None,
            &mut fetch,
            &mut |_, _| {},
        );
        assert_eq!(found.found.len(), 1);
        assert_eq!(found.failed, 0);
        let avatar = fetch.get("https://a.ppy.sh/7").unwrap();
        assert!(avatar.is_some());
        assert_eq!(inner.calls, vec!["https://a.ppy.sh/7".to_owned()]);
    }

    #[test]
    fn only_wide_export_rows_request_full_art_even_when_shared_with_tiles() {
        let dir = tempfile::tempdir().unwrap();
        let mut fetch = Counting::new(jpeg(400, 140));
        let keys = [CoverKey::Set(11), CoverKey::Set(12)];
        let mut calls = Vec::new();
        let out = super::artwork(
            &keys[..1],
            &keys,
            dir.path(),
            None,
            &mut fetch,
            &mut |i, n| calls.push((i, n)),
        );
        assert_eq!(calls, [(1, 2), (2, 2)]);
        assert_eq!(out.found.len(), 2);
        assert_eq!(fetch.calls, [cover_url(11), super::card_url(12)]);
        assert!(dir.path().join("11.jpg").exists());
        assert!(!dir.path().join("12.jpg").exists());
        assert!(dir.path().join("cards/12.jpg").exists());
        let again = super::artwork(&[], &keys, dir.path(), None, &mut fetch, &mut |_, _| {});
        assert_eq!(again.found.len(), 2);
        assert_eq!(fetch.calls.len(), 2);
        fetch.missing.push(cover_url(12));
        let fallback = super::artwork(&keys, &[], dir.path(), None, &mut fetch, &mut |_, _| {});
        assert_eq!(fallback.found.len(), 2);
        assert_eq!(fetch.calls.last(), Some(&cover_url(12)));
    }

    #[test]
    fn a_local_card_is_reused_and_the_wide_export_reads_the_original() {
        let songs = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        songs_with(
            songs.path(),
            "44 Song",
            r#"0,0,"bg.png",0,0"#,
            Some(("bg.png", png(960, 560))),
        );
        let local = LocalCovers {
            songs: Some(songs.path().to_owned()),
            ..Default::default()
        };
        let mut fetch = Counting::new(Vec::new());
        let key = [CoverKey::Set(44)];
        let first = super::artwork(
            &[],
            &key,
            cache.path(),
            Some(&local),
            &mut fetch,
            &mut |_, _| {},
        );
        let size = |bytes: &[u8]| {
            let image = image::load_from_memory(bytes).unwrap();
            (image.width(), image.height())
        };
        assert_eq!(size(&first.found[&key[0]]), (400, 140));
        assert!(cache.path().join("cards/44.jpg").is_file());
        let wide = super::artwork(
            &key,
            &key,
            cache.path(),
            Some(&local),
            &mut fetch,
            &mut |_, _| {},
        );
        assert_eq!(size(&wide.found[&key[0]]), (900, 250));
        assert!(fetch.calls.is_empty());
    }

    #[test]
    fn a_damaged_full_cover_does_not_hide_a_working_card() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("11.jpg"), b"broken").unwrap();
        let bytes = jpeg(400, 140);
        crate::map_cards::save(dir.path(), 11, &bytes).unwrap();
        let mut fetch = Counting::new(Vec::new());
        let key = [CoverKey::Set(11)];
        let result = super::artwork(&[], &key, dir.path(), None, &mut fetch, &mut |_, _| {});
        assert_eq!(&result.found[&key[0]], &bytes);
        assert!(fetch.calls.is_empty());
    }

    #[test]
    fn score_banners_are_rendered_at_physical_size_without_repeated_columns() {
        let src = image::RgbaImage::from_fn(400, 140, |x, y| {
            image::Rgba([(x % 128) as u8 * 2, (y % 128) as u8 * 2, 0, 255])
        });
        let original = slint::Image::from_rgba8(super::into_buffer(&src));
        for (width, height) in [(416, 112), (520, 140), (624, 168), (832, 224)] {
            let fitted = super::fit_score_banner(original.clone(), width, height);
            let pixels = fitted.to_rgba8().unwrap();
            assert_eq!(pixels.width(), width as u32);
            assert_eq!(pixels.height(), height as u32);
            let row = &pixels.as_slice()[10..110];
            assert!(row.windows(2).filter(|pair| pair[0].r == pair[1].r).count() < 10);
        }
        let empty = super::fit_score_banner(original.clone(), 0, 0);
        assert_eq!(empty.size(), original.size());
    }

    #[test]
    fn score_banners_keep_the_centre_and_crop_the_edges() {
        let src = image::RgbaImage::from_fn(900, 250, |_, y| {
            image::Rgba([if (4..246).contains(&y) { 255 } else { 0 }, 0, 0, 255])
        });
        let original = slint::Image::from_rgba8(super::into_buffer(&src));
        let fitted = super::fit_score_banner(original, 520, 140);
        let pixels = fitted.to_rgba8().unwrap();
        assert!(pixels.as_slice().iter().all(|px| px.r > 245));
    }
}
