use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::{Context, Result, anyhow};
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};
use jiff::tz::TimeZone;
use osu_scans_app::history::{self, SavedScan};
use osu_scans_app::{cache, setup};
use osu_scans_core::files::write_atomic;
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, WindowAdapter, WindowEvent};
use slint::{
    ComponentHandle, Image, ModelRc, PhysicalSize, PlatformError, Rgba8Pixel, SharedPixelBuffer,
    SharedString, VecModel,
};

use crate::avatar;
use crate::share::account::{self, account_card};
use crate::share::art::{self, Art};
use crate::share::milestones::{self, Lane, Mark, MilestonePlay, Ring, milestones_card};
use crate::share::model::{
    ShareOptions, ShareRow, Stats, cover_keys, lost_empty_text, lost_rows, mods_width,
    player_summary, potential_rows, stats, subtitle, subtitle_with, unranked_picture,
};
use crate::share::rasters::{self, CachedCovers, CoverKey, Fetch, HttpFetch};
use crate::share::stars::StarChoice;
use crate::share::stars::stars_card;
use crate::table::{when_day, when_short};
use crate::timeline_view::{coverage_note, first_label};
use crate::{
    ShareAccount, ShareAccountRow, ShareArt, ShareBadge, ShareItem, ShareLost, ShareMark,
    ShareMilestoneLane, ShareMilestonePlay, ShareMilestones, ShareMod, SharePotential,
    ShareStarSection, ShareStars,
};

pub const FAILURE_PREFIX: &str = "cannot render the share images: ";
pub const SCALE: f32 = 2.0;
pub const HEADER_AVATAR: (u32, f32) = (128, 28.0);
pub const BADGE_AVATAR: (u32, f32) = (208, 44.0);
pub const LOST_FILE: &str = "lost_scores.png";
pub const POTENTIAL_FILE: &str = "potential_top.png";
pub const BADGE_FILE: &str = "summary_badge.png";
pub const MILESTONES_FILE: &str = "milestones.png";
pub const ACCOUNT_FILE: &str = "milestones_account.png";
pub const STARS_FILE: &str = "milestones_stars.png";
pub const UNRANKED_FILE: &str = "unranked_top.png";

pub const SUMMARY_SECTION: &str = "Summary";
const LOST_SECTION: &str = "Lost scores";
const MILESTONES_SECTION: &str = "Milestones";
const UNRANKED_SECTION: &str = "Unranked PP";

const IMAGES: [(&str, &str, &str, &str); 7] = [
    (BADGE_FILE, "Badge", "badge", SUMMARY_SECTION),
    (MILESTONES_FILE, "Plays", "milestones", MILESTONES_SECTION),
    (ACCOUNT_FILE, "Account", "account", MILESTONES_SECTION),
    (STARS_FILE, "Stars", "stars", MILESTONES_SECTION),
    (LOST_FILE, "Lost scores", "lost", LOST_SECTION),
    (POTENTIAL_FILE, "Potential Top", "potential", LOST_SECTION),
    (UNRANKED_FILE, "Potential Top", "unranked", UNRANKED_SECTION),
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareImage {
    pub label: &'static str,
    pub kind: &'static str,
    pub section: &'static str,
    pub path: PathBuf,
}

pub const PICTURES_VERSION: u32 = 7;
const VERSION_FILE: &str = "pictures.version";

pub fn drawn_version(folder: &Path) -> u32 {
    std::fs::read_to_string(folder.join(VERSION_FILE))
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(1)
}

pub fn images_in(folder: &Path) -> Vec<ShareImage> {
    IMAGES
        .iter()
        .map(|(file, label, kind, section)| ShareImage {
            label,
            kind,
            section,
            path: folder.join(file),
        })
        .filter(|image| image.path.is_file())
        .collect()
}

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

#[derive(Default)]
pub struct Prepared {
    pub strips: HashMap<CoverKey, Pixels>,
    pub tiles: HashMap<CoverKey, Pixels>,
    pub header_avatar: Option<Pixels>,
    pub badge_avatar: Option<Pixels>,
    pub covers_total: usize,
    pub covers_failed: usize,
    pub avatar_error: Option<String>,
}

impl Prepared {
    pub fn warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        if self.covers_failed > 0 {
            warnings.push(format!(
                "{} of {} covers could not be used",
                self.covers_failed, self.covers_total
            ));
        }
        if let Some(error) = &self.avatar_error {
            warnings.push(format!("The avatar could not be downloaded: {error}"));
        }
        warnings
    }
}

