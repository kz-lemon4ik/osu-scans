use std::fs;
use std::io::Cursor;
use std::path::Path;

use anyhow::Result;
use image::{ImageFormat, Rgb, RgbImage};
use jiff::tz::TimeZone;
use osu_scans_app::history::{SavedScan, VERSION, save};
use osu_scans_app::pipeline::PotentialResult;
use osu_scans_app::rows::{Hits, LostRow, PotentialRow};
use osu_scans_core::grade::Grade;
use osu_scans_core::maps::MapStatus;
use osu_scans_gui::share::model::ShareOptions;
use osu_scans_gui::share::rasters::Fetch;
use osu_scans_gui::share::render::{
    ACCOUNT_FILE, BADGE_FILE, Caches, LOST_FILE, MILESTONES_FILE, POTENTIAL_FILE, Prepared,
    Rendered, STARS_FILE, UNRANKED_FILE, render_images, render_with, use_offscreen_platform,
};

const MADE_AT: i64 = 1_794_649_471;

struct Offline;

impl Fetch for Offline {
    fn get(&mut self, _url: &str) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
}

fn encoded(image: &RgbImage, format: ImageFormat) -> Vec<u8> {
    let mut bytes = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut bytes), format)
        .unwrap();
    bytes
}

fn hits() -> Hits {
    Hits {
        n300: 400,
        n100: 6,
        n50: 1,
        misses: 2,
    }
}

fn lost(index: u32, status: MapStatus, mods: &str) -> LostRow {
    LostRow {
        pp: 400.0 - f64::from(index),
        kept_pp: 380.0 - f64::from(index),
        counted_pp: None,
        score: 900_000,
        kept_score: 800_000,
        mods: mods.into(),
        unix_time: MADE_AT - 4000 * i64::from(index + 1),
        played: "2026-11-13".into(),
        status,
        beatmap_md5: format!("{index:032x}"),
        beatmap_id: Some(index),
        beatmapset_id: Some(100 + index),
        artist: "Synthetic Artist".into(),
        title: format!("Synthetic Title {index}"),
        version: "Insane".into(),
        file: "x.osr".into(),
        creator: "Synthetic Mapper".into(),
        hits: hits(),
        accuracy: 97.25,
        grade: Grade::S,
        max_combo: 321,
    }
}

fn weighted(place: usize, lost: bool) -> PotentialRow {
    PotentialRow {
        kept: None,
        place,
        pp: 600.0 - place as f64,
        weight: 0.95_f64.powi(place as i32 - 1),
        weighted: 500.0,
        lost,
        beatmap_id: place as u32,
        beatmapset_id: Some(100 + place as u32),
        artist: "Synthetic Artist".into(),
        title: format!("Synthetic Top {place}"),
        version: "Expert".into(),
        creator: "Synthetic Mapper".into(),
        mods: if place.is_multiple_of(2) { "HDDT" } else { "" }.into(),
        accuracy: 98.5,
        unix_time: MADE_AT - 86_400,
        played: "2026-11-13".into(),
        hits: hits(),
        score: 1_200_000,
        grade: Grade::A,
        status: MapStatus::Ranked,
        kept_pp: None,
        extra: None,
        lazer: false,
    }
}

fn scan(lost_rows: Vec<LostRow>, potential: Option<PotentialResult>) -> SavedScan {
    SavedScan {
        version: VERSION,
        made_at: MADE_AT,
        player_id: 77,
        player_name: "Synthetic".into(),
        include_all: false,
        check_missing: false,
        lost_total: lost_rows.len(),
        lost_ranked: lost_rows.len(),
        before_cutoff: None,
        timeline: None,
        restored_timeline: None,
        coverage: None,
        profile: None,
        lost: lost_rows,
        potential,
        missing: None,
    }
}

fn size(path: &Path) -> (u32, u32) {
    let image = image::open(path).unwrap();
    (image.width(), image.height())
}

