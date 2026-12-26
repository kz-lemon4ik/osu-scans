use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::thread;
use std::time::Duration;

use i_slint_backend_testing::ElementHandle;
use image::{Rgba, RgbaImage};
use jiff::tz::TimeZone;
use osu_scans_app::history::{SavedScan, VERSION};
use osu_scans_app::pipeline::PotentialResult;
use osu_scans_app::rows::{Hits, LostRow, OnlineRow, PotentialRow};
use osu_scans_core::grade::Grade;
use osu_scans_core::maps::MapStatus;
use osu_scans_core::unranked_pp::Extra;
use osu_scans_gui::avatar::{GUEST, render_avatar};
use osu_scans_gui::share::upload::{LINK_OPENED, pictures_summary, progress_label};
use osu_scans_gui::table::{Column, Source, Tab, Table, when_short};
use osu_scans_gui::view::{RowsModel, chips, foot};
use osu_scans_gui::{LogEntry, MainWindow, State};
use slint::platform::WindowEvent;
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, ModelRc, PhysicalSize, SharedString, VecModel};

const SCALE: f32 = 1.25;
const LOGICAL: (f32, f32) = (650.0, 800.0);
const WIDE: (f32, f32) = (1100.0, 800.0);
const COMPACT: (f32, f32) = (650.0, 720.0);
const TWO_COLUMNS: (f32, f32) = (1600.0, 800.0);

struct Offscreen(Rc<MinimalSoftwareWindow>);

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

#[test]
fn the_pictures_header_fits_one_row_in_the_narrowest_window() {
    let surface = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(surface.clone()))).unwrap();
    let window = MainWindow::new().unwrap();
    let state = window.global::<State>();
    state.set_has_results(true);
    state.set_has_images(true);
    state.set_feature(4);
    state.set_sent_state("Published \u{b7} checking".into());
    state.set_sent_public(true);
    state.set_lost_count(1234);
    let september = jiff::civil::date(2026, 9, 30)
        .at(12, 0, 0, 0)
        .to_zoned(TimeZone::UTC)
        .unwrap()
        .timestamp()
        .as_second();
    state.set_scan_date(when_short(september, &TimeZone::UTC).into());
    window.show().unwrap();
    window
        .window()
        .dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: SCALE,
        });
    surface.set_size(PhysicalSize::new(
        (LOGICAL.0 * SCALE) as u32,
        (LOGICAL.1 * SCALE) as u32,
    ));
    let picture = osu_api::Picture {
        url: "x".to_owned(),
        page: "y".to_owned(),
    };
    let partly = pictures_summary(&[
        ("a", Ok(picture)),
        ("b", Err("e".to_owned())),
        ("c", Err("e".to_owned())),
    ]);
    let failed = pictures_summary(&[("a", Err("e".to_owned()))]);
    let labels = [
        String::new(),
        progress_label(1, 1),
        progress_label(2, 3),
        partly.label,
        failed.label,
        LINK_OPENED.to_owned(),
    ];
    for (sent, public) in [("Private", false), ("Published \u{b7} checking", true)] {
        state.set_sent_state(sent.into());
        state.set_sent_public(public);
        for label in &labels {
            state.set_pictures_label(label.as_str().into());
            thread::sleep(Duration::from_millis(400));
            slint::platform::update_timers_and_animations();
            let button = ElementHandle::find_by_element_type_name(&window, "PicturesButton")
                .next()
                .unwrap();
            let right = button.absolute_position().x + button.size().width;
            assert!(
                right <= LOGICAL.0 - 26.0 + 0.5,
                "{sent} {label}: right edge {right}"
            );
        }
    }
}

fn draw(surface: &Rc<MinimalSoftwareWindow>, path: &PathBuf) {
    draw_sized(surface, LOGICAL, path);
}

fn draw_sized(surface: &Rc<MinimalSoftwareWindow>, logical: (f32, f32), path: &PathBuf) {
    let width = (logical.0 * SCALE) as u32;
    let height = (logical.1 * SCALE) as u32;
    surface.set_size(PhysicalSize::new(width, height));
    slint::platform::update_timers_and_animations();
    let mut buffer = vec![PremultipliedRgbaColor::default(); (width * height) as usize];
    surface.request_redraw();
    surface.draw_if_needed(|renderer| {
        renderer.render(&mut buffer, width as usize);
    });
    thread::sleep(Duration::from_millis(700));
    for _ in 0..3 {
        slint::platform::update_timers_and_animations();
        surface.request_redraw();
    }
    surface.draw_if_needed(|renderer| {
        renderer.render(&mut buffer, width as usize);
    });
    let bytes: Vec<u8> = buffer
        .iter()
        .flat_map(|p| [p.red, p.green, p.blue, p.alpha])
        .collect();
    RgbaImage::from_raw(width, height, bytes)
        .unwrap()
        .save(path)
        .unwrap();
}

fn avatar() -> slint::Image {
    let source = RgbaImage::from_fn(256, 256, |x, y| Rgba([(x as u8), (y as u8), 180, 255]));
    let mut png = Vec::new();
    source
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let pixels = (120.0 * SCALE) as u32;
    slint::Image::from_rgba8(render_avatar(&png, pixels).unwrap())
}

fn guest() -> slint::Image {
    let pixels = (120.0 * SCALE) as u32;
    slint::Image::from_rgba8(render_avatar(GUEST, pixels).unwrap())
}

fn show_log(state: &State<'_>, lines: &[(&str, &str)]) {
    state.set_log(log(lines));
    let text: Vec<String> = lines
        .iter()
        .map(|(time, text)| format!("{time} {text}").trim().to_owned())
        .collect();
    state.set_log_text(text.join("\n").into());
}

fn log(lines: &[(&str, &str)]) -> ModelRc<LogEntry> {
    ModelRc::new(VecModel::from(
        lines
            .iter()
            .map(|(time, text)| LogEntry {
                time: (*time).into(),
                text: (*text).into(),
            })
            .collect::<Vec<_>>(),
    ))
}

