use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use i_slint_backend_testing::ElementHandle;
use osu_scans_gui::{MainWindow, MapItem, ScoreRow, SourceChip, State};
use slint::LogicalPosition;
use slint::platform::WindowEvent;
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, Model, ModelRc, PhysicalSize, VecModel};

const HEIGHT: u32 = 800;

struct Clocked {
    window: Rc<MinimalSoftwareWindow>,
    now: Rc<Cell<Duration>>,
}

impl Platform for Clocked {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.now.get()
    }
}

struct Stage {
    window: Rc<MinimalSoftwareWindow>,
    now: Rc<Cell<Duration>>,
    main: MainWindow,
    width: Cell<u32>,
}

impl Stage {
    fn new() -> Self {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        let now = Rc::new(Cell::new(Duration::ZERO));
        slint::platform::set_platform(Box::new(Clocked {
            window: window.clone(),
            now: now.clone(),
        }))
        .unwrap();
        window.set_size(PhysicalSize::new(650, HEIGHT));
        let main = MainWindow::new().unwrap();
        main.show().unwrap();
        Self {
            window,
            now,
            main,
            width: Cell::new(650),
        }
    }

    fn widen(&self, width: u32) {
        self.width.set(width);
        self.window.set_size(PhysicalSize::new(width, HEIGHT));
        self.settle();
    }

    fn frame(&self, after: Duration) -> Vec<u8> {
        self.now.set(self.now.get() + after);
        slint::platform::update_timers_and_animations();
        let width = self.width.get();
        let mut buffer = vec![PremultipliedRgbaColor::default(); (width * HEIGHT) as usize];
        self.window.request_redraw();
        self.window.draw_if_needed(|renderer| {
            renderer.render(&mut buffer, width as usize);
        });
        buffer
            .iter()
            .flat_map(|p| [p.red, p.green, p.blue, p.alpha])
            .collect()
    }

    fn settle(&self) -> Vec<u8> {
        self.frame(Duration::from_millis(16));
        self.frame(Duration::from_secs(2))
    }
}

fn apart_by(a: &[u8], b: &[u8], step: u8) -> usize {
    a.chunks(4)
        .zip(b.chunks(4))
        .filter(|(x, y)| x.iter().zip(y.iter()).any(|(p, q)| p.abs_diff(*q) > step))
        .count()
}

fn apart(a: &[u8], b: &[u8]) -> usize {
    apart_by(a, b, 8)
}

