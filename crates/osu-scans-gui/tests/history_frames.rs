use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::thread;
use std::time::Duration;

use image::{Rgba, RgbaImage};
use jiff::tz::TimeZone;
use osu_scans_app::timeline::{SavedEarlier, SavedFirst, SavedSystem, SavedTimeline};
use osu_scans_core::timeline::{ReworkChange, TimelinePoint, TotalMark};
use osu_scans_gui::avatar::render_avatar;
use osu_scans_gui::{MainWindow, MapItem, State, milestones_panel, timeline_view};
use slint::platform::WindowEvent;
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, PhysicalSize};

const SCALE: f32 = 1.25;

struct Offscreen(Rc<MinimalSoftwareWindow>);

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}

fn draw(surface: &Rc<MinimalSoftwareWindow>, logical: (f32, f32), path: &PathBuf) {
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

fn day(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let shifted = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * shifted + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    (era * 146_097 + day_of_era - 719_468) * 86_400
}

fn first(
    milestone: u32,
    at: i64,
    then: f64,
    now: f64,
    deleted: bool,
    overweighted: bool,
    title: &str,
) -> SavedFirst {
    SavedFirst {
        milestone,
        time: at,
        then,
        now,
        deleted,
        overweighted,
        title: title.to_owned(),
        version: "Extra".to_owned(),
        beatmap_id: 1_000 + milestone,
        beatmapset_id: 2_000 + milestone,
        earlier: None,
        from_profile: false,
        mods: String::new(),
        details: None,
        lazer: false,
    }
}

fn fixture() -> SavedTimeline {
    let systems = [
        (day(2014, 1, 27), "ppv2 launch", true),
        (day(2018, 5, 16), "Hidden rework", false),
        (day(2019, 2, 5), "Angles and streams", false),
        (day(2021, 1, 14), "AR11 and miss penalty", false),
        (day(2021, 7, 27), "Difficulty spike nerf", false),
        (day(2021, 11, 9), "Aim and rhythm rework", false),
        (day(2022, 9, 30), "Speed accuracy scaling", false),
        (day(2024, 10, 28), "Combo scaling removal", false),
        (day(2025, 3, 6), "Acute angle rework", false),
        (day(2025, 10, 29), "Slider break estimation", false),
        (day(2026, 7, 3), "Reading skill", false),
    ];
    let climb = [
        (day(2016, 8, 1), 10.0, 10.0),
        (day(2017, 1, 1), 600.0, 620.0),
        (day(2017, 6, 1), 1_500.0, 1_560.0),
        (day(2017, 12, 1), 2_800.0, 2_900.0),
        (day(2018, 5, 15), 4_035.0, 4_180.0),
        (day(2018, 5, 16), 4_002.0, 4_150.0),
        (day(2018, 12, 1), 4_900.0, 5_050.0),
        (day(2019, 2, 4), 5_078.0, 5_250.0),
        (day(2019, 2, 5), 5_215.0, 5_390.0),
        (day(2019, 9, 1), 6_000.0, 6_150.0),
        (day(2020, 6, 1), 7_300.0, 7_420.0),
        (day(2021, 1, 13), 7_422.0, 7_500.0),
        (day(2021, 1, 14), 7_222.0, 7_300.0),
        (day(2021, 7, 26), 7_225.0, 7_290.0),
        (day(2021, 7, 27), 7_095.0, 7_160.0),
        (day(2021, 11, 8), 7_118.0, 7_180.0),
        (day(2021, 11, 9), 6_686.0, 6_745.0),
        (day(2022, 9, 29), 6_712.0, 6_770.0),
        (day(2022, 9, 30), 6_656.0, 6_714.0),
        (day(2023, 8, 1), 7_300.0, 7_330.0),
        (day(2024, 10, 27), 8_319.0, 8_330.0),
        (day(2024, 10, 28), 8_554.0, 8_610.0),
        (day(2025, 3, 5), 8_554.0, 8_610.0),
        (day(2025, 3, 6), 8_580.0, 8_640.0),
        (day(2025, 10, 28), 8_580.0, 8_640.0),
        (day(2025, 10, 29), 8_507.0, 8_566.0),
        (day(2026, 7, 2), 8_507.0, 8_566.0),
        (day(2026, 7, 3), 8_436.0, 8_494.0),
        (day(2026, 11, 24), 8_436.0, 8_494.0),
    ];
    let points: Vec<TimelinePoint> = climb
        .iter()
        .map(|(time, kept, all)| TimelinePoint {
            time: *time,
            kept: *kept,
            all: *all,
            today: 0.0,
        })
        .collect();
    let reworks = systems
        .iter()
        .enumerate()
        .skip(1)
        .filter_map(|(system, (start, _, _))| {
            let after = points.iter().find(|point| point.time == *start)?;
            let before = points.iter().rev().find(|point| point.time < *start)?;
            Some(ReworkChange {
                system,
                time: *start,
                before: before.kept,
                after: after.kept,
                moved: Vec::new(),
            })
        })
        .collect();
    let totals = |dates: [(i64, i64, i64); 8]| {
        dates
            .iter()
            .enumerate()
            .map(|(index, (y, m, d))| TotalMark {
                milestone: (index as u32 + 1) * 1_000,
                time: day(*y, *m, *d),
            })
            .collect::<Vec<_>>()
    };
    SavedTimeline {
        made_at: day(2026, 11, 24),
        first_play: Some(day(2016, 7, 20)),
        systems: systems
            .iter()
            .map(|(start, name, approximate)| SavedSystem {
                start: *start,
                name: (*name).to_owned(),
                approximate: *approximate,
            })
            .collect(),
        points,
        reworks,
        firsts_then: vec![
            first(
                100,
                day(2017, 6, 18),
                100.2,
                92.7,
                false,
                false,
                "Morning Glow",
            ),
            first(
                200,
                day(2018, 2, 8),
                203.3,
                180.9,
                true,
                false,
                "Paper Lanterns",
            ),
            first(
                300,
                day(2019, 2, 4),
                318.2,
                245.8,
                true,
                false,
                "Glass Garden",
            ),
            SavedFirst {
                earlier: Some(SavedEarlier {
                    time: day(2019, 12, 12),
                    pp: 412.6,
                    title: "Velvet Dawn".to_owned(),
                    version: "Extra".to_owned(),
                }),
                ..first(
                    400,
                    day(2019, 12, 19),
                    447.3,
                    289.9,
                    false,
                    false,
                    "Spring Clover",
                )
            },
            first(
                500,
                day(2020, 6, 28),
                526.8,
                218.9,
                false,
                true,
                "Sunlit Song",
            ),
        ],
        firsts_now: vec![
            first(100, day(2017, 6, 18), 74.9, 102.3, false, false, "Garnet"),
            first(
                200,
                day(2018, 2, 8),
                189.0,
                205.7,
                false,
                false,
                "Mirror Field",
            ),
            first(
                300,
                day(2019, 3, 6),
                317.9,
                312.2,
                true,
                false,
                "Surrendered Self",
            ),
            first(
                400,
                day(2023, 6, 28),
                416.3,
                408.8,
                false,
                false,
                "Evening Betrayal",
            ),
        ],
        regains: vec![
            first(
                500,
                day(2023, 3, 14),
                512.0,
                505.0,
                false,
                false,
                "Kaikai Kitan",
            ),
            first(
                500,
                day(2024, 9, 7),
                503.0,
                492.0,
                false,
                false,
                "Congrathalations!",
            ),
        ],
        totals_then: totals([
            (2017, 4, 30),
            (2017, 7, 11),
            (2018, 1, 11),
            (2018, 4, 18),
            (2019, 1, 31),
            (2019, 12, 17),
            (2020, 6, 11),
            (2024, 9, 4),
        ]),
        totals_now: totals([
            (2017, 4, 19),
            (2017, 6, 19),
            (2017, 10, 2),
            (2018, 2, 21),
            (2018, 9, 16),
            (2019, 12, 17),
            (2020, 7, 1),
            (2024, 9, 4),
        ]),
        stars: {
            let star = |level: u32, at: i64, then: f64, now: f64, title: &str, mods: &str| {
                let mut first = first(level, at, then, now, false, false, title);
                first.beatmapset_id = 3_000 + level;
                first.mods = mods.to_owned();
                first
            };
            let pass = vec![
                star(4, day(2016, 9, 2), 4.12, 4.31, "Night Drive", ""),
                star(5, day(2017, 3, 14), 5.08, 5.52, "Paper Lanterns", "HD"),
                star(6, day(2018, 7, 1), 6.01, 6.44, "Glass Garden", "HDDT"),
                star(7, day(2020, 11, 20), 7.05, 7.38, "Sunlit Song", "DT"),
            ];
            let full_combo = vec![
                star(4, day(2016, 12, 2), 4.40, 4.47, "Morning Glow", ""),
                star(5, day(2018, 2, 9), 5.21, 5.60, "Garnet", "HD"),
                star(6, day(2021, 5, 30), 6.10, 6.05, "Kaikai Kitan", "HDHR"),
            ];
            let perfect = vec![star(4, day(2019, 8, 8), 4.55, 4.61, "Mirror Field", "")];
            let mut today_pass = pass.clone();
            today_pass[2].time = day(2018, 3, 3);
            today_pass[2].title = "Spring Clover".to_owned();
            osu_scans_app::timeline::StarMilestones {
                then: osu_scans_app::timeline::SavedStars {
                    pass: pass.clone(),
                    full_combo: full_combo.clone(),
                    perfect: perfect.clone(),
                },
                now: osu_scans_app::timeline::SavedStars {
                    pass: today_pass,
                    full_combo,
                    perfect,
                },
                ..Default::default()
            }
        },
        formulas: vec![
            9_822.0, 8_800.0, 9_053.0, 8_859.0, 8_725.0, 8_127.0, 8_329.0, 8_664.0, 8_684.0,
            8_584.0, 8_494.0,
        ],
        playcounts: Vec::new(),
        partial: false,
        first_lazer: None,
        lazer_since: None,
    }
}

#[test]
fn the_fixture_makes_a_history_view() {
    let view = timeline_view::view(&fixture(), &TimeZone::UTC).unwrap();
    assert_eq!(view.kpis.len(), 5);
    assert_eq!(view.firsts_then.len(), 5);
    assert_eq!(view.firsts_then[3].earlier, "earlier: 12 Dec 2019");
    assert!(
        view.rework_note
            .contains("Your plays score most by the Angles and streams formula"),
        "{}",
        view.rework_note
    );
}

#[test]
#[ignore = "writes PNG snapshots to $OSU_SCANS_SNAPSHOTS"]
fn render_history_frames() {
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
    state.set_avatar(avatar());
    state.set_has_avatar(true);
    state.set_stats_ready(true);
    state.set_perf_now("8,436".into());
    state.set_rank("#14,856".into());
    draw(
        &surface,
        (650.0, 680.0),
        &dir.join("hub-logged-out-lowest.png"),
    );
    state.set_connected(true);
    state.set_logged_in(true);
    state.set_user_name("SamplePlayer".into());
    draw(&surface, (650.0, 800.0), &dir.join("hub-before-scan.png"));
    let view = timeline_view::view(&fixture(), &TimeZone::UTC).unwrap();
    state.set_has_results(true);
    state.set_scan_date("24 Nov 2026".into());
    state.set_status("Found 338 lost plays, 238 on ranked maps \u{b7} pictures ready".into());
    state.set_status_done(true);
    state.set_progress(1.0);
    state.set_tile_lost("338".into());
    state.set_summary_lost("58.4".into());
    state.set_summary_reworks("\u{2248}\u{2212}597".into());
    state.set_summary_reworks_tone(3);
    state.set_summary_earned("\u{2248}9,062".into());
    milestones_panel::show(&state, Some(&view));
    milestones_panel::milestones(&state, Some(&fixture()), None, &TimeZone::UTC);
    let shown = Rc::new((fixture(), view.clone()));
    let width = Rc::new(Cell::new(900.0_f32));
    let weak = window.as_weak();
    state.on_chart_resized({
        let shown = shown.clone();
        let width = width.clone();
        move |wide| {
            width.set(wide);
            if let Some(window) = weak.upgrade() {
                let state = window.global::<State>();
                milestones_panel::chart(&state, Some(&shown.0), Some(&shown.1), None, &[], wide);
            }
        }
    });
    let redraw = |state: &State| {
        milestones_panel::chart(
            state,
            Some(&shown.0),
            Some(&shown.1),
            None,
            &[],
            width.get(),
        )
    };
    draw(&surface, (650.0, 800.0), &dir.join("hub-after-scan.png"));
    draw(&surface, (650.0, 790.0), &dir.join("hub-lowest-full.png"));
    draw(&surface, (650.0, 680.0), &dir.join("hub-compact.png"));
    state.set_feature(2);
    draw(&surface, (650.0, 800.0), &dir.join("history-narrow.png"));
    draw(
        &surface,
        (650.0, 1900.0),
        &dir.join("history-narrow-full.png"),
    );
    draw(&surface, (1400.0, 800.0), &dir.join("history-wide.png"));
    let chart = redraw(&state).unwrap();
    milestones_panel::hover(&state, &view, &chart, (chart.width * 0.62) as f32);
    draw(
        &surface,
        (1400.0, 800.0),
        &dir.join("history-wide-hover.png"),
    );
    state.set_chart_hover_x(-1.0);
    draw(
        &surface,
        (1400.0, 1800.0),
        &dir.join("history-wide-plays.png"),
    );
    draw(
        &surface,
        (1900.0, 1700.0),
        &dir.join("history-widest-plays.png"),
    );
    state.set_history_view(1);
    redraw(&state);
    draw(
        &surface,
        (1400.0, 1500.0),
        &dir.join("history-wide-account.png"),
    );
    state.set_history_view(2);
    redraw(&state);
    draw(
        &surface,
        (1400.0, 1500.0),
        &dir.join("history-wide-stars.png"),
    );
    draw(
        &surface,
        (650.0, 1200.0),
        &dir.join("history-narrow-stars.png"),
    );
    state.set_history_view(1);
    redraw(&state);
    draw(
        &surface,
        (650.0, 1500.0),
        &dir.join("history-narrow-account.png"),
    );
    state.set_history_view(0);
    state.set_feature(1);
    state.set_log_open(true);
    draw(&surface, (650.0, 800.0), &dir.join("hub-log.png"));
    state.set_log_open(false);
    state.set_maps_ready(true);
    state.set_maps_count(4);
    state.set_tile_maps("4".into());
    state.set_maps_unknown("2 maps can't be restored: deleted or changed on osu!".into());
    state.set_maps_left(548);
    state.set_maps_find_button("Continue".into());
    state.set_maps_lookup("548 maps are left to find.".into());
    state.set_maps_button("Download 1 set".into());
    state.set_maps_picked(1);
    state.set_maps_summary("2 downloaded, 1 already downloaded, 1 can't be downloaded".into());
    state.set_maps_restart(true);
    let painted = |hue: u8| {
        let picture = image::RgbImage::from_fn(900, 250, |x, y| {
            let across = x as f32 / 900.0;
            let wave = ((x as f32 / 37.0).sin() * (y as f32 / 23.0).cos() * 40.0) as i32;
            image::Rgb([
                (i32::from(hue) + wave).clamp(0, 255) as u8,
                (90.0 + 120.0 * across) as u8,
                (230 - wave).clamp(0, 255) as u8,
            ])
        });
        let mut jpeg = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        slint::Image::from_rgba8(
            osu_scans_gui::share::rasters::cover_strip(jpeg.get_ref()).unwrap(),
        )
    };
    let row = |set_id: i32, title: &str, plays: &str, state: &str, tone: i32| MapItem {
        set_id,
        title: title.into(),
        plays: plays.into(),
        state: state.into(),
        tone,
        cover: if set_id == 219_763 {
            slint::Image::default()
        } else {
            painted((set_id % 200) as u8)
        },
        has_cover: set_id != 219_763,
        picked: set_id == 219_763,
        ..Default::default()
    };
    state.set_maps(slint::ModelRc::new(slint::VecModel::from(vec![
        row(
            1945175,
            "Mira Sol - Morning Glow",
            "12 plays",
            "downloaded",
            1,
        ),
        row(
            863227,
            "Kite Harbor - Paper Lanterns",
            "5 plays",
            "downloaded",
            1,
        ),
        row(
            474376,
            "Oro - Glass Garden",
            "2 plays",
            "already downloaded",
            0,
        ),
        row(
            219763,
            "Beatmap set 219763",
            "1 play",
            "can't be downloaded",
            2,
        ),
    ])));
    draw(&surface, (650.0, 800.0), &dir.join("hub-maps-tile.png"));
    state.set_feature(3);
    draw(&surface, (650.0, 800.0), &dir.join("maps-narrow.png"));
    draw(&surface, (1400.0, 800.0), &dir.join("maps-wide.png"));
    state.set_maps_finding(true);
    state.set_maps_find_summary("120 of 548".into());
    state.set_maps_find_progress(0.22);
    state.set_maps_restart(false);
    draw(
        &surface,
        (1400.0, 800.0),
        &dir.join("maps-wide-finding.png"),
    );
    state.set_has_results(false);
    state.set_maps_ready(false);
    draw(
        &surface,
        (1400.0, 800.0),
        &dir.join("maps-wide-no-scan.png"),
    );
}