#[test]
#[ignore = "writes PNG snapshots to $OSU_SCANS_SNAPSHOTS"]
fn render_snapshots() {
    let dir = PathBuf::from(std::env::var("OSU_SCANS_SNAPSHOTS").expect("OSU_SCANS_SNAPSHOTS"));
    std::fs::create_dir_all(&dir).unwrap();
    let surface = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(surface.clone()))).unwrap();
    let window = MainWindow::new().unwrap();
    window.show().unwrap();
    window
        .window()
        .dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: SCALE,
        });
    let state = window.global::<State>();
    state.set_osu_dir("/home/player/games/osu!".into());
    state.set_avatar(guest());
    state.set_has_avatar(true);

    draw(&surface, &dir.join("1-main-disconnected.png"));
    state.set_logging_in(true);
    draw(&surface, &dir.join("1-main-logging-in.png"));
    state.set_logging_in(false);
    state.set_terms_open(true);
    draw(&surface, &dir.join("1-new-terms.png"));
    state.set_terms_open(false);

    state.set_keys_open(true);
    state.set_keys_user("".into());
    state.set_keys_user_missing(true);
    state.set_keys_id_missing(true);
    state.set_keys_secret_missing(true);
    draw(&surface, &dir.join("2-keys-sheet-required.png"));

    state.set_keys_user("SamplePlayer".into());
    state.set_keys_user_from_config(true);
    state.set_keys_id("41234".into());
    state.set_keys_secret("hidden-secret".into());
    state.set_keys_user_missing(false);
    state.set_keys_id_missing(false);
    state.set_keys_secret_missing(false);
    state.set_keys_error("User not found or API keys are invalid".into());
    draw(&surface, &dir.join("3-keys-sheet-rejected.png"));

    state.set_keys_open(false);
    state.set_confirm_open(true);
    draw(&surface, &dir.join("4-forget-keys.png"));

    state.set_confirm_open(false);
    state.set_connected(true);
    state.set_own_keys(true);
    state.set_user_name("SamplePlayer".into());
    state.set_avatar(avatar());
    state.set_has_avatar(true);
    state.set_stats_ready(true);
    state.set_perf_now("8,557".into());
    state.set_rank("#14,856".into());
    state.set_status("Found 340 lost plays, 238 on ranked maps".into());
    state.set_progress(1.0);
    show_log(
        &state,
        &[
            ("[17:50:02]", "osu!: /home/player/games/osu!"),
            ("[17:50:02]", "player: SamplePlayer"),
            (
                "[17:50:09]",
                "14982 replays read in 5.1 s, 12287 of the player's have a local beatmap and pp",
            ),
            (
                "[17:50:15]",
                "asked again about 6 maps whose status can change, 0 changed",
            ),
        ],
    );
    draw(&surface, &dir.join("5-main-connected.png"));

    state.set_own_keys(false);
    state.set_logged_in(true);
    draw(&surface, &dir.join("5-main-logged-in.png"));
    state.set_logged_in(false);
    state.set_own_keys(true);
    state.set_editing_name(true);
    draw(&surface, &dir.join("5-main-editing-name.png"));
    state.set_editing_name(false);

    state.set_busy(true);
    state.set_progress(0.70);
    state.set_status("Server is busy: your turn in about 12 s".into());
    draw(&surface, &dir.join("6-main-queue.png"));

    state.set_progress(0.42);
    state.set_status("Step 3 of 9: calculating pp, 1,798 of 14,982".into());
    show_log(
        &state,
        &[
            ("[17:50:02]", "osu!: /home/player/games/osu!"),
            ("[17:50:02]", "player: SamplePlayer"),
            (
                "[17:50:07]",
                "14982 replays read in 4.9 s, 12287 of the player's have a local beatmap and pp",
            ),
            (
                "[17:50:08]",
                "asking the osu! API about 1738 maps, about 181 requests at one per second",
            ),
        ],
    );
    draw(&surface, &dir.join("6-main-scanning.png"));

    state.set_busy(false);
    state.set_progress(0.0);
    state.set_status("Scan failed: the osu! folder has no Songs".into());
    state.set_status_failed(true);
    show_log(
        &state,
        &[
            ("[17:50:02]", "osu!: /home/player/games/osu!"),
            (
                "",
                "Error: the osu! API did not accept the keys or does not know this player",
            ),
        ],
    );
    draw(&surface, &dir.join("7-main-failed.png"));
}

const SEPTEMBER_2024: i64 = 1_725_406_740;

fn hits(n100: u32, n50: u32, misses: u32) -> Hits {
    Hits {
        n300: 400,
        n100,
        n50,
        misses,
    }
}

#[allow(clippy::too_many_arguments)]
fn lost_row(
    artist: &str,
    title: &str,
    version: &str,
    mods: &str,
    grade: Grade,
    status: MapStatus,
    pp: f64,
    kept: f64,
    minutes: i64,
) -> LostRow {
    LostRow {
        pp,
        kept_pp: kept,
        counted_pp: None,
        score: 1_234_567,
        kept_score: 1_000_000,
        mods: mods.into(),
        unix_time: SEPTEMBER_2024 - minutes * 60,
        played: "2024-09-03".into(),
        status,
        beatmap_md5: "0b577cbe9bc774600d20cfa17c0aa94c".into(),
        beatmap_id: Some(1_000_000 + minutes as u32),
        beatmapset_id: None,
        artist: artist.into(),
        title: title.into(),
        version: version.into(),
        file: "a.osr".into(),
        creator: "Sample Mapper".into(),
        hits: hits(12, 2, 1),
        accuracy: 98.54,
        grade,
        max_combo: 500,
    }
}

fn weighted_row(place: usize, title: &str, pp: f64, lost: bool, status: MapStatus) -> PotentialRow {
    let weight = 0.95_f64.powi(place as i32 - 1);
    PotentialRow {
        kept: None,
        place,
        pp,
        weight,
        weighted: pp * weight,
        lost,
        beatmap_id: 2_000_000 + place as u32,
        beatmapset_id: None,
        artist: "Sample Artist".into(),
        title: title.into(),
        version: "Expert".into(),
        creator: "Sample Mapper".into(),
        mods: "HDDT".into(),
        accuracy: 99.12,
        unix_time: SEPTEMBER_2024 - place as i64 * 3600,
        played: "2024-09-03".into(),
        hits: hits(8, 1, 0),
        score: 2_345_678,
        grade: Grade::SH,
        status,
        kept_pp: lost.then_some(pp - 14.0),
        extra: None,
        lazer: false,
    }
}

fn online_row(place: usize, title: &str, pp: f64) -> OnlineRow {
    let weight = 0.95_f64.powi(place as i32 - 1);
    OnlineRow {
        place,
        pp,
        weight,
        weighted: pp * weight,
        beatmap_id: 3_000_000 + place as u32,
        beatmapset_id: None,
        artist: "Sample Artist".into(),
        title: title.into(),
        version: "Insane".into(),
        creator: "Sample Mapper".into(),
        mods: "".into(),
        accuracy: 97.8,
        grade: Grade::A,
        hits: hits(20, 3, 2),
        score: 1_900_000,
        max_combo: 0,
        beatmap_md5: None,
        score_page: None,
        unix_time: SEPTEMBER_2024 - place as i64 * 7200,
        played: "2024-09-03".into(),
        lazer: false,
    }
}