#[test]
fn the_milestones_picture_shows_each_play_in_its_cover_inside_a_thin_frame() {
    use osu_scans_app::timeline::{SavedFirst, SavedTimeline};
    use osu_scans_core::timeline::TimelinePoint;

    use_offscreen_platform().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let covers = dir.path().join("covers");
    fs::create_dir_all(&covers).unwrap();
    let picture = RgbImage::from_pixel(900, 250, Rgb([200, 100, 50]));
    fs::write(covers.join("100.jpg"), encoded(&picture, ImageFormat::Jpeg)).unwrap();
    let caches = Caches {
        covers: Some(covers),
        avatars: None,
    };
    let point = |time: i64, kept: f64| TimelinePoint {
        time,
        kept,
        all: kept,
        today: 0.0,
    };
    let mut history = scan(Vec::new(), None);
    history.timeline = Some(SavedTimeline {
        made_at: MADE_AT,
        first_play: Some(MADE_AT - 400 * 86_400),
        systems: Vec::new(),
        points: vec![point(MADE_AT - 400 * 86_400, 50.0), point(MADE_AT, 900.0)],
        reworks: Vec::new(),
        firsts_then: vec![SavedFirst {
            milestone: 100,
            time: MADE_AT - 300 * 86_400,
            then: 104.0,
            now: 96.0,
            deleted: false,
            overweighted: false,
            title: "Song".into(),
            version: "Insane".into(),
            beatmap_id: 10,
            beatmapset_id: 100,
            earlier: None,
            from_profile: false,
            mods: String::new(),
            details: None,
            lazer: false,
        }],
        firsts_now: Vec::new(),
        regains: Vec::new(),
        totals_then: Vec::new(),
        totals_now: Vec::new(),
        stars: Default::default(),
        formulas: Vec::new(),
        playcounts: Vec::new(),
        partial: false,
        first_lazer: None,
        lazer_since: None,
    });
    let folder = save(&dir.path().join("scans"), &history).unwrap();
    let options = ShareOptions {
        unranked: Default::default(),
        count: 5,
        include_all: false,
        show_lost_in_top: true,
        stars: Default::default(),
    };
    let written = render_with(&folder, &options, &caches, &mut Offline)
        .unwrap()
        .paths;
    let milestones = written
        .iter()
        .find(|path| path.ends_with(MILESTONES_FILE))
        .unwrap();
    assert_eq!(size(milestones), (1960, 2 * (498 + 90)));
    let drawn = image::open(milestones).unwrap().to_rgba8();
    let near = |pixel: [u8; 4], wanted: [u8; 3]| {
        pixel[..3]
            .iter()
            .zip(wanted)
            .all(|(value, wanted)| value.abs_diff(wanted) <= 6)
    };
    let middle = drawn.get_pixel(276, 960).0;
    assert!(near(middle, [170, 85, 43]), "{middle:?}");
    for x in 221..223 {
        let frame = drawn.get_pixel(x, 960).0;
        assert!(near(frame, [0xa2, 0x8a, 0xea]), "{x}: {frame:?}");
    }
    let inside = drawn.get_pixel(225, 960).0;
    assert!(near(inside, [170, 85, 43]), "{inside:?}");
    let corner = drawn.get_pixel(223, 907).0;
    assert!(
        !near(corner, [170, 85, 43]) && !near(corner, [0xa2, 0x8a, 0xea]),
        "{corner:?}"
    );
}

#[test]
fn the_account_picture_lists_every_thousand_without_a_chart() {
    use osu_scans_app::timeline::SavedTimeline;
    use osu_scans_core::timeline::{TimelinePoint, TotalMark};

    use_offscreen_platform().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let caches = Caches {
        covers: None,
        avatars: None,
    };
    let point = |time: i64, kept: f64| TimelinePoint {
        time,
        kept,
        all: kept,
        today: kept,
    };
    let total = |milestone: u32, time: i64| TotalMark { milestone, time };
    let mut history = scan(Vec::new(), None);
    history.timeline = Some(SavedTimeline {
        made_at: MADE_AT,
        first_play: Some(MADE_AT - 900 * 86_400),
        systems: Vec::new(),
        points: vec![
            point(MADE_AT - 900 * 86_400, 50.0),
            point(MADE_AT - 400 * 86_400, 1_500.0),
            point(MADE_AT, 3_200.0),
        ],
        reworks: Vec::new(),
        firsts_then: Vec::new(),
        firsts_now: Vec::new(),
        regains: Vec::new(),
        totals_then: vec![
            total(1_000, MADE_AT - 500 * 86_400),
            total(2_000, MADE_AT - 300 * 86_400),
            total(3_000, MADE_AT - 30 * 86_400),
        ],
        totals_now: vec![total(1_000, MADE_AT - 520 * 86_400)],
        stars: Default::default(),
        formulas: Vec::new(),
        playcounts: Vec::new(),
        partial: false,
        first_lazer: None,
        lazer_since: None,
    });
    let folder = save(&dir.path().join("scans"), &history).unwrap();
    let options = ShareOptions {
        unranked: Default::default(),
        count: 5,
        include_all: false,
        show_lost_in_top: true,
        stars: Default::default(),
    };
    let written = render_with(&folder, &options, &caches, &mut Offline)
        .unwrap()
        .paths;
    assert!(!written.iter().any(|path| path.ends_with(MILESTONES_FILE)));
    let account = written
        .iter()
        .find(|path| path.ends_with(ACCOUNT_FILE))
        .unwrap();
    assert_eq!(size(account), (1960, 2 * (332 + 3 * 46)));
}