pub struct Output {
    pub paths: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

pub struct Rendered {
    pub file: &'static str,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub struct Caches {
    pub covers: Option<PathBuf>,
    pub avatars: Option<PathBuf>,
}

impl Caches {
    pub fn standard() -> Self {
        Self {
            covers: cache::covers_dir(),
            avatars: cache::avatars_dir(),
        }
    }
}

thread_local! {
    static LAST_WINDOW: RefCell<Option<Rc<MinimalSoftwareWindow>>> = const { RefCell::new(None) };
}

struct Offscreen;

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        LAST_WINDOW.with(|slot| *slot.borrow_mut() = Some(window.clone()));
        Ok(window)
    }
}

pub fn use_offscreen_platform() -> Result<()> {
    slint::platform::set_platform(Box::new(Offscreen))
        .map_err(|error| anyhow!("cannot set up the offscreen renderer: {error}"))
}

fn draw<C: ComponentHandle>(
    component: &C,
    logical_width: f32,
    logical_height: f32,
    file: &'static str,
) -> Result<Rendered> {
    let window = LAST_WINDOW
        .with(|slot| slot.borrow_mut().take())
        .context("the offscreen renderer has not been set up")?;
    window.dispatch_event(WindowEvent::ScaleFactorChanged {
        scale_factor: SCALE,
    });
    component.show()?;
    let width = (logical_width * SCALE).round() as u32;
    let height = (logical_height * SCALE).round() as u32;
    window.set_size(PhysicalSize::new(width, height));
    for _ in 0..4 {
        slint::platform::update_timers_and_animations();
        window.request_redraw();
    }
    let mut buffer = vec![PremultipliedRgbaColor::default(); width as usize * height as usize];
    let drawn = window.draw_if_needed(|renderer| {
        renderer.render(&mut buffer, width as usize);
    });
    component.hide()?;
    if !drawn {
        return Err(anyhow!("the renderer produced no frame"));
    }
    let mut rgba = Vec::with_capacity(buffer.len() * 4);
    for pixel in &buffer {
        let alpha = u32::from(pixel.alpha);
        let straight = |channel: u8| {
            (u32::from(channel) * 255 + alpha / 2)
                .checked_div(alpha)
                .map_or(0, |value| value.min(255) as u8)
        };
        rgba.extend_from_slice(&[
            straight(pixel.red),
            straight(pixel.green),
            straight(pixel.blue),
            pixel.alpha,
        ]);
    }
    Ok(Rendered {
        file,
        width,
        height,
        rgba,
    })
}

fn item(row: &ShareRow, prepared: &Prepared, art: &Art) -> ShareItem {
    let cover = row
        .cover
        .as_ref()
        .and_then(|key| prepared.strips.get(key))
        .map(|strip| Image::from_rgba8(strip.clone()));
    let mods: Vec<ShareMod> = row
        .mods
        .iter()
        .map(|acronym| {
            let icon = art.module(acronym);
            ShareMod {
                has_icon: icon.is_some(),
                icon: icon.unwrap_or_default(),
                text: acronym.as_str().into(),
            }
        })
        .collect();
    ShareItem {
        place: row.place.as_str().into(),
        title: row.title.as_str().into(),
        artist: row.artist.as_str().into(),
        version: row.version.as_str().into(),
        creator: row.creator.as_str().into(),
        ago: row.ago.as_str().into(),
        accuracy: row.accuracy.as_str().into(),
        pp: row.pp.as_str().into(),
        sub_red: row.sub_red.as_str().into(),
        lost: row.lost,
        grade: art.grade(row.grade),
        has_cover: cover.is_some(),
        cover: cover.unwrap_or_default(),
        mods: ModelRc::new(VecModel::from(mods)),
        status_icon: row.mark,
        lazer: row.lazer,
    }
}

fn items(rows: &[ShareRow], prepared: &Prepared, art: &Art) -> ModelRc<ShareItem> {
    let list: Vec<ShareItem> = rows.iter().map(|row| item(row, prepared, art)).collect();
    ModelRc::new(VecModel::from(list))
}

fn physical(logical: f32) -> u32 {
    (logical * SCALE).round() as u32
}

fn wide_backdrop(image_height: f32) -> Image {
    Image::from_rgba8(art::backdrop_wide(physical(image_height)))
}

fn backdrop_height(image_height: f32) -> f32 {
    physical(image_height).min(art::BACKDROP_WIDE_HEIGHT) as f32 / SCALE
}