fn fake_scan(unicode: bool) -> SavedScan {
    let mut lost = vec![
        lost_row(
            "Sample Artist",
            "Sample Title One",
            "Insane",
            "HDDT",
            Grade::S,
            MapStatus::Ranked,
            411.87,
            396.1,
            10,
        ),
        lost_row(
            "Another Artist",
            "A Very Long Sample Title That Has To Be Cut With An Ellipsis Somewhere Near The End",
            "Extra Long Difficulty Name That Also Needs To Be Elided",
            "HDHR",
            Grade::X,
            MapStatus::Loved,
            388.2,
            360.0,
            200,
        ),
        lost_row(
            "Third Artist",
            "Third Sample",
            "Hard",
            "",
            Grade::A,
            MapStatus::Graveyard,
            301.4,
            300.9,
            4000,
        ),
        lost_row(
            "Fourth Artist",
            "Fourth Sample",
            "Normal",
            "EZNF",
            Grade::B,
            MapStatus::Qualified,
            250.0,
            120.0,
            90_000,
        ),
        lost_row(
            "Fifth Artist",
            "Fifth Sample",
            "Easy",
            "FL",
            Grade::C,
            MapStatus::Unknown,
            199.99,
            150.0,
            120_000,
        ),
        lost_row(
            "Sixth Artist",
            "Sixth Sample",
            "Lunatic",
            "HT",
            Grade::D,
            MapStatus::Ranked,
            120.5,
            119.0,
            300_000,
        ),
        lost_row(
            "Seventh Artist",
            "Camellia Remix",
            "Another",
            "NCHD",
            Grade::SH,
            MapStatus::Ranked,
            99.0,
            10.0,
            400_000,
        ),
    ];
    if unicode {
        lost.insert(
            1,
            lost_row(
                "Кино",
                "Группа крови (Cyrillic sample title)",
                "Лёгкая",
                "HD",
                Grade::S,
                MapStatus::Ranked,
                350.0,
                330.0,
                50,
            ),
        );
        lost.insert(
            2,
            lost_row(
                "初音ミク",
                "千本桜 (Japanese sample title)",
                "超高難度",
                "DT",
                Grade::A,
                MapStatus::Loved,
                340.0,
                300.0,
                70,
            ),
        );
    }
    let rows = vec![
        weighted_row(1, "Potential One", 455.0, true, MapStatus::Ranked),
        weighted_row(2, "Potential Two", 430.5, false, MapStatus::Ranked),
        weighted_row(3, "Potential Three", 420.1, true, MapStatus::Loved),
        weighted_row(4, "Potential Four", 400.0, false, MapStatus::Ranked),
    ];
    let online = vec![
        online_row(1, "Online One", 440.0),
        online_row(2, "Online Two", 430.5),
        online_row(3, "Online Three", 400.0),
    ];
    SavedScan {
        version: VERSION,
        made_at: SEPTEMBER_2024,
        player_id: 1,
        player_name: "SamplePlayer".into(),
        include_all: true,
        check_missing: false,
        lost_total: lost.len(),
        lost_ranked: lost.len() - 3,
        before_cutoff: None,
        timeline: None,
        restored_timeline: None,
        coverage: None,
        profile: None,
        lost,
        potential: Some(PotentialResult {
            current_pp: 8557.4,
            potential_pp: 8668.1,
            current_accuracy: 98.38,
            potential_accuracy: 97.95,
            global_rank: Some(14_856),
            lost_in_top: 2,
            extras_counted: false,
            rows,
            online,
            extras: Vec::new(),
        }),
        missing: None,
    }
}

struct Results {
    table: Rc<RefCell<Table>>,
    rows: Rc<RowsModel>,
}

impl Results {
    fn new(scan: &SavedScan) -> Self {
        let table = Rc::new(RefCell::new(Table::in_zone(scan, &TimeZone::UTC)));
        Self {
            rows: Rc::new(RowsModel::new(table.clone())),
            table,
        }
    }

    fn present(&self, state: &State<'_>, scan: &SavedScan, tab: Tab) {
        state.set_rows(ModelRc::from(self.rows.clone()));
        state.set_has_results(true);
        state.set_scan_date(when_short(scan.made_at, &TimeZone::UTC).into());
        state.set_tab(tab.index() as i32);
        state.set_foot(foot(&self.table.borrow(), tab));
        state.set_chips(chips(&self.table.borrow(), tab));
        state.set_has_top(self.table.borrow().has_top());
        state.set_has_extras(self.table.borrow().has_extras());
        state.set_lost_count(self.table.borrow().rows(Tab::Lost).len() as i32);
        state.set_mods_width(osu_scans_gui::view::mods_width(
            self.table.borrow().rows(tab),
        ));
        self.rows.show(tab);
        let (column, descending) = self.table.borrow().sorting(tab);
        state.set_sort_column(column.index());
        state.set_sort_desc(descending);
        state.set_search_open(false);
        state.set_search_text("".into());
        state.set_search_label("".into());
    }
}

#[test]
#[ignore = "writes PNG snapshots to $OSU_SCANS_SNAPSHOTS"]
fn render_potential_snapshots() {
    let dir = PathBuf::from(std::env::var("OSU_SCANS_SNAPSHOTS").expect("OSU_SCANS_SNAPSHOTS"));
    std::fs::create_dir_all(&dir).unwrap();
    let surface = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(surface.clone()))).unwrap();
    let window = MainWindow::new().unwrap();
    window.show().unwrap();
    window
        .window()
        .dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: SCALE,
        });
    let state = window.global::<State>();
    state.set_show_results(true);
    let mut scan = fake_scan(false);
    let top = scan.potential.as_mut().unwrap();
    let base = top.rows[0].clone();
    let lost_on = |pp: f64, title: &str, version: &str, status: MapStatus| PotentialRow {
        pp,
        lost: true,
        title: title.into(),
        version: version.into(),
        status,
        kept_pp: None,
        ..base.clone()
    };
    top.extras = vec![
        PotentialRow {
            extra: Some(Extra::Loved),
            lost: false,
            weight: 0.0,
            weighted: 0.0,
            beatmap_id: 901,
            ..lost_on(395.6, "Paper Lanterns", "Night Market", MapStatus::Loved)
        },
        PotentialRow {
            extra: Some(Extra::Unranked),
            lost: false,
            weight: 0.0,
            weighted: 0.0,
            beatmap_id: 902,
            ..lost_on(377.9, "Tidal Clockwork", "Undertow", MapStatus::Graveyard)
        },
    ];
    let results = Results::new(&scan);
    results.present(&state, &scan, Tab::Top);
    draw(&surface, &dir.join("top-lost-narrow.png"));
    draw_sized(&surface, WIDE, &dir.join("top-lost-wide.png"));
    results.table.borrow_mut().toggle(Tab::Top, Source::Loved);
    results
        .table
        .borrow_mut()
        .toggle(Tab::Top, Source::Unranked);
    results.present(&state, &scan, Tab::Top);
    draw(&surface, &dir.join("top-lost-loved-unranked-narrow.png"));
    draw_sized(
        &surface,
        WIDE,
        &dir.join("top-lost-loved-unranked-wide.png"),
    );
}

#[test]
#[ignore = "writes PNG snapshots to $OSU_SCANS_SNAPSHOTS"]
fn render_unranked_snapshots() {
    let dir = PathBuf::from(std::env::var("OSU_SCANS_SNAPSHOTS").expect("OSU_SCANS_SNAPSHOTS"));
    std::fs::create_dir_all(&dir).unwrap();
    let surface = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(surface.clone()))).unwrap();
    let window = MainWindow::new().unwrap();
    window.show().unwrap();
    window
        .window()
        .dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: SCALE,
        });
    let state = window.global::<State>();
    state.set_show_results(true);
    let mut scan = fake_scan(false);
    let top = scan.potential.as_mut().unwrap();
    let base = top.rows[0].clone();
    let row =
        |place: usize, pp: f64, title: &str, version: &str, status: MapStatus, extra: Extra| {
            let weight = 0.95_f64.powi(place as i32 - 1);
            PotentialRow {
                place,
                pp,
                weight,
                weighted: pp * weight,
                lost: false,
                title: title.into(),
                version: version.into(),
                status,
                kept_pp: None,
                extra: Some(extra),
                ..base.clone()
            }
        };
    let loved = vec![
        row(
            12,
            389.2,
            "Paper Lanterns",
            "Night Market",
            MapStatus::Loved,
            Extra::Loved,
        ),
        row(
            31,
            374.0,
            "Glass Garden",
            "Overgrown",
            MapStatus::Loved,
            Extra::Loved,
        ),
    ];
    let unranked = vec![
        row(
            20,
            380.4,
            "Tidal Clockwork",
            "Undertow",
            MapStatus::Graveyard,
            Extra::Unranked,
        ),
        row(
            33,
            373.1,
            "Pocket Satellite",
            "Orbit",
            MapStatus::Pending,
            Extra::Unranked,
        ),
    ];
    let practice = vec![row(
        9,
        402.7,
        "Morning Glow",
        "Stamina Training",
        MapStatus::Graveyard,
        Extra::Practice,
    )];
    top.extras = [practice, loved, unranked]
        .concat()
        .into_iter()
        .enumerate()
        .map(|(index, row)| PotentialRow {
            weight: 0.0,
            weighted: 0.0,
            beatmap_id: 800 + index as u32,
            ..row
        })
        .collect();
    top.extras.sort_by(|a, b| b.pp.total_cmp(&a.pp));
    for (index, row) in top.extras.iter_mut().enumerate() {
        row.place = index + 1;
    }
    let results = Results::new(&scan);
    results.present(&state, &scan, Tab::UnrankedTop);
    draw(&surface, &dir.join("unranked-top-narrow.png"));
    draw_sized(&surface, WIDE, &dir.join("unranked-top-wide.png"));
    results
        .table
        .borrow_mut()
        .toggle(Tab::UnrankedTop, Source::Practice);
    results.present(&state, &scan, Tab::UnrankedTop);
    draw(&surface, &dir.join("unranked-top-practice-narrow.png"));
    draw_sized(&surface, WIDE, &dir.join("unranked-top-practice-wide.png"));
    results.present(&state, &scan, Tab::UnrankedPlays);
    draw(&surface, &dir.join("unranked-plays-narrow.png"));
    draw_sized(&surface, WIDE, &dir.join("unranked-plays-wide.png"));
}

