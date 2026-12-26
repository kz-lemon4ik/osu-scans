use std::cell::RefCell;
use std::rc::Rc;

use slint::{ComponentHandle, LogicalSize};

use crate::{MainWindow, State};

const SCREEN_EDGE: f32 = 16.0;
const SCREEN_BARS: f32 = 72.0;
const MIN_WIDTH: f32 = 650.0;
const MIN_HEIGHT: f32 = 620.0;

pub fn fit(wanted: (f32, f32), screen: (f32, f32)) -> Option<(f32, f32)> {
    if screen.0 <= 0.0 || screen.1 <= 0.0 {
        return None;
    }
    let width = wanted.0.min((screen.0 - SCREEN_EDGE).max(MIN_WIDTH));
    let height = wanted.1.min((screen.1 - SCREEN_BARS).max(MIN_HEIGHT));
    (width < wanted.0 || height < wanted.1).then_some((width, height))
}

#[derive(Default)]
pub struct Fullscreen {
    undo: Option<LogicalSize>,
}

impl Fullscreen {
    pub fn enter(&mut self, window: &slint::Window) {
        self.undo =
            (!window.is_maximized()).then(|| window.size().to_logical(window.scale_factor()));
        window.set_maximized(true);
    }

    pub fn leave(&mut self, window: &slint::Window) {
        if let Some(size) = self.undo.take() {
            window.set_maximized(false);
            window.set_size(size);
        }
    }

    pub fn forget(&mut self) {
        self.undo = None;
    }
}

pub fn bind(window: &MainWindow) {
    let fullscreen = Rc::new(RefCell::new(Fullscreen::default()));
    let state = window.global::<State>();
    let weak = window.as_weak();
    let remembered = fullscreen.clone();
    state.on_see_full_results(move || {
        if let Some(window) = weak.upgrade() {
            window.global::<State>().set_milestones_first(false);
            remembered.borrow_mut().enter(window.window());
            window.global::<State>().invoke_results_opening();
            window.global::<State>().set_show_results(true);
        }
    });
    let weak = window.as_weak();
    let history = fullscreen.clone();
    state.on_see_history(move || {
        if let Some(window) = weak.upgrade() {
            history.borrow_mut().enter(window.window());
            window.global::<State>().set_feature(2);
        }
    });
    let weak = window.as_weak();
    let pictures = fullscreen.clone();
    state.on_see_pictures(move || {
        if let Some(window) = weak.upgrade() {
            pictures.borrow_mut().enter(window.window());
            window.global::<State>().set_feature(4);
        }
    });
    let weak = window.as_weak();
    let maps = fullscreen.clone();
    state.on_see_maps(move || {
        if let Some(window) = weak.upgrade() {
            maps.borrow_mut().enter(window.window());
            window.global::<State>().set_feature(3);
        }
    });
    let weak = window.as_weak();
    let leaving = fullscreen.clone();
    state.on_back(move || {
        if let Some(window) = weak.upgrade() {
            let state = window.global::<State>();
            let leaving_restore = state.get_feature() == 3;
            state.set_show_results(false);
            state.set_milestones_first(leaving_restore && !window.get_two_columns());
            state.set_feature(if leaving_restore && window.get_two_columns() {
                2
            } else {
                1
            });
            leaving.borrow_mut().leave(window.window());
        }
    });
    state.on_columns_took_over(move || {
        fullscreen.borrow_mut().forget();
    });
}

#[cfg(test)]
mod tests {
    use slint::{ComponentHandle, LogicalSize, PhysicalSize};

    use super::{bind, fit};

    #[test]
    fn the_window_never_opens_larger_than_the_screen() {
        assert_eq!(fit((1_440.0, 820.0), (1_920.0, 1_080.0)), None);
        assert_eq!(
            fit((1_440.0, 820.0), (1_366.0, 768.0)),
            Some((1_350.0, 696.0))
        );
        assert_eq!(
            fit((1_440.0, 820.0), (1_280.0, 720.0)),
            Some((1_264.0, 648.0))
        );
        assert_eq!(
            fit((2_400.0, 700.0), (1_920.0, 1_080.0)),
            Some((1_904.0, 700.0))
        );
        assert_eq!(fit((1_440.0, 820.0), (0.0, 0.0)), None);
        assert_eq!(fit((1_440.0, 820.0), (640.0, 480.0)), Some((650.0, 620.0)));
    }