fn avatar(buffer: &Option<Pixels>) -> Image {
    buffer.clone().map(Image::from_rgba8).unwrap_or_default()
}

fn share_art(art: &Art) -> ShareArt {
    ShareArt {
        lemon_small: art.lemon_small.clone(),
        lemon_large: art.lemon_large.clone(),
        clock: art.clock.clone(),
        trend_down: art.trend_down.clone(),
    }
}

struct TopWords<'a> {
    title: &'a str,
    subtitle: &'a str,
    gain: &'a str,
    count: &'a str,
}

struct Header<'a> {
    nick: &'a str,
    day: &'a str,
    prepared: &'a Prepared,
    art: &'a Art,
}

fn top_picture(
    rows: &[ShareRow],
    card: &Stats,
    words: TopWords,
    header: Header,
) -> Result<SharePotential> {
    let top = SharePotential::new()?;
    top.set_avatar(avatar(&header.prepared.header_avatar));
    top.set_art(share_art(header.art));
    top.set_mods_width(mods_width(rows));
    top.set_rows(items(rows, header.prepared, header.art));
    top.set_backdrop(wide_backdrop(top.get_image_height()));
    top.set_backdrop_height(backdrop_height(top.get_image_height()));
    top.set_nick(header.nick.into());
    top.set_date(header.day.into());
    top.set_heading(words.title.into());
    top.set_subtitle(words.subtitle.into());
    top.set_gain_label(words.gain.into());
    top.set_count_label(words.count.into());
    top.set_pp_from(card.pp_from.as_str().into());
    top.set_pp_to(card.pp_to.as_str().into());
    top.set_pp_delta(card.pp_delta.as_str().into());
    top.set_accuracy_from(card.accuracy_from.as_str().into());
    top.set_accuracy_to(card.accuracy_to.as_str().into());
    top.set_accuracy_delta(card.accuracy_delta.as_str().into());
    top.set_accuracy_rises(card.accuracy_rises);
    top.set_lost_in_top(card.lost_in_top.as_str().into());
    Ok(top)
}