#[test]
#[ignore = "writes PNG snapshots to $OSU_SCANS_SNAPSHOTS"]
fn render_results_snapshots() {
    let dir = PathBuf::from(std::env::var("OSU_SCANS_SNAPSHOTS").expect("OSU_SCANS_SNAPSHOTS"));
    std::fs::create_dir_all(&dir).unwrap();
    let surface = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(surface.clone()))).unwrap();
    let window = MainWindow::new().unwrap();
    window.show().unwrap();
    window
        .window()
        .dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: SCALE,
        });
    let state = window.global::<State>();
    state.set_show_results(true);

    draw(&surface, &dir.join("8-results-empty.png"));

    let scan = fake_scan(false);
    let results = Results::new(&scan);
    results.present(&state, &scan, Tab::Lost);
    draw(&surface, &dir.join("9-results-lost-narrow.png"));
    draw_sized(&surface, WIDE, &dir.join("10-results-lost-wide.png"));

    results.present(&state, &scan, Tab::Top);
    draw(&surface, &dir.join("11-results-top.png"));

    results.present(&state, &scan, Tab::Lost);
    results.table.borrow_mut().sort(Tab::Lost, Column::Beatmap);
    results.rows.refresh();
    state.set_sort_column(Column::Beatmap.index());
    state.set_sort_desc(false);
    draw(&surface, &dir.join("13-results-sorted-by-beatmap.png"));

    results.present(&state, &scan, Tab::Lost);
    let found = results.table.borrow().search(Tab::Lost, "camellia");
    state.set_search_text("camellia".into());
    state.set_search_label(format!("{} found", found.len()).into());
    state.set_search_open(true);
    results.rows.narrow(Some(found));
    draw(&surface, &dir.join("14-results-search.png"));

    let unicode = fake_scan(true);
    let results = Results::new(&unicode);
    results.present(&state, &unicode, Tab::Lost);
    draw(&surface, &dir.join("15-results-cyrillic-japanese.png"));

    let scan = fake_scan(false);
    let results = Results::new(&scan);
    results.present(&state, &scan, Tab::Lost);
    state.set_connected(true);
    state.set_user_name("SamplePlayer".into());
    state.set_avatar(avatar());
    state.set_has_avatar(true);
    state.set_stats_ready(true);
    state.set_perf_now("8,557".into());
    state.set_rank("#14,856".into());
    state.set_status("Found 7 lost plays, 3 on ranked maps \u{b7} pictures ready".into());
    state.set_status_done(true);
    state.set_progress(1.0);
    show_log(
        &state,
        &[
            ("[17:50:02]", "player: SamplePlayer"),
            ("[17:50:15]", "7 lost plays found, 4 of them on ranked maps"),
        ],
    );
    state.set_show_results(false);
    draw(&surface, &dir.join("16-main-one-column.png"));
    draw_sized(&surface, COMPACT, &dir.join("17-main-compact.png"));
    draw_sized(&surface, TWO_COLUMNS, &dir.join("18-main-two-columns.png"));
    state.set_show_results(true);
    draw_sized(
        &surface,
        LOGICAL,
        &dir.join("19-results-overlay-with-back.png"),
    );

    state.set_show_results(false);
    state.set_version("0.1.0".into());
    state.set_about_open(true);
    draw(&surface, &dir.join("20-about-sheet.png"));
    state.set_cache_size("3.4 MB".into());
    draw(&surface, &dir.join("21-cache-size.png"));
    state.set_about_open(false);

    state.set_show_results(true);
    draw_sized(
        &surface,
        (1470.0, 800.0),
        &dir.join("22-results-overlay-1470.png"),
    );
    state.set_show_results(false);
    draw_sized(
        &surface,
        (1480.0, 800.0),
        &dir.join("23-two-columns-1480.png"),
    );
    draw_sized(
        &surface,
        (1480.0, 680.0),
        &dir.join("24-two-columns-680-high.png"),
    );
    state.set_keys_open(true);
    state.set_keys_user("SamplePlayer".into());
    state.set_keys_id("41234".into());
    state.set_keys_secret("hidden-secret".into());
    draw(&surface, &dir.join("25-keys-sheet.png"));
    draw_sized(
        &surface,
        (650.0, 680.0),
        &dir.join("26-keys-sheet-short.png"),
    );

    state.set_keys_open(false);
    state.set_show_results(true);
    state.set_logged_in(true);
    state.set_own_keys(false);
    state.set_feature(4);
    state.set_has_images(true);
    state.set_show_results(true);
    draw(&surface, &dir.join("40-switch-count-images.png"));
    draw_sized(
        &surface,
        WIDE,
        &dir.join("40b-switch-count-images-wide.png"),
    );
    state.set_has_images(false);
    draw(&surface, &dir.join("40c-results-no-images.png"));
    state.set_drawing_images(true);
    draw(&surface, &dir.join("40d-results-drawing-images.png"));
    state.set_drawing_images(false);
    state.set_has_images(true);
    state.set_feature(1);
    state.set_show_results(true);
    draw(&surface, &dir.join("29-results-submit.png"));
    state.set_scans(ModelRc::new(VecModel::from(vec![
        SharedString::from("3 September 2024 \u{b7} 23:39"),
        SharedString::from("28 August 2024 \u{b7} 18:02"),
    ])));
    state.set_scans_open(true);
    draw(&surface, &dir.join("39-scan-menu.png"));
    state.set_scans_open(false);
    state.set_scans(ModelRc::new(VecModel::from(vec![SharedString::from(
        "3 September 2024 \u{b7} 23:39",
    )])));
    state.set_scans_open(true);
    draw(&surface, &dir.join("39b-scan-menu-one.png"));
    state.set_scans_open(false);
    state.set_sent_state("Private".into());
    draw(&surface, &dir.join("30-results-private.png"));
    state.set_sent_state("Published \u{b7} checking".into());
    state.set_sent_public(true);
    draw(&surface, &dir.join("31-results-published.png"));
    state.set_sent_state("Published \u{b7} hidden".into());
    state.set_sent_blocked(true);
    draw(&surface, &dir.join("41-results-hidden.png"));
    state.set_sent_blocked(false);
    state.set_sent_state("Published \u{b7} checking".into());
    draw_sized(&surface, WIDE, &dir.join("33-results-published-wide.png"));
    state.set_sent_state("".into());
    state.set_sent_public(false);
    state.set_logged_in(false);
    state.set_own_keys(true);
    draw(&surface, &dir.join("35-results-own-keys.png"));
    state.set_own_keys(false);
    state.set_logged_in(true);
    results.table.borrow_mut().set_replays(&[(3, 3), (4, 4)]);
    results.present(&state, &scan, Tab::Lost);
    state.set_sent_state("Published \u{b7} checking".into());
    state.set_sent_public(true);
    draw(&surface, &dir.join("37-replays-chips.png"));
}