#[test]
fn the_stars_picture_shows_a_section_for_each_kind_with_every_level() {
    use osu_scans_app::timeline::{SavedFirst, SavedStars, SavedTimeline, StarMilestones};
    use osu_scans_core::timeline::TimelinePoint;

    use_offscreen_platform().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let caches = Caches {
        covers: None,
        avatars: None,
    };
    let point = |time: i64, kept: f64| TimelinePoint {
        time,
        kept,
        all: kept,
        today: kept,
    };
    let star = |level: u32| SavedFirst {
        milestone: level,
        time: MADE_AT - 300 * 86_400 + i64::from(level) * 86_400,
        then: f64::from(level) + 0.25,
        now: f64::from(level) + 0.4,
        deleted: false,
        overweighted: false,
        title: format!("Song {level}"),
        version: "Insane".into(),
        beatmap_id: level,
        beatmapset_id: 0,
        earlier: None,
        from_profile: false,
        mods: String::new(),
        details: None,
        lazer: false,
    };
    let side = || SavedStars {
        pass: vec![star(1), star(2)],
        full_combo: vec![star(1)],
        perfect: Vec::new(),
    };
    let mut history = scan(Vec::new(), None);
    history.timeline = Some(SavedTimeline {
        made_at: MADE_AT,
        first_play: Some(MADE_AT - 400 * 86_400),
        systems: Vec::new(),
        points: vec![point(MADE_AT - 400 * 86_400, 50.0), point(MADE_AT, 900.0)],
        reworks: Vec::new(),
        firsts_then: Vec::new(),
        firsts_now: Vec::new(),
        regains: Vec::new(),
        totals_then: Vec::new(),
        totals_now: Vec::new(),
        stars: StarMilestones {
            then: side(),
            now: side(),
            ..StarMilestones::default()
        },
        formulas: Vec::new(),
        playcounts: Vec::new(),
        partial: false,
        first_lazer: None,
        lazer_since: None,
    });
    let folder = save(&dir.path().join("scans"), &history).unwrap();
    let options = ShareOptions {
        unranked: Default::default(),
        count: 5,
        include_all: false,
        show_lost_in_top: true,
        stars: Default::default(),
    };
    let written = render_with(&folder, &options, &caches, &mut Offline)
        .unwrap()
        .paths;
    let stars = written
        .iter()
        .find(|path| path.ends_with(STARS_FILE))
        .unwrap();
    assert_eq!(size(stars), (1960, 2 * (277 + 3 * 90 + 2 * 39)));
}

