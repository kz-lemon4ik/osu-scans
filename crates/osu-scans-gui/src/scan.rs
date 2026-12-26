use std::path::Path;

use osu_scans_app::pipeline::{Event, Step};
use osu_scans_app::rows::thousands;
use osu_scans_app::setup::Client;
use osu_scans_app::shared::Left;
use osu_scans_app::{detect, setup};

use crate::log::stamp;

pub const NEEDS_ACCOUNT: &str = "Log in first, or add your own API keys";
pub const LOGIN_EXPIRED: &str = "Your login has expired, log in again";
pub const NEEDS_FOLDER: &str = "Choose your osu! or osu!lazer folder above";

pub fn missing_folder(client: Client) -> &'static str {
    match client {
        Client::Stable => "Choose your osu! folder above",
        Client::Lazer => "Choose your osu!lazer folder above",
        Client::Both => NEEDS_FOLDER,
    }
}

pub fn check_folders(client: Client, osu_dir: &str, lazer_dir: &str) -> Result<(), String> {
    let lazer = !lazer_dir.is_empty() && detect::lazer_dir_of(Path::new(lazer_dir)).is_some();
    let stable = !osu_dir.is_empty() && detect::is_osu_dir(Path::new(osu_dir));
    let enough = match client {
        Client::Stable => stable,
        Client::Lazer => lazer,
        Client::Both => stable || lazer,
    };
    if !enough {
        return Err(missing_folder(client).to_owned());
    }
    if !stable {
        return Ok(());
    }
    let dir = Path::new(osu_dir);
    let config = setup::read_user_config(dir);
    match setup::songs_dir(dir, &config) {
        Ok(_) => Ok(()),
        Err(_) => Err(format!(
            "The Songs folder set in osu! does not exist: {}",
            config.beatmap_directory.unwrap_or_default()
        )),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Scanning,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScanState {
    pub phase: Phase,
    pub progress: f32,
    pub status: String,
    pub log: Vec<String>,
    pub waiting: bool,
    pub done: bool,
    stages: Vec<&'static str>,
    stopping: bool,
    logged_out: bool,
    check_missing: bool,
    maps: Option<(Step, usize, usize)>,
    ready: Option<(Step, usize)>,
}

impl ScanState {
    pub fn start(&mut self, check_missing: bool) {
        self.stages.clear();
        self.stages.push("start");
        self.phase = Phase::Scanning;
        self.progress = 0.0;
        self.waiting = false;
        self.done = false;
        self.stopping = false;
        self.logged_out = false;
        self.check_missing = check_missing;
        self.maps = None;
        self.ready = None;
        self.status = "Starting the scan\u{2026}".to_owned();
    }

    pub fn apply(&mut self, event: &Event, clock: (u8, u8, u8)) {
        match event {
            Event::Log(text) => self.log.push(stamp(clock, text)),
            Event::CoversReady => {}
            Event::Progress { .. } if self.stopping => {}
            Event::Progress { step, done, total } => {
                let stage = match step {
                    Step::Songs => "songs",
                    Step::Replays => "replays",
                    Step::MissingMaps => "missing",
                    Step::Pp => "pp",
                    Step::Catalog => "catalog",
                    Step::Refresh => "refresh",
                    Step::OnlineTop => "top",
                    Step::Potential => "potential",
                    Step::Milestones => "milestones",
                    Step::Covers => "covers",
                    Step::Images => "images",
                };
                if self.stages.last() != Some(&stage) {
                    self.stages.push(stage);
                    if self.stages.len() > 4 {
                        self.stages.remove(0);
                    }
                }
                let mut shown = *done;
                if matches!(step, Step::Catalog | Step::Refresh) {
                    self.maps = Some((*step, *done, *total));
                    if *done == 0 {
                        self.ready = None;
                    }
                    shown = self.counted(*step, *done).min(*total);
                }
                self.waiting = false;
                let (number, steps) = self.step_number(*step);
                self.status = format!(
                    "Step {number} of {steps}: {}",
                    step_text(*step, shown, *total)
                );
                self.progress = self.progress.max(self.position(*step, shown, *total));
            }
        }
    }

    fn counted(&mut self, step: Step, count: usize) -> usize {
        let known = self.ready.filter(|(of, _)| *of == step);
        let most = known.map_or(count, |(_, known)| known.max(count));
        self.ready = Some((step, most));
        most
    }

    pub fn cancelling(&mut self) {
        self.stopping = true;
        self.waiting = false;
        self.status = "Cancelling the scan\u{2026}".to_owned();
    }

    pub fn logged_out(&mut self) {
        self.cancelling();
        self.logged_out = true;
        self.status = "Stopping the scan\u{2026}".to_owned();
    }

    pub fn cancelled(&mut self) {
        self.phase = Phase::Idle;
        self.progress = 0.0;
        self.waiting = false;
        self.stopping = false;
        self.status = if self.logged_out {
            "Logged out: the scan was stopped".to_owned()
        } else {
            "Scan cancelled".to_owned()
        };
        self.logged_out = false;
    }

    pub fn queued(&mut self, seconds: u64, left: Option<Left>) {
        if self.stopping {
            return;
        }
        self.waiting = left.is_none();
        self.status = match (left, self.maps) {
            (None, _) => format!("Server is busy: your turn in about {seconds} s"),
            (Some(left), Some((step, done, total))) => {
                let answered = done + left.asked.saturating_sub(left.pending);
                let ready = self.counted(step, answered.min(total));
                self.progress = self.progress.max(self.position(step, ready, total));
                format!(
                    "Getting map info from osu!: {} of {} maps ready",
                    thousands(ready as f64),
                    thousands(total as f64)
                )
            }
            (Some(Left { pending: 1, .. }), None) => {
                format!("Getting map info from osu!: 1 map left, next check in {seconds} s")
            }
            (Some(left), None) => format!(
                "Getting map info from osu!: {} maps left, next check in {seconds} s",
                left.pending
            ),
        };
    }

    pub fn saving(&mut self) {
        self.status = "Saving results\u{2026}".to_owned();
        self.progress = self.progress.max(self.span(Step::Milestones).0);
    }

    pub fn finish(
        &mut self,
        lost_total: usize,
        lost_ranked: usize,
        images: bool,
        reason: Option<&str>,
    ) {
        self.phase = Phase::Idle;
        self.progress = 1.0;
        self.done = true;
        self.status = match reason {
            Some(reason) => format!("Scan finished. {reason}"),
            None if lost_total == 1 => {
                format!("Found 1 lost play, {lost_ranked} on ranked maps")
            }
            None => format!("Found {lost_total} lost plays, {lost_ranked} on ranked maps"),
        };
        if images {
            self.status.push_str(" \u{b7} pictures ready");
        }
    }

    pub fn failure_report(&self) -> Option<(Vec<&'static str>, &'static str)> {
        if self.phase != Phase::Failed
            || self.stages.is_empty()
            || self.logged_out
            || self.stopping
            || self.status == LOGIN_EXPIRED
        {
            return None;
        }
        let text = self.status.to_ascii_lowercase();
        let reason = if text.contains("timed out") || text.contains("timeout") {
            "timeout"
        } else if text.contains("permission") || text.contains("access denied") {
            "access"
        } else if text.contains("no space") || text.contains("disk full") {
            "disk"
        } else if text.contains("network")
            || text.contains("connect")
            || text.contains("did not answer")
        {
            "network"
        } else if text.contains("not found") || text.contains("no such file") {
            "missing"
        } else if text.contains("invalid") || text.contains("corrupt") {
            "invalid"
        } else {
            "failed"
        };
        Some((self.stages.clone(), reason))
    }

    pub fn fail(&mut self, error: &str, clock: (u8, u8, u8)) {
        self.phase = Phase::Failed;
        self.progress = 0.0;
        self.waiting = false;
        self.status = format!("Scan failed: {error}");
        self.log.push(stamp(clock, &format!("Error: {error}")));
    }

    pub fn expired(&mut self, clock: (u8, u8, u8)) {
        self.fail(LOGIN_EXPIRED, clock);
        self.status = LOGIN_EXPIRED.to_owned();
    }

    pub fn can_start(&self, connected: bool) -> bool {
        connected && self.phase != Phase::Scanning
    }
}

pub fn step_text(step: Step, done: usize, total: usize) -> String {
    let count = format!("{} of {}", thousands(done as f64), thousands(total as f64));
    match step {
        Step::Songs => format!("reading Songs, {count}"),
        Step::Replays => format!("reading replays, {count}"),
        Step::MissingMaps => format!("looking up missing maps, {count}"),
        Step::Pp => format!("calculating pp, {count}"),
        Step::Catalog => format!("fetching map statuses, {count}"),
        Step::Refresh => format!("checking map statuses again, {count}"),
        Step::OnlineTop => "fetching your top plays".to_owned(),
        Step::Potential => "building the potential top".to_owned(),
        Step::Milestones => format!("counting milestones, {count} replays"),
        Step::Covers => format!("preparing covers, {count}"),
        Step::Images => "drawing pictures".to_owned(),
    }
}

const BAR: [(Step, f32); 11] = [
    (Step::Songs, 10.0),
    (Step::Replays, 6.0),
    (Step::MissingMaps, 14.0),
    (Step::Pp, 20.0),
    (Step::Catalog, 14.0),
    (Step::OnlineTop, 6.0),
    (Step::Potential, 4.0),
    (Step::Milestones, 10.0),
    (Step::Covers, 14.0),
    (Step::Images, 8.0),
    (Step::Refresh, 4.0),
];

impl ScanState {
    fn step_number(&self, step: Step) -> (usize, usize) {
        let shown: Vec<Step> = BAR
            .iter()
            .map(|&(candidate, _)| candidate)
            .filter(|candidate| *candidate != Step::MissingMaps || self.check_missing)
            .collect();
        let number = shown
            .iter()
            .position(|candidate| *candidate == step)
            .map_or(shown.len(), |index| index + 1);
        (number, shown.len())
    }

    fn span(&self, step: Step) -> (f32, f32) {
        let weight = |candidate: Step, weight: f32| {
            if candidate == Step::MissingMaps && !self.check_missing {
                0.0
            } else {
                weight
            }
        };
        let whole: f32 = BAR.iter().map(|&(step, w)| weight(step, w)).sum();
        let mut start = 0.0;
        for &(candidate, w) in &BAR {
            if candidate == step {
                return (start / whole, weight(candidate, w) / whole);
            }
            start += weight(candidate, w);
        }
        (1.0, 0.0)
    }

    fn position(&self, step: Step, done: usize, total: usize) -> f32 {
        let (start, weight) = self.span(step);
        let fraction = if total == 0 {
            1.0
        } else {
            (done as f32 / total as f32).clamp(0.0, 1.0)
        };
        start + weight * fraction
    }
}

#[cfg(test)]
mod tests {
    use osu_scans_app::pipeline::{Event, Step};

    use osu_scans_app::shared::Left;

    use super::{Phase, ScanState, check_folders, step_text};

    const CLOCK: (u8, u8, u8) = (9, 30, 5);

    fn progress(step: Step, done: usize, total: usize) -> Event {
        Event::Progress { step, done, total }
    }

    impl ScanState {
        fn apply_and_show(&mut self, event: &Event) -> String {
            self.apply(event, CLOCK);
            self.status.clone()
        }
    }

    #[test]
    fn failure_reports_only_contain_the_last_four_stages_and_an_error_category() {
        let mut state = ScanState::default();
        state.start(false);
        for stage in [
            Step::Songs,
            Step::Replays,
            Step::Replays,
            Step::Pp,
            Step::Catalog,
            Step::Images,
        ] {
            state.apply(&progress(stage, 1, 2), CLOCK);
        }
        assert!(state.failure_report().is_none());
        state.fail("permission denied /home/player/token.txt", CLOCK);
        assert_eq!(
            state.failure_report(),
            Some((vec!["replays", "pp", "catalog", "images"], "access"))
        );
        state.start(false);
        assert!(state.failure_report().is_none());
        state.expired(CLOCK);
        assert!(state.failure_report().is_none());
    }

    #[test]
    fn a_finished_scan_with_nothing_to_show_says_why() {
        let mut state = ScanState::default();
        state.start(false);
        state.finish(
            3,
            3,
            true,
            Some("3 lost plays, but none would enter your top 200"),
        );
        assert_eq!(
            state.status,
            "Scan finished. 3 lost plays, but none would enter your top 200 \u{b7} pictures ready"
        );
    }

    #[test]
    fn a_finished_scan_with_images_says_so() {
        let mut state = ScanState::default();
        state.start(false);
        state.finish(340, 238, true, None);
        assert_eq!(
            state.status,
            "Found 340 lost plays, 238 on ranked maps \u{b7} pictures ready"
        );
    }

    #[test]
    fn a_failed_scan_returns_to_idle_with_the_error_in_the_log() {
        let mut state = ScanState::default();
        state.start(false);
        state.apply(&progress(Step::Pp, 5, 10), CLOCK);
        state.fail("the osu! API answered 401", CLOCK);
        assert_eq!(state.phase, Phase::Failed);
        assert_eq!(state.progress, 0.0);
        assert_eq!(state.status, "Scan failed: the osu! API answered 401");
        assert_eq!(
            state.log.last().map(String::as_str),
            Some("[09:30:05] Error: the osu! API answered 401")
        );
        assert!(state.can_start(true));
    }

    #[test]
    fn starting_without_a_valid_folder_shows_a_window_message() {
        use osu_scans_app::setup::Client;
        let dir = tempfile::tempdir().unwrap();
        let stable = dir.path().display().to_string();
        let missing = check_folders(Client::Both, "", "").unwrap_err();
        assert!(
            missing.contains("Choose your osu! or osu!lazer folder"),
            "{missing}"
        );
        let invalid = check_folders(Client::Both, &stable, "").unwrap_err();
        assert!(
            invalid.contains("Choose your osu! or osu!lazer folder"),
            "{invalid}"
        );
        let lazer = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(lazer.path().join("files")).unwrap();
        std::fs::write(lazer.path().join("client.realm"), "realm").unwrap();
        let lazer = lazer.path().display().to_string();
        assert_eq!(check_folders(Client::Both, "", &lazer), Ok(()));
        assert_eq!(check_folders(Client::Lazer, "", &lazer), Ok(()));
        assert_eq!(
            check_folders(Client::Stable, "", &lazer),
            Err("Choose your osu! folder above".to_owned())
        );
        std::fs::create_dir_all(dir.path().join("Data").join("r")).unwrap();
        assert_eq!(check_folders(Client::Both, &stable, ""), Ok(()));
        assert_eq!(check_folders(Client::Stable, &stable, ""), Ok(()));
        assert_eq!(
            check_folders(Client::Lazer, &stable, ""),
            Err("Choose your osu!lazer folder above".to_owned())
        );
        let gone = dir.path().join("elsewhere");
        std::fs::write(
            dir.path().join("osu!.Bob.cfg"),
            format!("BeatmapDirectory = {}\r\n", gone.display()),
        )
        .unwrap();
        let songs = check_folders(Client::Both, &stable, "");
        let songs = songs.unwrap_err();
        assert!(songs.contains("Songs folder"), "{songs}");
        for text in [&missing, &invalid, &songs] {
            assert!(!text.contains("--"), "{text}");
        }
    }

    #[test]
    fn step_texts_use_thousands_separators() {
        assert_eq!(
            step_text(Step::Pp, 1798, 14982),
            "calculating pp, 1,798 of 14,982"
        );
        assert_eq!(
            step_text(Step::Songs, 1200, 14000),
            "reading Songs, 1,200 of 14,000"
        );
        assert_eq!(
            step_text(Step::MissingMaps, 1, 2),
            "looking up missing maps, 1 of 2"
        );
        assert_eq!(
            step_text(Step::Potential, 0, 1),
            "building the potential top"
        );
    }

    #[test]
    fn only_a_finished_scan_is_marked_done() {
        let mut state = ScanState::default();
        state.start(false);
        assert!(!state.done);
        state.finish(3, 2, true, None);
        assert!(state.done);
        state.start(false);
        assert!(!state.done);
        state.fail("no Songs folder", CLOCK);
        assert!(!state.done);
        state.start(false);
        state.cancelled();
        assert!(!state.done);
    }

    #[test]
    fn the_status_numbers_the_steps_of_the_scan() {
        let mut state = ScanState::default();
        state.start(false);
        state.apply(&progress(Step::Songs, 1_200, 14_000), CLOCK);
        assert_eq!(state.status, "Step 1 of 10: reading Songs, 1,200 of 14,000");
        state.apply(&progress(Step::Pp, 1_798, 14_982), CLOCK);
        assert_eq!(
            state.status,
            "Step 3 of 10: calculating pp, 1,798 of 14,982"
        );
        state.apply(&progress(Step::Refresh, 1, 2), CLOCK);
        assert_eq!(
            state.status,
            "Step 10 of 10: checking map statuses again, 1 of 2"
        );
        state.start(true);
        state.apply(&progress(Step::Pp, 0, 10), CLOCK);
        assert_eq!(state.status, "Step 4 of 11: calculating pp, 0 of 10");
        state.apply(&progress(Step::OnlineTop, 0, 1), CLOCK);
        assert_eq!(state.status, "Step 6 of 11: fetching your top plays");
    }

    #[test]
    fn a_cancel_says_so_until_the_scan_stops_and_then_frees_the_button() {
        let mut state = ScanState::default();
        state.start(false);
        state.apply(&progress(Step::Pp, 5, 10), CLOCK);
        state.cancelling();
        assert_eq!(state.status, "Cancelling the scan\u{2026}");
        state.apply(&progress(Step::Pp, 6, 10), CLOCK);
        assert_eq!(state.status, "Cancelling the scan\u{2026}");
        assert!(!state.can_start(true));
        state.cancelled();
        assert_eq!(state.status, "Scan cancelled");
        assert_eq!(state.phase, Phase::Idle);
        assert_eq!(state.progress, 0.0);
        assert!(state.can_start(true));
        state.start(false);
        state.apply(&progress(Step::Pp, 1, 10), CLOCK);
        assert!(state.status.starts_with("Step"), "{}", state.status);
    }

    #[test]
    fn a_plain_wait_in_the_queue_is_not_drawn_as_progress() {
        let mut state = ScanState::default();
        state.start(false);
        state.apply(&progress(Step::Pp, 5, 10), CLOCK);
        assert!(!state.waiting);
        state.queued(12, None);
        assert!(state.waiting);
        state.apply(&progress(Step::Catalog, 1, 10), CLOCK);
        assert!(!state.waiting);
        state.queued(
            5,
            Some(Left {
                pending: 3,
                asked: 10,
            }),
        );
        assert!(!state.waiting, "a wait for counted maps moves the bar");
    }

    #[test]
    fn a_wait_in_the_shared_queue_shows_in_the_status_line() {
        let mut state = ScanState::default();
        state.start(false);
        state.queued(12, None);
        assert_eq!(state.status, "Server is busy: your turn in about 12 s");
        state.queued(
            12,
            Some(Left {
                pending: 120,
                asked: 500,
            }),
        );
        assert_eq!(
            state.status,
            "Getting map info from osu!: 120 maps left, next check in 12 s"
        );
        state.queued(
            3,
            Some(Left {
                pending: 1,
                asked: 500,
            }),
        );
        assert_eq!(
            state.status,
            "Getting map info from osu!: 1 map left, next check in 3 s"
        );
    }

    #[test]
    fn a_wait_for_maps_counts_every_map_of_the_scan_and_moves_the_bar() {
        let mut state = ScanState::default();
        state.start(false);
        state.apply(&progress(Step::Catalog, 500, 2522), CLOCK);
        let reached = state.progress;
        let left = Left {
            pending: 120,
            asked: 500,
        };
        state.queued(2, Some(left));
        assert_eq!(
            state.status,
            "Getting map info from osu!: 880 of 2,522 maps ready"
        );
        assert!(state.progress > reached);
        let moved = state.progress;
        state.queued(1, Some(left));
        assert_eq!(state.progress, moved);
        state.apply(&progress(Step::Catalog, 800, 2522), CLOCK);
        state.queued(
            1,
            Some(Left {
                pending: 40,
                asked: 60,
            }),
        );
        assert_eq!(
            state.status, "Getting map info from osu!: 880 of 2,522 maps ready",
            "a count already shown never goes back"
        );
        assert_eq!(
            state.apply_and_show(&progress(Step::Catalog, 850, 2522)),
            "Step 4 of 10: fetching map statuses, 880 of 2,522"
        );
        assert_eq!(
            state.apply_and_show(&progress(Step::Catalog, 0, 40)),
            "Step 4 of 10: fetching map statuses, 0 of 40",
            "a step that starts over counts anew"
        );
        state.apply(&progress(Step::Catalog, 30, 40), CLOCK);
        state.queued(
            1,
            Some(Left {
                pending: 0,
                asked: 60,
            }),
        );
        assert_eq!(
            state.status,
            "Getting map info from osu!: 40 of 40 maps ready"
        );
        state.start(false);
        assert_eq!(
            state.apply_and_show(&progress(Step::Catalog, 5, 2522)),
            "Step 4 of 10: fetching map statuses, 5 of 2,522",
            "a new scan counts anew"
        );
        state.apply(&progress(Step::Catalog, 800, 2522), CLOCK);
        state.apply(&progress(Step::Refresh, 10, 30), CLOCK);
        state.queued(
            1,
            Some(Left {
                pending: 5,
                asked: 10,
            }),
        );
        assert_eq!(
            state.status, "Getting map info from osu!: 15 of 30 maps ready",
            "another step counts anew"
        );
        state.apply(&progress(Step::Catalog, 1000, 2522), CLOCK);
        assert_eq!(
            state.status,
            "Step 4 of 10: fetching map statuses, 1,000 of 2,522"
        );
    }

    #[test]
    fn progress_never_goes_back_within_a_scan() {
        let mut state = ScanState::default();
        state.start(false);
        state.apply(&progress(Step::Pp, 50, 100), CLOCK);
        let reached = state.progress;
        state.apply(&progress(Step::Replays, 1, 100), CLOCK);
        assert_eq!(state.progress, reached);
        state.apply(&progress(Step::Pp, 100, 100), CLOCK);
        assert!(state.progress > reached);
    }

    #[test]
    fn step_weights_add_up_to_the_whole_bar() {
        for check_missing in [false, true] {
            let mut state = ScanState::default();
            state.start(check_missing);
            let mut reached = 0.0;
            for step in [
                Step::Songs,
                Step::Replays,
                Step::MissingMaps,
                Step::Pp,
                Step::Catalog,
                Step::OnlineTop,
                Step::Potential,
                Step::Milestones,
                Step::Covers,
                Step::Images,
                Step::Refresh,
            ] {
                state.apply(&progress(step, 0, 4), CLOCK);
                assert!(
                    (state.progress - reached).abs() < 1e-6,
                    "{step:?} starts at {}",
                    state.progress
                );
                state.apply(&progress(step, 4, 4), CLOCK);
                reached = state.progress;
            }
            assert!((reached - 1.0).abs() < 1e-6, "{reached}");
        }
    }

    #[test]
    fn missing_maps_take_a_part_of_the_bar_only_when_they_are_looked_up() {
        let mut off = ScanState::default();
        off.start(false);
        off.apply(&progress(Step::Replays, 10, 10), CLOCK);
        let replays = off.progress;
        off.apply(&progress(Step::Pp, 0, 10), CLOCK);
        assert!((off.progress - replays).abs() < 1e-6);
        let mut on = ScanState::default();
        on.start(true);
        on.apply(&progress(Step::Replays, 10, 10), CLOCK);
        let before = on.progress;
        on.apply(&progress(Step::MissingMaps, 5, 10), CLOCK);
        assert!(on.progress > before);
    }

    #[test]
    fn the_bar_fills_only_when_the_pictures_and_statuses_are_done() {
        let mut state = ScanState::default();
        state.start(false);
        state.apply(&progress(Step::Potential, 1, 1), CLOCK);
        let scanned = state.progress;
        assert!(scanned < 0.8, "{scanned}");
        state.saving();
        assert!((state.progress - scanned).abs() < 1e-6);
        state.apply(&progress(Step::Milestones, 0, 14_981), CLOCK);
        assert_eq!(
            state.status,
            "Step 7 of 10: counting milestones, 0 of 14,981 replays"
        );
        state.apply(&progress(Step::Milestones, 6_000, 14_981), CLOCK);
        let counting = state.progress;
        assert!(counting > scanned, "{counting}");
        assert_eq!(
            state.status,
            "Step 7 of 10: counting milestones, 6,000 of 14,981 replays"
        );
        state.apply(&progress(Step::Covers, 160, 319), CLOCK);
        let covers = state.progress;
        assert!(covers > counting && covers < 1.0, "{covers}");
        assert_eq!(state.status, "Step 8 of 10: preparing covers, 160 of 319");
        state.apply(&progress(Step::Images, 0, 1), CLOCK);
        assert!(state.progress > covers && state.progress < 1.0);
        state.apply(&progress(Step::Refresh, 1, 2), CLOCK);
        assert!(state.progress < 1.0);
        state.finish(339, 239, true, None);
        assert_eq!(state.progress, 1.0);
    }

    #[test]
    fn an_empty_stage_counts_as_complete_and_never_divides_by_zero() {
        let mut state = ScanState::default();
        state.start(false);
        state.apply(&progress(Step::Pp, 0, 0), CLOCK);
        let empty = state.progress;
        state.apply(&progress(Step::Catalog, 0, 1), CLOCK);
        assert!(empty.is_finite());
        assert!((state.progress - empty).abs() < 1e-6);
        assert_eq!(step_text(Step::Pp, 0, 0), "calculating pp, 0 of 0");
    }

    #[test]
    fn log_lines_get_a_timestamp() {
        let mut state = ScanState::default();
        state.start(false);
        state.apply(&Event::Log("player: Lemon".into()), CLOCK);
        assert_eq!(state.log, ["[09:30:05] player: Lemon"]);
    }

    #[test]
    fn start_needs_keys() {
        let mut state = ScanState::default();
        assert!(!state.can_start(false));
        assert!(state.can_start(true));
        state.start(false);
        assert_eq!(state.status, "Starting the scan\u{2026}");
        assert!(!state.can_start(true));
    }

    #[test]
    fn image_steps_have_their_own_status() {
        assert_eq!(step_text(Step::Covers, 3, 12), "preparing covers, 3 of 12");
        assert_eq!(step_text(Step::Images, 0, 1), "drawing pictures");
    }

    #[test]
    fn a_finished_scan_reports_its_counts() {
        let mut state = ScanState::default();
        state.start(false);
        state.finish(340, 238, false, None);
        assert_eq!(state.phase, Phase::Idle);
        assert_eq!(state.progress, 1.0);
        assert_eq!(state.status, "Found 340 lost plays, 238 on ranked maps");
        state.finish(1, 1, false, None);
        assert_eq!(state.status, "Found 1 lost play, 1 on ranked maps");
        assert!(state.can_start(true));
    }
}