    use crate::{MainWindow, State};

    #[test]
    fn back_leaves_restore_in_one_step_and_remembers_the_selected_tab() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        bind(&window);
        let state = window.global::<State>();
        state.set_feature(3);
        state.set_restore_scores_open(true);
        state.invoke_back();
        assert_eq!(state.get_feature(), 1);
        assert!(state.get_restore_scores_open());
        assert!(!state.get_show_results());
        state.set_feature(2);
        state.invoke_back();
        assert_eq!(state.get_feature(), 1);
    }

    #[test]
    fn expanding_after_back_from_restore_never_opens_lost_scores() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        bind(&window);
        window.window().set_size(LogicalSize::new(700.0, 800.0));
        slint::platform::update_timers_and_animations();
        let state = window.global::<State>();
        state.set_feature(3);
        state.invoke_back();
        assert_eq!(state.get_feature(), 1);
        assert!(!state.get_show_results());
        window.window().set_size(LogicalSize::new(1600.0, 900.0));
        slint::platform::update_timers_and_animations();
        assert_eq!(state.get_feature(), 2);
    }

    #[test]
    fn back_restores_the_size_before_maximize() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(700.0, 800.0));
        bind(&window);
        let state = window.global::<State>();

        state.invoke_see_full_results();
        assert!(state.get_show_results());
        window.window().set_size(LogicalSize::new(1400.0, 900.0));

        state.invoke_back();
        assert!(!state.get_show_results());
        assert_eq!(window.window().size(), PhysicalSize::new(700, 800));
        assert!(!window.window().is_maximized());
    }

    #[test]
    fn back_keeps_a_window_the_user_had_maximized() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(700.0, 800.0));
        bind(&window);
        let state = window.global::<State>();

        state.invoke_see_full_results();
        state.invoke_back();
        window.window().set_maximized(true);
        window.window().set_size(LogicalSize::new(1400.0, 900.0));

        state.invoke_see_full_results();
        state.invoke_back();
        assert!(window.window().is_maximized());
        assert_eq!(window.window().size(), PhysicalSize::new(1400, 900));
    }

    #[test]
    fn history_opens_maximized_and_back_returns_to_the_hub() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(700.0, 800.0));
        bind(&window);
        let state = window.global::<State>();

        state.invoke_see_history();
        assert_eq!(state.get_feature(), 2);
        assert!(!state.get_show_results());
        assert!(window.window().is_maximized());
        window.window().set_size(LogicalSize::new(1200.0, 900.0));

        state.invoke_back();
        assert_eq!(state.get_feature(), 1);
        assert_eq!(window.window().size(), PhysicalSize::new(700, 800));
        assert!(!window.window().is_maximized());
    }

    #[test]
    fn maps_open_maximized_and_back_returns_to_the_hub() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(700.0, 800.0));
        bind(&window);
        let state = window.global::<State>();

        state.invoke_see_maps();
        assert_eq!(state.get_feature(), 3);
        assert!(window.window().is_maximized());
        state.invoke_back();
        assert_eq!(state.get_feature(), 1);
        assert_eq!(window.window().size(), PhysicalSize::new(700, 800));
    }

    #[test]
    fn maximizing_into_two_columns_drops_the_undo_so_back_does_not_shrink_it() {
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(700.0, 800.0));
        bind(&window);
        let state = window.global::<State>();

        state.invoke_see_full_results();
        window.window().set_size(LogicalSize::new(1600.0, 900.0));
        slint::platform::update_timers_and_animations();
        assert!(window.get_two_columns());
        assert!(!state.get_show_results());

        state.invoke_back();
        assert!(window.window().is_maximized());
        assert_eq!(window.window().size(), PhysicalSize::new(1600, 900));
    }
}