pub fn render_images(
    scan: &SavedScan,
    options: &ShareOptions,
    prepared: &Prepared,
    zone: &TimeZone,
) -> Result<Vec<Rendered>> {
    let art = Art::load();
    let day = when_day(scan.made_at, zone);
    let mut images = Vec::new();

    let lost_any = scan.lost_total > 0;
    if lost_any {
        let rows = lost_rows(scan, options);
        let lost = ShareLost::new()?;
        lost.set_avatar(avatar(&prepared.header_avatar));
        lost.set_art(share_art(&art));
        lost.set_mods_width(mods_width(&rows));
        lost.set_rows(items(&rows, prepared, &art));
        lost.set_empty_text(lost_empty_text(scan).replace(". ", ".\n").into());
        lost.set_backdrop(wide_backdrop(lost.get_image_height()));
        lost.set_backdrop_height(backdrop_height(lost.get_image_height()));
        lost.set_nick(SharedString::from(scan.player_name.as_str()));
        lost.set_subtitle(subtitle(scan, options).into());
        lost.set_date(day.as_str().into());
        images.push(draw(&lost, 980.0, lost.get_image_height(), LOST_FILE)?);
    }

    if let Some(potential) = &scan.potential {
        if lost_any {
            let top = top_picture(
                &potential_rows(scan, options),
                &stats(potential),
                TopWords {
                    title: "Potential Top",
                    subtitle: "if peppy had kept my best plays",
                    gain: "Now \u{2192} with lost plays",
                    count: "Lost plays in my top",
                },
                Header {
                    nick: &scan.player_name,
                    day: &day,
                    prepared,
                    art: &art,
                },
            )?;
            images.push(draw(&top, 980.0, top.get_image_height(), POTENTIAL_FILE)?);
        }
        if let Some(picture) = unranked_picture(scan, options) {
            let top = top_picture(
                &picture.rows,
                &picture.stats,
                TopWords {
                    title: "Unranked PP",
                    subtitle: &picture.subtitle,
                    gain: "Now \u{2192} with these plays",
                    count: "New in my top",
                },
                Header {
                    nick: &scan.player_name,
                    day: &day,
                    prepared,
                    art: &art,
                },
            )?;
            images.push(draw(&top, 980.0, top.get_image_height(), UNRANKED_FILE)?);
        }

        let badge = ShareBadge::new()?;
        let summary = player_summary(scan);
        badge.set_backdrop(art.backdrop_badge.clone());
        badge.set_avatar(avatar(&prepared.badge_avatar));
        badge.set_art(share_art(&art));
        badge.set_nick(SharedString::from(scan.player_name.as_str()));
        badge.set_date(when_short(scan.made_at, zone).into());
        badge.set_lost(summary.lost.as_str().into());
        badge.set_reworks(summary.reworks.as_str().into());
        badge.set_reworks_tone(summary.reworks_tone as i32);
        badge.set_earned(summary.earned.as_str().into());
        badge.set_unranked(summary.unranked.as_str().into());
        images.push(draw(&badge, 520.0, badge.get_image_height(), BADGE_FILE)?);
    }

    let note = coverage_note(scan.coverage, zone);
    let first = first_label(
        scan.timeline
            .as_ref()
            .is_some_and(|timeline| timeline.partial),
    );
    if let Some(card) = scan
        .timeline
        .as_ref()
        .and_then(|timeline| milestones_card(timeline, zone))
    {
        let picture = ShareMilestones::new()?;
        picture.set_avatar(avatar(&prepared.header_avatar));
        picture.set_art(share_art(&art));
        picture.set_nick(SharedString::from(scan.player_name.as_str()));
        picture.set_date(day.as_str().into());
        picture.set_subtitle(subtitle_with(&card.chart.subtitle, &note).into());
        picture.set_first(first.into());
        picture.set_path(card.chart.path.as_str().into());
        picture.set_plays_path(card.chart.plays_path.as_str().into());
        picture.set_ticks(share_marks(&card.chart.ticks));
        picture.set_firsts(share_marks(&card.chart.firsts));
        picture.set_again(share_marks(&card.chart.again));
        picture.set_years(share_marks(&card.chart.years));
        picture.set_lazer(share_marks(&card.chart.lazer));
        picture.set_lazer_early(card.chart.lazer_early);
        picture.set_lanes(milestone_lanes(&card.lanes, prepared, &art, &|milestone| {
            milestone.to_string()
        }));
        picture.set_rows(i32::try_from(card.rows()).unwrap_or(i32::MAX));
        picture.set_extra_lines(i32::try_from(card.extra_lines()).unwrap_or(i32::MAX));
        picture.set_since(card.chart.since.as_str().into());
        picture.set_lazer_since(card.chart.lazer_since.as_str().into());
        picture.set_now_pp(card.chart.now.as_str().into());
        picture.set_peak(card.chart.peak.as_str().into());
        picture.set_earned(card.chart.earned.as_str().into());
        picture.set_reworks(card.chart.reworks.as_str().into());
        picture.set_reworks_tone(card.chart.reworks_tone as i32);
        picture.set_backdrop(wide_backdrop(picture.get_image_height()));
        picture.set_backdrop_height(backdrop_height(picture.get_image_height()));
        images.push(draw(
            &picture,
            980.0,
            picture.get_image_height(),
            MILESTONES_FILE,
        )?);
    }

    if let Some(card) = scan
        .timeline
        .as_ref()
        .and_then(|timeline| account_card(timeline, zone))
    {
        let picture = ShareAccount::new()?;
        picture.set_avatar(avatar(&prepared.header_avatar));
        picture.set_art(share_art(&art));
        picture.set_nick(SharedString::from(scan.player_name.as_str()));
        picture.set_date(day.as_str().into());
        picture.set_subtitle(subtitle_with(&card.subtitle, &note).into());
        picture.set_first(first.into());
        picture.set_track_years(share_marks(&card.years));
        picture.set_track(account::TRACK as f32);
        picture.set_rows(ModelRc::new(VecModel::from(
            card.rows
                .iter()
                .map(|row| ShareAccountRow {
                    label: row.label.as_str().into(),
                    then_x: row.then_x,
                    now_x: row.now_x.unwrap_or(row.then_x),
                    has_now: row.now_x.is_some(),
                    then_text: row.then_text.as_str().into(),
                    now_text: row.now_text.as_str().into(),
                    gap: row.gap.as_str().into(),
                })
                .collect::<Vec<_>>(),
        )));
        picture.set_since(card.stats.since.as_str().into());
        picture.set_lazer_since(card.stats.lazer_since.as_str().into());
        picture.set_now_pp(card.stats.now.as_str().into());
        picture.set_peak(card.stats.peak.as_str().into());
        picture.set_earned(card.stats.earned.as_str().into());
        picture.set_reworks(card.stats.reworks.as_str().into());
        picture.set_reworks_tone(card.stats.reworks_tone as i32);
        picture.set_backdrop(wide_backdrop(picture.get_image_height()));
        picture.set_backdrop_height(backdrop_height(picture.get_image_height()));
        images.push(draw(
            &picture,
            980.0,
            picture.get_image_height(),
            ACCOUNT_FILE,
        )?);
    }

    if let Some(card) = scan
        .timeline
        .as_ref()
        .and_then(|timeline| stars_card(timeline, zone, options.stars))
    {
        let picture = ShareStars::new()?;
        picture.set_avatar(avatar(&prepared.header_avatar));
        picture.set_art(share_art(&art));
        picture.set_nick(SharedString::from(scan.player_name.as_str()));
        picture.set_date(day.as_str().into());
        picture.set_subtitle(subtitle_with(&card.subtitle, &note).into());
        picture.set_first(first.into());
        picture.set_sections(ModelRc::new(VecModel::from(
            card.sections
                .iter()
                .map(|section| ShareStarSection {
                    title: section.title.into(),
                    lanes: milestone_lanes(&section.lanes, prepared, &art, &|level| {
                        format!("{level}\u{2605}")
                    }),
                })
                .collect::<Vec<_>>(),
        )));
        picture.set_rows(i32::try_from(card.rows()).unwrap_or(i32::MAX));
        picture.set_extra_lines(i32::try_from(card.extra_lines()).unwrap_or(i32::MAX));
        picture.set_best_pass(card.best_pass.as_str().into());
        picture.set_best_full_combo(card.best_full_combo.as_str().into());
        picture.set_best_perfect(card.best_perfect.as_str().into());
        picture.set_backdrop(wide_backdrop(picture.get_image_height()));
        picture.set_backdrop_height(backdrop_height(picture.get_image_height()));
        images.push(draw(
            &picture,
            980.0,
            picture.get_image_height(),
            STARS_FILE,
        )?);
    }
    Ok(images)
}