#[test]
fn render_all_writes_three_pngs_of_the_right_size() {
    use_offscreen_platform().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let covers = dir.path().join("covers");
    let avatars = dir.path().join("avatars");
    fs::create_dir_all(&covers).unwrap();
    fs::create_dir_all(&avatars).unwrap();
    let picture = RgbImage::from_pixel(900, 250, Rgb([90, 160, 220]));
    fs::write(covers.join("100.jpg"), encoded(&picture, ImageFormat::Jpeg)).unwrap();
    fs::write(
        avatars.join("77"),
        encoded(
            &RgbImage::from_pixel(256, 256, Rgb([220, 150, 40])),
            ImageFormat::Png,
        ),
    )
    .unwrap();
    let caches = Caches {
        covers: Some(covers),
        avatars: Some(avatars),
    };
    let options = ShareOptions {
        unranked: Default::default(),
        count: 5,
        include_all: false,
        show_lost_in_top: true,
        stars: Default::default(),
    };

    let potential = PotentialResult {
        current_pp: 5000.0,
        potential_pp: 5050.0,
        current_accuracy: 98.0,
        potential_accuracy: 98.1,
        global_rank: Some(1234),
        lost_in_top: 2,
        extras_counted: false,
        rows: (1..=12)
            .map(|place| weighted(place, place == 3 || place == 9))
            .collect(),
        online: Vec::new(),
        extras: Vec::new(),
    };
    let folder = save(
        &dir.path().join("scans"),
        &scan(
            (0..3)
                .map(|n| lost(n, MapStatus::Ranked, if n == 0 { "HDDTHR" } else { "" }))
                .collect(),
            Some(potential),
        ),
    )
    .unwrap();
    let written = render_with(&folder, &options, &caches, &mut Offline)
        .unwrap()
        .paths;
    let names: Vec<_> = written
        .iter()
        .map(|path| path.file_name().unwrap().to_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, [LOST_FILE, POTENTIAL_FILE, BADGE_FILE]);
    assert_eq!(size(&written[0]), (1960, 2 * (150 + 64 * 3)));
    assert_eq!(size(&written[1]), (1960, 2 * (222 + 64 * 5)));
    assert_eq!(size(&written[2]), (1040, 280));

    let empty = save(&dir.path().join("scans"), &{
        let mut empty = scan(Vec::new(), None);
        empty.made_at += 60;
        empty
    })
    .unwrap();
    let written = render_with(&empty, &options, &caches, &mut Offline)
        .unwrap()
        .paths;
    assert!(written.is_empty(), "{written:?}");
    assert!(!empty.join(LOST_FILE).exists());
    assert!(!empty.join(POTENTIAL_FILE).exists());
    assert!(!empty.join(BADGE_FILE).exists());

    for rows in [0usize, 1, 4, 12] {
        let shape = scan(
            (0..rows as u32)
                .map(|n| lost(n, MapStatus::Ranked, ""))
                .collect(),
            Some(PotentialResult {
                current_pp: 1.0,
                potential_pp: 2.0,
                current_accuracy: 98.0,
                potential_accuracy: 98.1,
                global_rank: None,
                lost_in_top: 0,
                extras_counted: false,
                rows: (1..=rows).map(|place| weighted(place, false)).collect(),
                online: Vec::new(),
                extras: Vec::new(),
            }),
        );
        let wide = ShareOptions {
            unranked: Default::default(),
            count: 12,
            include_all: false,
            show_lost_in_top: false,
            stars: Default::default(),
        };
        let images = render_images(&shape, &wide, &Prepared::default(), &TimeZone::UTC).unwrap();
        assert_eq!(images.len(), if shape.lost_total == 0 { 1 } else { 3 });
        for image in &images {
            for (x, y) in corners(image) {
                let alpha = image.rgba[(y * image.width as usize + x) * 4 + 3];
                assert_eq!(alpha, 0, "{} with {rows} rows, corner {x},{y}", image.file);
            }
        }
    }
}

fn corners(image: &Rendered) -> [(usize, usize); 4] {
    let (right, bottom) = (image.width as usize - 1, image.height as usize - 1);
    [(0, 0), (right, 0), (0, bottom), (right, bottom)]
}

#[test]
fn the_unranked_pp_picture_follows_the_ticks_of_its_top() {
    use osu_scans_app::combined::Sources;
    use osu_scans_core::unranked_pp::Extra;

    use_offscreen_platform().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let caches = Caches {
        covers: None,
        avatars: None,
    };
    let loved = |place: usize| PotentialRow {
        extra: Some(Extra::Loved),
        status: MapStatus::Loved,
        beatmap_id: 500 + place as u32,
        weight: 0.0,
        weighted: 0.0,
        ..weighted(place, false)
    };
    let potential = PotentialResult {
        current_pp: 5000.0,
        potential_pp: 5050.0,
        current_accuracy: 98.0,
        potential_accuracy: 98.1,
        global_rank: Some(1234),
        lost_in_top: 0,
        extras_counted: true,
        rows: Vec::new(),
        online: Vec::new(),
        extras: (1..=3).map(loved).collect(),
    };
    let folder = save(
        &dir.path().join("scans"),
        &scan(Vec::new(), Some(potential)),
    )
    .unwrap();
    let options = |unranked: Sources| ShareOptions {
        count: 5,
        include_all: false,
        show_lost_in_top: false,
        stars: Default::default(),
        unranked,
    };
    let written = render_with(
        &folder,
        &options(Sources {
            loved: true,
            ..Sources::default()
        }),
        &caches,
        &mut Offline,
    )
    .unwrap()
    .paths;
    let unranked = written
        .iter()
        .find(|path| path.ends_with(UNRANKED_FILE))
        .expect("an Unranked PP picture");
    assert_eq!(size(unranked), (1960, 2 * (222 + 64 * 3)));
    let written = render_with(&folder, &options(Sources::default()), &caches, &mut Offline)
        .unwrap()
        .paths;
    assert!(!written.iter().any(|path| path.ends_with(UNRANKED_FILE)));
    assert!(
        !folder.join(UNRANKED_FILE).exists(),
        "an old picture goes away"
    );
}
