pub mod account;
pub mod app;
pub mod avatar;
pub mod clipboard;
mod handoff;
pub mod layout;
pub mod log;
mod map_cards;
pub mod milestones_panel;
pub mod newest;
pub mod previews;
pub mod profile_view;
mod restore;
pub mod scan;
pub mod scans;
pub mod send;
pub mod share;
pub mod shortcuts;
pub mod table;
pub mod timeline_view;
pub mod update;
pub mod view;
pub mod worker;

use std::path::Path;

use anyhow::Result;
use osu_scans_app::{detect, setup};

slint::include_modules!();

pub use osu_scans_app::launcher::APP_ID;

pub fn show_path(path: &Path) -> String {
    path.display().to_string()
}

#[derive(Debug, PartialEq, Eq)]
pub enum Chosen {
    Stable(String),
    Lazer(String),
}

pub fn choose_folder(dir: &Path) -> Result<Chosen> {
    if detect::lazer_dir_of(dir).is_some()
        && let Some(chosen) = setup::resolve_lazer_dir(Some(dir))?
    {
        return Ok(Chosen::Lazer(show_path(&chosen)));
    }
    setup::resolve_osu_dir(Some(dir)).map(|chosen| Chosen::Stable(show_path(&chosen)))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use i_slint_backend_testing::{AccessibleRole, ElementHandle};
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    use slint::{
        ComponentHandle, LogicalPosition, LogicalSize, Model, ModelRc, SharedString, VecModel,
    };

    use super::{
        BarItem, ChartMedal, FootItem, KpiItem, LogEntry, MainWindow, MapItem, ModPill, Preview,
        ScoreInfo, ScoreRow, ShareMilestoneLane, ShareMilestonePlay, SourceChip, State,
        choose_folder,
    };

    fn click_start_scan(window: &MainWindow) {
        ElementHandle::find_by_element_type_name(window, "StartScan")
            .next()
            .unwrap()
            .mock_single_click(PointerEventButton::Left);
    }

    #[test]
    fn a_tile_names_one_play_in_the_singular() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(650.0, 900.0));
        let state = window.global::<State>();
        state.set_has_results(true);
        let shown = |text: &str| {
            ElementHandle::find_by_accessible_label(&window, text)
                .next()
                .is_some()
        };
        for (count, caption, other) in [
            (1, "lost play", "lost plays"),
            (2, "lost plays", "lost play"),
            (0, "lost plays", "lost play"),
        ] {
            state.set_lost_count(count);
            state.set_tile_lost(count.to_string().into());
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(1));
            assert!(shown(caption), "{count}");
            assert!(!shown(other), "{count}");
        }
        state.set_maps_ready(true);
        for (count, caption, others) in [
            (1, "set missing", ["sets missing", "all in Songs"]),
            (2, "sets missing", ["set missing", "all in Songs"]),
            (0, "all in Songs", ["set missing", "sets missing"]),
        ] {
            state.set_maps_count(count);
            state.set_tile_maps(count.to_string().into());
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(1));
            assert!(shown(caption), "{count}");
            assert!(others.iter().all(|other| !shown(other)), "{count}");
        }
        state.set_restore_saved(true);
        state.set_maps_count(17);
        state.set_tile_maps("17".into());
        settle();
        assert!(shown("saved history"));
        assert!(!shown("17"));
        state.set_restored(true);
        settle();
        assert!(shown("17"));
        assert!(shown("sets missing"));
    }

    #[test]
    fn clicks_do_not_reach_the_controls_under_the_results_overlay() {
        i_slint_backend_testing::init_integration_test_with_mock_time();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(650.0, 800.0));
        let started = Rc::new(Cell::new(0));
        let counter = started.clone();
        window
            .global::<State>()
            .on_start_scan(move || counter.set(counter.get() + 1));

        window.window().dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(1.0, 1.0),
        });
        click_start_scan(&window);
        assert_eq!(started.get(), 1);

        window.global::<State>().set_show_results(true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        click_start_scan(&window);
        assert_eq!(started.get(), 1);
    }

    #[test]
    fn the_log_opens_from_the_icon_by_the_status() {
        let (window, _calls) = keyboard_window();
        window
            .global::<State>()
            .set_log(ModelRc::new(VecModel::from(vec![LogEntry {
                time: "21:40".into(),
                text: "14982 replays read in 2.7 s".into(),
            }])));
        settle();
        let log_box = || {
            ElementHandle::find_by_element_type_name(&window, "LogBox")
                .next()
                .is_some()
        };
        assert!(!log_box());
        activate(&window, "Log");
        assert!(log_box());
        activate(&window, "Close");
        assert!(!log_box());
    }

    #[test]
    fn the_tiles_open_milestones_and_lost_scores_without_a_mouse() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        let record = |name: &'static str| {
            let calls = calls.clone();
            move || calls.borrow_mut().push(name)
        };
        state.on_see_history(record("see-history"));
        state.on_see_full_results(record("see-full-results"));
        settle();
        activate(&window, "Milestones");
        activate(&window, "Lost scores");
        assert!(calls.borrow().is_empty());

        state.set_has_results(true);
        settle();
        activate(&window, "Milestones");
        activate(&window, "Lost scores");
        activate(&window, "Unranked PP");
        activate(&window, "Restore maps");
        assert_eq!(
            *calls.borrow(),
            ["see-history", "see-full-results", "see-full-results"],
            "an earlier scan opens Unranked PP to scan again"
        );

        window.window().set_size(LogicalSize::new(1400.0, 800.0));
        settle();
        activate(&window, "Milestones");
        assert_eq!(state.get_feature(), 2);
        activate(&window, "Lost scores");
        assert_eq!(state.get_feature(), 1);
        assert_eq!(
            calls.borrow().len(),
            3,
            "the wide window switches the panel in place"
        );
    }

    #[test]
    fn the_newest_scan_is_listed_above_older_scans() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(650.0, 800.0));
        let labels = [
            "15 Nov 2026 · 10:00",
            "14 Nov 2026 · 09:00",
            "13 Nov 2026 · 08:00",
        ];
        let state = window.global::<State>();
        state.set_scans(ModelRc::new(VecModel::from(
            labels.map(SharedString::from).to_vec(),
        )));
        let selected = Rc::new(Cell::new(-1));
        let chosen = selected.clone();
        state.on_select_scan(move |index| chosen.set(index));
        state.set_has_results(true);
        state.set_show_results(true);
        state.set_scans_open(true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));

        let find = |label: &str| {
            let found: Vec<_> = ElementHandle::find_by_accessible_label(&window, label).collect();
            assert_eq!(found.len(), 1, "{label}");
            found.into_iter().next().unwrap()
        };
        let y = |label: &str| find(label).absolute_position().y;
        assert!(y(labels[0]) < y("Older scans"));
        assert!(y("Older scans") < y(labels[1]));
        assert!(y(labels[1]) < y(labels[2]));

        find(labels[2]).mock_single_click(PointerEventButton::Left);
        assert_eq!(selected.get(), 2);
    }

    #[test]
    fn the_crosses_stay_left_of_the_scan_lists_scrollbar() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(650.0, 800.0));
        let labels: Vec<SharedString> = (0..14)
            .map(|n| SharedString::from(format!("{} Nov 2026 · 09:00", 14 - n)))
            .collect();
        let state = window.global::<State>();
        state.set_scans(ModelRc::new(VecModel::from(labels)));
        state.set_has_results(true);
        state.set_show_results(true);
        state.set_scans_open(true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));

        let bars: Vec<_> = ElementHandle::find_by_element_type_name(&window, "ScrollBar")
            .map(|bar| bar.absolute_position().x)
            .collect();
        assert!(!bars.is_empty(), "no scrollbar found");
        let popup_bar = bars.iter().copied().fold(f32::MIN, f32::max);
        let crosses: Vec<_> =
            ElementHandle::find_by_accessible_label(&window, "Delete this scan").collect();
        assert!(!crosses.is_empty());
        for cross in crosses {
            let right = cross.absolute_position().x + cross.size().width;
            assert!(
                right <= popup_bar,
                "cross right {right}, scrollbar {popup_bar}"
            );
        }
    }

    #[test]
    fn only_older_scans_have_a_delete_button() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(650.0, 800.0));
        let labels = [
            "15 November 2026 · 10:00",
            "14 November 2026 · 09:00",
            "13 November 2026 · 08:00",
        ];
        let state = window.global::<State>();
        state.set_scans(ModelRc::new(VecModel::from(
            labels.map(SharedString::from).to_vec(),
        )));
        let deleted = Rc::new(Cell::new(-1));
        let older = Rc::new(Cell::new(0));
        let (one, many) = (deleted.clone(), older.clone());
        state.on_delete_scan(move |index| one.set(index));
        state.on_delete_older_scans(move || many.set(many.get() + 1));
        state.set_has_results(true);
        state.set_show_results(true);
        state.set_scans_open(true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));

        let buttons: Vec<_> =
            ElementHandle::find_by_accessible_label(&window, "Delete this scan").collect();
        assert_eq!(buttons.len(), 2);
        buttons[1].mock_single_click(PointerEventButton::Left);
        assert_eq!(deleted.get(), 2);
        buttons[0].mock_single_click(PointerEventButton::Left);
        assert_eq!(deleted.get(), 1);

        ElementHandle::find_by_accessible_label(&window, "Delete older scans")
            .next()
            .unwrap()
            .mock_single_click(PointerEventButton::Left);
        assert_eq!(older.get(), 1);
    }

    #[test]
    fn delete_older_scans_is_set_apart_below_the_list() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(650.0, 800.0));
        let labels = [
            "15 November 2026 · 10:00",
            "14 November 2026 · 09:00",
            "13 November 2026 · 08:00",
        ];
        let state = window.global::<State>();
        state.set_scans(ModelRc::new(VecModel::from(
            labels.map(SharedString::from).to_vec(),
        )));
        state.set_has_results(true);
        state.set_show_results(true);
        state.set_scans_open(true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));

        let y = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap()
                .absolute_position()
                .y
        };
        let gap = y("Delete older scans") - y(labels[2]);
        assert!(gap >= 33.0, "gap {gap}");
    }

    #[test]
    fn a_menu_with_one_scan_keeps_the_folder_row_right_below_it() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(650.0, 800.0));
        let label = "15 November 2026 · 10:00";
        let state = window.global::<State>();
        state.set_scans(ModelRc::new(VecModel::from(vec![SharedString::from(
            label,
        )])));
        state.set_has_results(true);
        state.set_show_results(true);
        state.set_scans_open(true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));

        let middle = |label: &str| {
            let element = ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap();
            element.absolute_position().y + element.size().height / 2.0
        };
        let gap = middle("Open the scan folder") - middle(label);
        assert!((gap - 41.0).abs() < 1.0, "gap {gap}");
    }

    #[test]
    fn start_scan_sees_the_text_still_being_typed_in_the_plays_box() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(1400.0, 800.0));
        let seen = Rc::new(std::cell::RefCell::new(String::from("unset")));
        let record = seen.clone();
        let weak = window.as_weak();
        let state = window.global::<State>();
        state.set_connected(true);
        state.set_has_results(true);
        show_pictures(&state, true);
        state.on_start_scan(move || {
            let window = weak.upgrade().unwrap();
            *record.borrow_mut() = window.global::<State>().get_scores_pending().to_string();
        });
        settle();

        ElementHandle::find_by_element_type_name(&window, "ScoresBox")
            .next()
            .unwrap()
            .mock_single_click(PointerEventButton::Left);
        for event in [
            WindowEvent::KeyPressed { text: "3".into() },
            WindowEvent::KeyReleased { text: "3".into() },
        ] {
            window.window().dispatch_event(event);
        }
        click_start_scan(&window);
        assert_eq!(*seen.borrow(), "3");
    }

    fn images_window(width: f32, labels: &[&str]) -> MainWindow {
        i_slint_backend_testing::init_no_event_loop();
        make_images_window(width, labels)
    }

    fn make_images_window(width: f32, labels: &[&str]) -> MainWindow {
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(width, 800.0));
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_show_results(true);
        state.set_has_images(!labels.is_empty());
        let previews: Vec<Preview> = labels
            .iter()
            .map(|label| Preview {
                label: (*label).into(),
                section: "".into(),
                group: "".into(),
                hidden: false,
                image: slint::Image::default(),
                width: 0.0,
                height: 0.0,
                ready: false,
            })
            .collect();
        state.set_previews(ModelRc::new(VecModel::from(previews)));
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        window
    }

    fn show_pictures(state: &State<'_>, on: bool) {
        state.set_show_results(!on);
        state.set_feature(if on { 4 } else { 1 });
    }

    fn count(window: &MainWindow, type_name: &str) -> usize {
        ElementHandle::find_by_element_type_name(window, type_name).count()
    }

    #[test]
    fn the_table_has_the_tabs_of_its_section_and_the_pictures_panel_none() {
        let window = images_window(650.0, &["Lost Scores"]);
        let state = window.global::<State>();
        state.set_has_top(true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        let views = |window: &MainWindow, labels: [&str; 2]| {
            let mut views: Vec<_> = labels
                .iter()
                .filter_map(|label| ElementHandle::find_by_accessible_label(window, label).next())
                .map(|view| view.absolute_position().x)
                .collect();
            views.sort_by(f32::total_cmp);
            views
        };
        let shown = views(
            &window,
            ["Lost scores: Lost plays", "Lost scores: Potential Top"],
        );
        assert_eq!(shown.len(), 2);
        assert!(shown[0] < shown[1]);
        state.set_tab(3);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        let unranked = views(
            &window,
            ["Unranked PP: Potential Top", "Unranked PP: All plays"],
        );
        assert_eq!(unranked.len(), 2);
        assert!(unranked[0] < unranked[1]);
        assert!(
            ElementHandle::find_by_accessible_label(&window, "Lost scores: Lost plays")
                .next()
                .is_none()
        );
        show_pictures(&state, true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        assert!(
            views(
                &window,
                ["Unranked PP: Potential Top", "Unranked PP: All plays"]
            )
            .is_empty()
        );
        state.set_unranked_labels(ModelRc::new(VecModel::from(vec![
            "All plays \u{b7} 730".into(),
            "Potential Top \u{b7} 200".into(),
        ])));
        show_pictures(&state, false);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        let counted = [
            "Unranked PP: All plays \u{b7} 730",
            "Unranked PP: Potential Top \u{b7} 200",
        ];
        assert_eq!(views(&window, counted).len(), 2);
        let left = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap()
                .absolute_position()
                .x
        };
        assert!(left(counted[0]) < left(counted[1]));
        let calls = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = calls.clone();
        state.on_set_tab(move |tab| seen.borrow_mut().push(tab));
        for label in counted {
            click_label(&window, label);
        }
        assert_eq!(*calls.borrow(), [3, 2]);
        for (tab, label) in [(3, counted[0]), (2, counted[1])] {
            state.set_tab(tab);
            settle();
            let current = ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap()
                .accessible_checked();
            assert_eq!(current, Some(true), "{label}");
        }
    }

    #[test]
    fn the_tab_buttons_ask_for_the_tables() {
        let window = images_window(650.0, &["Lost Scores"]);
        let calls = Rc::new(std::cell::RefCell::new(Vec::new()));
        let tables = calls.clone();
        let state = window.global::<State>();
        state.on_set_tab(move |index| tables.borrow_mut().push(index));
        state.set_has_top(true);
        settle();
        for label in ["Lost scores: Lost plays", "Lost scores: Potential Top"] {
            click_label(&window, label);
        }
        state.set_tab(2);
        settle();
        for label in ["Unranked PP: Potential Top", "Unranked PP: All plays"] {
            click_label(&window, label);
        }
        assert_eq!(*calls.borrow(), [0, 1, 2, 3]);
    }

    fn arrows(window: &MainWindow) -> usize {
        ["Previous picture", "Next picture"]
            .iter()
            .map(|label| ElementHandle::find_by_accessible_label(window, label).count())
            .sum()
    }

    #[test]
    fn the_arrows_show_only_in_images_mode_with_pictures() {
        let window = images_window(650.0, &["Badge", "Lost Scores"]);
        let state = window.global::<State>();
        assert_eq!(arrows(&window), 0);
        show_pictures(&state, true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        assert_eq!(arrows(&window), 2);
        state.set_has_images(false);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        assert_eq!(arrows(&window), 0);
    }

    #[test]
    fn the_arrows_sit_in_the_header_off_the_pictures_and_follow_their_enabled_state() {
        let window = images_window(650.0, &["Badge", "Lost Scores"]);
        let state = window.global::<State>();
        show_pictures(&state, true);
        state.set_next_picture_ok(true);
        let steps = Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = steps.clone();
        state.on_step_picture(move |direction| log.borrow_mut().push(direction));
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        let find = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap()
        };
        let (previous, next) = (find("Previous picture"), find("Next picture"));
        assert!(previous.absolute_position().x < next.absolute_position().x);
        assert!(next.absolute_position().y + next.size().height < 80.0);
        previous.mock_single_click(PointerEventButton::Left);
        next.mock_single_click(PointerEventButton::Left);
        assert_eq!(*steps.borrow(), [1]);
    }

    #[test]
    fn the_pictures_say_they_are_being_prepared_until_the_previews_come() {
        let window = images_window(1440.0, &["Badge"]);
        let state = window.global::<State>();
        show_pictures(&state, true);
        state.set_previews(ModelRc::new(VecModel::from(Vec::<Preview>::new())));
        settle();
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Preparing the pictures\u{2026}")
                .count(),
            1
        );
        assert_eq!(arrows(&window), 0);
    }

    #[test]
    fn the_pictures_panel_has_no_search_header_tabs_or_foot_in_one_column() {
        i_slint_backend_testing::init_no_event_loop();
        search_and_header_follow_the_tab(650.0);
    }

    #[test]
    fn the_pictures_panel_has_no_search_header_tabs_or_foot_in_two_columns() {
        i_slint_backend_testing::init_no_event_loop();
        search_and_header_follow_the_tab(1600.0);
    }

    fn views(window: &MainWindow) -> usize {
        ["Lost scores: Lost plays", "Lost scores: Potential Top"]
            .iter()
            .map(|label| ElementHandle::find_by_accessible_label(window, label).count())
            .sum()
    }

    fn search_and_header_follow_the_tab(width: f32) {
        {
            let window = make_images_window(width, &["Lost Scores"]);
            let state = window.global::<State>();
            state.set_lost_ranked(9);
            state.set_foot(ModelRc::new(VecModel::from(vec![FootItem {
                label: "Lost plays".into(),
                value: "9".into(),
                tail: "".into(),
                tone: 0,
            }])));
            state.set_search_open(true);
            state.set_has_top(true);
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
            assert_eq!(count(&window, "FootPair"), 1, "{width} tables");
            assert_eq!(count(&window, "SearchToggle"), 1, "{width} tables");
            assert_eq!(views(&window), 2, "{width} tables");
            assert_eq!(count(&window, "SearchField"), 1, "{width} tables");
            assert!(count(&window, "HeaderCell") > 0, "{width} tables");
            show_pictures(&state, true);
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
            assert_eq!(count(&window, "SearchField"), 0, "{width} images");
            assert_eq!(count(&window, "SearchToggle"), 0, "{width} images");
            assert_eq!(count(&window, "HeaderCell"), 0, "{width} images");
            assert_eq!(count(&window, "FootPair"), 0, "{width} images");
            assert_eq!(views(&window), 0, "{width} images");
        }
    }

    #[test]
    fn one_share_button_sits_in_the_pictures_header_and_none_on_the_pictures() {
        let window = images_window(650.0, &["Badge", "Lost Scores", "Potential Top"]);
        let state = window.global::<State>();
        show_pictures(&state, true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(400));
        let labelled =
            |label: &str| ElementHandle::find_by_accessible_label(&window, label).count();
        assert_eq!(labelled("Copy link"), 1);
        assert_eq!(labelled("Open"), 0);
        let share = ElementHandle::find_by_accessible_label(&window, "Copy link")
            .next()
            .unwrap();
        let selector = ElementHandle::find_by_element_type_name(&window, "ScanSelector")
            .next()
            .unwrap();
        let middle =
            |element: &ElementHandle| element.absolute_position().y + element.size().height / 2.0;
        assert!((middle(&share) - middle(&selector)).abs() < 2.0);
        assert!(share.absolute_position().x > selector.absolute_position().x);
        show_pictures(&state, false);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(400));
        assert_eq!(labelled("Copy link"), 0);
    }

    #[test]
    fn the_share_button_uploads_all_pictures_at_once() {
        let window = images_window(650.0, &["Badge", "Lost Scores", "Potential Top"]);
        let state = window.global::<State>();
        show_pictures(&state, true);
        let uploads = Rc::new(Cell::new(0));
        let seen = uploads.clone();
        state.on_upload_all(move || seen.set(seen.get() + 1));
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(400));
        ElementHandle::find_by_accessible_label(&window, "Copy link")
            .next()
            .unwrap()
            .mock_single_click(PointerEventButton::Left);
        assert_eq!(uploads.get(), 1);
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Potential Top").count(),
            0
        );
    }

    #[test]
    fn the_share_button_shows_the_upload_and_ignores_clicks_while_busy() {
        let window = images_window(650.0, &["Badge", "Lost Scores"]);
        let state = window.global::<State>();
        show_pictures(&state, true);
        let uploads = Rc::new(Cell::new(0));
        let seen = uploads.clone();
        state.on_upload_all(move || seen.set(seen.get() + 1));
        state.set_pictures_busy(true);
        state.set_pictures_label("Uploading 2 of 3".into());
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(400));
        let button = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap()
        };
        button("Uploading 2 of 3").mock_single_click(PointerEventButton::Left);
        assert_eq!(uploads.get(), 0);
        state.set_pictures_busy(false);
        state.set_pictures_label("Copy link".into());
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
        button("Copy link").mock_single_click(PointerEventButton::Left);
        assert_eq!(uploads.get(), 1);
    }

    fn picture(window: &MainWindow, label: &str) -> ElementHandle {
        ElementHandle::find_by_accessible_label(window, &format!("{label} picture"))
            .next()
            .unwrap()
    }

    #[test]
    fn a_click_on_a_picture_opens_it() {
        let window = images_window(650.0, &["Badge", "Lost Scores"]);
        let state = window.global::<State>();
        show_pictures(&state, true);
        let opened = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = opened.clone();
        state.on_open_image(move |index| seen.borrow_mut().push(index));
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        picture(&window, "Lost Scores").mock_single_click(PointerEventButton::Left);
        assert_eq!(*opened.borrow(), [1]);
    }

    #[test]
    fn a_right_click_on_a_picture_offers_copy_and_open() {
        let window = images_window(650.0, &["Badge", "Lost Scores"]);
        let state = window.global::<State>();
        show_pictures(&state, true);
        let calls = Rc::new(std::cell::RefCell::new(Vec::new()));
        let (copy, open) = (calls.clone(), calls.clone());
        state.on_copy_image(move |index| copy.borrow_mut().push(("copy", index)));
        state.on_open_image(move |index| open.borrow_mut().push(("open", index)));
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        let labelled =
            |label: &str| ElementHandle::find_by_accessible_label(&window, label).count();
        assert_eq!(labelled("Copy image"), 0);

        picture(&window, "Badge").mock_single_click(PointerEventButton::Right);
        assert_eq!(labelled("Copy image"), 1);
        assert_eq!(labelled("Open"), 1);
        ElementHandle::find_by_accessible_label(&window, "Copy image")
            .next()
            .unwrap()
            .mock_single_click(PointerEventButton::Left);
        assert_eq!(labelled("Copy image"), 0);

        picture(&window, "Lost Scores").mock_single_click(PointerEventButton::Right);
        ElementHandle::find_by_accessible_label(&window, "Open")
            .next()
            .unwrap()
            .mock_single_click(PointerEventButton::Left);
        assert_eq!(*calls.borrow(), [("copy", 0), ("open", 1)]);
    }

    #[test]
    fn escape_closes_the_picture_menu_before_anything_else() {
        let window = images_window(650.0, &["Badge"]);
        let state = window.global::<State>();
        show_pictures(&state, true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        picture(&window, "Badge").mock_single_click(PointerEventButton::Right);
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Copy image").count(),
            1
        );
        press(&window, Key::Escape);
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Copy image").count(),
            0
        );
        assert_eq!(state.get_feature(), 4);
    }

    #[test]
    fn images_mode_has_no_open_folder_button_and_no_picture_titles() {
        let window = images_window(650.0, &["Lost Scores", "Badge"]);
        show_pictures(&window.global::<State>(), true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        let labelled =
            |label: &str| ElementHandle::find_by_accessible_label(&window, label).count();
        assert_eq!(labelled("Open folder"), 0);
        assert_eq!(labelled("Open the scan's folder"), 0);
        assert_eq!(labelled("Lost Scores"), 0);
        assert_eq!(labelled("Badge"), 0);
        assert_eq!(labelled("Open"), 0);
        assert_eq!(labelled("Copy link"), 1);
    }

    #[test]
    fn a_scan_without_images_says_so_and_offers_to_draw_them() {
        let window = images_window(650.0, &[]);
        show_pictures(&window.global::<State>(), true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "No pictures for this scan").count(),
            1
        );
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Draw pictures").count(),
            1
        );
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Open").count(),
            0
        );
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Copy link").count(),
            0
        );
    }

    #[test]
    fn the_pictures_button_of_the_card_waits_for_results_and_opens_the_pictures() {
        i_slint_backend_testing::init_no_event_loop();
        for (width, two_columns) in [(1400.0, true), (650.0, false)] {
            let window = MainWindow::new().unwrap();
            window.show().unwrap();
            window.window().set_size(LogicalSize::new(width, 800.0));
            let state = window.global::<State>();
            state.set_connected(true);
            let asked = Rc::new(Cell::new(0));
            let seen = asked.clone();
            state.on_see_pictures(move || seen.set(seen.get() + 1));
            settle();
            let button = || {
                ElementHandle::find_by_accessible_label(&window, "Pictures")
                    .next()
                    .unwrap()
            };
            button().invoke_accessible_default_action();
            assert_eq!((state.get_feature(), asked.get()), (1, 0), "{width}");
            state.set_has_results(true);
            settle();
            button().invoke_accessible_default_action();
            if two_columns {
                assert_eq!((state.get_feature(), asked.get()), (4, 0), "{width}");
            } else {
                assert_eq!((state.get_feature(), asked.get()), (1, 1), "{width}");
            }
        }
    }

    #[test]
    fn the_pictures_panel_has_no_title_and_its_plays_box_waits_in_the_bar_before_pictures() {
        let window = images_window(1800.0, &[]);
        let state = window.global::<State>();
        show_pictures(&state, true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        assert!(!state.get_connected());
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Pictures").count(),
            0,
            "no title in the panel and no card button before login"
        );
        let middle =
            |element: ElementHandle| element.absolute_position().y + element.size().height / 2.0;
        let plays = ElementHandle::find_by_element_type_name(&window, "ScoresBox")
            .next()
            .unwrap();
        let back = ElementHandle::find_by_element_type_name(&window, "ScanSelector")
            .next()
            .unwrap();
        assert!((middle(plays) - middle(back)).abs() < 1.0);
    }

    #[test]
    fn a_group_carries_its_settings_above_its_pictures_and_folds_from_its_heading() {
        let window = images_window(1400.0, &[]);
        let state = window.global::<State>();
        let make = |label: &str, section: &str, group: &str, hidden: bool| Preview {
            label: label.into(),
            section: section.into(),
            group: group.into(),
            hidden,
            image: slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(
                400, 60,
            )),
            width: 400.0,
            height: 60.0,
            ready: true,
        };
        let shown = |hidden: bool| {
            ModelRc::new(VecModel::from(vec![
                make("Badge", "Summary", "Summary", false),
                make("Plays", "Milestones", "Milestones", false),
                make("Lost Scores", "Lost scores", "Lost scores", hidden),
                make("Potential Top", "", "Lost scores", hidden),
            ]))
        };
        state.set_has_images(true);
        state.set_has_loved_stars(true);
        state.set_previews(shown(false));
        let folded: Rc<std::cell::RefCell<Vec<String>>> = Rc::default();
        let seen = folded.clone();
        state.on_toggle_group(move |group| seen.borrow_mut().push(group.to_string()));
        show_pictures(&state, true);
        settle();
        let top = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap_or_else(|| panic!("no {label}"))
                .absolute_position()
                .y
        };
        let loved = top("With Loved");
        assert!(top("Pictures: Milestones") <= loved && loved < top("Plays picture"));
        let plays = ElementHandle::find_by_element_type_name(&window, "ScoresBox")
            .next()
            .unwrap()
            .absolute_position()
            .y;
        assert!(top("Pictures: Lost scores") <= plays && plays < top("Lost Scores picture"));
        assert!(
            plays > top("Plays picture"),
            "the plays box is no longer in the bar"
        );
        ElementHandle::find_by_accessible_label(&window, "Fold Lost scores")
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        assert_eq!(*folded.borrow(), ["Lost scores"]);
        state.set_previews(shown(true));
        settle();
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Lost Scores picture").count(),
            0
        );
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Potential Top picture").count(),
            0
        );
        assert!(
            ElementHandle::find_by_accessible_label(&window, "Unfold Lost scores")
                .next()
                .is_some()
        );
        assert_eq!(
            ElementHandle::find_by_element_type_name(&window, "ScoresBox").count(),
            1,
            "the settings of a folded group stay in reach"
        );
    }

    #[test]
    fn the_unranked_group_carries_the_ticks_of_its_top_and_the_plays_box() {
        let window = images_window(1400.0, &[]);
        let state = window.global::<State>();
        let make = |label: &str, section: &str, group: &str| Preview {
            label: label.into(),
            section: section.into(),
            group: group.into(),
            hidden: false,
            image: slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(
                400, 60,
            )),
            width: 400.0,
            height: 60.0,
            ready: true,
        };
        state.set_has_images(true);
        state.set_has_unranked_stars(true);
        state.set_previews(ModelRc::new(VecModel::from(vec![
            make("Plays", "Milestones", "Milestones"),
            make("Unranked Top", "Unranked PP", "Unranked PP"),
        ])));
        let chip = |index: i32, label: &str, on: bool, apart: bool| SourceChip {
            index,
            label: label.into(),
            on,
            apart,
            ..SourceChip::default()
        };
        state.set_top_chips(ModelRc::new(VecModel::from(vec![
            chip(2, "Loved \u{b7} 10", true, false),
            chip(4, "Practice", false, false),
            chip(1, "Lost", false, true),
        ])));
        let picked: Rc<std::cell::RefCell<Vec<i32>>> = Rc::default();
        let seen = picked.clone();
        state.on_toggle_top_source(move |index| seen.borrow_mut().push(index));
        show_pictures(&state, true);
        settle();
        let top = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap_or_else(|| panic!("no {label}"))
                .absolute_position()
                .y
        };
        assert!(top("Pictures: Milestones") <= top("With Unranked"));
        let heading = top("Pictures: Unranked PP");
        let picture = top("Unranked Top picture");
        for label in ["Loved \u{b7} 10", "Practice", "Lost"] {
            let tick = top(label);
            assert!(heading <= tick && tick < picture, "{label}");
        }
        let plays = ElementHandle::find_by_element_type_name(&window, "ScoresBox")
            .next()
            .unwrap()
            .absolute_position()
            .y;
        assert!(heading <= plays && plays < picture);
        ElementHandle::find_by_accessible_label(&window, "Practice")
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        assert_eq!(*picked.borrow(), [4]);
    }

    #[test]
    fn the_first_picture_of_a_section_carries_its_heading() {
        let window = images_window(1400.0, &[]);
        let state = window.global::<State>();
        let make = |label: &str, section: &str| Preview {
            label: label.into(),
            section: section.into(),
            group: section.into(),
            hidden: false,
            image: slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(
                400, 60,
            )),
            width: 400.0,
            height: 60.0,
            ready: true,
        };
        state.set_has_images(true);
        state.set_previews(ModelRc::new(VecModel::from(vec![
            make("Badge", "First section"),
            make("Lost Scores", ""),
            make("Milestones", "Second section"),
        ])));
        show_pictures(&state, true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
        let top = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap()
                .absolute_position()
                .y
        };
        let first = top("Pictures: First section");
        let second = top("Pictures: Second section");
        assert!(first < top("Badge picture"));
        assert!(top("Lost Scores picture") < second);
        assert!(second < top("Milestones picture"));
        assert_eq!(
            ElementHandle::find_by_element_type_name(&window, "PicturesPanel").count(),
            1
        );
    }

    #[test]
    fn every_picture_is_centred() {
        let window = images_window(650.0, &[]);
        let state = window.global::<State>();
        let make = |label: &str, width: f32| Preview {
            label: label.into(),
            section: "".into(),
            group: "".into(),
            hidden: false,
            image: slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(
                width as u32,
                60,
            )),
            width,
            height: 60.0,
            ready: true,
        };
        state.set_has_images(true);
        state.set_previews(ModelRc::new(VecModel::from(vec![
            make("Badge", 300.0),
            make("Lost Scores", 500.0),
        ])));
        show_pictures(&state, true);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));

        let image = |width: f32| {
            ElementHandle::find_by_element_type_name(&window, "Image")
                .find(|element| element.size().width == width && element.size().height == 60.0)
                .unwrap()
        };
        let card = ElementHandle::find_by_element_type_name(&window, "PreviewCard")
            .next()
            .unwrap();
        let badge = image(300.0);
        let wide = image(500.0);
        let centre = card.absolute_position().x + card.size().width / 2.0;
        assert!((badge.absolute_position().x + 150.0 - centre).abs() < 1.0);
        assert!((wide.absolute_position().x + 250.0 - centre).abs() < 1.0);
    }

    #[test]
    fn the_header_has_no_share_button_in_one_column() {
        i_slint_backend_testing::init_no_event_loop();
        no_share_button(650.0);
    }

    #[test]
    fn the_header_has_no_share_button_in_two_columns() {
        i_slint_backend_testing::init_no_event_loop();
        no_share_button(1600.0);
    }

    fn no_share_button(width: f32) {
        {
            let window = make_images_window(width, &["Lost Scores"]);
            let share = "Share the images of this scan";
            assert_eq!(
                ElementHandle::find_by_accessible_label(&window, share).count(),
                0
            );
            assert_eq!(count(&window, "ShareButton"), 0);
        }
    }

    fn press(window: &MainWindow, key: Key) {
        let text = SharedString::from(key);
        window
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text });
    }

    type Calls = Rc<std::cell::RefCell<Vec<&'static str>>>;

    fn keyboard_window() -> (MainWindow, Calls) {
        i_slint_backend_testing::init_no_event_loop();
        make_keyboard_window()
    }

    fn make_keyboard_window() -> (MainWindow, Calls) {
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(650.0, 800.0));
        let calls: Calls = Rc::default();
        let state = window.global::<State>();
        let record = |name: &'static str| {
            let calls = calls.clone();
            move || calls.borrow_mut().push(name)
        };
        state.on_cancel_logout(record("cancel-logout"));
        state.on_confirm_logout(record("confirm-logout"));
        state.on_cancel_keys(record("cancel-keys"));
        state.on_save_keys(record("save-keys"));
        state.on_cancel_delete(record("cancel-delete"));
        state.on_confirm_delete(record("confirm-delete"));
        state.on_clear_cache(record("clear-cache"));
        state.on_close_about(record("close-about"));
        state.on_back(record("back"));
        let searches = calls.clone();
        state.on_search_changed(move |text| {
            searches.borrow_mut().push(if text.is_empty() {
                "search-cleared"
            } else {
                "search-edited"
            })
        });
        (window, calls)
    }

    fn settle() {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
    }

    #[test]
    fn a_dangerous_answer_is_a_plain_button_not_the_big_purple_one() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        let primary = || ElementHandle::find_by_element_type_name(&window, "PrimaryButton").count();
        settle();
        let before = primary();
        for open in [State::set_confirm_open, State::set_delete_confirm_open] {
            open(&state, true);
            settle();
            assert_eq!(primary(), before);
            open(&state, false);
        }
    }

    #[test]
    fn every_tile_is_open_once_all_the_features_are_here() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_has_results(true);
        settle();
        let found = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap_or_else(|| panic!("no {label}"))
        };
        let order: Vec<f32> = ["Milestones", "Unranked PP", "Lost scores", "Restore maps"]
            .iter()
            .map(|label| found(label).absolute_position().x)
            .collect();
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "{order:?}");
        for gone in ["soon", "Restore maps comes in 7.27.2"] {
            assert_eq!(
                ElementHandle::find_by_accessible_label(&window, gone).count(),
                0,
                "{gone}"
            );
        }
    }

    #[test]
    fn empty_panels_say_what_is_missing_and_offer_a_scan() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        let scans = Rc::new(Cell::new(0));
        let started = scans.clone();
        state.on_start_scan(move || started.set(started.get() + 1));
        state.set_empty_title("No lost plays".into());
        let shown = |text: &str| ElementHandle::find_by_accessible_label(&window, text).count();
        for (feature, lost_scores) in [(2, false), (0, true), (4, false)] {
            state.set_has_results(false);
            state.set_feature(feature);
            state.set_show_results(lost_scores);
            settle();
            assert_eq!(shown("No scan yet"), 1, "{feature}");
            assert_eq!(shown("No lost plays"), 0, "{feature}");
            activate(&window, "Scan now");
        }
        state.set_show_results(false);
        assert_eq!(scans.get(), 3);
        state.set_has_results(true);
        state.set_feature(2);
        settle();
        assert_eq!(shown("No milestones in this scan"), 1);
        activate(&window, "Scan again");
        assert_eq!(scans.get(), 4);
        state.set_busy(true);
        settle();
        let again: Vec<_> =
            ElementHandle::find_by_accessible_label(&window, "Scan again").collect();
        again[0].invoke_accessible_default_action();
        assert_eq!(scans.get(), 4, "no second scan while one runs");
    }

    #[test]
    fn escape_closes_one_layer_at_a_time_from_the_top() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_show_results(true);
        state.set_confirm_open(true);
        settle();

        press(&window, Key::Escape);
        assert_eq!(*calls.borrow(), ["cancel-logout"]);
        state.set_confirm_open(false);
        settle();

        press(&window, Key::Escape);
        assert_eq!(*calls.borrow(), ["cancel-logout", "back"]);
    }

    #[test]
    fn escape_closes_the_scan_list_before_the_overlay_goes_back() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_show_results(true);
        state.set_scans_open(true);
        settle();
        press(&window, Key::Escape);
        assert!(!state.get_scans_open());
        assert!(calls.borrow().is_empty());
        press(&window, Key::Escape);
        assert_eq!(*calls.borrow(), ["back"]);
    }

    #[test]
    fn the_unranked_tile_opens_all_plays_and_the_sources_switch_without_a_mouse() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        let shown = calls.clone();
        state.on_see_full_results(move || shown.borrow_mut().push("see-full-results"));
        let tabs = calls.clone();
        state.on_set_tab(move |index| {
            tabs.borrow_mut()
                .push(if index == 3 { "all-plays" } else { "other-tab" })
        });
        let toggled = calls.clone();
        state.on_toggle_source(move |index| {
            toggled
                .borrow_mut()
                .push(["ranked", "lost", "loved", "unranked", "practice"][index as usize])
        });
        state.set_has_results(true);
        settle();
        activate(&window, "Unranked PP");
        assert_eq!(
            *calls.borrow(),
            ["see-full-results", "all-plays"],
            "an earlier scan opens it to scan again"
        );
        calls.borrow_mut().clear();
        state.set_extras_counted(true);
        settle();
        activate(&window, "Unranked PP");
        assert!(calls.borrow().is_empty(), "none played");
        state.set_has_extras(true);
        settle();
        activate(&window, "Unranked PP");
        assert_eq!(*calls.borrow(), ["see-full-results", "all-plays"]);
        state.set_show_results(true);
        state.set_tab(2);
        state.set_chips(chips(&[(2, "Loved", true), (4, "Practice", false)]));
        settle();
        activate_as(&window, "Practice", AccessibleRole::Checkbox);
        activate_as(&window, "Loved", AccessibleRole::Checkbox);
        assert_eq!(calls.borrow()[2..], ["practice", "loved"]);
    }

    fn chips(list: &[(i32, &str, bool)]) -> slint::ModelRc<SourceChip> {
        slint::ModelRc::new(slint::VecModel::from(
            list.iter()
                .map(|(index, label, on)| SourceChip {
                    index: *index,
                    label: (*label).into(),
                    on: *on,
                    ..SourceChip::default()
                })
                .collect::<Vec<_>>(),
        ))
    }

    #[test]
    fn restore_keeps_a_separate_scan_action_and_two_estimates_at_every_width() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_logged_in(true);
        state.set_connected(true);
        state.set_restore_scores_time("~2 h 13 min".into());
        state.set_restore_maps_time("~1 min 20 s".into());
        state.set_feature(3);
        let answers = calls.clone();
        state.on_start_scan(move || answers.borrow_mut().push("local"));
        let answers = calls.clone();
        state.on_restore(move |local| {
            answers
                .borrow_mut()
                .push(if local { "offline" } else { "search" })
        });
        for width in [650.0, 1300.0, 1510.0, 2100.0] {
            window.window().set_size(LogicalSize::new(width, 824.0));
            settle();
            assert_eq!(in_panel(&window, "Start restore"), 1);
            assert_eq!(in_panel(&window, "Start scan"), 0);
            assert_eq!(in_panel(&window, "~2 h 13 min"), 1);
            assert_eq!(in_panel(&window, "~1 min 20 s"), 1);
            let top = top_of(&window, "Start restore");
            assert_eq!(top_of(&window, "Scores & maps"), top);
            assert_eq!(top_of(&window, "Maps only"), top);
        }
        assert_eq!(in_panel(&window, "Back"), 0);
        let scan = top_of(&window, "Start scan");
        activate_as(&window, "Maps only", AccessibleRole::RadioButton);
        assert!(calls.borrow().is_empty());
        activate(&window, "Start restore");
        assert!(state.get_restore_maps_only());
        assert!(!state.get_restore_scores_open());
        activate(&window, "Start scan");
        state.set_has_results(true);
        activate_as(&window, "Milestones", AccessibleRole::Button);
        assert_eq!(state.get_feature(), 2);
        assert_eq!(top_of(&window, "Start scan"), scan);
        assert_eq!(*calls.borrow(), ["search", "local"]);
    }

    #[test]
    fn checking_again_keeps_results_until_a_search_is_requested() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_logged_in(true);
        state.set_client(1);
        state.set_restored(true);
        state.set_restore_complete(true);
        state.set_restore_saved(true);
        state.set_restore_score_count("8".into());
        state.set_restore_scores_open(true);
        state.set_maps_count(5);
        state.set_feature(3);
        let answers = calls.clone();
        state.on_restore(move |_| answers.borrow_mut().push("search"));
        settle();
        assert_eq!(in_panel(&window, "Add scores to osu!stable"), 1);
        activate(&window, "Show missing maps");
        assert!(!state.get_restore_scores_open());
        assert_eq!(in_panel(&window, "Install maps in osu!stable"), 1);
        state.set_client(2);
        settle();
        assert_eq!(in_panel(&window, "Install maps in osu!lazer"), 1);
        activate(&window, "Check again");
        activate_as(&window, "Maps only", AccessibleRole::RadioButton);
        assert!(state.get_restore_choice_maps());
        assert!(!state.get_restore_maps_only());
        activate(&window, "Back to results");
        assert!(!state.get_restore_scores_open());
        assert_eq!(in_panel(&window, "Install maps in osu!lazer"), 1);
        assert!(calls.borrow().is_empty());
        activate(&window, "Check again");
        assert!(!state.get_restore_choice_maps());
        activate(&window, "Start restore");
        assert_eq!(*calls.borrow(), ["search"]);
        assert!(state.get_restore_scores_open());
    }

    #[test]
    fn online_restore_keeps_the_same_start_action_and_opens_the_existing_milestones() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_osu_dir("/game".into());
        state.set_client(1);
        state.set_logged_in(true);
        state.set_feature(3);
        state.set_maps_count(1);
        state.set_maps_picked(1);
        state.set_maps_button("Download 1 set".into());
        state.set_maps(ModelRc::new(VecModel::from(vec![MapItem {
            set_id: 77,
            title: "Track".into(),
            ..Default::default()
        }])));
        let answers = calls.clone();
        state.on_restore(move |local| {
            answers
                .borrow_mut()
                .push(if local { "offline" } else { "check" })
        });
        let nav = calls.clone();
        state.on_choose_history(move |private| {
            nav.borrow_mut()
                .push(if private { "private" } else { "scan" })
        });
        settle();
        activate(&window, "Start restore");
        assert_eq!(*calls.borrow(), ["check"]);
        state.set_restore_scores_open(false);
        state.set_maps_ready(true);
        state.set_restored(true);
        state.set_restore_saved(true);
        state.set_restored_history_available(true);
        state.set_restored_plays(ModelRc::new(VecModel::from(vec![
            super::ScoreRow::default(),
        ])));
        settle();
        assert_eq!(in_panel(&window, "Start restoring"), 0);
        assert_eq!(in_panel(&window, "Resume restore"), 1);
        assert_eq!(in_panel(&window, "Install maps in osu!stable"), 1);
        activate(&window, "Install maps in osu!stable");
        settle();
        assert!(state.get_maps_confirm());
        activate(&window, "Cancel");
        assert!(!state.get_maps_confirm());
        assert_eq!(*calls.borrow(), ["check"]);
        window.window().set_size(LogicalSize::new(1984.0, 960.0));
        settle();
        assert!(!state.get_restore_scores_open());
        assert_eq!(in_panel(&window, "Back to local scan"), 0);
        activate(&window, "Restore results: Missing scores   1");
        assert!(state.get_restore_scores_open());
        assert_eq!(state.get_maps_picked(), 1);
        assert_eq!(state.get_restore_sort(), 3);
        assert!(state.get_restore_desc());
        assert_eq!(in_panel(&window, "Milestones"), 0);
        assert_eq!(in_panel(&window, "Back"), 0);
        activate_as(&window, "Milestones", AccessibleRole::Button);
        assert_eq!(state.get_feature(), 2);
        assert_eq!(*calls.borrow(), ["check", "private"]);
    }

    #[test]
    fn the_maps_tile_and_its_panel_work_without_a_mouse() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_osu_dir("/game".into());
        state.set_client(1);
        let record = |name: &'static str| {
            let calls = calls.clone();
            move || calls.borrow_mut().push(name)
        };
        state.on_see_maps(record("see-maps"));
        state.on_download_maps(record("download-maps"));
        let opened = calls.clone();
        state.on_open_set(move |id| {
            opened
                .borrow_mut()
                .push(if id == 77 { "set 77" } else { "other set" })
        });
        let picks = calls.clone();
        state.on_pick_map(move |id, on| {
            picks.borrow_mut().push(if id == 77 && on {
                "tick 77"
            } else {
                "other tick"
            })
        });
        let all = calls.clone();
        state.on_pick_all_maps(move |on| {
            all.borrow_mut()
                .push(if on { "select all" } else { "clear" })
        });
        state.on_find_sets(record("find-sets"));
        state.on_stop_finding(record("stop-finding"));
        state.set_has_results(true);
        settle();
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "New").count(),
            2,
            "an earlier scan shows Unranked PP and Restore maps as new"
        );
        activate(&window, "Restore maps");
        assert_eq!(
            *calls.borrow(),
            ["see-maps"],
            "an earlier scan opens Restore maps to scan again"
        );
        calls.borrow_mut().clear();
        state.set_maps_ready(true);
        state.set_maps_count(1);
        state.set_tile_maps("1".into());
        state.set_maps_button("Download 1 set".into());
        state.set_maps_picked(1);
        state.set_maps(ModelRc::new(VecModel::from(vec![MapItem {
            set_id: 77,
            title: "Beatmap set 77".into(),
            plays: "3 plays".into(),
            ..Default::default()
        }])));
        settle();
        activate(&window, "Restore maps");
        assert_eq!(*calls.borrow(), ["see-maps"]);
        state.set_feature(3);
        settle();
        activate(&window, "Download 1 set");
        settle();
        assert!(state.get_maps_confirm());
        activate(&window, "Download");
        settle();
        assert!(!state.get_maps_confirm());
        activate(&window, "Open Beatmap set 77 on osu!");
        activate_as(&window, "Beatmap set 77", AccessibleRole::Checkbox);
        activate_as(
            &window,
            "Select all \u{b7} 1 of 1",
            AccessibleRole::Checkbox,
        );
        state.set_maps_left(548);
        state.set_maps_find_button("Find maps".into());
        settle();
        activate(&window, "Find maps");
        state.set_maps_finding(true);
        settle();
        activate(&window, "Stop");
        assert_eq!(
            calls.borrow()[1..],
            [
                "download-maps",
                "set 77",
                "tick 77",
                "clear",
                "find-sets",
                "stop-finding"
            ]
        );
        window.window().set_size(LogicalSize::new(1400.0, 800.0));
        state.set_feature(1);
        settle();
        activate(&window, "Restore maps");
        assert_eq!(state.get_feature(), 3);
    }

    #[test]
    fn about_names_where_the_maps_come_from() {
        let (window, _calls) = keyboard_window();
        window.global::<State>().set_about_open(true);
        settle();
        assert_eq!(
            ElementHandle::find_by_accessible_label(
                &window,
                "Map downloads: catboy.best, osu.direct and others"
            )
            .count(),
            1
        );
    }

    #[test]
    fn restore_maps_tells_what_to_do_before_a_scan_and_after_a_download() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_feature(3);
        settle();
        let shown = |label: &str| ElementHandle::find_by_accessible_label(&window, label).count();
        assert_eq!(shown("No scan yet"), 1);
        state.set_has_results(true);
        settle();
        assert_eq!(shown("Scan again"), 1);
        state.set_maps_ready(true);
        state.set_maps_count(2);
        state.set_maps_picked(1);
        settle();
        assert_eq!(shown("Select all \u{b7} 1 of 2"), 1);
        assert_eq!(shown("Clear"), 0);
        assert_eq!(
            shown("Press F5 in osu!stable song select to refresh maps"),
            0
        );
        state.set_maps_restart(true);
        settle();
        assert_eq!(
            shown("Press F5 in osu!stable song select to refresh maps"),
            1
        );
    }

    #[test]
    fn the_open_icon_stands_at_the_right_edge_and_a_status_before_it() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_maps_ready(true);
        state.set_maps_count(1);
        state.set_feature(3);
        let row = |status: &str| {
            ModelRc::new(VecModel::from(vec![MapItem {
                set_id: 77,
                title: "Beatmap set 77".into(),
                plays: "3 plays".into(),
                state: status.into(),
                ..Default::default()
            }]))
        };
        let icon = || {
            let found =
                ElementHandle::find_by_accessible_label(&window, "Open Beatmap set 77 on osu!")
                    .next()
                    .unwrap();
            found.absolute_position().x + found.size().width
        };
        state.set_maps(row(""));
        settle();
        let plain = icon();
        let edge = ElementHandle::find_by_element_type_name(&window, "MapRow")
            .next()
            .map(|found| found.absolute_position().x + found.size().width)
            .unwrap();
        assert!(edge - plain <= 18.0, "{plain} of {edge}");
        let places = || ElementHandle::find_by_element_id(&window, "MapRow::status").count();
        assert_eq!(places(), 0, "an empty status takes no room");
        state.set_maps(row("already downloaded"));
        settle();
        assert_eq!((icon(), places()), (plain, 1));
        let status = ElementHandle::find_by_accessible_label(&window, "already downloaded")
            .next()
            .unwrap();
        assert!(status.absolute_position().x + status.size().width <= plain - 28.0);
    }

    fn maps_window(left: i32, count: i32) -> MainWindow {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(1440.0, 820.0));
        let state = window.global::<State>();
        state.set_osu_dir("/game".into());
        state.set_client(1);
        state.set_has_results(true);
        state.set_maps_ready(true);
        state.set_maps_left(left);
        state.set_maps_lookup("548 maps you played are not in Songs.".into());
        state.set_maps_find_button("Find maps".into());
        state.set_maps_count(count);
        state.set_maps_picked(count);
        state.set_maps_button("Download 1 set".into());
        state.set_feature(3);
        settle();
        window
    }

    fn top_of(window: &MainWindow, label: &str) -> f32 {
        ElementHandle::find_by_accessible_label(window, label)
            .next()
            .unwrap_or_else(|| panic!("no {label}"))
            .absolute_position()
            .y
    }

    fn in_panel(window: &MainWindow, label: &str) -> usize {
        ElementHandle::find_by_element_type_name(window, "MapsPanel")
            .next()
            .unwrap()
            .query_descendants()
            .match_predicate({
                let label = label.to_owned();
                move |found| found.accessible_label().as_deref() == Some(label.as_str())
            })
            .find_all()
            .len()
    }

    fn primary(window: &MainWindow) -> Vec<String> {
        ElementHandle::find_by_element_type_name(window, "MapsPanel")
            .next()
            .unwrap()
            .query_descendants()
            .match_predicate(|found| found.type_name().as_deref() == Some("PrimaryButton"))
            .find_all()
            .into_iter()
            .flat_map(|button| {
                button
                    .query_descendants()
                    .match_predicate(|found| {
                        found.accessible_role() == Some(AccessibleRole::Button)
                    })
                    .find_all()
            })
            .filter_map(|button| button.accessible_label().map(Into::into))
            .collect()
    }

    #[test]
    fn a_missing_folder_and_lazer_only_offer_a_safe_next_step() {
        let window = maps_window(0, 1);
        let state = window.global::<State>();
        state.set_osu_dir("".into());
        settle();
        assert_eq!(
            in_panel(&window, "Choose the osu!stable folder to download maps."),
            1
        );
        assert!(primary(&window).is_empty());
        state.set_osu_dir("/old-game".into());
        state.set_client(2);
        settle();
        assert_eq!(in_panel(&window, "Missing maps"), 1);
        assert!(primary(&window).is_empty());
        state.set_lazer_dir("/lazer".into());
        settle();
        assert_eq!(primary(&window), ["Download 1 set"]);
        assert_eq!(in_panel(&window, "Download maps into lazer"), 1);
        state.set_client(3);
        settle();
        assert_eq!(primary(&window), ["Download 1 set"]);
    }

    #[test]
    fn missing_history_offers_saved_scores_without_starting_a_search() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_feature(2);
        state.set_history_gone("No replays".into());
        let answers = calls.clone();
        state.on_restore(move |local| {
            answers
                .borrow_mut()
                .push(if local { "offline" } else { "check" })
        });
        settle();
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Open Restore").count(),
            0
        );
        state.set_logged_in(true);
        settle();
        activate(&window, "Open Restore");
        assert_eq!(state.get_feature(), 3);
        assert!(calls.borrow().is_empty());
        state.set_feature(2);
        state.set_profile_ready(true);
        state.set_restore_saved(true);
        settle();
        activate(&window, "View saved scores");
        assert_eq!(state.get_feature(), 3);
        assert!(calls.borrow().is_empty());
    }

    #[test]
    fn an_empty_local_scan_does_not_claim_to_have_checked_the_profile() {
        let (window, _) = keyboard_window();
        let state = window.global::<State>();
        state.set_logged_in(true);
        state.set_connected(true);
        state.set_maps_ready(true);
        state.set_has_results(true);
        state.set_tile_maps("0".into());
        settle();
        let shown = |text| ElementHandle::find_by_accessible_label(&window, text).count();
        assert_eq!(shown("all in Songs"), 0);
        assert_eq!(shown("from osu!"), 1);
        state.set_feature(3);
        state.set_maps_busy(true);
        state.set_maps_downloading(true);
        state.set_restore_scores_open(true);
        settle();
        assert_eq!(in_panel(&window, "Stop downloads"), 1);
        assert_eq!(in_panel(&window, "Restore scores"), 0);
        state.set_maps_stopping(true);
        settle();
        assert_eq!(in_panel(&window, "Finishing active downloads"), 1);
    }

    #[test]
    fn restore_actions_and_select_all_stay_in_place_on_a_narrow_screen() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_feature(3);
        state.set_logged_in(true);
        state.set_restore_scores_open(true);
        state.set_client(1);
        state.set_osu_dir("/game".into());
        state.set_restored(true);
        state.set_restore_complete(true);
        state.set_maps_ready(true);
        state.set_maps_count(1);
        settle();
        let start = top_of(&window, "Check again");
        activate(&window, "Restore results: Missing maps   1");
        assert!(!state.get_restore_scores_open());
        settle();
        let all = top_of(&window, "Select all");
        let download = top_of(&window, "Install maps in osu!stable");
        state.set_maps_picked(1);
        state.set_maps_button("Download 1 set".into());
        settle();
        assert_eq!(top_of(&window, "Select all"), all);
        assert_eq!(top_of(&window, "Install maps in osu!stable"), download);
        assert_eq!(top_of(&window, "Check again"), start);
        assert_eq!(in_panel(&window, "Selected only"), 0);
        activate(&window, "Install maps in osu!stable");
        assert!(state.get_maps_confirm());
        assert!(calls.borrow().is_empty());
    }

    #[test]
    fn offline_map_selection_keeps_the_first_row_in_place() {
        let (window, _) = keyboard_window();
        let state = window.global::<State>();
        state.set_feature(3);
        state.set_logged_in(true);
        state.set_offline_preview(true);
        state.set_restored(true);
        state.set_osu_dir("/game".into());
        state.set_client(1);
        state.set_maps_ready(true);
        state.set_maps_count(1);
        state.set_maps(ModelRc::new(VecModel::from(vec![MapItem {
            set_id: 7,
            title: "Test song".into(),
            ..Default::default()
        }])));
        settle();
        let before = top_of(&window, "Test song");
        state.set_maps_picked(1);
        state.set_maps_button("Download 1 set".into());
        settle();
        assert_eq!(in_panel(&window, "Install maps in osu!stable"), 1);
        activate(&window, "Install maps in osu!stable");
        assert!(state.get_maps_confirm());
        state.invoke_approve_download();
        assert!(state.get_maps_confirm());
        state.set_maps_confirm(false);
        assert_eq!(top_of(&window, "Test song"), before);
    }

    #[test]
    fn opening_saved_restore_data_stays_offline_and_skips_empty_history() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_logged_in(true);
        state.set_restore_saved(true);
        state.set_feature(3);
        let answers = calls.clone();
        state.on_restore(move |local| {
            answers
                .borrow_mut()
                .push(if local { "offline" } else { "check" })
        });
        settle();
        assert_eq!(in_panel(&window, "View saved"), 0);
        assert!(calls.borrow().is_empty());
        state.set_restore_read(true);
        settle();
        assert_eq!(in_panel(&window, "No folder check saved"), 1);
        assert!(!state.get_restoring());
        activate(&window, "Recheck folder");
        assert_eq!(*calls.borrow(), ["offline"]);
        state.set_restoring(true);
        state.set_restore_reviewing(true);
        state.set_restored_plays(ModelRc::new(VecModel::from(vec![
            super::ScoreRow::default(),
        ])));
        settle();
        activate(&window, "Restore results: Missing scores   1");
        assert!(state.get_restore_scores_open());
        state.set_restore_scores_open(false);
        state.set_restoring(false);
        state.set_restore_reviewing(false);
        state.set_restored(true);
        state.set_restore_maps_pending(true);
        state.set_restore_checked("300 entries".into());
        settle();
        assert_eq!(in_panel(&window, "Map search paused"), 1);
        assert_eq!(in_panel(&window, "300 entries · Progress saved"), 1);
        assert_eq!(in_panel(&window, "Resume restore"), 1);
        assert_eq!(in_panel(&window, "Continue"), 0);
        state.set_restore_maps_pending(false);
        state.set_restore_complete(true);
        settle();
        assert_eq!(in_panel(&window, "Check again"), 1);
        assert_eq!(in_panel(&window, "Milestones"), 0);
        assert_eq!(*calls.borrow(), ["offline"]);
    }

    #[test]
    fn restore_maps_starts_with_finding_the_maps() {
        let window = maps_window(548, 1);
        assert_eq!(primary(&window), ["Find maps"]);
        assert!(top_of(&window, "Find maps") < top_of(&window, "Download 1 set"));
        for step in [
            "1",
            "Find the missing maps",
            "2",
            "Download maps into Songs",
        ] {
            assert_eq!(in_panel(&window, step), 1, "{step}");
        }
        for old in ["Look them up", "Change folder"] {
            assert_eq!(in_panel(&window, old), 0, "{old}");
        }
        let state = window.global::<State>();
        state.set_maps_busy(true);
        state.set_maps_finding(true);
        state.set_maps_find_summary("25 of 548".into());
        settle();
        let shown = ["Find maps", "Stop", "25 of 548"].map(|label| in_panel(&window, label));
        assert_eq!(shown, [0, 1, 1]);
    }

    #[test]
    fn once_the_maps_are_found_the_download_is_the_main_button() {
        let window = maps_window(0, 1);
        assert_eq!(primary(&window), ["Download 1 set"]);
        let shown = ["Find the missing maps", "2"].map(|label| in_panel(&window, label));
        assert_eq!(shown, [0, 0]);
        window.global::<State>().set_maps_found(true);
        settle();
        let shown = ["All maps are looked up", "2"].map(|label| in_panel(&window, label));
        assert_eq!(shown, [1, 1]);
        assert_eq!(primary(&window), ["Download 1 set"]);
    }

    #[test]
    fn before_anything_is_found_there_is_nothing_to_download() {
        let window = maps_window(548, 0);
        assert_eq!(primary(&window), ["Find maps"]);
        let shown = ["Download 1 set", "Nothing found yet"].map(|label| in_panel(&window, label));
        assert_eq!(shown, [0, 1]);
        let state = window.global::<State>();
        state.set_maps_left(0);
        state.set_maps_empty_title("Nothing to restore".into());
        settle();
        assert_eq!(in_panel(&window, "Nothing to restore"), 1);
        assert!(primary(&window).is_empty());
    }

    #[test]
    fn the_line_under_the_search_tells_how_it_ended_or_what_is_gone() {
        let window = maps_window(504, 1);
        let state = window.global::<State>();
        let gone = "63 maps can't be restored: deleted or changed on osu!";
        let ended = "Search stopped. 44 of 548 maps checked";
        let shown = || {
            settle();
            [gone, ended].map(|label| in_panel(&window, label))
        };
        assert_eq!(shown(), [0, 0]);
        state.set_maps_unknown(gone.into());
        assert_eq!(shown(), [1, 0]);
        assert!(top_of(&window, gone) > top_of(&window, "Find maps"));
        state.set_maps_find_summary(ended.into());
        assert_eq!(shown(), [0, 1]);
        state.set_maps_finding(true);
        state.set_maps_find_summary("25 of 504".into());
        assert_eq!(shown(), [1, 0]);
    }

    #[test]
    fn the_bar_of_the_search_grows_with_its_answers() {
        let window = maps_window(548, 1);
        let state = window.global::<State>();
        state.set_maps_busy(true);
        state.set_maps_finding(true);
        let width = || {
            settle();
            ElementHandle::find_by_element_id(&window, "FindStep::filled")
                .next()
                .expect("the bar of the search")
                .size()
                .width
        };
        state.set_maps_find_progress(0.25);
        let quarter = width();
        assert!(quarter > 10.0);
        state.set_maps_find_progress(0.5);
        assert!((width() - 2.0 * quarter).abs() < 1.0);
    }

    #[test]
    fn the_steps_of_restore_maps_stay_where_they_are_while_a_search_runs() {
        let window = maps_window(548, 1);
        let state = window.global::<State>();
        let places = || {
            [
                "Find the missing maps",
                "Download maps into Songs",
                "Download 1 set",
            ]
            .map(|label| top_of(&window, label))
        };
        let before = places();
        state.set_maps_busy(true);
        state.set_maps_finding(true);
        state.set_maps_find_summary("25 of 548".into());
        settle();
        assert_eq!(places(), before);
    }

    #[test]
    fn escape_closes_the_scan_list_before_history_goes_back() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_feature(2);
        state.set_scans_open(true);
        settle();
        assert!(
            ElementHandle::find_by_element_type_name(&window, "ScansMenu")
                .next()
                .is_some()
        );
        press(&window, Key::Escape);
        assert!(!state.get_scans_open());
        assert!(calls.borrow().is_empty());
        press(&window, Key::Escape);
        assert_eq!(*calls.borrow(), ["back"]);
    }

    #[test]
    fn escape_in_the_scores_field_cancels_the_edit_and_stays_there() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_connected(true);
        state.set_search_text("camellia".into());
        state.set_scores_to_show(10);
        state.set_has_results(true);
        state.set_show_results(true);
        show_pictures(&state, true);
        settle();
        let boxed = || {
            ElementHandle::find_by_element_type_name(&window, "ScoresBox")
                .next()
                .unwrap()
        };
        boxed().mock_single_click(PointerEventButton::Left);
        let text = SharedString::from("3");
        window
            .window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window
            .window()
            .dispatch_event(WindowEvent::KeyReleased { text });
        assert_eq!(state.get_scores_pending(), "3");
        press(&window, Key::Escape);
        assert_eq!(state.get_scores_pending(), "");
        assert_eq!(state.get_search_text(), "camellia");
        assert!(calls.borrow().is_empty(), "{:?}", calls.borrow());
    }

    #[test]
    fn escape_clears_the_search_text_before_the_overlay_goes_back() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_show_results(true);
        state.set_search_text("camellia".into());
        state.set_search_open(true);
        settle();

        press(&window, Key::Escape);
        assert_eq!(state.get_search_text(), "");
        assert!(!state.get_search_open());
        assert!(state.get_show_results());
        assert_eq!(*calls.borrow(), ["search-cleared"]);

        press(&window, Key::Escape);
        assert_eq!(*calls.borrow(), ["search-cleared", "back"]);
    }

    #[test]
    fn escape_in_the_search_field_clears_it_too() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_show_results(true);
        state.set_search_text("camellia".into());
        state.set_search_open(true);
        settle();
        ElementHandle::find_by_element_type_name(&window, "TextInput")
            .next()
            .unwrap()
            .mock_single_click(PointerEventButton::Left);
        press(&window, Key::Escape);
        assert_eq!(state.get_search_text(), "");
        assert!(!state.get_search_open());
        assert_eq!(*calls.borrow(), ["search-cleared"]);
    }

    fn results_window() -> (MainWindow, Calls) {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        let record = |name: &'static str| {
            let calls = calls.clone();
            move || calls.borrow_mut().push(name)
        };
        state.on_open_scan_folder(record("open-scan-folder"));
        state.set_has_results(true);
        state.set_show_results(true);
        state.set_logged_in(true);
        state.set_own_keys(false);
        state.set_scans(ModelRc::new(VecModel::from(vec![SharedString::from(
            "3 September 2024 \u{b7} 23:39",
        )])));
        settle();
        (window, calls)
    }

    fn click_label(window: &MainWindow, label: &str) {
        ElementHandle::find_by_accessible_label(window, label)
            .next()
            .unwrap_or_else(|| panic!("no {label}"))
            .mock_single_click(PointerEventButton::Left);
        settle();
    }

    fn activate(window: &MainWindow, label: &str) {
        activate_as(window, label, AccessibleRole::Button);
    }

    fn activate_as(window: &MainWindow, label: &str, role: AccessibleRole) {
        let found: Vec<_> = ElementHandle::find_by_accessible_label(window, label).collect();
        assert_eq!(
            found.len(),
            1,
            "{label}: {} elements carry this label",
            found.len()
        );
        assert_eq!(found[0].accessible_role(), Some(role), "{label}");
        found[0].invoke_accessible_default_action();
        settle();
    }

    fn record_more(window: &MainWindow, calls: &Calls) {
        let state = window.global::<State>();
        let record = |name: &'static str| {
            let calls = calls.clone();
            move || calls.borrow_mut().push(name)
        };
        state.on_log_in(record("log-in"));
        state.on_open_keys(record("open-keys"));
        state.on_start_scan(record("start-scan"));
        state.on_open_developer_site(record("open-developer-site"));
        state.on_open_about(record("open-about"));
        state.on_open_hall(record("open-hall"));
        state.on_open_profile(record("open-profile"));
        state.on_check_updates(record("check-updates"));
        state.on_open_licenses(record("open-licenses"));
        state.on_delete_older_scans(record("delete-older-scans"));
        let tabs = calls.clone();
        state.on_set_tab(move |tab| {
            tabs.borrow_mut()
                .push(["tab-0", "tab-1", "tab-2", "tab-3"][tab as usize])
        });
        let sorts = calls.clone();
        state.on_sort_by(move |column| {
            sorts.borrow_mut().push(if column == 1 {
                "sort-mods"
            } else {
                "sort-other"
            })
        });
        let scans = calls.clone();
        state.on_select_scan(move |index| {
            scans.borrow_mut().push(if index == 1 {
                "select-scan-1"
            } else {
                "select-scan-other"
            })
        });
    }

    #[test]
    fn a_running_scan_offers_cancel_in_place_of_start() {
        let (window, calls) = keyboard_window();
        record_more(&window, &calls);
        let state = window.global::<State>();
        let cancelled = calls.clone();
        state.on_cancel_scan(move || cancelled.borrow_mut().push("cancel-scan"));
        settle();
        let shown = |label: &str| ElementHandle::find_by_accessible_label(&window, label).count();
        assert_eq!((shown("Start scan"), shown("Cancel scan")), (1, 0));
        state.set_busy(true);
        settle();
        assert_eq!((shown("Start scan"), shown("Cancel scan")), (0, 1));
        activate(&window, "Cancel scan");
        assert_eq!(*calls.borrow(), ["cancel-scan"]);
    }

    #[test]
    fn before_the_first_scan_the_window_says_it_is_ready() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        let ready = || ElementHandle::find_by_accessible_label(&window, "Ready to scan").count();
        settle();
        assert_eq!(ready(), 0, "nobody is logged in yet");
        state.set_connected(true);
        state.set_osu_dir("/games/osu!".into());
        settle();
        assert_eq!(ready(), 1);
        state.set_status("Step 1 of 6: reading replays".into());
        settle();
        assert_eq!(ready(), 0);
        state.set_status("".into());
        state.set_has_results(true);
        settle();
        assert_eq!(ready(), 0);
    }

    #[test]
    fn the_log_says_what_it_is_for_while_it_is_empty() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_log_open(true);
        settle();
        let hint = || {
            ElementHandle::find_by_accessible_label(
                &window,
                "Nothing here yet. Messages of scans and logins appear here.",
            )
            .count()
        };
        assert_eq!(hint(), 1);
        state.set_log_text("[12:00:00] hello".into());
        settle();
        assert_eq!(hint(), 0);
    }

    #[test]
    fn a_waiting_login_can_be_cancelled_or_opened_again() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        let calls = Rc::new(std::cell::RefCell::new(Vec::new()));
        let (again, cancel) = (calls.clone(), calls.clone());
        state.on_log_in(move || again.borrow_mut().push("again"));
        state.on_cancel_login(move || cancel.borrow_mut().push("cancel"));
        state.set_logging_in(true);
        state.set_terms_ticked(true);
        settle();
        activate(&window, "Open the browser again");
        activate(&window, "Cancel");
        assert_eq!(*calls.borrow(), ["again", "cancel"]);
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Use your own API keys").count(),
            0
        );
    }

    #[test]
    fn a_question_is_set_apart_from_its_explanation() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_confirm_open(true);
        settle();
        for label in [
            "Forget your API keys?",
            "You will need to enter them again.",
        ] {
            assert_eq!(
                ElementHandle::find_by_accessible_label(&window, label).count(),
                1,
                "{label}"
            );
        }
        let height = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .find(|element| element.accessible_role() == Some(AccessibleRole::Button))
                .unwrap()
                .size()
                .height
        };
        assert_eq!(height("Cancel"), height("Forget keys"));
    }

    #[test]
    fn the_callback_url_of_the_keys_sheet_can_be_copied() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        let copied = Rc::new(Cell::new(0));
        let seen = copied.clone();
        state.on_copy_callback_url(move || seen.set(seen.get() + 1));
        state.set_keys_open(true);
        settle();
        activate(&window, "Copy");
        assert_eq!(copied.get(), 1);
        state.set_copied(true);
        settle();
        let shown = |label: &str| ElementHandle::find_by_accessible_label(&window, label).count();
        assert_eq!((shown("Copied"), shown("Copy")), (1, 0));
        let field = ElementHandle::find_by_element_type_name(&window, "AddressField")
            .next()
            .unwrap();
        let address = ElementHandle::find_by_accessible_label(&window, "http://localhost")
            .next()
            .unwrap();
        let (left, right) = (
            field.absolute_position().x,
            field.absolute_position().x + field.size().width,
        );
        assert!(address.absolute_position().x >= left + 10.0);
        assert!(address.absolute_position().x + address.size().width <= right - 28.0);
    }

    #[test]
    fn the_button_that_leaves_the_program_carries_an_icon() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_keys_open(true);
        settle();
        let icons = |label: &'static str| {
            ElementHandle::find_by_element_type_name(&window, "SecondaryButton")
                .find(|button| {
                    !button
                        .query_descendants()
                        .match_predicate(|found| found.accessible_label().as_deref() == Some(label))
                        .find_all()
                        .is_empty()
                })
                .unwrap()
                .query_descendants()
                .match_predicate(|found| found.type_name().as_deref() == Some("Image"))
                .find_all()
                .len()
        };
        assert_eq!(icons("Open osu! account settings"), 1);
        assert_eq!(icons("Cancel"), 0);
    }

    #[test]
    fn a_tip_at_the_bottom_edge_opens_above_its_button() {
        let (window, _calls) = keyboard_window();
        let tips = window.global::<crate::Tip>();
        tips.set_x(20.0);
        tips.set_top(760.0);
        tips.set_y(798.0);
        tips.set_text("Opens above".into());
        settle();
        let tip = ElementHandle::find_by_accessible_label(&window, "Opens above")
            .next()
            .unwrap();
        assert!(tip.absolute_position().y + tip.size().height <= 760.0);
    }

    #[test]
    fn a_failed_scan_shows_its_reason_with_a_way_to_the_log() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_status("Scan failed: the osu! API answered 401".into());
        settle();
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Details").count(),
            0
        );
        state.set_status_failed(true);
        settle();
        activate(&window, "Details");
        assert!(state.get_log_open());
    }

    #[test]
    fn a_scan_only_tells_whether_it_is_published() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_show_results(true);
        state.set_logged_in(true);
        state.set_sent_state("Published \u{b7} checking".into());
        state.set_sent_public(true);
        settle();
        let shown = |label: &str| ElementHandle::find_by_accessible_label(&window, label).count();
        assert_eq!(shown("Published \u{b7} checking"), 1);
        for label in [
            "Share",
            "Unpublish",
            "Delete from the server",
            "Publish",
            "Not now",
        ] {
            assert_eq!(shown(label), 0, "{label}");
        }
    }

    fn bounds(window: &MainWindow, kind: &str) -> (f32, f32) {
        let found = ElementHandle::find_by_element_type_name(window, kind)
            .next()
            .unwrap_or_else(|| panic!("no {kind}"));
        let top = found.absolute_position().y;
        (top, top + found.size().height)
    }

    #[test]
    fn the_agreement_ends_where_the_avatar_ends() {
        let (window, _calls) = keyboard_window();
        for (width, height) in [(650.0, 820.0), (650.0, 660.0), (1440.0, 820.0)] {
            window.window().set_size(LogicalSize::new(width, height));
            settle();
            let avatar = bounds(&window, "Avatar").0;
            assert_eq!(avatar % 4.0, 0.0, "the avatar is drawn off its place");
            let found = |label: &str| {
                let handle = ElementHandle::find_by_accessible_label(&window, label)
                    .next()
                    .unwrap_or_else(|| panic!("no {label}"));
                let top = handle.absolute_position().y;
                (top, top + handle.size().height)
            };
            let login = found("Log in with osu!");
            let agree = found("I agree to the Terms and Privacy policy");
            assert!(login.1 < agree.0, "{login:?} {agree:?}");
            assert!(
                (agree.1 - (avatar + 120.0)).abs() <= 2.0,
                "{width}: {agree:?} next to an avatar at {avatar}"
            );
            let middle = |label: &str| {
                let (top, bottom) = found(label);
                (top + bottom) / 2.0
            };
            for link in ["Terms", "Privacy policy"] {
                let off = middle(link) - 1.5 - middle("I agree to the");
                assert!(
                    off.abs() <= 1.0,
                    "{width}: {link} stands {off} off its line"
                );
            }
            let keys = found("Use your own API keys");
            let note = found("Private: nothing is published");
            assert!(agree.1 < keys.0 && keys.1 <= note.0, "{keys:?} {note:?}");
            let line = ElementHandle::find_by_element_id(&window, "Connect::line")
                .next()
                .expect("a line between the two ways");
            let button = ElementHandle::find_by_accessible_label(&window, "Log in with osu!")
                .next()
                .unwrap();
            assert_eq!(line.size().width, button.size().width);
            assert!(line.absolute_position().y > agree.1 && line.absolute_position().y < keys.0);
            for old in ["or", "Nothing is sent to osu!Scans"] {
                assert_eq!(
                    ElementHandle::find_by_accessible_label(&window, old).count(),
                    0
                );
            }
        }
    }

    #[test]
    fn the_login_asks_for_the_tick_without_more_warnings() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        let shown = |text: &str| ElementHandle::find_by_accessible_label(&window, text).count();
        let warning = "Your scans, pictures and lost replays become public on the osu!Scans site.";
        settle();
        assert_eq!(shown(warning), 0);
        state.set_terms_open(true);
        settle();
        assert_eq!(shown(warning), 0);
        assert_eq!(
            shown("New scans, their pictures and lost replays are now public."),
            1
        );
    }

    #[test]
    fn the_space_over_start_scan_equals_the_space_under_it() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        for (width, height) in [(650.0, 820.0), (650.0, 660.0), (1440.0, 820.0)] {
            window.window().set_size(LogicalSize::new(width, height));
            for connected in [false, true] {
                state.set_connected(connected);
                for failed in [false, true] {
                    state.set_status("The browser did not finish the login in time".into());
                    state.set_status_failed(failed);
                    settle();
                    let start = bounds(&window, "StartScan");
                    let over = start.0 - bounds(&window, "AccountCard").1;
                    let under = bounds(&window, "StatusLine").0 - start.1;
                    let lines = if failed { 40.0 } else { 19.0 };
                    let tiles = bounds(&window, "Roster").0 - bounds(&window, "StatusLine").0;
                    assert!(
                        tiles - lines <= 24.0,
                        "{width}x{height} connected {connected} failed {failed}: {tiles} to the tiles"
                    );
                    assert!(
                        (over - under).abs() <= 1.0,
                        "{width}x{height} connected {connected} failed {failed}: {over} over, {under} under"
                    );
                }
            }
        }
    }

    #[test]
    fn a_player_without_lost_plays_sees_neither_the_order_nor_the_foot() {
        i_slint_backend_testing::init_no_event_loop();
        for width in [650.0, 1440.0] {
            let (window, _calls) = make_keyboard_window();
            window.window().set_size(LogicalSize::new(width, 820.0));
            let state = window.global::<State>();
            state.set_has_results(true);
            state.set_show_results(true);
            state.set_feature(1);
            state.set_tab(0);
            state.set_foot(ModelRc::new(VecModel::from(vec![
                crate::FootItem::default(),
            ])));
            let shown =
                |kind: &str| ElementHandle::find_by_element_type_name(&window, kind).count();
            state.set_empty_title("No lost plays".into());
            settle();
            assert_eq!(
                (shown("OrderSegments"), shown("FootPair")),
                (0, 0),
                "{width}"
            );
            state.set_lost_loved(2);
            state.set_empty_title("".into());
            settle();
            assert_eq!(
                (shown("OrderSegments"), shown("FootPair")),
                (1, 1),
                "{width}"
            );
            state.set_lost_loved(0);
            state.set_tab(1);
            settle();
            assert_eq!(shown("FootPair"), 1, "the top has its own foot at {width}");
        }
    }

    #[test]
    fn about_shows_how_much_the_cache_takes() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_cache_size("3.4 MB".into());
        state.set_about_open(true);
        settle();
        let found = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap_or_else(|| panic!("no {label}"))
        };
        let (button, size) = (found("Clear cache"), found("3.4 MB"));
        assert!(size.absolute_position().x > button.absolute_position().x + button.size().width);
        click_label(&window, "Clear cache");
        assert_eq!(*calls.borrow(), ["clear-cache"]);
    }

    #[test]
    fn the_card_shows_the_earned_pp_the_reworks_unranked_pp_and_lost_pp_in_this_order() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_connected(true);
        state.set_has_results(true);
        state.set_summary_earned("\u{2248}12,345".into());
        state.set_summary_unranked("12,345".into());
        state.set_summary_lost("12,345.6".into());
        state.set_summary_reworks("\u{2248}\u{2212}1,234".into());
        settle();
        let card = ElementHandle::find_by_element_type_name(&window, "AccountCard")
            .next()
            .unwrap();
        let places: Vec<(f32, f32)> = ["earned", "reworks", "pp with Loved", "pp lost"]
            .iter()
            .map(|label| {
                let found = card
                    .query_descendants()
                    .match_predicate({
                        let label = (*label).to_owned();
                        move |found| found.accessible_label().as_deref() == Some(label.as_str())
                    })
                    .find_all();
                assert_eq!(found.len(), 1, "{label}");
                let left = found[0].absolute_position().x;
                (left, left + found[0].size().width)
            })
            .collect();
        assert!(
            places.windows(2).all(|two| two[0].1 < two[1].0),
            "{places:?}"
        );
        let edge = card.absolute_position().x + card.size().width;
        assert!(places[3].1 <= edge - 26.0, "{places:?} of {edge}");
    }

    #[test]
    fn the_card_shows_rank_and_pp_only_until_a_scan_gives_its_numbers() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_connected(true);
        state.set_stats_ready(true);
        state.set_rank("#14,856".into());
        state.set_perf_now("8,557".into());
        settle();
        let shown = |label: &str| ElementHandle::find_by_accessible_label(&window, label).count();
        assert_eq!((shown("#14,856"), shown("8,557 pp")), (1, 1));
        state.set_summary_lost("+54.2".into());
        state.set_has_results(true);
        settle();
        assert_eq!((shown("#14,856"), shown("8,557 pp")), (0, 0));
        assert_eq!((shown("pp lost"), shown("lost pp")), (1, 0));
    }

    #[test]
    fn the_marks_of_a_play_stand_on_its_picture_too() {
        const MARKS: [&str; 4] = [
            "Overweighted map",
            "First without overweighted",
            "Unranked map",
            "Loved map",
        ];
        i_slint_backend_testing::init_no_event_loop();
        let shown = |on: bool| {
            let lanes = lanes_of_cards(vec![ShareMilestonePlay {
                title: "Song".into(),
                loved: on,
                overweighted: on,
                fair: on,
                unranked: on,
                ..Default::default()
            }]);
            let plays = crate::ShareMilestones::new().unwrap();
            plays.set_lanes(lanes.clone());
            plays.show().unwrap();
            let stars = crate::ShareStars::new().unwrap();
            stars.set_sections(ModelRc::new(VecModel::from(vec![
                crate::ShareStarSection {
                    title: "Pass".into(),
                    lanes,
                },
            ])));
            stars.show().unwrap();
            settle();
            MARKS.map(|label| {
                (
                    ElementHandle::find_by_accessible_label(&plays, label).count(),
                    ElementHandle::find_by_accessible_label(&stars, label).count(),
                )
            })
        };
        assert_eq!(shown(false), [(0, 0); 4]);
        assert_eq!(shown(true), [(1, 1); 4]);
    }

    #[test]
    fn a_label_of_the_chart_stands_on_its_side_of_the_dot() {
        i_slint_backend_testing::init_no_event_loop();
        let picture = crate::ShareMilestones::new().unwrap();
        picture.show().unwrap();
        let place = |again: bool, side: i32| {
            let marks = ModelRc::new(VecModel::from(vec![crate::ShareMark {
                x: 300.0,
                y: 90.0,
                label: "300".into(),
                side,
            }]));
            picture.set_firsts(if again {
                ModelRc::default()
            } else {
                marks.clone()
            });
            picture.set_again(if again { marks } else { ModelRc::default() });
            settle();
            let found = ElementHandle::find_by_accessible_label(&picture, "300")
                .next()
                .unwrap()
                .absolute_position();
            (found.x, found.y)
        };
        for (again, half, aside) in [(false, 30.0, 68.0), (true, 45.0, 98.0)] {
            let [above, below, left, right] = [0, 1, 2, 3].map(|side| place(again, side));
            assert_eq!(above.0, below.0);
            assert!(above.1 < left.1 && left.1 < below.1);
            assert_eq!(left.1, right.1);
            assert_eq!(right.0 - above.0, half + 8.0);
            assert_eq!(right.0 - left.0, aside + 8.0);
        }
    }

    #[test]
    fn the_badge_names_its_numbers_like_the_card() {
        i_slint_backend_testing::init_no_event_loop();
        let badge = crate::ShareBadge::new().unwrap();
        badge.set_earned("9,083".into());
        badge.set_unranked("12".into());
        badge.set_lost("54.2".into());
        badge.set_reworks("\u{2212}604".into());
        badge.show().unwrap();
        settle();
        let found = |label: &'static str| ElementHandle::find_by_accessible_label(&badge, label);
        for label in [
            "peak",
            "peak pp",
            "Unranked PP",
            "lost pp",
            "pp from reworks",
        ] {
            assert_eq!(found(label).count(), 0, "{label}");
        }
        let place = |label: &'static str| {
            let one = found(label).next().unwrap_or_else(|| panic!("no {label}"));
            (
                one.absolute_position().x,
                one.absolute_position().x + one.size().width,
            )
        };
        let line = || ElementHandle::find_by_element_type_name(&badge, "NumbersLine");
        let x = line().next().unwrap().absolute_position().x;
        let [earned, reworks, unranked, lost] =
            ["earned", "reworks", "pp with Loved", "pp lost"].map(place);
        assert!(earned.1 < reworks.0 && reworks.1 < x);
        assert!(x < unranked.0 && unranked.1 < lost.0);
        badge.set_earned("".into());
        badge.set_reworks("".into());
        settle();
        assert_eq!(line().count(), 0);
    }

    #[test]
    fn the_card_sets_apart_what_osu_does_not_count_and_explains_the_earned_pp() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_connected(true);
        state.set_has_results(true);
        state.set_summary_earned("9,083".into());
        state.set_summary_reworks("\u{2212}604".into());
        state.set_summary_unranked("12".into());
        state.set_summary_lost("54.2".into());
        settle();
        let find = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap_or_else(|| panic!("no {label}"))
        };
        let left = |label: &str| find(label).absolute_position().x;
        let line = || ElementHandle::find_by_element_type_name(&window, "NumbersLine");
        let x = line().next().unwrap().absolute_position().x;
        assert!(left("earned") < left("reworks") && left("reworks") < x);
        assert!(x < left("pp with Loved") && left("pp with Loved") < left("pp lost"));
        let value = find("9,083");
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(
                    value.absolute_position().x + 6.0,
                    value.absolute_position().y + 6.0,
                ),
            });
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(600));
        assert_eq!(
            window.global::<crate::Tip>().get_text(),
            crate::timeline_view::EARNED
        );
        state.set_summary_earned("".into());
        state.set_summary_reworks("".into());
        settle();
        assert_eq!(line().count(), 0);
    }

    #[test]
    fn the_five_numbers_of_milestones_fit_the_narrowest_window() {
        i_slint_backend_testing::init_no_event_loop();
        for width in [650.0, 900.0, 1440.0] {
            let window = milestones_window(width, 900.0);
            let state = window.global::<State>();
            let kpi = |label: &str, value: &str| crate::KpiItem {
                label: label.into(),
                value: value.into(),
                ..Default::default()
            };
            state.set_history_kpis(ModelRc::new(VecModel::from(vec![
                kpi("playing since", "2016"),
                kpi("peak pp", "\u{2248}12,345"),
                kpi("pp earned", "\u{2248}12,345"),
                kpi("pp from reworks", "\u{2248}\u{2212}1,234"),
                kpi("pp now", "12,345"),
            ])));
            settle();
            let mut last = 0.0;
            for label in [
                "playing since",
                "peak pp",
                "pp earned",
                "pp from reworks",
                "pp now",
            ] {
                let found = ElementHandle::find_by_accessible_label(&window, label)
                    .next()
                    .unwrap();
                let (from, to) = (
                    found.absolute_position().x,
                    found.absolute_position().x + found.size().width,
                );
                assert!(from >= last + 8.0, "{label} at {width}");
                assert!(to <= width - 16.0, "{label} ends at {to} of {width}");
                last = to;
            }
        }
    }

    #[test]
    fn the_marks_of_a_play_stand_in_the_corner_of_the_card() {
        const MARKS: [&str; 4] = [
            "Overweighted map",
            "First without overweighted",
            "Unranked map",
            "Loved map",
        ];
        i_slint_backend_testing::init_no_event_loop();
        let window = milestones_window(1440.0, 900.0);
        let state = window.global::<State>();
        let card = |on: bool| {
            lanes_of_cards(vec![ShareMilestonePlay {
                title: "A title that is far too long for the card it stands on and more".into(),
                version: "Insane".into(),
                loved: on,
                overweighted: on,
                fair: on,
                unranked: on,
                beatmap_id: 5,
                ..Default::default()
            }])
        };
        let find = |label: &str| ElementHandle::find_by_accessible_label(&window, label).next();
        state.set_history_lanes(card(false));
        settle();
        for label in MARKS {
            assert!(find(label).is_none(), "{label}");
        }
        state.set_history_lanes(card(true));
        settle();
        let frame = ElementHandle::find_by_element_type_name(&window, "MilestoneCard")
            .next()
            .unwrap();
        let (top, right) = (
            frame.absolute_position().y,
            frame.absolute_position().x + frame.size().width,
        );
        let tips = window.global::<crate::Tip>();
        let mark = find("Loved map").unwrap();
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::PointerMoved {
                position: slint::LogicalPosition::new(
                    mark.absolute_position().x + 9.0,
                    mark.absolute_position().y + 8.0,
                ),
            });
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(600));
        assert_eq!(
            tips.get_text(),
            "Overweighted map, First without overweighted, Unranked map, Loved map"
        );
        let title = find("A title that is far too long for the card it stands on and more")
            .filter(|found| found.accessible_role() == Some(AccessibleRole::Text));
        for label in MARKS {
            let mark = find(label).unwrap_or_else(|| panic!("no {label}"));
            let place = mark.absolute_position();
            assert!(place.y - top <= 16.0, "{label} {}", place.y - top);
            assert!(right - (place.x + mark.size().width) <= 76.0, "{label}");
            if let Some(title) = &title {
                assert!(title.absolute_position().x + title.size().width <= place.x);
            }
        }
    }

    #[test]
    fn the_login_card_keeps_its_height_while_the_player_logs_in() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_connected(false);
        state.set_terms_ticked(true);
        for (width, height) in [(650.0, 820.0), (650.0, 660.0), (1440.0, 820.0)] {
            window.window().set_size(LogicalSize::new(width, height));
            state.set_logging_in(false);
            settle();
            let before = bounds(&window, "AccountCard");
            let start = bounds(&window, "StartScan");
            state.set_logging_in(true);
            settle();
            assert_eq!(bounds(&window, "AccountCard"), before, "{width}x{height}");
            assert_eq!(bounds(&window, "StartScan"), start, "{width}x{height}");
            let links = ElementHandle::find_by_accessible_label(&window, "Open the browser again")
                .next()
                .unwrap();
            assert!(links.absolute_position().y + links.size().height <= before.1);
        }
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Use your own API keys").count(),
            0
        );
    }

    #[test]
    fn logging_out_is_possible_while_a_scan_runs() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        let asked = calls.clone();
        state.on_ask_logout(move || asked.borrow_mut().push("ask-logout"));
        state.set_connected(true);
        state.set_logged_in(true);
        state.set_busy(true);
        settle();
        activate(&window, "Log out");
        assert_eq!(*calls.borrow(), ["ask-logout"]);
    }

    #[test]
    fn logging_in_waits_for_the_ticked_terms() {
        let (window, calls) = keyboard_window();
        record_more(&window, &calls);
        settle();
        let login = || {
            ElementHandle::find_by_accessible_label(&window, "Log in with osu!")
                .next()
                .unwrap()
                .invoke_accessible_default_action();
            settle();
        };
        login();
        assert!(calls.borrow().is_empty());
        activate_as(
            &window,
            "I agree to the Terms and Privacy policy",
            AccessibleRole::Checkbox,
        );
        assert!(window.global::<State>().get_terms_ticked());
        login();
        assert_eq!(*calls.borrow(), ["log-in"]);
    }

    #[test]
    fn the_connect_and_footer_buttons_work_without_a_mouse() {
        let (window, calls) = keyboard_window();
        record_more(&window, &calls);
        settle();
        window.global::<State>().set_terms_ticked(true);
        settle();
        for label in ["Log in with osu!", "Use your own API keys", "About"] {
            activate(&window, label);
        }
        assert_eq!(*calls.borrow(), ["log-in", "open-keys", "open-about"]);
        let state = window.global::<State>();
        state.set_connected(true);
        settle();
        assert!(
            ElementHandle::find_by_accessible_label(&window, "My page")
                .next()
                .is_none()
        );
        activate(&window, "About");
        state.set_logged_in(true);
        settle();
        activate(&window, "My page");
        assert_eq!(calls.borrow()[3..], ["open-about", "open-profile"]);
    }

    #[test]
    fn the_about_links_work_without_a_mouse() {
        let (window, calls) = keyboard_window();
        record_more(&window, &calls);
        window.global::<State>().set_about_open(true);
        settle();
        for label in [
            "Made by KZ_Lemon4ik",
            "Check for updates",
            "Library licenses",
            "Clear cache",
        ] {
            activate(&window, label);
        }
        assert_eq!(
            *calls.borrow(),
            [
                "open-developer-site",
                "check-updates",
                "open-licenses",
                "clear-cache"
            ]
        );
    }

    #[test]
    fn start_scan_works_without_a_mouse_and_the_card_has_no_toggles() {
        let (window, calls) = keyboard_window();
        record_more(&window, &calls);
        let state = window.global::<State>();
        state.set_connected(true);
        settle();
        activate(&window, "Start scan");
        assert_eq!(*calls.borrow(), ["start-scan"]);
        for gone in [
            "Include unranked and loved beatmaps",
            "Check missing beatmap IDs (may take a long time)",
            "Ensure at least one lost score is visible in the top plays image",
        ] {
            assert_eq!(
                ElementHandle::find_by_accessible_label(&window, gone).count(),
                0,
                "{gone}"
            );
        }
    }

    fn score_row(title: &str, version: &str, mods: &[&str], date: &str, short: &str) -> ScoreRow {
        ScoreRow {
            place: "1".into(),
            rank: "Grade A".into(),
            grade: 4,
            title: title.into(),
            artist: "Artist".into(),
            version: version.into(),
            creator: "Mapper".into(),
            date: date.into(),
            date_short: short.into(),
            mods: ModelRc::new(VecModel::from(
                mods.iter()
                    .map(|text| ModPill {
                        text: (*text).into(),
                        name: (*text).into(),
                        ..ModPill::default()
                    })
                    .collect::<Vec<_>>(),
            )),
            acc: "98.65%".into(),
            pp: "415".into(),
            sub_red: "\u{2212}83.2 pp".into(),
            ..ScoreRow::default()
        }
    }

    fn table_window(width: f32, rows: Vec<ScoreRow>) -> MainWindow {
        let (window, _calls) = make_keyboard_window();
        window.window().set_size(LogicalSize::new(width, 800.0));
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_show_results(width < 1300.0);
        let widest = rows.iter().map(|row| row.mods.row_count()).max();
        state.set_mods_width(widest.unwrap_or(0) as f32 * 32.0 - 2.0);
        state.set_rows(ModelRc::new(VecModel::from(rows)));
        settle();
        window
    }

    #[test]
    fn the_pp_of_a_row_is_never_cut_whatever_mods_it_has() {
        i_slint_backend_testing::init_no_event_loop();
        for mods in [
            vec!["HD"],
            vec!["HD", "HR", "DT"],
            vec!["HD", "HR", "DT", "FL"],
            vec!["EZ", "HD", "DT", "FL", "SO", "PF"],
        ] {
            for width in [650.0, 900.0, 1300.0, 1440.0, 2560.0] {
                let row = score_row("A long title of a map", "Insane", &mods, "", "");
                let window = table_window(width, vec![row]);
                let pp = ElementHandle::find_by_accessible_label(&window, "415 pp")
                    .next()
                    .unwrap_or_else(|| panic!("no pp at {width} with {mods:?}"));
                let right = pp.absolute_position().x + pp.size().width;
                assert!(
                    right <= width - 26.0 - 14.0 - 1.0 && pp.size().width >= 99.0,
                    "{width} {mods:?}: the pp ends at {right}"
                );
            }
        }
    }

    #[test]
    fn a_row_and_its_score_show_the_grade_art_of_osu() {
        i_slint_backend_testing::init_no_event_loop();
        let window = table_window(1440.0, vec![score_row("Title", "Insane", &["HD"], "", "")]);
        let state = window.global::<State>();
        state.set_score(ScoreInfo {
            grade: 4,
            rank: "Grade A".into(),
            ..ScoreInfo::default()
        });
        let arts = || {
            ElementHandle::find_by_element_type_name(&window, "GradeArt")
                .map(|art| {
                    (
                        art.accessible_label().unwrap().to_string(),
                        art.size().width,
                        art.size().height,
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(arts(), [("Grade A".to_owned(), 48.0, 24.0)]);
        state.set_score_open(true);
        settle();
        assert_eq!(arts()[1], ("Grade A".to_owned(), 64.0, 32.0));
    }

    #[test]
    fn the_beatmap_header_stands_over_the_titles() {
        i_slint_backend_testing::init_no_event_loop();
        for width in [650.0, 1440.0, 2560.0] {
            let row = score_row("A title", "Insane", &["HD"], "", "");
            let window = table_window(width, vec![row]);
            let x = |label: &str| {
                ElementHandle::find_by_accessible_label(&window, label)
                    .next()
                    .unwrap_or_else(|| panic!("no {label} at {width}"))
                    .absolute_position()
                    .x
            };
            assert_eq!(x("Sort by Beatmap"), x("A title"), "{width}");
        }
    }

    #[test]
    fn a_very_wide_window_keeps_the_rows_readable() {
        i_slint_backend_testing::init_no_event_loop();
        let window = table_window(2560.0, vec![score_row("Title", "Insane", &["HD"], "", "")]);
        let pp = ElementHandle::find_by_accessible_label(&window, "415 pp")
            .next()
            .unwrap();
        let title = ElementHandle::find_by_accessible_label(&window, "Title")
            .next()
            .unwrap();
        let apart = pp.absolute_position().x - title.absolute_position().x;
        assert!(apart < 1150.0, "{apart}");
    }

    #[test]
    fn every_row_of_a_table_writes_its_date_the_same_way() {
        i_slint_backend_testing::init_no_event_loop();
        let long = "3 September 2024 \u{b7} 23:29";
        let short = "3 Sep 2024";
        for (width, shown, hidden) in [(650.0, short, long), (2000.0, long, short)] {
            let window = table_window(
                width,
                vec![
                    score_row("One", "Insane", &["HD"], long, short),
                    score_row(
                        "Two",
                        "A difficulty with quite a long name of its own",
                        &["HD"],
                        long,
                        short,
                    ),
                ],
            );
            let found =
                |label: &str| ElementHandle::find_by_accessible_label(&window, label).count();
            assert_eq!(found(shown), 2, "{width}");
            assert_eq!(found(hidden), 0, "{width}");
        }
    }

    #[test]
    fn a_click_on_a_row_opens_its_score_and_escape_closes_it() {
        i_slint_backend_testing::init_no_event_loop();
        let window = table_window(1440.0, vec![score_row("Title", "Insane", &["HD"], "", "")]);
        let state = window.global::<State>();
        let opened = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = opened.clone();
        state.on_open_score(move |index| seen.borrow_mut().push(index));
        click_label(&window, "Title [Insane]");
        activate(&window, "Title [Insane]");
        assert_eq!(*opened.borrow(), [0, 0]);

        state.set_score(ScoreInfo {
            title: "Title".into(),
            version: "Insane".into(),
            score: "871,349".into(),
            accuracy: "98.65%".into(),
            combo: "774x".into(),
            n100: "2".into(),
            n50: "0".into(),
            misses: "1".into(),
            pp: "415".into(),
            loss: "\u{2212}83.2 pp".into(),
            kept: "osu! kept a play with a score of 942,801 and 331.8 pp".into(),
            beatmap_id: 42,
            ..ScoreInfo::default()
        });
        state.set_score_open(true);
        settle();
        for label in [
            "871,349",
            "774x",
            "osu! kept a play with a score of 942,801 and 331.8 pp",
        ] {
            assert!(
                ElementHandle::find_by_accessible_label(&window, label)
                    .next()
                    .is_some(),
                "no {label}"
            );
        }
        let calls = Rc::new(std::cell::RefCell::new(Vec::new()));
        let map = calls.clone();
        state.on_open_beatmap(move |id| map.borrow_mut().push(id));
        let copied = calls.clone();
        state.on_copy_score(move || copied.borrow_mut().push(-1));
        let pages = Rc::new(std::cell::RefCell::new(Vec::new()));
        let page = pages.clone();
        state.on_open_score_page(move |path| page.borrow_mut().push(path.to_string()));
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "View score").count(),
            0
        );
        activate(&window, "Open map");
        activate(&window, "Copy");
        assert_eq!(*calls.borrow(), [42, -1]);
        state.set_score(ScoreInfo {
            title: "Title".into(),
            page: "osu/4973600436".into(),
            ..ScoreInfo::default()
        });
        settle();
        activate(&window, "View score");
        assert_eq!(*pages.borrow(), ["osu/4973600436"]);
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Open map").count(),
            0
        );
        press(&window, Key::Escape);
        assert!(!state.get_score_open());
    }

    #[test]
    fn the_ticks_of_lost_plays_stand_over_the_list_and_only_for_statuses_it_has() {
        i_slint_backend_testing::init_no_event_loop();
        for width in [650.0, 1440.0] {
            let window = table_window(width, vec![score_row("Title", "Insane", &["HD"], "", "")]);
            let state = window.global::<State>();
            let count =
                |label: &str| ElementHandle::find_by_accessible_label(&window, label).count();
            state.set_lost_ranked(237);
            settle();
            assert_eq!(count("Ranked \u{b7} 237"), 0, "one status needs no ticks");
            state.set_lost_loved(35);
            settle();
            assert_eq!(count("Ranked \u{b7} 237"), 1, "{width}");
            assert_eq!(count("Loved \u{b7} 35"), 1);
            assert_eq!(count("Unranked \u{b7} 0"), 0);
            let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
            let picked = seen.clone();
            state.on_pick_status(move |status, on| picked.borrow_mut().push((status, on)));
            click_label(&window, "Loved \u{b7} 35");
            activate_as(&window, "Ranked \u{b7} 237", AccessibleRole::Checkbox);
            assert_eq!(*seen.borrow(), [(1, false), (0, false)]);
            let tick = ElementHandle::find_by_accessible_label(&window, "Loved \u{b7} 35")
                .next()
                .unwrap();
            let row = ElementHandle::find_by_accessible_label(&window, "Title [Insane]")
                .next()
                .unwrap();
            assert!(tick.absolute_position().y + tick.size().height <= row.absolute_position().y);
            state.set_tab(1);
            settle();
            assert_eq!(
                count("Loved \u{b7} 35"),
                0,
                "the Potential Top has no ticks"
            );
        }
    }

    #[test]
    fn an_empty_list_shows_its_reason_and_the_tabs_their_counts() {
        i_slint_backend_testing::init_no_event_loop();
        let window = table_window(1440.0, Vec::new());
        let state = window.global::<State>();
        state.set_has_top(true);
        state.set_empty_title("No lost plays".into());
        state.set_empty_text("No replays from before 9 October 2024".into());
        state.set_tab_labels(ModelRc::new(VecModel::from(vec![
            "Lost plays \u{b7} 337".into(),
            "Potential Top \u{b7} 200".into(),
        ])));
        state.set_scan_player("mrekk".into());
        settle();
        for label in [
            "No lost plays",
            "No replays from before 9 October 2024",
            "Lost scores: Lost plays \u{b7} 337",
            "Lost scores: Potential Top \u{b7} 200",
            "mrekk",
        ] {
            assert!(
                ElementHandle::find_by_accessible_label(&window, label).count() > 0,
                "{label}"
            );
        }
        let heads = || ElementHandle::find_by_accessible_label(&window, "Sort by Beatmap").count();
        assert_eq!(heads(), 0, "an empty list has no columns");
        state.set_empty_title("".into());
        state.set_scan_player("".into());
        settle();
        assert_eq!(heads(), 1);
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "mrekk").count(),
            0
        );
    }

    #[test]
    fn the_sheet_of_a_lost_play_draws_the_arrow_of_the_loss() {
        i_slint_backend_testing::init_no_event_loop();
        let window = table_window(1440.0, vec![score_row("Title", "Insane", &["HD"], "", "")]);
        let state = window.global::<State>();
        let arrows =
            || ElementHandle::find_by_element_id(&window, "ScoreSheet::loss-arrow").count();
        state.set_score_open(true);
        settle();
        assert_eq!(arrows(), 0);
        state.set_score(ScoreInfo {
            loss: "\u{2212}83.2 pp".into(),
            ..ScoreInfo::default()
        });
        settle();
        assert_eq!(arrows(), 1);
    }

    #[test]
    fn the_foot_of_the_top_ends_before_its_edge_at_every_width() {
        i_slint_backend_testing::init_no_event_loop();
        let pair = |label: &str, value: &str, tail: &str| FootItem {
            label: label.into(),
            value: value.into(),
            tail: tail.into(),
            tone: 0,
        };
        for width in [650.0, 1300.0, 1366.0, 1440.0, 1500.0, 1600.0, 2000.0] {
            let window = table_window(width, vec![score_row("Title", "Insane", &["HD"], "", "")]);
            let state = window.global::<State>();
            state.set_tab(1);
            state.set_foot(ModelRc::new(VecModel::from(vec![
                pair("Now", "18,479 pp", ""),
                pair("With lost plays", "18,533 pp", ""),
                pair("Gain", "+154.2 pp", ""),
                pair("Accuracy", "98.52% \u{2192}", "98.41%"),
                pair("Lost plays in your top", "155", ""),
            ])));
            settle();
            let edge = ElementHandle::find_by_element_id(&window, "ResultsPanel::foot-card")
                .map(|card| card.absolute_position().x + card.size().width)
                .fold(0.0, f32::max);
            assert!(edge > 0.0, "{width}");
            for label in ["98.41%", "155"] {
                let end = ElementHandle::find_by_accessible_label(&window, label)
                    .map(|text| text.absolute_position().x + text.size().width)
                    .fold(0.0, f32::max);
                assert!(
                    end > 0.0 && end <= edge - 14.0,
                    "{width} {label}: {end} of {edge}"
                );
            }
        }
    }

    #[test]
    fn lost_plays_can_be_ordered_by_pp_or_by_pp_lost() {
        i_slint_backend_testing::init_no_event_loop();
        let window = table_window(1440.0, vec![score_row("Title", "Insane", &["HD"], "", "")]);
        let state = window.global::<State>();
        state.set_lost_ranked(1);
        settle();
        let orders = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = orders.clone();
        state.on_order_lost(move |index| seen.borrow_mut().push(index));
        activate(&window, "Order: Most pp lost");
        activate(&window, "Order: Highest pp");
        assert_eq!(*orders.borrow(), [1, 0]);
        state.set_tab(1);
        settle();
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Order: Most pp lost").count(),
            0
        );
    }

    #[test]
    fn the_controls_above_the_rows_end_where_the_rows_end() {
        i_slint_backend_testing::init_no_event_loop();
        let window = table_window(2560.0, vec![score_row("Title", "Insane", &["HD"], "", "")]);
        window.global::<State>().set_lost_ranked(1);
        settle();
        let right = |label: &str| {
            let found = ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap_or_else(|| panic!("no {label}"));
            found.absolute_position().x + found.size().width
        };
        let rows = right("415 pp");
        for label in ["Order: Most pp lost", "Search in the table (Ctrl+F)"] {
            let end = right(label);
            assert!(
                (end - rows).abs() < 24.0,
                "{label} ends at {end}, rows at {rows}"
            );
        }
    }

    #[test]
    fn the_source_bar_says_what_it_counts_and_explains_practice() {
        i_slint_backend_testing::init_no_event_loop();
        let window = table_window(2560.0, vec![score_row("Title", "Insane", &["HD"], "", "")]);
        let state = window.global::<State>();
        let chip = |index: i32, label: &str, on: bool, tip: &str| SourceChip {
            apart: false,
            index,
            label: label.into(),
            on,
            about: if tip.is_empty() {
                "".into()
            } else {
                format!("What are {} plays?", label.to_lowercase()).into()
            },
            tip: tip.into(),
        };
        state.set_chips(ModelRc::new(VecModel::from(vec![
            chip(2, "Loved", true, ""),
            chip(4, "Practice", false, "Plays on maps made for training"),
        ])));
        state.set_tab(2);
        settle();
        let found = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap_or_else(|| panic!("no {label}"))
        };
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Count:").count(),
            0
        );
        let practice = found("Practice");
        assert_eq!(practice.accessible_checked(), Some(false));
        let hint = found("What are practice plays?");
        assert_eq!(
            hint.accessible_description().as_deref(),
            Some("Plays on maps made for training")
        );
        let right = |element: &ElementHandle| element.absolute_position().x + element.size().width;
        let bar = ElementHandle::find_by_element_type_name(&window, "SourceBar")
            .next()
            .unwrap();
        let rows = right(&found("415 pp"));
        assert!(
            (right(&bar) - rows).abs() < 24.0,
            "bar ends at {}, rows at {rows}",
            right(&bar)
        );
        let toggled = Rc::new(std::cell::Cell::new(-1));
        let seen = toggled.clone();
        state.on_toggle_source(move |index| seen.set(index));
        practice.invoke_accessible_default_action();
        assert_eq!(toggled.get(), 4);
    }

    #[test]
    fn every_source_switch_fits_the_narrowest_window_in_line() {
        i_slint_backend_testing::init_no_event_loop();
        let window = table_window(650.0, vec![score_row("Title", "Insane", &["HD"], "", "")]);
        let state = window.global::<State>();
        let chips: Vec<SourceChip> = ["Loved", "Unranked", "Practice", "Lost"]
            .iter()
            .enumerate()
            .map(|(index, label)| SourceChip {
                apart: false,
                index: index as i32,
                label: (*label).into(),
                on: true,
                about: if *label == "Practice" {
                    "What are practice plays?".into()
                } else {
                    "".into()
                },
                tip: if *label == "Practice" {
                    "Training".into()
                } else {
                    "".into()
                },
            })
            .collect();
        state.set_chips(ModelRc::new(VecModel::from(chips)));
        state.set_tab(2);
        settle();
        let bar = ElementHandle::find_by_element_type_name(&window, "SourceBar")
            .next()
            .unwrap();
        let hint = ElementHandle::find_by_accessible_label(&window, "What are practice plays?")
            .next()
            .unwrap();
        let practice = ElementHandle::find_by_accessible_label(&window, "Practice")
            .next()
            .unwrap();
        let end = |element: &ElementHandle| element.absolute_position().x + element.size().width;
        assert!(
            end(&hint) <= end(&bar) - 6.0,
            "hint ends at {}, bar at {}",
            end(&hint),
            end(&bar)
        );
        let middle =
            |element: &ElementHandle| element.absolute_position().y + element.size().height / 2.0;
        assert!(
            (middle(&hint) - middle(&practice)).abs() < 1.5,
            "{} {}",
            middle(&hint),
            middle(&practice)
        );
    }

    #[test]
    fn the_box_and_the_words_of_a_tick_fill_the_place_that_answers_the_pointer() {
        i_slint_backend_testing::init_no_event_loop();
        let window = table_window(1440.0, vec![score_row("Title", "Insane", &["HD"], "", "")]);
        let state = window.global::<State>();
        state.set_chips(ModelRc::new(VecModel::from(vec![SourceChip {
            index: 2,
            label: "Loved".into(),
            on: true,
            ..Default::default()
        }])));
        state.set_tab(2);
        settle();
        let bar = ElementHandle::find_by_element_type_name(&window, "SourceBar")
            .next()
            .unwrap();
        let inside = |element: &ElementHandle| {
            let (a, b) = (element.absolute_position(), bar.absolute_position());
            a.y >= b.y && a.y + element.size().height <= b.y + bar.size().height
        };
        let ticks: Vec<_> = ElementHandle::find_by_element_type_name(&window, "LabeledTick")
            .filter(inside)
            .collect();
        assert_eq!(ticks.len(), 1);
        let body = ElementHandle::find_by_element_id(&window, "LabeledTick::body")
            .find(|element| inside(element))
            .unwrap();
        assert!(
            (ticks[0].absolute_position().x - bar.absolute_position().x).abs() < 0.6,
            "the ticks start where the list starts"
        );
        assert_eq!(bar.size().height, 26.0);
        let (tick_left, body_left) = (ticks[0].absolute_position().x, body.absolute_position().x);
        assert!(
            (tick_left - body_left).abs() < 0.6,
            "{tick_left} {body_left}"
        );
        let right = |element: &ElementHandle| element.absolute_position().x + element.size().width;
        assert!((right(&ticks[0]) - right(&body)).abs() < 0.6);
        let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
        let toggled = seen.clone();
        state.on_toggle_source(move |index| toggled.borrow_mut().push(index));
        ticks[0].mock_single_click(PointerEventButton::Left);
        settle();
        assert_eq!(*seen.borrow(), [2]);
    }

    #[test]
    fn a_practice_row_is_marked_once_by_its_status_mark() {
        i_slint_backend_testing::init_no_event_loop();
        let mut practice = score_row("Drill", "practice", &[], "3 September 2024", "3 Sep 2024");
        practice.practice = true;
        let window = table_window(
            1440.0,
            vec![practice, score_row("Song", "Insane", &[], "", "")],
        );
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "practice play").count(),
            0
        );
    }

    #[test]
    fn the_unranked_tile_says_to_scan_again_only_when_that_would_help() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_connected(true);
        state.set_has_results(true);
        state.set_history_ready(true);
        state.set_maps_ready(true);
        let shown = |label: &str| ElementHandle::find_by_accessible_label(&window, label).count();
        settle();
        assert_eq!((shown("scan again"), shown("none played")), (1, 0));
        assert_eq!(shown("New"), 1, "an earlier scan shows Unranked PP as new");
        state.set_extras_counted(true);
        settle();
        assert_eq!((shown("scan again"), shown("none played")), (0, 1));
        assert_eq!(shown("New"), 0);
        state.set_has_extras(true);
        settle();
        assert_eq!((shown("scan again"), shown("none played")), (0, 0));
        assert_eq!(shown("New"), 0);
    }

    #[test]
    fn a_scan_without_milestones_says_to_scan_again_on_its_tile() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_connected(true);
        state.set_has_results(true);
        state.set_has_extras(true);
        state.set_maps_ready(true);
        state.set_history_ready(false);
        settle();
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "scan again").count(),
            1
        );
        state.set_history_busy(true);
        settle();
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "scan again").count(),
            0
        );
    }

    #[test]
    fn the_lost_scores_panel_carries_its_name() {
        i_slint_backend_testing::init_no_event_loop();
        let window = table_window(1440.0, Vec::new());
        assert!(
            ElementHandle::find_by_accessible_label(&window, "Lost scores")
                .any(|element| element.accessible_role() == Some(AccessibleRole::Text))
        );
    }

    #[test]
    fn the_buttons_work_from_the_keyboard_alone() {
        let (window, calls) = keyboard_window();
        record_more(&window, &calls);
        let state = window.global::<State>();
        state.set_connected(true);
        state.set_logged_in(true);
        state.set_has_results(true);
        settle();
        let reach = |wanted: &'static str| {
            for _ in 0..40 {
                press(&window, Key::Tab);
                let before = calls.borrow().len();
                press_text(&window, " ");
                settle();
                let fired = calls.borrow().get(before).copied();
                if fired == Some(wanted) {
                    return true;
                }
                state.set_confirm_open(false);
                state.set_feature(1);
                state.set_scans_open(false);
                settle();
            }
            false
        };
        assert!(reach("open-about"), "Tab and Space never reach About");
        assert!(reach("start-scan"), "Tab and Space never reach Start scan");
        state.set_about_open(true);
        settle();
        calls.borrow_mut().clear();
        for _ in 0..12 {
            press(&window, Key::Tab);
            press_text(&window, " ");
            settle();
        }
        assert!(
            !calls.borrow().contains(&"start-scan"),
            "the keyboard reaches the window behind a sheet"
        );
        assert!(calls.borrow().contains(&"close-about"));
    }

    fn press_text(window: &MainWindow, text: &str) {
        for event in [
            WindowEvent::KeyPressed { text: text.into() },
            WindowEvent::KeyReleased { text: text.into() },
        ] {
            window.window().dispatch_event(event);
        }
    }

    #[test]
    fn the_results_controls_work_without_a_mouse() {
        let (window, calls) = results_window();
        record_more(&window, &calls);
        let state = window.global::<State>();
        show_pictures(&state, false);
        settle();
        activate(&window, "Back");
        state.set_has_top(true);
        settle();
        for label in ["Lost scores: Potential Top", "Lost scores: Lost plays"] {
            activate(&window, label);
        }
        activate(&window, "Sort by Mods");
        state.set_scans(ModelRc::new(VecModel::from(vec![
            SharedString::from("3 September 2024 \u{b7} 23:39"),
            SharedString::from("28 August 2024 \u{b7} 18:02"),
        ])));
        state.set_scans_open(true);
        settle();
        activate(&window, "28 August 2024 \u{b7} 18:02");
        state.set_scans_open(true);
        settle();
        activate(&window, "Delete older scans");
        state.set_scans_open(true);
        settle();
        activate(&window, "Open the scan folder");
        assert_eq!(
            *calls.borrow(),
            [
                "back",
                "tab-1",
                "tab-0",
                "sort-mods",
                "select-scan-1",
                "delete-older-scans",
                "open-scan-folder"
            ]
        );
    }

    #[test]
    fn the_scan_menu_opens_with_one_scan_and_opens_its_folder() {
        let (window, calls) = results_window();
        let state = window.global::<State>();
        ElementHandle::find_by_element_type_name(&window, "ScanSelector")
            .next()
            .unwrap()
            .mock_single_click(PointerEventButton::Left);
        settle();
        assert!(state.get_scans_open());
        click_label(&window, "Open the scan folder");
        assert!(!state.get_scans_open());
        assert_eq!(*calls.borrow(), ["open-scan-folder"]);
    }

    #[test]
    fn control_f_opens_the_search_over_the_results() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_show_results(true);
        settle();
        let control = SharedString::from(Key::Control);
        window.window().dispatch_event(WindowEvent::KeyPressed {
            text: control.clone(),
        });
        for event in [
            WindowEvent::KeyPressed { text: "f".into() },
            WindowEvent::KeyReleased { text: "f".into() },
            WindowEvent::KeyReleased { text: control },
        ] {
            window.window().dispatch_event(event);
        }
        assert!(state.get_search_open());
    }

    fn control_f(window: &MainWindow) {
        let control = SharedString::from(Key::Control);
        window.window().dispatch_event(WindowEvent::KeyPressed {
            text: control.clone(),
        });
        for event in [
            WindowEvent::KeyPressed { text: "f".into() },
            WindowEvent::KeyReleased { text: "f".into() },
            WindowEvent::KeyReleased { text: control },
        ] {
            window.window().dispatch_event(event);
        }
    }

    #[test]
    fn control_f_leaves_history_in_the_right_column_alone() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        window.window().set_size(LogicalSize::new(1400.0, 800.0));
        state.set_has_results(true);
        state.set_feature(2);
        settle();
        control_f(&window);
        assert!(!state.get_search_open());
        state.set_feature(1);
        settle();
        control_f(&window);
        assert!(state.get_search_open());
    }

    fn history_with_one_first(state: &State<'_>) {
        state.set_has_results(true);
        state.set_history_ready(true);
        state.set_chart_medals(ModelRc::new(VecModel::from(vec![ChartMedal {
            x: 0.5,
            y: 0.5,
            text: "100".into(),
            map: "Song [Insane]".into(),
            beatmap_id: 5,
            ..Default::default()
        }])));
        state.set_history_lanes(lanes_of_cards(vec![ShareMilestonePlay {
            title: "Song".into(),
            version: "Insane".into(),
            beatmap_id: 5,
            ..Default::default()
        }]));
    }

    fn lanes_of_cards(cards: Vec<ShareMilestonePlay>) -> ModelRc<ShareMilestoneLane> {
        ModelRc::new(VecModel::from(
            cards
                .into_iter()
                .map(|card| ShareMilestoneLane {
                    pp: "100".into(),
                    lines: i32::from(!card.note.is_empty()),
                    plays: ModelRc::new(VecModel::from(vec![card])),
                })
                .collect::<Vec<_>>(),
        ))
    }

    #[test]
    fn the_window_says_things_in_the_plain_words_of_the_audit() {
        i_slint_backend_testing::init_no_event_loop();
        let shown = |window: &MainWindow, label: &str| {
            ElementHandle::find_by_accessible_label(window, label).count()
        };
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(650.0, 800.0));
        let state = window.global::<State>();
        settle();
        assert_eq!(shown(&window, "Log in to scan"), 1);
        state.set_connected(true);
        settle();
        assert_eq!(shown(&window, "Loading your profile\u{2026}"), 1);

        let mut waiting = score_row("Waiting", "Insane", &[], "", "");
        waiting.replay = 3;
        let mut sent = score_row("Sent", "Insane", &[], "", "");
        sent.replay = 4;
        let table = table_window(1440.0, vec![waiting, sent]);
        let state = table.global::<State>();
        assert_eq!(shown(&table, "replay uploading"), 1);
        assert_eq!(shown(&table, "replay"), 1);
        state.set_search_open(true);
        settle();
        assert_eq!(shown(&table, "Search maps\u{2026}"), 1);

        let lanes = milestones_window(1440.0, 900.0);
        lanes
            .global::<State>()
            .set_history_lanes(lanes_of_cards(vec![ShareMilestonePlay {
                ring: 3,
                ..Default::default()
            }]));
        settle();
        assert_eq!(shown(&lanes, "nothing holds it today"), 1);
    }

    #[test]
    fn the_history_switch_maps_and_medals_work_without_a_mouse() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        let opened = calls.clone();
        state.on_open_map(move |id| {
            opened
                .borrow_mut()
                .push(if id == 5 { "map" } else { "other map" })
        });
        history_with_one_first(&state);
        state.set_feature(2);
        settle();
        activate(&window, "Open Song [Insane] on osu!");
        activate(&window, "100 pp: Song [Insane]");
        assert_eq!(*calls.borrow(), ["map", "map"]);
    }

    #[test]
    fn a_milestone_opens_its_score_by_click_key_and_chart_mark_and_copies_by_right_click() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
        let opened = seen.clone();
        state.on_open_milestone(move |sheet| opened.borrow_mut().push(("open", sheet)));
        let copied = seen.clone();
        state.on_copy_milestone(move |sheet| copied.borrow_mut().push(("copy", sheet)));
        let maps = seen.clone();
        state.on_open_map(move |id| maps.borrow_mut().push(("map", id)));
        history_with_one_first(&state);
        state.set_history_lanes(lanes_of_cards(vec![ShareMilestonePlay {
            title: "Song".into(),
            version: "Insane".into(),
            beatmap_id: 5,
            sheet: 3,
            ..Default::default()
        }]));
        state.set_chart_medals(ModelRc::new(VecModel::from(vec![ChartMedal {
            x: 40.0,
            y: 40.0,
            text: "100".into(),
            map: "Song [Insane]".into(),
            beatmap_id: 5,
            sheet: 3,
            ..Default::default()
        }])));
        state.set_feature(2);
        reveal_the_chart(&window);
        click_label(&window, "Song [Insane]");
        activate(&window, "Song [Insane]");
        activate(&window, "100 pp: Song [Insane]");
        ElementHandle::find_by_accessible_label(&window, "Song [Insane]")
            .next()
            .unwrap()
            .mock_single_click(PointerEventButton::Right);
        settle();
        assert_eq!(
            *seen.borrow(),
            [("open", 3), ("open", 3), ("open", 3), ("copy", 3)]
        );
        press(&window, Key::Backtab);
        press_text(&window, " ");
        settle();
        assert_eq!(seen.borrow().last(), Some(&("open", 3)));
    }

    #[test]
    fn a_sheet_without_a_status_shows_no_status_and_names_its_unit() {
        i_slint_backend_testing::init_no_event_loop();
        let window = table_window(1440.0, vec![score_row("Title", "Insane", &["HD"], "", "")]);
        let state = window.global::<State>();
        state.set_score(ScoreInfo {
            title: "Title".into(),
            pp: "8.25".into(),
            unit: "\u{2605}".into(),
            ..ScoreInfo::default()
        });
        state.set_score_open(true);
        settle();
        let count = |label: &str| ElementHandle::find_by_accessible_label(&window, label).count();
        assert_eq!(count("8.25"), 1);
        assert_eq!(count("\u{2605}"), 1);
        let marks = || ElementHandle::find_by_element_type_name(&window, "StatusMark").count();
        let before = marks();
        state.set_score(ScoreInfo {
            title: "Title".into(),
            status_tip: "Loved".into(),
            status_icon: 2,
            unit: "pp".into(),
            ..ScoreInfo::default()
        });
        settle();
        assert_eq!(marks(), before + 1);
        assert_eq!(count("\u{2605}"), 0);
    }

    #[test]
    fn a_card_shows_its_note_inside_the_card() {
        i_slint_backend_testing::init_no_event_loop();
        let window = milestones_window(1440.0, 900.0);
        let state = window.global::<State>();
        state.set_history_lanes(lanes_of_cards(vec![ShareMilestonePlay {
            title: "Song".into(),
            version: "Insane".into(),
            note: "deleted by osu!".into(),
            beatmap_id: 5,
            ..Default::default()
        }]));
        settle();
        let found = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .unwrap_or_else(|| panic!("no {label}"))
        };
        let note = found("deleted by osu!");
        let card = ElementHandle::find_by_element_type_name(&window, "MilestoneCard")
            .next()
            .unwrap();
        let end = note.absolute_position().y + note.size().height;
        assert!(end <= card.absolute_position().y + card.size().height);
        let top = found("Song").absolute_position().y;
        assert!(top >= card.absolute_position().y);
    }

    fn reveal_the_chart(window: &MainWindow) {
        assert_eq!(
            ElementHandle::find_by_element_type_name(window, "HistoryChart").count(),
            1
        );
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(700));
    }

    #[test]
    fn the_words_next_to_a_star_tick_toggle_it_too() {
        i_slint_backend_testing::init_no_event_loop();
        let window = milestones_window(1440.0, 900.0);
        let state = window.global::<State>();
        state.set_history_view(2);
        state.set_history_star_kinds(ModelRc::new(VecModel::from(vec!["Pass".into()])));
        state.set_has_loved_stars(true);
        let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
        let picked = seen.clone();
        state.on_stars_loved_picked(move |on| picked.borrow_mut().push(on));
        settle();
        let tick = ElementHandle::find_by_element_type_name(&window, "LabeledTick")
            .next()
            .expect("the tick is shown");
        assert!(tick.size().width > 60.0);
        tick.mock_single_click(PointerEventButton::Left);
        settle();
        click_label(&window, "With Loved");
        assert_eq!(*seen.borrow(), [true, true]);
    }

    #[test]
    fn every_star_tick_fits_the_window_and_answers() {
        i_slint_backend_testing::init_no_event_loop();
        for width in [650.0, 900.0, 1440.0] {
            let window = milestones_window(width, 900.0);
            let state = window.global::<State>();
            state.set_history_view(2);
            let kinds: Vec<slint::SharedString> =
                ["Pass", "Full combo", "Perfect"].map(Into::into).to_vec();
            state.set_history_star_kinds(ModelRc::new(VecModel::from(kinds)));
            state.set_has_strict_stars(true);
            state.set_has_loved_stars(true);
            state.set_has_unranked_stars(true);
            let seen = Rc::new(std::cell::Cell::new(false));
            let picked = seen.clone();
            state.on_stars_unranked_picked(move |on| picked.set(on));
            settle();
            let ticks: Vec<ElementHandle> =
                ElementHandle::find_by_element_type_name(&window, "LabeledTick").collect();
            assert_eq!(ticks.len(), 3, "{width}");
            for tick in &ticks {
                let end = tick.absolute_position().x + tick.size().width;
                assert!(end <= width - 16.0, "ends at {end} of {width}");
            }
            let kinds = ElementHandle::find_by_element_type_name(&window, "StarChoices")
                .next()
                .unwrap()
                .query_descendants()
                .match_type_name("Segments")
                .find_all();
            assert_eq!(kinds.len(), 1);
            let shown: Vec<&ElementHandle> = ticks.iter().chain(&kinds).collect();
            for (at, one) in shown.iter().enumerate() {
                for two in &shown[at + 1..] {
                    let (a, b) = (one.absolute_position(), two.absolute_position());
                    let aside = a.x + one.size().width <= b.x || b.x + two.size().width <= a.x;
                    let apart = a.y + one.size().height <= b.y || b.y + two.size().height <= a.y;
                    assert!(
                        aside || apart,
                        "at {width}: {a:?} {:?} and {b:?} {:?}",
                        one.size(),
                        two.size()
                    );
                }
            }
            click_label(&window, "With Unranked");
            assert!(seen.get(), "{width}");
        }
    }

    #[test]
    fn the_facts_of_the_profile_stand_side_by_side_or_one_under_another() {
        i_slint_backend_testing::init_no_event_loop();
        let count = |label: &str, count: i32, share: f32| crate::CountItem {
            label: label.into(),
            count: count.to_string().into(),
            share,
        };
        for (width, beside) in [(1440.0, true), (650.0, false)] {
            let window = milestones_window(width, 1200.0);
            let state = window.global::<State>();
            state.set_history_ready(false);
            state.set_history_gone("No replays of mrekk in this folder".into());
            state.set_profile_ready(true);
            state.set_profile_stats(ModelRc::new(VecModel::from(vec![crate::KpiItem {
                value: "2016".into(),
                label: "playing since".into(),
                ..Default::default()
            }])));
            state.set_profile_by_pp(ModelRc::new(VecModel::from(vec![
                count("1,600\u{2013}1,699", 1, 0.25),
                count("1,500\u{2013}1,599", 4, 1.0),
            ])));
            state.set_profile_by_year(ModelRc::new(VecModel::from(vec![
                count("2021", 2, 1.0),
                count("2022", 0, 0.0),
            ])));
            state.set_profile_top_note("4 plays".into());
            settle();
            let at = |label: &str| {
                ElementHandle::find_by_accessible_label(&window, label)
                    .next()
                    .unwrap_or_else(|| panic!("no {label} at {width}"))
                    .absolute_position()
            };
            let (pp, year) = (at("Top plays by pp"), at("Top plays by year"));
            assert_eq!(pp.y == year.y, beside, "{width}: {pp:?} {year:?}");
            assert!(at("1,600\u{2013}1,699").y < at("1,500\u{2013}1,599").y);
            assert!(at("No replays of mrekk in this folder").y < at("From the osu! profile").y);
            let bars: Vec<f32> = ElementHandle::find_by_element_id(&window, "CountBars::bar")
                .map(|bar| bar.size().width)
                .collect();
            assert_eq!(bars.len(), 4);
            let lists: Vec<f32> = ElementHandle::find_by_element_type_name(&window, "CountBars")
                .map(|list| list.size().width)
                .collect();
            assert_eq!(lists.len(), 2);
            assert!((lists[0] - lists[1]).abs() < 0.5, "{width}: {lists:?}");
            assert!((bars[0] / bars[1] - 0.25).abs() < 0.02, "{bars:?}");
            assert_eq!(bars[3], 0.0);
            let starts: Vec<f32> = ElementHandle::find_by_element_id(&window, "CountBars::bar")
                .map(|bar| bar.absolute_position().x)
                .collect();
            let lists: Vec<f32> = ElementHandle::find_by_element_type_name(&window, "CountBars")
                .map(|list| list.absolute_position().x)
                .collect();
            assert!(
                starts[0] - lists[0] >= 120.0,
                "the ranges of pp have room: {starts:?} {lists:?}"
            );
            assert!(
                starts[2] - lists[1] < 100.0,
                "the years keep their place: {starts:?} {lists:?}"
            );
        }
    }

    #[test]
    fn pointing_at_a_medal_shows_its_map_card() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        history_with_one_first(&state);
        state.set_feature(2);
        reveal_the_chart(&window);
        let medal = ElementHandle::find_by_accessible_label(&window, "100 pp: Song [Insane]")
            .next()
            .unwrap();
        let corner = medal.absolute_position();
        let size = medal.size();
        window.window().dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(
                corner.x + size.width / 2.0,
                corner.y + size.height / 2.0,
            ),
        });
        settle();
        assert!(state.get_medal_card_show());
        assert_eq!(state.get_medal_card_map(), "Song [Insane]");
        window.window().dispatch_event(WindowEvent::PointerMoved {
            position: LogicalPosition::new(1.0, 1.0),
        });
        settle();
        assert!(!state.get_medal_card_show());
    }

    #[test]
    fn hovering_the_chart_moves_nothing_and_shows_the_day_next_to_the_pointer() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(1500.0, 900.0));
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_history_ready(true);
        state.set_feature(2);
        state.set_chart_path("M 50 100 L 800 50".into());
        settle();
        let plays = || {
            ElementHandle::find_by_accessible_label(&window, "Milestones: Plays")
                .next()
                .unwrap()
                .absolute_position()
        };
        let before = plays();
        state.set_chart_hover_when("30 Sep 2022 \u{b7} Speed accuracy scaling".into());
        state.set_chart_hover_pp("6,656 pp".into());
        state.set_chart_hover_x(400.0);
        state.set_chart_hover_y(80.0);
        settle();
        assert_eq!(plays(), before);
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "6,656 pp").count(),
            1
        );
    }

    fn milestones_window(width: f32, height: f32) -> MainWindow {
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(width, height));
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_history_ready(true);
        state.set_feature(2);
        settle();
        window
    }

    #[test]
    fn the_chart_names_as_many_marks_as_fit() {
        i_slint_backend_testing::init_no_event_loop();
        let shown = |width: f32, plays: &str| {
            let window = milestones_window(width, 900.0);
            let state = window.global::<State>();
            let mark = || ModelRc::new(VecModel::from(vec![super::ShareMark::default()]));
            state.set_chart_firsts(mark());
            state.set_chart_again(mark());
            state.set_chart_plays(plays.into());
            settle();
            ElementHandle::find_by_element_type_name(&window, "ChartKey").count()
        };
        assert_eq!(shown(1440.0, ""), 3);
        assert_eq!(shown(1440.0, "M 0 0"), 3);
        assert_eq!(shown(2048.0, "M 0 0"), 4);
        assert_eq!(shown(650.0, ""), 2);
    }

    #[test]
    fn a_tall_window_shows_the_milestones_to_their_last_row() {
        i_slint_backend_testing::init_no_event_loop();
        let window = milestones_window(1440.0, 1800.0);
        let state = window.global::<State>();
        state.set_rework_title("Reworks took 597 pp from you".into());
        state.set_rework_note(
            "3 helped, 7 hurt \u{b7} worst: Aim and rhythm rework \u{2212}432\nYour plays score most by the Angles and streams formula (Feb 2019): 9,053 pp, 559 more than by today's. Formulas marked \u{2248} are estimates and left out.".into(),
        );
        state.set_rework_bars(ModelRc::new(VecModel::from(
            (0..15)
                .map(|index| BarItem {
                    label: format!("rework {index}").into(),
                    pp: "9,000 pp".into(),
                    divider: if index == 11 { "Estimates" } else { "" }.into(),
                    ..BarItem::default()
                })
                .collect::<Vec<_>>(),
        )));
        state.set_history_view(1);
        settle();
        let last = ElementHandle::find_by_accessible_label(&window, "rework 14")
            .next()
            .unwrap();
        let end = last.absolute_position().y + last.size().height;
        let panel = ElementHandle::find_by_element_type_name(&window, "HistoryPanel")
            .next()
            .unwrap();
        let shown = ElementHandle::find_by_element_type_name(&window, "Flickable")
            .map(|flick| flick.absolute_position().y + flick.size().height)
            .fold(0.0_f32, f32::max);
        assert!(end < panel.size().height);
        assert!(
            shown >= end,
            "the list ends at {shown}, its last row at {end}"
        );
    }

    #[test]
    fn the_narrowest_window_keeps_the_milestones_under_their_heading() {
        i_slint_backend_testing::init_no_event_loop();
        let window = milestones_window(650.0, 800.0);
        let state = window.global::<State>();
        state.set_history_kpis(ModelRc::new(VecModel::from(vec![KpiItem {
            label: "playing since".into(),
            value: "2016".into(),
            note: "".into(),
            tone: 0,
        }])));
        state.set_chart_path("M 50 100 L 500 50".into());
        state.set_history_lanes(lanes_of_cards(vec![ShareMilestonePlay::default()]));
        settle();
        let left = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .find(|element| element.accessible_role() == Some(AccessibleRole::Text))
                .unwrap_or_else(|| panic!("no {label}"))
                .absolute_position()
                .x
        };
        assert_eq!(left("Milestones"), 26.0);
        assert_eq!(left("2016"), 26.0);
        let legend = ElementHandle::find_by_accessible_label(&window, "by today's formula")
            .next()
            .unwrap();
        assert!(legend.absolute_position().x + legend.size().width <= 624.0);
    }

    #[test]
    fn history_forgets_an_old_hover_when_it_opens() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        history_with_one_first(&state);
        state.set_chart_hover_x(0.4);
        state.set_medal_card_show(true);
        state.set_feature(2);
        settle();
        assert_eq!(state.get_chart_hover_x(), -1.0);
        assert!(!state.get_medal_card_show());
    }

    #[test]
    fn marked_firsts_are_named_in_words() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        history_with_one_first(&state);
        state.set_feature(2);
        settle();
        let note = "deleted by osu! \u{b7} from the osu! profile \u{b7} earlier: 18 Aug 2024";
        state.set_history_lanes(lanes_of_cards(vec![ShareMilestonePlay {
            title: "Song".into(),
            version: "Insane".into(),
            beatmap_id: 5,
            note: note.into(),
            ..Default::default()
        }]));
        settle();
        let card: Vec<_> =
            ElementHandle::find_by_accessible_label(&window, "Open Song [Insane] on osu!")
                .collect();
        assert_eq!(card.len(), 1);
        assert_eq!(card[0].accessible_description().as_deref(), Some(note));
    }

    #[test]
    fn history_hides_sections_with_nothing_to_show() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_history_ready(true);
        state.set_rework_title("Reworks gave you 0 pp".into());
        state.set_feature(2);
        settle();
        let shown = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .is_some()
        };
        assert!(!shown("Reworks gave you 0 pp"));
        assert!(!shown("Total pp milestones, as your profile showed them"));
        state.set_rework_bars(ModelRc::new(VecModel::from(vec![BarItem {
            label: "Nov 2021 \u{b7} The big rework".into(),
            ..Default::default()
        }])));
        settle();
        assert!(!shown("Reworks gave you 0 pp"), "reworks belong to Account");
        state.set_history_view(1);
        settle();
        assert!(shown("Reworks gave you 0 pp"));
    }

    #[test]
    fn the_picked_sources_are_told_to_screen_readers() {
        let (window, _calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_has_extras(true);
        state.set_show_results(true);
        state.set_tab(3);
        state.set_chips(chips(&[(2, "Loved", false), (4, "Practice", true)]));
        settle();
        let checked = |label: &str| {
            ElementHandle::find_by_accessible_label(&window, label)
                .next()
                .and_then(|element| element.accessible_checked())
        };
        assert_eq!(checked("Practice"), Some(true));
        assert_eq!(checked("Loved"), Some(false));
    }

    #[test]
    fn escape_does_nothing_on_the_main_page() {
        let (window, calls) = keyboard_window();
        settle();
        press(&window, Key::Escape);
        press(&window, Key::Return);
        assert!(calls.borrow().is_empty());
    }

    #[test]
    fn enter_presses_the_primary_button_of_the_sheet_on_top() {
        let (window, calls) = keyboard_window();
        type Open = fn(&MainWindow, bool);
        let sheets: [(Open, &str); 4] = [
            (
                |w, v| w.global::<State>().set_delete_confirm_open(v),
                "confirm-delete",
            ),
            (
                |w, v| w.global::<State>().set_confirm_open(v),
                "confirm-logout",
            ),
            (|w, v| w.global::<State>().set_keys_open(v), "save-keys"),
            (|w, v| w.global::<State>().set_about_open(v), "close-about"),
        ];
        for (open, name) in sheets {
            calls.borrow_mut().clear();
            open(&window, true);
            settle();
            press(&window, Key::Return);
            assert_eq!(*calls.borrow(), [name]);
            open(&window, false);
            settle();
        }
    }

    #[test]
    fn enter_in_the_keys_sheet_waits_while_it_is_busy() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_keys_open(true);
        state.set_keys_busy(true);
        settle();
        press(&window, Key::Return);
        press(&window, Key::Escape);
        assert!(calls.borrow().is_empty());
    }

    #[test]
    fn a_text_field_keeps_enter_and_still_lets_escape_through() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_keys_open(true);
        settle();
        ElementHandle::find_by_element_type_name(&window, "TextField")
            .next()
            .unwrap()
            .mock_single_click(PointerEventButton::Left);
        press(&window, Key::Return);
        assert!(calls.borrow().is_empty(), "{:?}", calls.borrow());
        press(&window, Key::Escape);
        assert_eq!(*calls.borrow(), ["cancel-keys"]);
    }

    #[test]
    fn escape_closes_the_sheet_before_the_ones_under_it() {
        let (window, calls) = keyboard_window();
        let state = window.global::<State>();
        state.set_keys_open(true);
        state.set_confirm_open(true);
        state.set_about_open(true);
        settle();
        press(&window, Key::Escape);
        assert_eq!(*calls.borrow(), ["close-about"]);
    }

    #[test]
    fn a_folder_without_data_r_is_refused_with_the_cli_message() {
        let dir = tempfile::tempdir().unwrap();
        let error = choose_folder(dir.path()).unwrap_err().to_string();
        assert!(error.ends_with("is not an osu! folder: there is no Data/r inside"));
    }

    #[test]
    fn the_window_builds() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        assert_eq!(window.get_product(), "osu!Scans");
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "osu!Scans").count(),
            1
        );
        assert_eq!(
            ElementHandle::find_by_accessible_label(&window, "Scans").count(),
            0
        );
    }
}