fn milestone_lanes(
    lanes: &[Lane],
    prepared: &Prepared,
    art: &Art,
    label: &dyn Fn(u32) -> String,
) -> ModelRc<ShareMilestoneLane> {
    lane_items(
        lanes,
        &|key| {
            prepared
                .tiles
                .get(key)
                .map(|pixels| Image::from_rgba8(pixels.clone()))
        },
        &|acronym| art.small_module(acronym),
        label,
        &|_| 0,
    )
}

pub fn lane_items(
    lanes: &[Lane],
    cover: &dyn Fn(&CoverKey) -> Option<Image>,
    icon: &dyn Fn(&str) -> Option<Image>,
    label: &dyn Fn(u32) -> String,
    sheet: &dyn Fn(&MilestonePlay) -> i32,
) -> ModelRc<ShareMilestoneLane> {
    let blank = Image::from_rgba8(rasters::blank_tile());
    ModelRc::new(VecModel::from(
        lanes
            .iter()
            .map(|lane| ShareMilestoneLane {
                pp: lane.label(label).into(),
                lines: i32::try_from(lane.lines()).unwrap_or_default(),
                plays: ModelRc::new(VecModel::from(
                    lane.plays
                        .iter()
                        .map(|play| ShareMilestonePlay {
                            cover: if play.ring == Ring::Missing {
                                Image::default()
                            } else {
                                play.cover
                                    .as_ref()
                                    .and_then(cover)
                                    .unwrap_or_else(|| blank.clone())
                            },
                            title: play.title.as_str().into(),
                            version: play.version.as_str().into(),
                            day: play.day.as_str().into(),
                            time: play.time.as_str().into(),
                            then: play.then.as_str().into(),
                            now: play.now.as_str().into(),
                            below: play.below,
                            ring: play.ring as i32,
                            beatmap_id: i32::try_from(play.beatmap_id).unwrap_or_default(),
                            note: play.note.as_str().into(),
                            loved: play.loved,
                            overweighted: play.overweighted,
                            fair: play.fair,
                            unranked: play.unranked,
                            lazer: play.lazer,
                            sheet: sheet(play),
                            mods: ModelRc::new(VecModel::from(
                                play.mods
                                    .iter()
                                    .map(|acronym| {
                                        let found = icon(acronym);
                                        ShareMod {
                                            has_icon: found.is_some(),
                                            icon: found.unwrap_or_default(),
                                            text: acronym.as_str().into(),
                                        }
                                    })
                                    .collect::<Vec<_>>(),
                            )),
                        })
                        .collect::<Vec<_>>(),
                )),
            })
            .collect::<Vec<_>>(),
    ))
}