fn mods_scan() -> SavedScan {
    let mut scan = fake_scan(false);
    scan.lost.push(lost_row(
        "Eighth Artist",
        "Four Mods Sample",
        "Overdose",
        "HDHRDTFL",
        Grade::S,
        MapStatus::Ranked,
        360.0,
        340.0,
        20,
    ));
    scan.lost.push(lost_row(
        "Ninth Artist",
        "Another Combo Sample",
        "Lunatic",
        "HRDT",
        Grade::A,
        MapStatus::Ranked,
        330.0,
        300.0,
        30,
    ));
    scan.lost_total = scan.lost.len();
    scan
}

fn connect_sample(state: &State<'_>) {
    state.set_connected(true);
    state.set_user_name("SamplePlayer".into());
    state.set_avatar(avatar());
    state.set_has_avatar(true);
    state.set_stats_ready(true);
    state.set_perf_now("8,557".into());
    state.set_rank("#14,856".into());
    state.set_status("Found 9 lost plays, 6 on ranked maps".into());
    state.set_progress(1.0);
    show_log(
        state,
        &[
            ("[17:50:02]", "player: SamplePlayer"),
            ("[17:50:15]", "9 lost plays found, 6 of them on ranked maps"),
        ],
    );
}

#[test]
#[ignore = "writes PNG snapshots to $OSU_SCANS_SNAPSHOTS"]
fn render_walkthrough_snapshots() {
    let dir = PathBuf::from(std::env::var("OSU_SCANS_SNAPSHOTS").expect("OSU_SCANS_SNAPSHOTS"));
    std::fs::create_dir_all(&dir).unwrap();
    let surface = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(surface.clone()))).unwrap();
    let window = MainWindow::new().unwrap();
    window.show().unwrap();
    window
        .window()
        .dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: SCALE,
        });
    let state = window.global::<State>();
    state.set_osu_dir("/home/player/games/osu!".into());
    connect_sample(&state);
    draw(&surface, &dir.join("w01-card.png"));

    let scan = mods_scan();
    let results = Results::new(&scan);
    state.set_mods_width(osu_scans_gui::view::mods_width(
        results.table.borrow().rows(Tab::Lost),
    ));
    results.present(&state, &scan, Tab::Lost);
    state.set_show_results(true);
    draw(&surface, &dir.join("w03-results-four-mods-narrow.png"));
    draw_sized(&surface, WIDE, &dir.join("w04-results-four-mods-wide.png"));
    state.set_show_results(false);
    draw_sized(
        &surface,
        (1480.0, 800.0),
        &dir.join("w05-two-columns-1480x800.png"),
    );
    draw_sized(
        &surface,
        (2048.0, 1280.0),
        &dir.join("w06-two-columns-2048x1280.png"),
    );
    state.set_score(osu_scans_gui::view::score_info(
        &results.table.borrow().rows(Tab::Lost)[1],
    ));
    state.set_score_open(true);
    draw_sized(&surface, (1440.0, 820.0), &dir.join("w19-score-sheet.png"));
    state.set_score_open(false);
    state.set_show_results(true);

    let sorts = [
        ("w07-sort-beatmap", Column::Beatmap, 1),
        ("w08-sort-mods", Column::Mods, 1),
        ("w09-sort-mods-reversed", Column::Mods, 2),
        ("w10-sort-hits", Column::Hits, 1),
        ("w11-sort-score", Column::Score, 1),
        ("w12-sort-accuracy", Column::Accuracy, 1),
        ("w13-sort-pp", Column::Pp, 1),
    ];
    for (name, column, clicks) in sorts {
        results.present(&state, &scan, Tab::Lost);
        for _ in 0..clicks {
            results.table.borrow_mut().sort(Tab::Lost, column);
        }
        results.rows.refresh();
        let (column, descending) = results.table.borrow().sorting(Tab::Lost);
        state.set_sort_column(column.index());
        state.set_sort_desc(descending);
        draw_sized(&surface, WIDE, &dir.join(format!("{name}.png")));
    }
}

#[test]
#[ignore = "writes PNG snapshots to $OSU_SCANS_SNAPSHOTS"]
fn render_walkthrough2_snapshots() {
    let dir = PathBuf::from(std::env::var("OSU_SCANS_SNAPSHOTS").expect("OSU_SCANS_SNAPSHOTS"));
    std::fs::create_dir_all(&dir).unwrap();
    let surface = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(surface.clone()))).unwrap();
    let window = MainWindow::new().unwrap();
    window.show().unwrap();
    window
        .window()
        .dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: SCALE,
        });
    let state = window.global::<State>();
    state.set_osu_dir("/home/player/games/osu!".into());
    connect_sample(&state);
    draw(&surface, &dir.join("w14-card-without-toggles.png"));

    let scan = fake_scan(false);
    let results = Results::new(&scan);
    results.present(&state, &scan, Tab::Lost);
    state.set_show_results(true);
    draw(&surface, &dir.join("w16-results-overlay-settled.png"));
    state.set_show_results(false);
    draw(&surface, &dir.join("w17-controls-after-back.png"));

    state.set_show_results(true);
    state.set_scans(ModelRc::new(VecModel::from(vec![
        "14 November 2026 · 09:44".into(),
        "14 November 2026 · 09:32".into(),
        "14 November 2026 · 08:57".into(),
    ])));
    state.set_scan_selected(0);
    state.set_scans_open(true);
    draw(&surface, &dir.join("w18-scan-list.png"));
}

fn synthetic_pictures(folder: PathBuf) {
    use osu_scans_gui::share::model::ShareOptions;
    use osu_scans_gui::share::render::{Prepared, render_images, use_offscreen_platform};

    std::fs::create_dir_all(&folder).unwrap();
    thread::spawn(move || {
        use_offscreen_platform().unwrap();
        let options = ShareOptions {
            unranked: Default::default(),
            count: 6,
            include_all: true,
            show_lost_in_top: false,
            stars: Default::default(),
        };
        let scan = fake_scan(false);
        let images = render_images(&scan, &options, &Prepared::default(), &TimeZone::UTC).unwrap();
        for image in images {
            RgbaImage::from_raw(image.width, image.height, image.rgba)
                .unwrap()
                .save(folder.join(image.file))
                .unwrap();
        }
    })
    .join()
    .unwrap();
}