type Change = fn(&State<'_>, bool);

#[test]
fn every_change_of_the_window_moves_instead_of_jumping() {
    let stage = Stage::new();
    let state = stage.main.global::<State>();
    state.set_connected(true);
    state.set_logged_in(true);
    state.set_user_name("SamplePlayer".into());
    state.set_stats_ready(true);
    state.set_perf_now("8,557".into());
    state.set_rank("#14,856".into());
    state.set_has_results(true);
    state.set_has_top(true);
    state.set_history_ready(true);
    state.set_scan_date("3 Sep 2024".into());
    state.set_previews(ModelRc::new(VecModel::from(Vec::new())));
    let changes: [(&str, Change); 18] = [
        ("Milestones over the controls", |s, on| {
            s.set_feature(if on { 2 } else { 1 })
        }),
        ("Lost scores over the controls", |s, on| {
            s.set_show_results(on)
        }),
        ("Pictures over the controls", |s, on| {
            s.set_feature(if on { 4 } else { 1 })
        }),
        ("Lost plays to Potential Top", |s, on| {
            s.set_show_results(true);
            s.set_tab(i32::from(on));
        }),
        ("Plays to Account in Milestones", |s, on| {
            s.set_feature(2);
            s.set_history_view(i32::from(on));
        }),
        ("the About sheet", |s, on| s.set_about_open(on)),
        ("the keys sheet", |s, on| s.set_keys_open(on)),
        ("the sheet that forgets the keys", |s, on| {
            s.set_confirm_open(on)
        }),
        ("the list of scans", |s, on| {
            s.set_show_results(true);
            s.set_scans_open(on);
        }),
        ("the score sheet", |s, on| s.set_score_open(on)),
        ("the log", |s, on| s.set_log_open(on)),
        ("the delete sheet", |s, on| {
            s.set_show_results(true);
            s.set_delete_confirm_open(on);
        }),
        ("the terms sheet", |s, on| s.set_terms_open(on)),
        ("Restore maps over the controls", |s, on| {
            s.set_feature(if on { 3 } else { 1 })
        }),
        ("a map set ticked", |s, on| {
            s.set_feature(3);
            s.set_maps_ready(true);
            s.set_maps_count(1);
            let item = MapItem {
                set_id: 77,
                title: "Beatmap set 77".into(),
                plays: "3 plays".into(),
                picked: on,
                ..MapItem::default()
            };
            let shown = s.get_maps();
            if shown.row_count() == 1 {
                shown.set_row_data(0, item);
            } else {
                s.set_maps(ModelRc::new(VecModel::from(vec![item])));
            }
        }),
        ("Potential Top to All plays in Unranked PP", |s, on| {
            s.set_show_results(true);
            s.set_tab(if on { 3 } else { 2 });
        }),
        ("a source switch", |s, on| {
            s.set_show_results(true);
            s.set_tab(2);
            let chip = |index: i32, label: &str, on: bool| SourceChip {
                index,
                label: label.into(),
                on,
                ..SourceChip::default()
            };
            let shown = s.get_chips();
            if shown.row_count() == 2 {
                shown.set_row_data(1, chip(2, "Loved", on));
            } else {
                s.set_chips(ModelRc::new(VecModel::from(vec![
                    chip(0, "Ranked", true),
                    chip(2, "Loved", on),
                ])));
            }
        }),
        ("the search of Lost scores", |s, on| {
            s.set_show_results(true);
            s.set_search_open(on);
        }),
    ];
    let mut jumps = Vec::new();
    for (name, change) in changes {
        change(&state, false);
        let before = stage.settle();
        change(&state, true);
        stage.frame(Duration::ZERO);
        let middle = stage.frame(Duration::from_millis(60));
        let after = stage.settle();
        let moved = apart(&before, &after);
        assert!(
            moved > 200,
            "{name}: the change shows nothing ({moved} pixels)"
        );
        if apart(&middle, &after) < 50 || apart(&before, &middle) < 50 {
            jumps.push(name);
        }
        change(&state, false);
        stage.settle();
        state.set_feature(1);
        state.set_show_results(false);
        state.set_tab(0);
        state.set_history_view(0);
        state.set_search_open(false);
        stage.settle();
    }
    stage.widen(1440);
    let wide: [(&str, Change); 3] = [
        (
            "Lost scores to Restore maps next to the controls",
            |s, on| s.set_feature(if on { 3 } else { 1 }),
        ),
        ("Lost scores to Milestones next to the controls", |s, on| {
            s.set_feature(if on { 2 } else { 1 })
        }),
        ("Lost scores to Pictures next to the controls", |s, on| {
            s.set_feature(if on { 4 } else { 1 })
        }),
    ];
    for (name, change) in wide {
        change(&state, false);
        let before = stage.settle();
        change(&state, true);
        stage.frame(Duration::ZERO);
        let middle = stage.frame(Duration::from_millis(60));
        let after = stage.settle();
        assert!(
            apart(&before, &after) > 200,
            "{name}: the change shows nothing"
        );
        if apart(&middle, &after) < 50 || apart(&before, &middle) < 50 {
            jumps.push(name);
        }
        change(&state, false);
        stage.settle();
    }
    let row = ScoreRow {
        title: "Granat".into(),
        version: "Extra".into(),
        rank: "Grade A".into(),
        grade: 4,
        pp: "415".into(),
        ..ScoreRow::default()
    };
    state.set_rows(ModelRc::new(VecModel::from(vec![row])));
    state.set_feature(1);
    let away = stage.settle();
    let granat = ElementHandle::find_by_accessible_label(&stage.main, "Granat [Extra]")
        .next()
        .expect("the row is shown");
    let corner = granat.absolute_position();
    let size = granat.size();
    stage
        .main
        .window()
        .dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(
                corner.x + size.width / 2.0,
                corner.y + size.height / 2.0,
            ),
        });
    stage.frame(Duration::ZERO);
    let middle = stage.frame(Duration::from_millis(40));
    let over = stage.settle();
    assert!(
        apart_by(&away, &over, 1) > 500,
        "pointing at a row shows nothing"
    );
    if apart_by(&middle, &over, 1) < 200 || apart_by(&away, &middle, 1) < 200 {
        jumps.push("pointing at a row");
    }
    assert!(jumps.is_empty(), "these changes jump: {jumps:?}");
}