pub fn share_marks(marks: &[Mark]) -> ModelRc<ShareMark> {
    ModelRc::new(VecModel::from(
        marks
            .iter()
            .map(|mark| ShareMark {
                x: mark.x,
                y: mark.y,
                label: mark.label.as_str().into(),
                side: mark.side as i32,
            })
            .collect::<Vec<_>>(),
    ))
}

pub fn prepare(
    scan: &SavedScan,
    options: &ShareOptions,
    caches: &Caches,
    fetch: &mut dyn Fetch,
) -> Prepared {
    let row_keys = cover_keys(scan, options);
    let tile_keys = scan
        .timeline
        .as_ref()
        .map(milestones::cover_keys)
        .unwrap_or_default();
    let mut keys: Vec<CoverKey> = row_keys.iter().chain(&tile_keys).cloned().collect();
    keys.sort_unstable();
    keys.dedup();
    let mut covers_failed = 0;
    let mut strips = HashMap::new();
    let mut tiles = HashMap::new();
    if let Some(dir) = caches.covers.as_deref() {
        let covers = rasters::covers(&keys, dir, None, fetch, &mut |_, _| {});
        covers_failed = covers.failed;
        for (key, bytes) in covers.found {
            if row_keys.contains(&key) {
                match rasters::cover_strip(&bytes) {
                    Ok(strip) => {
                        strips.insert(key.clone(), strip);
                    }
                    Err(_) => covers_failed += 1,
                }
            }
            if tile_keys.contains(&key) {
                match rasters::cover_tile(&bytes) {
                    Ok(tile) => {
                        tiles.insert(key, tile);
                    }
                    Err(_) => covers_failed += 1,
                }
            }
        }
    }
    let mut avatar_error = None;
    let bytes = match avatar::fetch_via(scan.player_id, caches.avatars.as_deref(), fetch) {
        Ok(bytes) => Some(bytes),
        Err(error) => {
            avatar_error = Some(format!("{error:#}"));
            None
        }
    };
    let mut square = |(size, radius): (u32, f32)| {
        let bytes = bytes.as_deref()?;
        match rasters::rounded_square(bytes, size, radius) {
            Ok(square) => Some(square),
            Err(error) => {
                avatar_error.get_or_insert(format!("{error:#}"));
                None
            }
        }
    };
    let header_avatar = square(HEADER_AVATAR);
    let badge_avatar = square(BADGE_AVATAR);
    Prepared {
        strips,
        tiles,
        header_avatar,
        badge_avatar,
        covers_total: keys.len(),
        covers_failed,
        avatar_error,
    }
}

fn png(rendered: &Rendered) -> Result<Vec<u8>> {
    let expected = u64::from(rendered.width) * u64::from(rendered.height) * 4;
    if rendered.rgba.len() as u64 != expected {
        return Err(anyhow!("the rendered image has the wrong size"));
    }
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes).write_image(
        &rendered.rgba,
        rendered.width,
        rendered.height,
        ExtendedColorType::Rgba8,
    )?;
    Ok(bytes)
}

pub fn render_with(
    folder: &Path,
    options: &ShareOptions,
    caches: &Caches,
    fetch: &mut dyn Fetch,
) -> Result<Output> {
    let scan = history::load(folder)?;
    let prepared = prepare(&scan, options, caches, fetch);
    let images = render_images(&scan, options, &prepared, &TimeZone::system())?;
    let mut written = Vec::new();
    for rendered in &images {
        let path = folder.join(rendered.file);
        write_atomic(&path, &png(rendered)?)
            .with_context(|| format!("cannot write {}", path.display()))?;
        written.push(path);
    }
    for (file, ..) in IMAGES {
        let path = folder.join(file);
        if !written.contains(&path) && path.exists() {
            std::fs::remove_file(&path)
                .with_context(|| format!("cannot remove {}", path.display()))?;
        }
    }
    let version = folder.join(VERSION_FILE);
    write_atomic(&version, PICTURES_VERSION.to_string().as_bytes())
        .with_context(|| format!("cannot write {}", version.display()))?;
    Ok(Output {
        paths: written,
        warnings: prepared.warnings(),
    })
}