fn preview_from(state: &State<'_>, folder: &std::path::Path, room: f32) {
    use osu_scans_gui::Preview;
    use osu_scans_gui::previews::{natural_width, preview_pixels, render_preview};

    let files = [
        ("Badge", "summary_badge.png"),
        ("Lost scores", "lost_scores.png"),
        ("Potential Top", "potential_top.png"),
    ];
    let items: Vec<Preview> = files
        .iter()
        .enumerate()
        .map(|(index, (label, file))| {
            let path = folder.join(file);
            let pixels = preview_pixels(natural_width(&path), room, SCALE);
            let buffer = render_preview(&path, pixels).unwrap();
            Preview {
                label: (*label).into(),
                section: if index == 0 { "Lost scores" } else { "" }.into(),
                group: "Lost scores".into(),
                hidden: false,
                width: buffer.width() as f32 / SCALE,
                height: buffer.height() as f32 / SCALE,
                image: slint::Image::from_rgba8(buffer),
                ready: true,
            }
        })
        .collect();
    state.set_previews(ModelRc::new(VecModel::from(items)));
}

#[test]
#[ignore = "writes PNG snapshots to $OSU_SCANS_SNAPSHOTS"]
fn render_switch_snapshots() {
    let dir = PathBuf::from(std::env::var("OSU_SCANS_SNAPSHOTS").expect("OSU_SCANS_SNAPSHOTS"));
    std::fs::create_dir_all(&dir).unwrap();
    let scratch = PathBuf::from(
        std::env::var("OSU_SCANS_SCRATCH")
            .unwrap_or_else(|_| "/dev/shm/osu-lsa_it_pictures".into()),
    );
    synthetic_pictures(scratch.clone());
    let surface = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(surface.clone()))).unwrap();
    let window = MainWindow::new().unwrap();
    let state = window.global::<State>();
    let weak = window.as_weak();
    let pictures = scratch.clone();
    state.on_preview_room_changed(move |room| {
        if let Some(window) = weak.upgrade() {
            preview_from(&window.global::<State>(), &pictures, room);
        }
    });
    window.show().unwrap();
    window
        .window()
        .dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: SCALE,
        });
    state.set_osu_dir("/home/player/games/osu!".into());
    connect_sample(&state);
    state.set_status("Found 9 lost plays, 6 on ranked maps \u{b7} pictures ready".into());
    let scan = mods_scan();
    let results = Results::new(&scan);
    state.set_mods_width(osu_scans_gui::view::mods_width(
        results.table.borrow().rows(Tab::Lost),
    ));
    results.present(&state, &scan, Tab::Lost);
    let labels = [
        "14 November 2026 \u{b7} 09:32",
        "13 November 2026 \u{b7} 21:05",
    ];
    state.set_scans(ModelRc::new(VecModel::from(
        labels.map(slint::SharedString::from).to_vec(),
    )));
    state.set_scan_selected(0);
    state.set_scan_date("14 Nov 2026".into());
    state.set_has_images(true);

    state.set_show_results(true);
    draw_sized(&surface, LOGICAL, &dir.join("switch3-table-650.png"));

    state.set_feature(4);
    state.set_prev_picture_ok(false);
    state.set_next_picture_ok(true);
    draw_sized(&surface, LOGICAL, &dir.join("switch3-images-650.png"));
    draw_sized(&surface, TWO_COLUMNS, &dir.join("switch3-images-1600.png"));
    state.set_scan_date("30 Sep 2026".into());
    state.set_sent_state("Published \u{b7} checking".into());
    state.set_sent_public(true);
    state.set_pictures_label("Uploading 2 of 3".into());
    state.set_pictures_busy(true);
    state.set_show_results(true);
    state.set_feature(4);
    draw_sized(
        &surface,
        LOGICAL,
        &dir.join("switch3-images-650-widest.png"),
    );
    state.set_pictures_label("Copy link".into());
    state.set_pictures_busy(false);
    state.set_sent_state("".into());
    state.set_sent_public(false);
    state.set_scan_date("14 Nov 2026".into());

    state.set_feature(1);
    state.set_show_results(true);
    results.present(&state, &scan, Tab::Top);
    draw_sized(&surface, LOGICAL, &dir.join("top-foot-650.png"));
    results.present(&state, &scan, Tab::Lost);

    let many: Vec<slint::SharedString> = (0..14)
        .map(|n| format!("{} November 2026 \u{b7} 09:{:02}", 14 - n, 40 - n).into())
        .collect();
    state.set_scans(ModelRc::new(VecModel::from(many)));
    state.set_scans_open(true);
    surface.dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(300.0, 150.0),
    });
    surface.dispatch_event(WindowEvent::PointerScrolled {
        position: slint::LogicalPosition::new(300.0, 150.0),
        delta_x: 0.0,
        delta_y: -60.0,
    });
    surface.dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(300.0, 152.0),
    });
    draw_sized(&surface, LOGICAL, &dir.join("scanlist-scroll-650.png"));
}

#[test]
#[ignore = "writes PNG snapshots to $OSU_SCANS_SNAPSHOTS"]
fn render_fade_snapshots() {
    use osu_scans_gui::share::model::ShareOptions;
    use osu_scans_gui::share::render::{
        LOST_FILE, POTENTIAL_FILE, Prepared, render_images, use_offscreen_platform,
    };

    let dir = PathBuf::from(std::env::var("OSU_SCANS_SNAPSHOTS").expect("OSU_SCANS_SNAPSHOTS"));
    std::fs::create_dir_all(&dir).unwrap();
    use_offscreen_platform().unwrap();
    let scan = fake_scan(false);
    let wanted = [
        (2, LOST_FILE, "fade-lost-2rows.png"),
        (4, POTENTIAL_FILE, "fade-potential-4rows.png"),
        (1, POTENTIAL_FILE, "fade-potential-1row.png"),
    ];
    for (count, file, name) in wanted {
        let options = ShareOptions {
            unranked: Default::default(),
            count,
            include_all: true,
            show_lost_in_top: false,
            stars: Default::default(),
        };
        let images = render_images(&scan, &options, &Prepared::default(), &TimeZone::UTC).unwrap();
        let image = images.iter().find(|image| image.file == file).unwrap();
        RgbaImage::from_raw(image.width, image.height, image.rgba.clone())
            .unwrap()
            .save(dir.join(name))
            .unwrap();
    }
}

fn on(year: i16, month: i8, day: i8) -> i64 {
    jiff::civil::date(year, month, day)
        .to_zoned(TimeZone::UTC)
        .unwrap()
        .timestamp()
        .as_second()
}

fn milestone_play(
    milestone: u32,
    when: (i16, i8, i8),
    map: (&str, &str),
    pp: (f64, f64),
    id: u32,
) -> osu_scans_app::timeline::SavedFirst {
    osu_scans_app::timeline::SavedFirst {
        milestone,
        time: on(when.0, when.1, when.2) + 13 * 3_600 + 49 * 60,
        then: pp.0,
        now: pp.1,
        deleted: false,
        overweighted: false,
        title: map.0.to_owned(),
        version: map.1.to_owned(),
        beatmap_id: id,
        beatmapset_id: id * 10,
        earlier: None,
        from_profile: false,
        mods: String::new(),
        details: None,
        lazer: false,
    }
}