pub fn render_all(folder: &Path, options: &ShareOptions, cached_covers: bool) -> Result<Output> {
    let mut http = HttpFetch::new();
    let caches = Caches::standard();
    if cached_covers {
        return render_with(folder, options, &caches, &mut CachedCovers(&mut http));
    }
    render_with(folder, options, &caches, &mut http)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub count: usize,
    pub show_lost_in_top: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderArgs {
    pub folder: PathBuf,
    pub cached: bool,
    pub choice: Option<Choice>,
}

impl RenderArgs {
    pub fn parse<I>(args: I) -> Result<Self, String>
    where
        I: IntoIterator,
        I::Item: Into<OsString>,
    {
        let mut args = args.into_iter().map(Into::into);
        let mut folder = None;
        let mut cached = false;
        let mut count = None;
        let mut show_lost_in_top = false;
        while let Some(arg) = args.next() {
            match arg.to_str().unwrap_or_default() {
                "--cached" => cached = true,
                "--show-lost-in-top" => show_lost_in_top = true,
                "--count" => {
                    let value = args
                        .next()
                        .map(|value| value.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    count = Some(
                        setup::parse_scores_to_show(&value)
                            .map(usize::from)
                            .ok_or_else(|| {
                                format!(
                                    "--count needs a number from {} to {}, got '{value}'",
                                    setup::SCORES_TO_SHOW.start(),
                                    setup::SCORES_TO_SHOW.end()
                                )
                            })?,
                    );
                }
                flag if flag.starts_with("--") => {
                    return Err(format!("render-images does not know {flag}"));
                }
                _ => folder = Some(PathBuf::from(arg)),
            }
        }
        let folder = folder
            .ok_or_else(|| "render-images needs the scan folder as its argument".to_owned())?;
        if show_lost_in_top && count.is_none() {
            return Err("--show-lost-in-top needs --count".to_owned());
        }
        let choice = count.map(|count| Choice {
            count,
            show_lost_in_top,
        });
        Ok(Self {
            folder,
            cached,
            choice,
        })
    }
}

pub fn panic_message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "the renderer stopped unexpectedly".to_owned())
}

pub fn guarded<T>(work: impl FnOnce() -> Result<T>) -> Result<T, String> {
    match panic::catch_unwind(AssertUnwindSafe(work)) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(format!("{error:#}")),
        Err(payload) => Err(panic_message(payload.as_ref())),
    }
}

pub fn render_folder(args: &RenderArgs) -> Result<Output> {
    let scan = history::load(&args.folder)?;
    let settings = setup::config_file()
        .map(|path| setup::load_settings(&path))
        .unwrap_or_default();
    let (count, show_lost_in_top) = match args.choice {
        Some(choice) => (choice.count, choice.show_lost_in_top),
        None => (
            usize::from(settings.scores_to_show),
            settings.show_lost_in_top_image,
        ),
    };
    let options = ShareOptions {
        count,
        include_all: scan.include_all,
        show_lost_in_top,
        stars: StarChoice::of(&settings),
        unranked: settings.unranked_top,
    };
    use_offscreen_platform()?;
    render_all(&args.folder, &options, args.cached)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{
        ACCOUNT_FILE, BADGE_FILE, Choice, LOST_FILE, MILESTONES_FILE, POTENTIAL_FILE, Prepared,
        RenderArgs, Rendered, STARS_FILE, UNRANKED_FILE, guarded, images_in, png,
    };

    fn parse(args: &[&str]) -> Result<RenderArgs, String> {
        RenderArgs::parse(args.iter().map(|arg| (*arg).to_owned()))
    }

    #[test]
    fn render_images_reads_the_options_the_window_passes() {
        let parsed = parse(&["--cached", "--count", "3", "--show-lost-in-top", "/scans/x"]);
        assert_eq!(
            parsed,
            Ok(RenderArgs {
                folder: PathBuf::from("/scans/x"),
                cached: true,
                choice: Some(Choice {
                    count: 3,
                    show_lost_in_top: true
                }),
            })
        );
        let parsed = parse(&["--count", "12", "/scans/x"]).unwrap();
        assert!(!parsed.cached);
        assert_eq!(
            parsed.choice,
            Some(Choice {
                count: 12,
                show_lost_in_top: false
            })
        );
    }

    #[test]
    fn render_images_without_flags_keeps_the_saved_settings() {
        let parsed = parse(&["--cached", "/scans/x"]).unwrap();
        assert_eq!(parsed.choice, None);
        assert_eq!(parsed.folder, PathBuf::from("/scans/x"));
    }

    #[test]
    fn render_images_refuses_bad_arguments() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["--cached"]).is_err());
        assert!(parse(&["--count", "0", "/scans/x"]).is_err());
        assert!(parse(&["--count", "101", "/scans/x"]).is_err());
        assert!(parse(&["--count", "100", "/scans/x"]).is_ok());
        assert!(parse(&["--count", "/scans/x"]).is_err());
        assert!(parse(&["--show-lost-in-top", "/scans/x"]).is_err());
        assert!(parse(&["--unknown", "/scans/x"]).is_err());
    }

    #[test]
    fn the_folder_lists_the_images_it_has_in_a_fixed_order() {
        let dir = tempfile::tempdir().unwrap();
        assert!(images_in(dir.path()).is_empty());
        std::fs::write(dir.path().join(BADGE_FILE), b"x").unwrap();
        std::fs::write(dir.path().join(LOST_FILE), b"x").unwrap();
        std::fs::write(dir.path().join("scan.json"), b"{}").unwrap();
        let found = images_in(dir.path());
        let labels: Vec<_> = found.iter().map(|image| image.label).collect();
        assert_eq!(labels, ["Badge", "Lost scores"]);
        assert_eq!(found[1].path, dir.path().join(LOST_FILE));
        std::fs::write(dir.path().join(POTENTIAL_FILE), b"x").unwrap();
        std::fs::write(dir.path().join(MILESTONES_FILE), b"x").unwrap();
        std::fs::write(dir.path().join(ACCOUNT_FILE), b"x").unwrap();
        std::fs::write(dir.path().join(STARS_FILE), b"x").unwrap();
        std::fs::write(dir.path().join(UNRANKED_FILE), b"x").unwrap();
        let found = images_in(dir.path());
        let labels: Vec<_> = found.iter().map(|image| image.label).collect();
        assert_eq!(
            labels,
            [
                "Badge",
                "Plays",
                "Account",
                "Stars",
                "Lost scores",
                "Potential Top",
                "Potential Top"
            ]
        );
        let kinds: Vec<_> = found.iter().map(|image| image.kind).collect();
        assert_eq!(
            kinds,
            [
                "badge",
                "milestones",
                "account",
                "stars",
                "lost",
                "potential",
                "unranked"
            ]
        );
        let sections: Vec<_> = found.iter().map(|image| image.section).collect();
        assert_eq!(
            sections,
            [
                "Summary",
                "Milestones",
                "Milestones",
                "Milestones",
                "Lost scores",
                "Lost scores",
                "Unranked PP"
            ]
        );
    }

    #[test]
    fn warnings_name_what_was_skipped() {
        assert!(Prepared::default().warnings().is_empty());
        let prepared = Prepared {
            covers_total: 19,
            covers_failed: 3,
            avatar_error: Some("network down".into()),
            ..Prepared::default()
        };
        assert_eq!(
            prepared.warnings(),
            [
                "3 of 19 covers could not be used",
                "The avatar could not be downloaded: network down"
            ]
        );
    }

    #[test]
    fn a_panic_becomes_an_error_message() {
        let caught: Result<(), String> = guarded(|| panic!("boom {}", 7));
        assert_eq!(caught, Err("boom 7".to_owned()));
        let caught: Result<(), String> = guarded(|| panic!("plain"));
        assert_eq!(caught, Err("plain".to_owned()));
        let failed: Result<(), String> = guarded(|| Err(anyhow::anyhow!("no folder")));
        assert_eq!(failed, Err("no folder".to_owned()));
        assert_eq!(guarded(|| Ok(3)), Ok(3));
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_is_not_utf8_is_kept_as_it_is() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let folder = OsString::from_vec(b"/scans/\xff\xfe".to_vec());
        let parsed = RenderArgs::parse([OsString::from("--cached"), folder.clone()]).unwrap();
        assert_eq!(parsed.folder, PathBuf::from(folder));
        assert!(parsed.cached);
    }

    #[test]
    fn the_png_carries_the_pixels_of_the_frame() {
        let rendered = Rendered {
            file: LOST_FILE,
            width: 3,
            height: 2,
            rgba: (0..24).map(|value| value as u8 * 9).collect(),
        };
        let bytes = png(&rendered).unwrap();
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (3, 2));
        assert_eq!(decoded.as_raw(), &rendered.rgba);
        let short = Rendered {
            rgba: vec![0; 5],
            ..rendered
        };
        assert!(png(&short).is_err());
    }
}