fn milestones_timeline() -> osu_scans_app::timeline::SavedTimeline {
    use osu_scans_app::timeline::{SavedSystem, SavedTimeline};
    use osu_scans_core::timeline::{ReworkChange, TimelinePoint};

    let points = (0..126)
        .map(|index: i32| {
            let month = index + 5;
            let time = on(2016 + (month / 12) as i16, (month % 12 + 1) as i8, 1);
            let mut kept = 8_600.0 * (1.0 - (-f64::from(index) / 30.0).exp());
            if time >= on(2021, 1, 1) {
                kept -= 300.0;
            }
            if time >= on(2025, 10, 1) {
                kept -= 150.0;
            }
            TimelinePoint {
                time,
                kept,
                all: kept + 120.0,
                today: 8_450.0 * (1.0 - (-f64::from(index) / 26.0).exp()),
            }
        })
        .collect();
    let playcounts = (0..126)
        .map(|index: i32| {
            let month = index + 5;
            let wave = (f64::from(index) / 9.0).sin().abs();
            osu_scans_app::timeline::MonthPlays {
                time: on(2016 + (month / 12) as i16, (month % 12 + 1) as i8, 1),
                count: (200.0 + 4_800.0 * wave * (-f64::from(index) / 90.0).exp()) as u32,
            }
        })
        .collect();
    let play = milestone_play;
    let mut timeline = SavedTimeline {
        made_at: on(2026, 11, 1),
        first_play: Some(on(2016, 5, 20)),
        systems: vec![
            SavedSystem {
                start: 0,
                name: "Before 2021".to_owned(),
                approximate: true,
            },
            SavedSystem {
                start: on(2021, 1, 1),
                name: "January 2021".to_owned(),
                approximate: false,
            },
            SavedSystem {
                start: on(2025, 10, 1),
                name: "October 2025".to_owned(),
                approximate: false,
            },
        ],
        points,
        reworks: vec![
            ReworkChange {
                system: 1,
                time: on(2021, 1, 1),
                before: 7_400.0,
                after: 7_100.0,
                moved: Vec::new(),
            },
            ReworkChange {
                system: 2,
                time: on(2025, 10, 1),
                before: 8_600.0,
                after: 8_450.0,
                moved: Vec::new(),
            },
        ],
        firsts_then: vec![
            play(
                100,
                (2017, 6, 18),
                ("Kimi no Shiranai Monogatari", "Insane"),
                (100.4, 93.0),
                1,
            ),
            play(
                200,
                (2018, 2, 8),
                ("Sore wa Chiisana Hikari no Youna", "Review"),
                (203.0, 181.0),
                2,
            ),
            play(
                300,
                (2019, 2, 4),
                ("Lonely Go! (TV Size)", "Fiery's Extreme"),
                (318.0, 246.0),
                3,
            ),
            play(
                400,
                (2019, 12, 19),
                ("Harumachi Clover (Swing Arrangement)", "Fiery's Extreme"),
                (447.0, 290.0),
                4,
            ),
            play(
                500,
                (2020, 6, 28),
                ("Hidamari no Uta", "Expert"),
                (527.0, 219.0),
                5,
            ),
            play(
                600,
                (2024, 8, 3),
                ("Start Again", "Another"),
                (615.0, 590.0),
                6,
            ),
        ],
        firsts_now: vec![
            play(
                100,
                (2017, 6, 18),
                ("Granat", "Irre's Extra"),
                (75.0, 102.0),
                7,
            ),
            play(
                200,
                (2018, 2, 8),
                ("MIIRO", "Moecho's Extra"),
                (189.0, 206.0),
                8,
            ),
            play(
                300,
                (2019, 3, 6),
                ("The Self Surrender", "Forever"),
                (318.0, 312.0),
                9,
            ),
            play(
                400,
                (2023, 6, 28),
                ("Uragiri no Yuuyake", "Deception"),
                (416.0, 409.0),
                10,
            ),
            play(
                500,
                (2026, 3, 14),
                ("DANZEN! Futari wa Pretty Cure", "Expert"),
                (512.0, 512.0),
                11,
            ),
        ],
        regains: vec![
            play(
                400,
                (2023, 6, 28),
                ("Uragiri no Yuuyake", "Deception"),
                (416.0, 409.0),
                10,
            ),
            play(
                500,
                (2021, 5, 2),
                ("Seishun Complex", "Hard Rock"),
                (501.0, 470.0),
                12,
            ),
            play(
                500,
                (2022, 2, 11),
                ("Kaikai Kitan", "Extreme"),
                (505.0, 480.0),
                13,
            ),
            play(
                500,
                (2023, 1, 9),
                ("Gurenge", "Lunatic"),
                (509.0, 486.0),
                14,
            ),
            play(
                500,
                (2024, 9, 7),
                ("Congrathalations! (Cut Ver.)", "browiec's Expert"),
                (503.0, 492.0),
                15,
            ),
            play(
                500,
                (2026, 3, 14),
                ("DANZEN! Futari wa Pretty Cure", "Expert"),
                (512.0, 512.0),
                11,
            ),
        ],
        totals_then: Vec::new(),
        totals_now: Vec::new(),
        stars: Default::default(),
        formulas: vec![7_400.0, 8_600.0, 8_450.0],
        playcounts,
        partial: false,
        first_lazer: None,
        lazer_since: None,
    };
    let reached = |series: &dyn Fn(&TimelinePoint) -> f64| {
        (1..=8)
            .filter_map(|step: u32| {
                let milestone = step * 1_000;
                timeline
                    .points
                    .iter()
                    .find(|point| series(point) >= f64::from(milestone))
                    .map(|point| osu_scans_core::timeline::TotalMark {
                        milestone,
                        time: point.time + 3 * 86_400 + 13 * 3_600,
                    })
            })
            .collect::<Vec<_>>()
    };
    timeline.totals_then = reached(&|point| point.kept);
    timeline.totals_now = reached(&|point| point.today);
    for first in timeline
        .firsts_then
        .iter_mut()
        .chain(&mut timeline.firsts_now)
        .chain(&mut timeline.regains)
    {
        first.mods = match first.title.as_str() {
            "Hidamari no Uta" => "DT",
            "Uragiri no Yuuyake" => "HDDT",
            "Start Again" => "HR",
            "Kaikai Kitan" => "HD",
            _ => "",
        }
        .to_owned();
        first.overweighted = first.title == "Hidamari no Uta";
    }
    if let Some(first) = timeline.firsts_then.get_mut(1) {
        first.deleted = true;
    }
    timeline
}

#[test]
#[ignore = "writes PNG snapshots to $OSU_SCANS_SNAPSHOTS"]
fn render_milestones_snapshot() {
    use osu_scans_gui::share::model::ShareOptions;
    use osu_scans_gui::share::render::{
        MILESTONES_FILE, Prepared, render_images, use_offscreen_platform,
    };

    let dir = PathBuf::from(std::env::var("OSU_SCANS_SNAPSHOTS").expect("OSU_SCANS_SNAPSHOTS"));
    std::fs::create_dir_all(&dir).unwrap();
    use_offscreen_platform().unwrap();
    let mut scan = fake_scan(false);
    scan.timeline = Some(milestones_timeline());
    let options = ShareOptions {
        unranked: Default::default(),
        count: 6,
        include_all: true,
        show_lost_in_top: false,
        stars: Default::default(),
    };
    let images = render_images(&scan, &options, &Prepared::default(), &TimeZone::UTC).unwrap();
    assert!(images.iter().any(|image| image.file == MILESTONES_FILE));
    for image in &images {
        RgbaImage::from_raw(image.width, image.height, image.rgba.clone())
            .unwrap()
            .save(dir.join(format!("share-{}", image.file)))
            .unwrap();
    }
}

#[test]
#[ignore = "writes PNG snapshots to $OSU_SCANS_SNAPSHOTS"]
fn render_restore_snapshots() {
    use osu_scans_gui::{MapItem, ScoreRow};
    let dir = PathBuf::from(std::env::var("OSU_SCANS_SNAPSHOTS").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    let surface = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Offscreen(surface.clone()))).unwrap();
    let window = MainWindow::new().unwrap();
    window.show().unwrap();
    window
        .window()
        .dispatch_event(WindowEvent::ScaleFactorChanged {
            scale_factor: SCALE,
        });
    let state = window.global::<State>();
    connect_sample(&state);
    state.set_logged_in(true);
    state.set_client(1);
    state.set_osu_dir("/home/player/osu!".into());
    state.set_status_failed(true);
    state.set_report_available(true);
    state.set_status("Scan failed: access denied while opening a replay".into());
    draw_sized(&surface, (650.0, 620.0), &dir.join("scan-failure.png"));
    state.set_status_failed(false);
    state.set_report_available(false);
    state.set_status("".into());
    state.set_tile_maps("20".into());
    state.set_feature(3);
    draw_sized(&surface, COMPACT, &dir.join("restore-start.png"));
    state.set_restore_saved(true);
    state.set_restored(true);
    state.set_maps_ready(true);
    state.set_maps_count(20);
    state.set_maps_picked(0);
    state.set_maps_button("Select the sets to download".into());
    let covers = osu_scans_app::cache::covers_dir();
    state.set_maps(ModelRc::new(VecModel::from(
        (1..=20)
            .map(|id| {
                let cover = covers
                    .as_deref()
                    .and_then(|dir| std::fs::read(dir.join(format!("{id}.jpg"))).ok())
                    .and_then(|bytes| osu_scans_gui::share::rasters::cover_strip(&bytes).ok())
                    .map(slint::Image::from_rgba8);
                MapItem {
                    set_id: id,
                    title: format!("Sample Artist - Track {id}").into(),
                    plays: "Most Played · 18 attempts".into(),
                    picked: false,
                    has_cover: cover.is_some(),
                    cover: cover.unwrap_or_default(),
                    ..Default::default()
                }
            })
            .collect::<Vec<_>>(),
    )));
    state.set_restored_plays(ModelRc::new(VecModel::from(
        (1..=16)
            .map(|id| ScoreRow {
                title: format!("Track {id}").into(),
                artist: "Sample Artist".into(),
                version: "Insane".into(),
                date: "19 March 2025".into(),
                date_short: "19 Mar 2025".into(),
                grade: 3,
                status_icon: 1,
                acc: "98.51%".into(),
                pp: format!("{}", 500 - id).into(),
                beatmap_id: id,
                ..Default::default()
            })
            .collect::<Vec<_>>(),
    )));
    state.set_restored_history_available(true);
    state.set_private_history(true);
    state.set_restore_score_count("3,154".into());
    state.set_restore_checked("300 entries".into());
    state.set_restore_maps_pending(true);
    state.set_restore_status(
        "300 Most Played entries checked. Resume to look for more scores.".into(),
    );
    draw_sized(&surface, COMPACT, &dir.join("restore-resume.png"));
    state.set_restore_maps_pending(false);
    state.set_restore_estimate("4,672 maps to check · About 1 h 57 min of active time\nThe daily limit may pause this search. Continue after 00:00 UTC.".into());
    draw_sized(&surface, COMPACT, &dir.join("restore-estimate.png"));
    state.set_restore_estimate("".into());
    state.set_restoring(true);
    state.set_maps_busy(true);
    state.set_restore_progress(0.42);
    state.set_restore_status(
        "1,962 of 4,672 maps checked · 3,154 scores saved · 1 h 8 min left".into(),
    );
    state.set_restore_wait(12);
    draw_sized(&surface, COMPACT, &dir.join("restore-queue.png"));
    state.set_restore_wait(0);
    state.set_restore_progress(0.0);
    state.set_restoring(false);
    state.set_maps_busy(false);
    state.set_restore_status("1,962 of 4,672 maps checked. Resume to check the rest.".into());
    draw_sized(&surface, COMPACT, &dir.join("restore-maps.png"));
    draw_sized(&surface, (842.0, 620.0), &dir.join("restore-short.png"));
    draw_sized(&surface, TWO_COLUMNS, &dir.join("restore-wide.png"));
    state.set_restore_scores_open(true);
    draw_sized(&surface, COMPACT, &dir.join("restore-scores.png"));
    state.set_restore_scores_open(false);
    state.set_restore_complete(true);
    state.set_restore_score_count("5,913".into());
    state.set_restore_status("4,672 of 4,672 maps checked".into());
    draw_sized(&surface, COMPACT, &dir.join("restore-complete.png"));
    state.set_client(2);
    draw_sized(&surface, COMPACT, &dir.join("restore-lazer.png"));
    state.set_client(1);
    state.set_maps_busy(true);
    state.set_maps_downloading(true);
    state.set_maps_picked(11);
    let mut items: Vec<_> = slint::Model::iter(&state.get_maps()).collect();
    for (i, row) in items.iter_mut().enumerate() {
        row.picked = i < 11;
        if i == 0 {
            row.title =
                "An extremely long artist name - An extremely long title in this beatmap set"
                    .into();
            row.state = "from osu.direct…".into();
        }
    }
    state.set_maps(ModelRc::new(VecModel::from(items)));
    state.set_maps_download_progress(5.0 / 11.0);
    state.set_maps_summary("Downloading 11 sets… 5 done".into());
    draw_sized(
        &surface,
        (650.0, 620.0),
        &dir.join("restore-downloading.png"),
    );
    state.set_maps_busy(false);
    state.set_maps_downloading(false);
    let mut items: Vec<_> = slint::Model::iter(&state.get_maps()).collect();
    for (i, row) in items.iter_mut().enumerate().take(11) {
        row.picked = i < 3;
        row.state = if i < 3 { "stopped" } else { "downloaded" }.into();
        row.tone = if i < 3 { 0 } else { 1 };
    }
    state.set_maps(ModelRc::new(VecModel::from(items)));
    state.set_maps_button("Download 3 sets".into());
    state.set_maps_picked(3);
    state.set_maps_summary("8 downloaded, 3 stopped".into());
    state.set_maps_restart(true);
    draw_sized(&surface, (650.0, 620.0), &dir.join("restore-stopped.png"));
    state.set_maps_restart(false);
    state.set_maps_summary("".into());
    state.set_feature(2);
    state.set_private_history(true);
    draw_sized(&surface, COMPACT, &dir.join("restore-no-maps.png"));
    state.set_has_results(true);
    state.set_scan_date("19 Dec 2026".into());
    let mut timeline = milestones_timeline();
    timeline.partial = true;
    let view = osu_scans_gui::timeline_view::view(&timeline, &TimeZone::UTC);
    use osu_scans_gui::milestones_panel;
    milestones_panel::show(&state, view.as_ref());
    let sheets = milestones_panel::milestones(&state, Some(&timeline), None, &TimeZone::UTC);
    milestones_panel::chart(&state, Some(&timeline), view.as_ref(), None, &sheets, 592.0);
    draw_sized(&surface, COMPACT, &dir.join("restore-milestones.png"));
}
