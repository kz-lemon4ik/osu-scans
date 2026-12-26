use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::Result;
use jiff::tz::TimeZone;
use osu_api::{ApiError, Credentials, Http, Picture, Server, UserKey};
use osu_scans_app::archives::{self, Fetched, Mirror, Progress, Skip};
use osu_scans_app::combined::Sources;
use osu_scans_app::login::{self as loopback, LoginError, PRIVACY_URL, TERMS_URL};
use osu_scans_app::online::{Online, Player, USER_AGENT};
use osu_scans_app::pipeline::{self, LazerFolder, Source};
use osu_scans_app::rows::thousands;
use osu_scans_app::session::{self as stored, Session as Login};
use osu_scans_app::setup::{Client, Settings};
use osu_scans_app::shared::{self, Shared};
use osu_scans_app::timeline::CoverageKind;
use osu_scans_app::updates::latest_release;
use osu_scans_app::{cache, detect, history, keys, replays, sets, setup, submission};
use osu_scans_core::maps::{FetchedMap, MapCatalog, MapSource};
use osu_scans_core::missing::{MissingMaps, MissingSet};
use slint::{ComponentHandle, Image, LogicalSize, Model, ModelExt, ModelRc, VecModel, Weak};

use crate::account::{
    Account, Field, KeysError, Profile, check_fields, keys_error, lookup_failure, parse_account,
    sentence,
};
use crate::avatar::{GUEST, avatar_pixels, fetch, render_avatar};
use crate::clipboard::{Clipboard, Request};
use crate::log::{clock_now, stamp};
use crate::map_cards;
use crate::newest::{load_newest, newest_of_player};
use crate::previews::{Wanted, picture_tops, plan, render_all, step_target};
use crate::scan::{
    LOGIN_EXPIRED, NEEDS_ACCOUNT, NEEDS_FOLDER, Phase, ScanState, check_folders, missing_folder,
};
use crate::scans::{delete_folders, older_done, older_prompt, reread, size_text};
use crate::send::{self, Call, Courier, Reply};
use crate::share::rasters::{self, CoverKey, HttpFetch};
use crate::share::render::{
    PICTURES_VERSION, SUMMARY_SECTION, ShareImage, drawn_version, images_in,
};
use crate::share::upload::{self, Choices};
use crate::table::{Column, Source as PlaySource, Tab, Table, when, when_short};
use crate::timeline_view::{coverage_note, first_label};
use crate::update::{self, Outcome};
use crate::view::{
    self, RowsModel, chips, foot, milestone_info, milestone_text, mods_width, score_info,
};
use crate::worker::{self, Job, Message, Sink};
use crate::{
    APP_ID, Chosen, LogEntry, MainWindow, MapItem, Preview, State, choose_folder, show_path,
};

const AVATAR_LOGICAL: f32 = 120.0;
const ROW_HEIGHT: f32 = 64.0;
const ACCOUNT_SETTINGS: &str = "https://osu.ppy.sh/home/account/edit";
const BEATMAP_PAGE: &str = "https://osu.ppy.sh/b/";
const SCORE_PAGE: &str = "https://osu.ppy.sh/scores/";
const SET_PAGE: &str = "https://osu.ppy.sh/s/";
const MAP_WORKERS: usize = 2;

#[derive(Clone, Copy)]
enum Opened {
    Row(usize),
    Milestone(i32),
    Restored,
}
const DEVELOPER_SITE: &str = "https://lemon4ik.kz/";
const SITE: &str = "https://osu.scans.moe";
const UPDATE_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
const COPIED_FOR: Duration = Duration::from_secs(2);
const PICTURES_DONE_FOR: Duration = Duration::from_secs(4);
const PICTURES_FAILED_FOR: Duration = Duration::from_secs(6);
const PREVIEW_DEBOUNCE: Duration = Duration::from_millis(150);

type CoverFetcher = Arc<dyn Fn(&[CoverKey], &Path, &rasters::LocalCovers) + Send + Sync>;

struct Uploading {
    folder: PathBuf,
    quiet: bool,
}

struct Session {
    window: MainWindow,
    weak: Weak<MainWindow>,
    log: Rc<VecModel<LogEntry>>,
    log_file: Option<PathBuf>,
    updated: RefCell<Option<String>>,
    renderer: RefCell<Option<PathBuf>>,
    credentials: RefCell<Option<Credentials>>,
    login: RefCell<Option<Login>>,
    login_epoch: Cell<u64>,
    avatar: RefCell<Option<Vec<u8>>>,
    rendered: Cell<u32>,
    scan: RefCell<ScanState>,
    shown: Cell<usize>,
    refreshing: Cell<bool>,
    counts: Cell<(usize, usize)>,
    reason: RefCell<Option<String>>,
    history: RefCell<Option<crate::timeline_view::TimelineView>>,
    history_chart: RefCell<Option<crate::share::milestones::Chart>>,
    chart_width: Cell<f32>,
    maps: RefCell<Vec<MissingSet>>,
    missing: RefCell<Option<MissingMaps>>,
    finder: RefCell<Option<FinderMaker>>,
    maps_finished: Cell<usize>,
    mirror: RefCell<MirrorMaker>,
    unpicked_maps: RefCell<std::collections::HashSet<u32>>,
    profile_sets: RefCell<std::collections::HashSet<u32>>,
    stop_downloads: Arc<AtomicBool>,
    stop_finding: Arc<AtomicBool>,
    stop_restore: Arc<AtomicBool>,
    logged_out: Cell<bool>,
    closed: Arc<AtomicBool>,
    cancel: RefCell<Arc<AtomicBool>>,
    login_stop: RefCell<Arc<AtomicBool>>,
    settings: RefCell<Settings>,
    player: Cell<Option<u32>>,
    shown_player: Cell<Option<u32>>,
    card_player: Cell<Option<u32>>,
    redraws: Cell<bool>,
    cover_fetcher: RefCell<Option<CoverFetcher>>,
    redrawn: RefCell<HashSet<PathBuf>>,
    opened: Cell<Opened>,
    banner: Cell<Option<u32>>,
    no_lost: RefCell<String>,
    shown_name: RefCell<String>,
    sheets: RefCell<Vec<crate::milestones_panel::Sheet>>,
    timeline: RefCell<Option<osu_scans_app::timeline::SavedTimeline>>,
    restored_scores: RefCell<Rc<crate::restore::SavedRows>>,
    imports: RefCell<Vec<osu_scans_app::import::Candidate>>,
    restored_history: RefCell<Option<osu_scans_app::timeline::SavedTimeline>>,
    visible_sets: Cell<(usize, usize)>,
    pending_covers: slint::Timer,
    card_source: Cell<Option<map_cards::Source>>,
    card_stop: RefCell<Option<Arc<AtomicBool>>>,
    covers_requested: RefCell<HashSet<u32>>,
    recent_covers: RefCell<std::collections::VecDeque<(u32, Image)>>,
    profile_rows: RefCell<Vec<osu_scans_app::rows::OnlineRow>>,
    report_generation: Cell<u64>,
    epoch: Cell<u64>,
    dialog: Arc<AtomicBool>,
    table: Rc<RefCell<Table>>,
    rows: Rc<RowsModel>,
    tab: Cell<Tab>,
    chosen_sources: Cell<Option<[Sources; 4]>>,
    query: RefCell<String>,
    entries: RefCell<Vec<history::ScanEntry>>,
    folder: RefCell<Option<PathBuf>>,
    clipboard: RefCell<Clipboard>,
    copied: slint::Timer,
    pictures_reset: slint::Timer,
    choices: RefCell<Choices>,
    uploading: RefCell<Option<Uploading>>,
    pending_delete: RefCell<Option<Removal>>,
    opens_milestones: Cell<bool>,
    pictures_page: RefCell<Option<(PathBuf, String)>>,
    opener: RefCell<Opener>,
    revoker: RefCell<Revoker>,
    agreer: RefCell<Agreer>,
    courier: RefCell<Courier>,
    sent_epoch: Cell<u64>,
    publish_next: Cell<bool>,
    quiet_next: Cell<bool>,
    replays_next: RefCell<Option<PathBuf>>,
    pictures_next: RefCell<Option<PathBuf>>,
    replays_running: RefCell<Option<(PathBuf, Arc<AtomicBool>)>>,
    replays_turned_away: RefCell<Vec<PathBuf>>,
    top_rows: RefCell<Vec<usize>>,
    marks: RefCell<Vec<(usize, i32)>>,
    picture_tops: RefCell<Vec<f32>>,
    open_groups: RefCell<std::collections::BTreeSet<String>>,
    images_scroll: Cell<(f32, f32, f32)>,
    preview_room: Cell<f32>,
    preview_shown: RefCell<Vec<Wanted>>,
    preview_wanted: RefCell<Vec<Wanted>>,
    preview_epoch: Cell<u64>,
    preview_timer: slint::Timer,
}

type Opener = Arc<dyn Fn(&OsStr) -> std::io::Result<()> + Send + Sync>;
type Revoker = Arc<dyn Fn(Login) + Send + Sync>;
type Agreer = Arc<dyn Fn(Login) -> Result<(), ApiError> + Send + Sync>;
type MirrorMaker = Arc<dyn Fn() -> Box<dyn Mirror> + Send + Sync>;

enum Access {
    Keys(Credentials),
    Login(String),
}

enum Lookup {
    Expired,
    Failed(String),
}

struct Removal {
    folders: Vec<PathBuf>,
    done: String,
}

struct LoopSink {
    weak: Weak<MainWindow>,
    closed: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}

impl Sink for LoopSink {
    fn is_open(&self) -> bool {
        !self.closed.load(Ordering::Relaxed) && !self.cancel.load(Ordering::Relaxed)
    }

    fn send(&self, message: Message) -> bool {
        !self.closed.load(Ordering::Relaxed)
            && self
                .weak
                .upgrade_in_event_loop(move |_| {
                    if let Some(app) = SESSION.with(|slot| slot.borrow().clone()) {
                        app.handle(message);
                    }
                })
                .is_ok()
    }
}

pub fn run() -> Result<()> {
    run_with(|_| {})
}

fn refresh_chips(state: &State, fresh: ModelRc<crate::SourceChip>) {
    if let Some(fresh) = changed_chips(&state.get_chips(), fresh) {
        state.set_chips(fresh);
    }
}

fn refresh_top_chips(state: &State, fresh: ModelRc<crate::SourceChip>) {
    if let Some(fresh) = changed_chips(&state.get_top_chips(), fresh) {
        state.set_top_chips(fresh);
    }
}

fn changed_chips(
    shown: &ModelRc<crate::SourceChip>,
    fresh: ModelRc<crate::SourceChip>,
) -> Option<ModelRc<crate::SourceChip>> {
    let same = shown.row_count() == fresh.row_count()
        && shown
            .iter()
            .zip(fresh.iter())
            .all(|(old, new)| old.index == new.index);
    if !same {
        return Some(fresh);
    }
    for (row, chip) in fresh.iter().enumerate() {
        if shown.row_data(row).as_ref() != Some(&chip) {
            shown.set_row_data(row, chip);
        }
    }
    None
}

fn new_in(version: &str) -> Option<&'static str> {
    match version {
        "7.27.1" => Some("Unranked PP and osu!lazer support"),
        "7.27.2" => Some("Restore maps and scores"),
        _ => None,
    }
}

fn update_note(version: &str) -> String {
    if version == "7.27.2" {
        return "Updated to 7.27.2. Open Restore to find maps and scores.".into();
    }
    match new_in(version) {
        Some(feature) => format!("Updated to {version}: {feature}, scan again to see them"),
        None => format!("Updated to {version}: a new scan shows everything it brings"),
    }
}

fn empty_maps(missing: &MissingMaps) -> &'static str {
    match (
        missing.sets.is_empty(),
        missing.unlisted.len(),
        missing.unknown,
    ) {
        (true, 0, 0) => "Every map you played is in Songs",
        (true, 0, _) => "Nothing to restore",
        _ => "",
    }
}

fn unknown_maps(missing: &MissingMaps) -> String {
    match missing.unknown.saturating_sub(missing.unlisted.len()) {
        0 => String::new(),
        1 => "1 map can't be restored: deleted or changed on osu!".to_owned(),
        gone => format!("{gone} maps can't be restored: deleted or changed on osu!"),
    }
}

fn lookup_line(missing: &MissingMaps) -> String {
    match (missing.unlisted.len(), begun(missing)) {
        (0, _) => String::new(),
        (1, true) => "1 map is left to find.".to_owned(),
        (left, true) => format!("{left} maps are left to find."),
        (1, false) => "1 map you played is not in Songs. Find out if osu! still has it.".to_owned(),
        (left, false) => {
            format!("{left} maps you played are not in Songs. Find the ones osu! still has.")
        }
    }
}

fn begun(missing: &MissingMaps) -> bool {
    missing.unknown > missing.unlisted.len()
}

#[derive(Debug)]
pub(crate) enum SetLookup {
    Stopped,
    Failed(ApiError),
}

impl From<ApiError> for SetLookup {
    fn from(error: ApiError) -> SetLookup {
        match error {
            ApiError::Cancelled => SetLookup::Stopped,
            error => SetLookup::Failed(error),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Ending {
    Stopped,
    LogIn,
    Failed(String),
}

impl From<SetLookup> for Ending {
    fn from(error: SetLookup) -> Ending {
        match error {
            SetLookup::Stopped => Ending::Stopped,
            SetLookup::Failed(ApiError::LoginRequired) => Ending::LogIn,
            SetLookup::Failed(error) => Ending::Failed(error.to_string()),
        }
    }
}

fn keep_answers(
    path: &Path,
    folder: Option<&Path>,
    catalog: &MapCatalog,
    missing: &MissingMaps,
) -> Result<()> {
    sets::save_found(path, catalog)?;
    if let Some(folder) = folder {
        let mut scan = history::load(folder)?;
        scan.missing = Some(missing.clone());
        history::replace(folder, &scan)?;
    }
    Ok(())
}

pub(crate) struct Stoppable {
    pub inner: Box<dyn MapSource<Error = ApiError>>,
    pub stop: Arc<AtomicBool>,
}

impl Stoppable {
    fn check(&self) -> Result<(), SetLookup> {
        if self.stop.load(Ordering::Relaxed) {
            Err(SetLookup::Stopped)
        } else {
            Ok(())
        }
    }
}

impl MapSource for Stoppable {
    type Error = SetLookup;

    fn batch(&mut self, ids: &[u32]) -> Result<Vec<FetchedMap>, SetLookup> {
        self.check()?;
        self.inner.batch(ids).map_err(SetLookup::from)
    }

    fn lookup(&mut self, md5: &str) -> Result<Option<FetchedMap>, SetLookup> {
        self.check()?;
        self.inner.lookup(md5).map_err(SetLookup::from)
    }

    fn batch_size(&self) -> usize {
        self.inner.batch_size()
    }

    fn lookup_size(&self) -> usize {
        self.inner.lookup_size()
    }

    fn lookups(&mut self, md5s: &[String]) -> Result<Vec<Option<FetchedMap>>, SetLookup> {
        self.check()?;
        self.inner.lookups(md5s).map_err(SetLookup::from)
    }

    fn set_name(&self, set_id: u32) -> Option<String> {
        self.inner.set_name(set_id)
    }
}

impl Session {
    fn create(window: &MainWindow) -> Rc<Self> {
        let table = Rc::new(RefCell::new(Table::default()));
        Rc::new(Session {
            rows: Rc::new(RowsModel::new(table.clone())),
            table,
            tab: Cell::new(Tab::Lost),
            chosen_sources: Cell::new(None),
            query: RefCell::new(String::new()),
            entries: RefCell::new(Vec::new()),
            folder: RefCell::new(None),
            clipboard: RefCell::new(Clipboard::system()),
            copied: slint::Timer::default(),
            pictures_reset: slint::Timer::default(),
            choices: RefCell::new(Choices::default()),
            uploading: RefCell::new(None),
            pending_delete: RefCell::new(None),
            opens_milestones: Cell::new(false),
            pictures_page: RefCell::new(None),
            opener: RefCell::new(Arc::new(|target| open::that(target))),
            revoker: RefCell::new(Arc::new(|login: Login| {
                thread::spawn(move || {
                    let _ = Server::new(Http::new(USER_AGENT), &login.server)
                        .with_session(&login.token)
                        .logout();
                });
            })),
            agreer: RefCell::new(Arc::new(|login: Login| {
                Server::new(Http::new(USER_AGENT), &login.server)
                    .with_session(&login.token)
                    .agree(setup::TERMS_VERSION)
            })),
            courier: RefCell::new(send::over_http()),
            sent_epoch: Cell::new(0),
            publish_next: Cell::new(false),
            quiet_next: Cell::new(false),
            replays_next: RefCell::new(None),
            pictures_next: RefCell::new(None),
            replays_running: RefCell::new(None),
            replays_turned_away: RefCell::new(Vec::new()),
            top_rows: RefCell::new(Vec::new()),
            marks: RefCell::new(Vec::new()),
            picture_tops: RefCell::new(Vec::new()),
            open_groups: RefCell::new(std::collections::BTreeSet::new()),
            images_scroll: Cell::new((0.0, 0.0, 0.0)),
            preview_room: Cell::new(0.0),
            preview_shown: RefCell::new(Vec::new()),
            preview_wanted: RefCell::new(Vec::new()),
            preview_epoch: Cell::new(0),
            preview_timer: slint::Timer::default(),
            window: window.clone_strong(),
            weak: window.as_weak(),
            log: Rc::new(VecModel::default()),
            updated: RefCell::new(None),
            renderer: RefCell::new(None),
            log_file: setup::data_root()
                .map(|dir| dir.join("log.txt"))
                .inspect(|file| crate::log::rotate(file)),
            credentials: RefCell::new(None),
            login: RefCell::new(None),
            login_epoch: Cell::new(0),
            avatar: RefCell::new(None),
            rendered: Cell::new(0),
            scan: RefCell::new(ScanState::default()),
            shown: Cell::new(0),
            refreshing: Cell::new(false),
            counts: Cell::new((0, 0)),
            reason: RefCell::new(None),
            history: RefCell::new(None),
            history_chart: RefCell::new(None),
            chart_width: Cell::new(900.0),
            maps: RefCell::new(Vec::new()),
            missing: RefCell::new(None),
            finder: RefCell::new(None),
            maps_finished: Cell::new(0),
            unpicked_maps: RefCell::new(std::collections::HashSet::new()),
            profile_sets: RefCell::default(),
            stop_downloads: Arc::new(AtomicBool::new(false)),
            stop_finding: Arc::new(AtomicBool::new(false)),
            stop_restore: Arc::new(AtomicBool::new(false)),
            logged_out: Cell::new(false),
            mirror: RefCell::new(Arc::new(|| -> Box<dyn Mirror> {
                Box::new(ureq::Agent::from(
                    ureq::Agent::config_builder()
                        .timeout_global(Some(DOWNLOAD_TIMEOUT))
                        .user_agent(USER_AGENT)
                        .build(),
                ))
            })),
            closed: Arc::new(AtomicBool::new(false)),
            cancel: RefCell::new(Arc::new(AtomicBool::new(false))),
            login_stop: RefCell::new(Arc::new(AtomicBool::new(false))),
            settings: RefCell::new(Settings::default()),
            player: Cell::new(None),
            shown_player: Cell::new(None),
            card_player: Cell::new(None),
            redraws: Cell::new(false),
            cover_fetcher: RefCell::new(None),
            redrawn: RefCell::new(HashSet::new()),
            opened: Cell::new(Opened::Row(0)),
            banner: Cell::new(None),
            no_lost: RefCell::new(String::new()),
            shown_name: RefCell::new(String::new()),
            sheets: RefCell::new(Vec::new()),
            timeline: RefCell::new(None),
            restored_scores: RefCell::default(),
            imports: RefCell::default(),
            restored_history: RefCell::new(None),
            visible_sets: Cell::new((0, 0)),
            pending_covers: slint::Timer::default(),
            card_source: Cell::new(None),
            card_stop: RefCell::default(),
            covers_requested: RefCell::new(HashSet::new()),
            recent_covers: RefCell::default(),
            profile_rows: RefCell::new(Vec::new()),
            report_generation: Cell::new(0),
            epoch: Cell::new(0),
            dialog: Arc::new(AtomicBool::new(false)),
        })
    }
}

pub fn run_with(prepare: impl FnOnce(&MainWindow)) -> Result<()> {
    let window = MainWindow::new()?;
    #[cfg(debug_assertions)]
    window.global::<State>().set_offline_preview(
        std::env::var("OSU_SCANS_OFFLINE_PREVIEW").as_deref() == Ok("1")
            && shared::server_url().starts_with("http://127.0.0.1:"),
    );
    slint::set_xdg_app_id(APP_ID)?;
    #[cfg(target_os = "linux")]
    if let Some(data) = setup::data_home() {
        let _ = osu_scans_app::launcher::migrate(&data);
    }
    prepare(&window);
    let session = Session::create(&window);
    session.redraws.set(true);
    session.card_source.set(Some(|| Box::new(HttpFetch::new())));
    if !window.global::<State>().get_offline_preview() {
        *session.cover_fetcher.borrow_mut() = Some(Arc::new(|keys, dir, local| {
            rasters::artwork(
                &[],
                keys,
                dir,
                Some(local),
                &mut HttpFetch::new(),
                &mut |_, _| {},
            );
        }));
    }
    let closed = session.closed.clone();
    let leaving = session.clone();
    window.window().on_close_requested(move || {
        leaving.remember_size();
        leaving.stop_downloads.store(true, Ordering::Relaxed);
        leaving.stop_finding.store(true, Ordering::Relaxed);
        leaving.stop_restore.store(true, Ordering::Relaxed);
        leaving.cancel_cards();
        closed.store(true, Ordering::Relaxed);
        slint::CloseRequestResponse::HideWindow
    });
    crate::layout::bind(&window);
    crate::shortcuts::bind(window.window());
    session.setup(&window);
    SESSION.with(|slot| *slot.borrow_mut() = Some(session.clone()));
    let opened = session.clone();
    slint::Timer::single_shot(Duration::from_millis(40), move || opened.fit_screen());
    let timer = slint::Timer::default();
    let watcher = session.clone();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(500),
        move || {
            watcher.refresh_avatar();
            watcher.refresh_previews();
        },
    );
    window.run()?;
    Ok(())
}

fn clamped_scores(count: u16) -> u16 {
    count.clamp(*setup::SCORES_TO_SHOW.start(), *setup::SCORES_TO_SHOW.end())
}

fn stored_credentials() -> Option<Credentials> {
    keys::from_env().or_else(|| setup::credentials_file().and_then(|path| keys::load(&path)))
}

fn stored_login() -> Option<Login> {
    setup::session_file().and_then(|path| stored::load_for(&path, &shared::server_url()))
}

fn load_settings() -> Settings {
    setup::config_file()
        .map(|path| setup::load_settings(&path))
        .unwrap_or_default()
}

impl Session {
    fn setup(self: &Rc<Self>, window: &MainWindow) {
        let state = window.global::<State>();
        state.set_log(ModelRc::from(self.log.clone()));
        state.set_rows(ModelRc::from(self.rows.clone()));
        state.set_version(env!("CARGO_PKG_VERSION").into());
        self.open_settings();
        self.restore_size();
        {
            let settings = self.settings.borrow();
            state.set_scores_to_show(i32::from(clamped_scores(settings.scores_to_show)));
            state.set_stars_strict(settings.strict_stars);
            state.set_stars_loved(settings.loved_stars);
            state.set_stars_unranked(settings.unranked_stars);
        }
        self.show_tab(self.tab.get());
        self.bind(&state);
        self.bind_extras(&state);
        self.load_newest();
        self.refresh_avatar();
        self.restore(stored_login(), stored_credentials());
        let leftovers = std::mem::take(&mut self.settings.borrow_mut().update_leftovers);
        if !leftovers.is_empty() {
            for leftover in &leftovers {
                osu_scans_app::updates::remove_leftover(leftover);
            }
            self.change_settings(|settings| settings.update_leftovers.clear());
        }
        if update::due(
            self.settings.borrow().update_checked_at,
            pipeline::unix_now(),
        ) {
            self.check_updates(false);
        }
    }

    fn open_settings(&self) {
        let state = self.window.global::<State>();
        let before = load_settings();
        let known = before.osu_dir.is_some() || before.player.is_some();
        if let Ok(dir) = setup::resolve_osu_dir(None) {
            state.set_osu_dir(show_path(&dir).into());
        }
        if let Ok(Some(dir)) = setup::resolve_lazer_dir(None) {
            state.set_lazer_dir(show_path(&dir).into());
        }
        *self.settings.borrow_mut() = load_settings();
        let found = (
            !state.get_osu_dir().is_empty(),
            !state.get_lazer_dir().is_empty(),
        );
        let client = self.settings.borrow().client.or(match found {
            (true, false) => Some(Client::Stable),
            (false, true) => Some(Client::Lazer),
            _ => None,
        });
        match client {
            Some(client) => {
                state.set_client(client_index(client));
                if self.settings.borrow().client.is_none() {
                    self.change_settings(|settings| settings.client = Some(client));
                }
            }
            None => state.set_client_open(true),
        }
        if found == (false, false) && client.is_some() {
            self.complain(NEEDS_FOLDER);
        }
        self.note_update(known);
    }

    fn forget_restore_view(&self) {
        let state = self.window.global::<State>();
        if state.get_restored() || state.get_restore_read() {
            let saved = state.get_restore_saved();
            self.clear_restore();
            state.set_restore_saved(saved);
        }
    }

    fn choose_client(&self, index: i32) {
        let Some(client) = client_at(index) else {
            return;
        };
        let state = self.window.global::<State>();
        if state.get_maps_busy() || state.get_busy() {
            return;
        }
        if state.get_client() != index {
            self.forget_restore_view();
        }
        state.set_client(index);
        state.set_client_open(false);
        self.change_settings(|settings| settings.client = Some(client));
        let missing = (client.reads_stable() && state.get_osu_dir().is_empty())
            || (client.reads_lazer() && state.get_lazer_dir().is_empty());
        if missing {
            self.complain(missing_folder(client));
        } else if state.get_status_failed() {
            state.set_status("".into());
        }
    }

    fn restore(self: &Rc<Self>, login: Option<Login>, credentials: Option<Credentials>) {
        let keys = credentials.is_some();
        *self.credentials.borrow_mut() = credentials;
        self.window.global::<State>().set_own_keys(keys);
        match login {
            Some(login) if !keys => self.adopt_login(login),
            _ => self.connect_with_keys(),
        }
    }

    fn connect_with_keys(self: &Rc<Self>) {
        if self.credentials.borrow().is_none() {
            return;
        }
        let Some(name) = self.saved_player().or_else(|| self.config_name()) else {
            return;
        };
        let state = self.window.global::<State>();
        state.set_connected(true);
        state.set_user_name(name.clone().into());
        self.fetch_profile(Account::Name(name));
    }

    fn adopt_login(self: &Rc<Self>, login: Login) {
        let state = self.window.global::<State>();
        self.dismiss_report();
        self.epoch.set(self.epoch.get() + 1);
        self.clear_restore();
        self.show_guest();
        state.set_restore_saved(crate::restore::saved(login.osu_id));
        state.set_logged_in(true);
        state.set_connected(true);
        state.set_editing_name(false);
        state.set_stats_ready(false);
        state.set_user_name(login.username.clone().into());
        let account = Account::Id(login.osu_id);
        *self.login.borrow_mut() = Some(login);
        self.show_sent();
        self.refresh_sent();
        self.fetch_profile(account);
        self.ask_terms_if_needed();
        self.report_agreement();
    }

    fn log_in(self: &Rc<Self>) {
        let state = self.window.global::<State>();
        let mut server = Server::new(Http::new(USER_AGENT), &shared::server_url());
        let pending = match loopback::begin(&server) {
            Ok(pending) => pending,
            Err(error) => {
                self.complain(&format!("Could not start the login: {error}"));
                return;
            }
        };
        self.login_epoch.set(self.login_epoch.get() + 1);
        let epoch = self.login_epoch.get();
        state.set_logging_in(true);
        self.say("");
        self.launch_or(
            "the browser",
            pending.url.clone().into(),
            Some(login_fallback(&pending.url)),
        );
        let stop = self.renew_login_stop();
        let weak = self.weak.clone();
        thread::spawn(move || {
            let result = loopback::wait_unless(&mut server, pending, loopback::LIMIT, &stop);
            on_ui(&weak, move |app| app.login_finished(epoch, result));
        });
    }

    fn renew_login_stop(&self) -> Arc<AtomicBool> {
        let fresh = Arc::new(AtomicBool::new(false));
        self.login_stop
            .replace(fresh.clone())
            .store(true, Ordering::Relaxed);
        fresh
    }

    fn say(&self, text: &str) {
        self.dismiss_report();
        let state = self.window.global::<State>();
        state.set_status_failed(false);
        state.set_status_done(false);
        state.set_status(text.into());
    }

    fn complain(&self, text: &str) {
        self.dismiss_report();
        let state = self.window.global::<State>();
        state.set_status_failed(true);
        state.set_status_done(false);
        state.set_status(text.into());
    }

    fn cancel_login(&self) {
        self.renew_login_stop();
        self.login_epoch.set(self.login_epoch.get() + 1);
        let state = self.window.global::<State>();
        state.set_logging_in(false);
        self.say("");
        self.log("Login cancelled");
    }

    fn login_finished(self: &Rc<Self>, epoch: u64, result: Result<Login, LoginError>) {
        if self.login_epoch.get() != epoch {
            return;
        }
        let state = self.window.global::<State>();
        state.set_logging_in(false);
        match result {
            Ok(login) => {
                if let Some(path) = setup::session_file()
                    && let Err(error) = stored::save(&path, &login)
                {
                    self.complain("Could not save the login");
                    self.log(&format!("Could not save the login: {error:#}"));
                    return;
                }
                self.say("");
                self.log(&format!("Logged in as {}", login.username));
                if state.get_terms_ticked() {
                    self.agree_terms();
                }
                self.adopt_login(login);
            }
            Err(error) => {
                let text = sentence(&error.to_string());
                self.log(&format!("Login failed: {text}"));
                self.complain(&text);
            }
        }
    }

    fn login_expired(&self) {
        *self.login.borrow_mut() = None;
        if let Some(path) = setup::session_file()
            && let Err(error) = stored::delete(&path)
        {
            self.log(&format!("Could not delete the saved login: {error:#}"));
        }
        self.disconnect();
        self.window
            .global::<State>()
            .set_status(LOGIN_EXPIRED.into());
    }

    fn saved_player(&self) -> Option<String> {
        self.settings.borrow().player.clone()
    }

    fn config_name(&self) -> Option<String> {
        let state = self.window.global::<State>();
        let dir = state.get_osu_dir().to_string();
        if dir.is_empty() {
            let lazer = state.get_lazer_dir().to_string();
            return (!lazer.is_empty())
                .then(|| detect::lazer_player(Path::new(&lazer)))
                .flatten();
        }
        setup::player(&setup::read_user_config(Path::new(&dir))).ok()
    }

    fn remember_size(&self) {
        let window = self.window.window();
        if window.is_maximized() || window.is_fullscreen() {
            return;
        }
        let size = window.size().to_logical(window.scale_factor());
        let kept = (size.width.round() as u32, size.height.round() as u32);
        self.change_settings(|settings| settings.window_size = Some(kept));
    }

    fn restore_size(&self) {
        let kept = self.settings.borrow().window_size;
        if let Some((width, height)) = kept {
            self.window
                .window()
                .set_size(LogicalSize::new(width as f32, height as f32));
        }
    }

    fn fit_screen(&self) {
        use slint::winit_030::WinitWindowAccessor;

        let window = self.window.window();
        let screen = window.with_winit_window(|native| {
            native.current_monitor().map(|monitor| {
                let size = monitor.size().to_logical::<f32>(monitor.scale_factor());
                (size.width, size.height)
            })
        });
        if window.is_maximized() || window.is_fullscreen() {
            return;
        }
        let size = window.size().to_logical(window.scale_factor());
        if let Some(Some(screen)) = screen
            && let Some((width, height)) = crate::layout::fit((size.width, size.height), screen)
        {
            window.set_size(LogicalSize::new(width, height));
        }
    }

    fn change_settings(&self, change: impl FnOnce(&mut Settings)) {
        let saved = {
            let mut settings = self.settings.borrow_mut();
            change(&mut settings);
            setup::config_file().map(|path| setup::save_settings(&path, &settings))
        };
        if let Some(Err(error)) = saved {
            self.log(&format!("Could not save the settings: {error:#}"));
        }
    }

    fn pick_strict_stars(&self, strict: bool) {
        let state = self.window.global::<State>();
        state.set_stars_strict(strict);
        self.change_settings(|settings| settings.strict_stars = strict);
        self.redraw_history();
        if state.get_has_images() {
            self.draw_images();
        }
    }

    fn pick_unranked_stars(&self, unranked: bool) {
        let state = self.window.global::<State>();
        state.set_stars_unranked(unranked);
        self.change_settings(|settings| settings.unranked_stars = unranked);
        self.redraw_history();
        if state.get_has_images() {
            self.draw_images();
        }
    }

    fn pick_loved_stars(&self, loved: bool) {
        let state = self.window.global::<State>();
        state.set_stars_loved(loved);
        self.change_settings(|settings| settings.loved_stars = loved);
        self.redraw_history();
        if state.get_has_images() {
            self.draw_images();
        }
    }

    fn note_update(&self, known: bool) {
        let current = env!("CARGO_PKG_VERSION");
        let seen = self.settings.borrow().version_seen.clone();
        if seen.as_deref() == Some(current) {
            return;
        }
        self.change_settings(|settings| settings.version_seen = Some(current.to_owned()));
        if seen.is_some() || known {
            self.say(&update_note(current));
            self.log(&format!("Updated to {current}"));
        }
    }

    fn redraw_old_pictures(&self) {
        if !self.redraws.get() {
            return;
        }
        let Some(folder) = self.folder.borrow().clone() else {
            return;
        };
        let state = self.window.global::<State>();
        let old = state.get_has_images() && drawn_version(&folder) < PICTURES_VERSION;
        if old && !state.get_drawing_images() && self.redrawn.borrow_mut().insert(folder) {
            self.log("Drawing the pictures of this scan anew: they are of an older version");
            self.draw_images();
        }
    }

    fn commit_scores(&self, text: &str) {
        if let Some(count) = setup::scores_to_show_typed(text) {
            let state = self.window.global::<State>();
            let changed = self.settings.borrow().scores_to_show != count;
            state.set_scores_to_show(i32::from(count));
            self.change_settings(|settings| settings.scores_to_show = count);
            if changed && state.get_feature() == 4 && state.get_has_images() {
                self.draw_images();
            }
        }
    }

    fn commit_pending_scores(&self) {
        let state = self.window.global::<State>();
        let pending = state.get_scores_pending();
        state.set_scores_pending("".into());
        self.commit_scores(&pending);
        state.set_outside_clicks(state.get_outside_clicks() + 1);
    }

    fn bind(self: &Rc<Self>, state: &State<'_>) {
        let session = self.clone();
        state.on_pick_folder(move || session.pick_folder("Choose the osu! or osu!lazer folder"));
        let session = self.clone();
        state.on_pick_folder_of(move |kind| {
            session.pick_folder(if kind == 2 {
                "Choose the osu!lazer folder"
            } else {
                "Choose the osu! folder"
            })
        });
        let session = self.clone();
        state.on_choose_client(move |index| session.choose_client(index));
        let session = self.clone();
        state.on_open_keys(move || session.open_keys());
        let session = self.clone();
        state.on_log_in(move || session.log_in());
        let session = self.clone();
        state.on_cancel_login(move || session.cancel_login());
        let session = self.clone();
        state.on_copy_callback_url(move || {
            session.put_on_clipboard("http://localhost".to_owned(), |app, result| match result {
                Ok(()) => app.toast("Copied to clipboard"),
                Err(error) => app.log(&format!("Could not copy the address: {error}")),
            });
        });
        let session = self.clone();
        state.on_change_player(move |text| session.change_player(&text));
        let session = self.clone();
        state.on_cancel_keys(move || session.window.global::<State>().set_keys_open(false));
        let session = self.clone();
        state.on_save_keys(move || session.save_keys());
        let session = self.clone();
        state.on_open_account_settings(move || session.launch("the page", ACCOUNT_SETTINGS.into()));
        let session = self.clone();
        state.on_ask_logout(move || {
            session.close_popups();
            if session.window.global::<State>().get_own_keys() {
                session.window.global::<State>().set_confirm_open(true);
            } else {
                session.log_out();
            }
        });
        let session = self.clone();
        state.on_cancel_logout(move || session.window.global::<State>().set_confirm_open(false));
        let session = self.clone();
        state.on_confirm_logout(move || session.log_out());
        let session = self.clone();
        state.on_commit_scores(move |text| session.commit_scores(&text));
        let session = self.clone();
        state.on_start_scan(move || session.start_scan());
        let session = self.clone();
        state.on_cancel_scan(move || session.cancel_scan());
        let session = self.clone();
        state.on_report_scan(move || session.report_scan());
        let session = self.clone();
        state.on_set_tab(move |index| session.show_tab(Tab::from_index(index)));
        let session = self.clone();
        state.on_toggle_source(move |index| session.toggle_source(index));
        let session = self.clone();
        state.on_toggle_top_source(move |index| session.toggle_top_source(index));
        let session = self.clone();
        state.on_sort_by(move |index| session.sort_by(Column::from_index(index)));
        let session = self.clone();
        state.on_search_changed(move |text| session.search_changed(&text));
        let session = self.clone();
        state.on_select_scan(move |index| session.select_scan(index as usize));
        let session = self.clone();
        state.on_open_scan_folder(move || session.open_scan_folder());
        let session = self.clone();
        state.on_draw_images(move || session.draw_images());
        let session = self.clone();
        state.on_open_beatmap(move |id| {
            if id > 0 {
                session.launch("the page", format!("{BEATMAP_PAGE}{id}").into());
            }
        });
        let session = self.clone();
        state.on_copy_row(move |index| session.copy_row(index as usize));
        let session = self.clone();
        state.on_open_score(move |index| session.open_score(index as usize));
        state.on_fit_score_banner(rasters::fit_score_banner);
        let session = self.clone();
        state.on_open_restored(move |index| session.open_restored(index as usize));
        let session = self.clone();
        state.on_copy_restored(move |index| session.copy_restored(index as usize));
        let session = self.clone();
        state.on_pick_status(move |status, on| session.pick_status(status, on));
        let session = self.clone();
        state.on_copy_score(move || match session.opened.get() {
            Opened::Row(index) => session.copy_row(index),
            Opened::Milestone(sheet) => session.copy_milestone(sheet),
            Opened::Restored => {
                let page = session.window.global::<State>().get_score().page;
                if let Some(row) = session
                    .restored_scores
                    .borrow()
                    .items
                    .iter()
                    .find(|r| r.has_page(page.as_str()))
                {
                    session.copy_line(row.copy_text());
                }
            }
        });
        let session = self.clone();
        state.on_open_milestone(move |sheet| session.open_milestone(sheet));
        let session = self.clone();
        state.on_open_profile_year(move |year| session.open_profile_year(&year));
        let session = self.clone();
        state.on_copy_milestone(move |sheet| session.copy_milestone(sheet));
        let session = self.clone();
        state.on_open_score_page(move |page| {
            session.launch("the score page", format!("{SCORE_PAGE}{page}").into());
        });
        let session = self.clone();
        state.on_order_lost(move |order| session.order_lost(order == 1));
        let session = self.clone();
        state.on_delete_scan(move |index| session.ask_delete_scan(index as usize));
        let session = self.clone();
        state.on_delete_older_scans(move || session.ask_delete_older());
        let session = self.clone();
        state.on_confirm_delete(move || session.confirm_delete());
        let session = self.clone();
        state.on_cancel_delete(move || session.cancel_delete());
        let session = self.clone();
        state.on_results_opening(move || session.show_tab(session.tab.get()));
        let session = self.clone();
        state.on_images_scrolled(move |top, visible, content| {
            session.images_scrolled(top, visible, content)
        });
        let session = self.clone();
        state.on_step_picture(move |direction| session.step_picture(direction));
        let session = self.clone();
        state.on_preview_room_changed(move |room| session.preview_room_changed(room));
        let session = self.clone();
        state.on_open_image(move |index| session.open_image(index as usize));
        let session = self.clone();
        state.on_toggle_group(move |group| session.toggle_group(&group));
        let session = self.clone();
        state.on_copy_image(move |index| session.copy_image(index as usize));
        let session = self.clone();
        state.on_upload_all(move || session.copy_pictures_link());
        let session = self.clone();
        state.on_agree_terms(move || session.agree_terms());
    }

    fn bind_extras(self: &Rc<Self>, state: &State<'_>) {
        let session = self.clone();
        state.on_open_developer_site(move || session.launch("the page", DEVELOPER_SITE.into()));
        let session = self.clone();
        state.on_open_licenses(move || {
            session.launch(
                "the page",
                osu_scans_app::updates::licenses_page(env!("CARGO_PKG_VERSION")).into(),
            )
        });
        let session = self.clone();
        state.on_open_terms(move || session.launch("the page", TERMS_URL.into()));
        let session = self.clone();
        state.on_open_privacy(move || session.launch("the page", PRIVACY_URL.into()));
        let session = self.clone();
        state.on_chart_hover(move |x| {
            if let (Some(view), Some(chart)) = (
                session.history.borrow().as_ref(),
                session.history_chart.borrow().as_ref(),
            ) {
                crate::milestones_panel::hover(&session.window.global::<State>(), view, chart, x);
            }
        });
        let session = self.clone();
        state.on_chart_resized(move |width| {
            if (width - session.chart_width.get()).abs() >= 1.0 {
                session.chart_width.set(width);
                session.redraw_chart();
            }
        });
        let session = self.clone();
        state.on_history_view_picked(move |view| {
            session.window.global::<State>().set_history_view(view);
            session.redraw_chart();
        });
        let session = self.clone();
        state.on_stars_strict_picked(move |strict| session.pick_strict_stars(strict));
        let session = self.clone();
        state.on_stars_loved_picked(move |loved| session.pick_loved_stars(loved));
        let session = self.clone();
        state.on_stars_unranked_picked(move |unranked| session.pick_unranked_stars(unranked));
        let session = self.clone();
        state.on_history_star_kind_picked(move |kind| {
            session.window.global::<State>().set_history_star_kind(kind);
            session.redraw_history();
        });
        let session = self.clone();
        state.on_import_scores(move || session.import_scores());
        let session = self.clone();
        state.on_download_maps(move || session.download_maps());
        let session = self.clone();
        state.on_maps_opened(move || {
            if !session.window.global::<State>().get_logged_in() {
                session.visible_maps(0, 16);
            }
        });
        let session = self.clone();
        state.on_read_saved_results(move || session.read_saved_results());
        let session = self.clone();
        state.on_restore(move |local| session.restore_history(local));
        let session = self.clone();
        state.on_filter_restore(move || session.filter_restore());
        let session = self.clone();
        state.on_sort_restore(move |column| {
            let state = session.window.global::<State>();
            let desc = if state.get_restore_sort() == column {
                !state.get_restore_desc()
            } else {
                column != 0
            };
            state.set_restore_sort(column);
            state.set_restore_desc(desc);
            session.filter_restore();
        });
        let session = self.clone();
        state.on_sort_sets(move || {
            let state = session.window.global::<State>();
            state.set_sets_desc(!state.get_sets_desc());
            session.sort_sets();
            session.filter_restore();
        });
        let session = self.clone();
        state.on_show_score_set(move || session.show_score_set());
        let session = self.clone();
        state.on_review_download(move || session.review_download());
        let session = self.clone();
        state.on_choose_history(move |private| session.choose_history(private));
        let session = self.clone();
        state.on_visible_maps(move |first, count| {
            session.visible_maps(first.max(0) as usize, count.max(0) as usize)
        });
        let session = self.clone();
        state.on_find_sets(move || session.find_sets());
        let session = self.clone();
        state.on_stop_downloads(move || {
            session.stop_downloads.store(true, Ordering::Relaxed);
            session.window.global::<State>().set_maps_stopping(true);
        });
        let session = self.clone();
        state.on_stop_finding(move || session.stop_finding.store(true, Ordering::Relaxed));
        let session = self.clone();
        state.on_pick_map(move |set_id, on| session.pick_maps(Some(set_id as u32), on));
        let session = self.clone();
        state.on_pick_all_maps(move |on| session.pick_maps(None, on));
        let session = self.clone();
        state.on_open_set(move |id| {
            session.launch("the beatmap set page", format!("{SET_PAGE}{id}").into());
        });
        let session = self.clone();
        state.on_open_map(move |id| {
            session.launch("the map page", format!("https://osu.ppy.sh/b/{id}").into());
        });
        let session = self.clone();
        state.on_open_hall(move || {
            let page = match session.login.borrow().as_ref() {
                Some(login) => format!("{SITE}/rankings?me={}", login.osu_id),
                None => format!("{SITE}/rankings"),
            };
            session.launch("the page", page.into());
        });
        let session = self.clone();
        state.on_open_profile(move || {
            let page = session
                .login
                .borrow()
                .as_ref()
                .map(|login| format!("{SITE}/u/{}", login.osu_id));
            if let Some(page) = page {
                session.launch("the page", page.into());
            }
        });
        let session = self.clone();
        state.on_open_about(move || {
            session.close_popups();
            session.show_cache_size();
            session.window.global::<State>().set_about_open(true);
        });
        let session = self.clone();
        state.on_close_about(move || session.window.global::<State>().set_about_open(false));
        let session = self.clone();
        state.on_clear_cache(move || session.clear_cache());
        let session = self.clone();
        state.on_check_updates(move || session.check_updates(true));
    }

    fn fetch_history_covers(&self) {
        let (Some(fetcher), Some(dir)) = (self.cover_fetcher.borrow().clone(), cache::covers_dir())
        else {
            return;
        };
        if self.busy() {
            return;
        }
        let history = if self.window.global::<State>().get_private_history() {
            &self.restored_history
        } else {
            &self.timeline
        };
        let keys: Vec<CoverKey> = history
            .borrow()
            .as_ref()
            .map(crate::share::milestones::cover_keys)
            .unwrap_or_default()
            .into_iter()
            .filter(|key| match key {
                CoverKey::Set(id) => {
                    map_cards::read(&dir, *id, |p| p.is_file().then_some(())).is_none()
                }
                CoverKey::Map(_) => false,
            })
            .collect();
        if keys.is_empty() {
            return;
        }
        let weak = self.weak.clone();
        let library = self.artwork_source();
        thread::spawn(move || {
            let local = library();
            fetcher(&keys, &dir, &local);
            on_ui(&weak, |app| app.refresh_history_covers());
        });
    }

    fn show_cache_size(&self) {
        let bytes = setup::cache_root().map_or(0, |root| cache::size(&root));
        self.window
            .global::<State>()
            .set_cache_size(size_text(bytes).into());
    }

    fn clear_cache(&self) {
        let Some(root) = setup::cache_root() else {
            self.log("Could not find the cache folder");
            return;
        };
        match cache::clear(&root) {
            Ok(removed) => {
                self.log(&format!("Cache cleared: {removed} files removed"));
            }
            Err(error) => {
                self.log(&format!("Could not clear the cache: {error:#}"));
                self.toast("Could not clear the cache");
            }
        }
        self.refresh_history_covers();
        self.show_cache_size();
        self.fetch_history_covers();
    }

    fn check_updates(self: &Rc<Self>, asked: bool) {
        let state = self.window.global::<State>();
        if state.get_checking_updates() {
            return;
        }
        if let Some(version) = self.updated.borrow().clone() {
            if asked {
                self.log(&format!(
                    "Version {version} is installed; restart the program to use it"
                ));
            }
            return;
        }
        state.set_checking_updates(true);
        let weak = self.weak.clone();
        thread::spawn(move || {
            let agent = |timeout| -> ureq::Agent {
                ureq::Agent::config_builder()
                    .timeout_global(Some(timeout))
                    .user_agent(osu_scans_app::online::USER_AGENT)
                    .build()
                    .into()
            };
            let outcome = latest_release(&agent(UPDATE_TIMEOUT)).map(|release| {
                update::update(
                    release,
                    env!("CARGO_PKG_VERSION"),
                    update::official(),
                    &std::env::current_exe().unwrap_or_default(),
                    osu_scans_app::updates::PUBLIC_KEY,
                    &mut agent(DOWNLOAD_TIMEOUT),
                )
            });
            on_ui(&weak, move |app| {
                app.window.global::<State>().set_checking_updates(false);
                match outcome {
                    Ok(outcome) => {
                        if !matches!(outcome, Outcome::Failed(_)) {
                            app.change_settings(|settings| {
                                settings.update_checked_at = Some(pipeline::unix_now())
                            });
                        }
                        if asked || !outcome.quiet() {
                            app.log(&outcome.text());
                        }
                        match outcome {
                            Outcome::Updated { version, installed } => {
                                *app.updated.borrow_mut() = Some(version);
                                *app.renderer.borrow_mut() = Some(installed.old_program);
                                app.change_settings(|settings| {
                                    settings.update_leftovers = installed.leftovers
                                });
                            }
                            Outcome::Manual {
                                page: Some(page), ..
                            } if asked => {
                                app.launch("the page", page.into());
                            }
                            _ => {}
                        }
                    }
                    Err(error) if asked => {
                        app.log(&format!("Could not check for updates: {error:#}"))
                    }
                    Err(_) => {}
                }
            });
        });
    }

    fn load_newest(self: &Rc<Self>) {
        let Some(dir) = history::scans_dir() else {
            return;
        };
        let weak = self.weak.clone();
        thread::spawn(move || {
            let entries = history::list(&dir);
            let newest = load_newest(&entries, history::load);
            on_ui(&weak, move |app| {
                let zone = TimeZone::system();
                for (made_at, error) in &newest.failures {
                    app.log(&format!(
                        "Could not load the scan from {}: {error}",
                        when(*made_at, &zone)
                    ));
                }
                let folder = newest
                    .loaded
                    .as_ref()
                    .map(|(index, _)| entries[*index].folder.clone());
                *app.entries.borrow_mut() = entries;
                match newest.loaded {
                    Some((index, scan)) => app.open_newest(index, folder, &scan),
                    None => app.start_on_milestones(),
                }
            });
        });
    }

    fn open_newest(&self, index: usize, folder: Option<PathBuf>, scan: &history::SavedScan) {
        self.show_scan(index, folder, scan);
        if scan.timeline.is_some() {
            self.start_on_milestones();
        }
    }

    fn start_on_milestones(&self) {
        let state = self.window.global::<State>();
        if state.get_feature() != 1 {
            return;
        }
        if self.window.get_two_columns() {
            state.set_feature(2);
        } else {
            state.set_milestones_first(true);
        }
    }

    fn select_scan(self: &Rc<Self>, index: usize) {
        let state = self.window.global::<State>();
        state.set_scans_open(false);
        if state.get_maps_busy() {
            return;
        }
        let Some(entry) = self.entries.borrow().get(index).cloned() else {
            return;
        };
        let weak = self.weak.clone();
        thread::spawn(move || {
            let loaded = history::load(&entry.folder);
            on_ui(&weak, move |app| match loaded {
                Ok(_) if app.window.global::<State>().get_maps_busy() => (),
                Ok(scan) => app.show_scan(index, Some(entry.folder), &scan),
                Err(error) => app.log(&format!("Could not open the scan: {error:#}")),
            });
        });
    }

    fn register(&self, folder: &Path, scan: &history::SavedScan) {
        if let Some(dir) = history::scans_dir() {
            *self.entries.borrow_mut() = history::list(&dir);
        }
        self.show_scan(0, Some(folder.to_path_buf()), scan);
    }

    fn show_scan(&self, index: usize, folder: Option<PathBuf>, scan: &history::SavedScan) {
        let zone = TimeZone::system();
        let state = self.window.global::<State>();
        let mut table = Table::from_scan(scan);
        if let Some(chosen) = self.chosen_sources.get() {
            table.use_sources(chosen);
        } else {
            let mut saved = table.all_sources();
            saved[Tab::UnrankedTop.index()] = self.settings.borrow().unranked_top;
            table.use_sources(saved);
        }
        state.set_has_top(table.has_top());
        state.set_has_extras(table.has_extras());
        state.set_extras_counted(table.extras_counted());
        state.set_tile_unranked(crate::share::model::loved_gain(scan).into());
        let tab = self.tab.get();
        if (tab.unranked() && !table.has_extras()) || (tab == Tab::Top && !table.has_top()) {
            self.tab.set(Tab::Lost);
        }
        *self.table.borrow_mut() = table;
        *self.folder.borrow_mut() = folder;
        self.shown_player.set(Some(scan.player_id));
        *self.top_rows.borrow_mut() = replays::in_top(scan);
        self.marks.borrow_mut().clear();
        self.relist(index);
        state.set_scan_date(when_short(scan.made_at, &zone).into());
        *self.shown_name.borrow_mut() = scan.player_name.clone();
        self.name_scan_player();
        *self.no_lost.borrow_mut() = scan
            .zero_reason()
            .unwrap_or_else(|| "This scan found no plays that a higher score replaced.".into());
        self.show_picks();
        state.set_has_results(true);
        self.show_history(scan);
        if !state.get_restore_scanning() {
            state.invoke_clear_restore_scan();
            self.show_maps(scan);
            if let Some(history) = scan.restored_timeline.as_ref() {
                self.restored_history.replace(Some(history.clone()));
                state.set_restored_history_available(true);
            } else {
                self.restored_history.replace(None);
                state.set_restored_history_available(false);
            }
        }
        self.refresh_shared();
        self.redraw_old_pictures();
        self.show_tab(self.tab.get());
        self.show_sent();
        self.refresh_sent();
        let waiting = self
            .shown_sent()
            .is_some_and(|sent| !sent.queued.is_empty());
        if waiting && let Some(folder) = self.folder.borrow().clone() {
            self.send_replays(&folder);
        }
    }

    fn relist(&self, fallback: usize) {
        let zone = TimeZone::system();
        let folder = self.folder.borrow().clone();
        let index = folder
            .as_ref()
            .and_then(|folder| {
                self.entries
                    .borrow()
                    .iter()
                    .position(|entry| &entry.folder == folder)
            })
            .unwrap_or(fallback);
        let labels: Vec<slint::SharedString> = self
            .entries
            .borrow()
            .iter()
            .map(|entry| when(entry.made_at, &zone).into())
            .collect();
        let state = self.window.global::<State>();
        state.set_scans(ModelRc::new(VecModel::from(labels)));
        state.set_scan_selected(index as i32);
        self.mark_scans();
    }

    fn mark_scans(&self) {
        let server = self.sending_login().map(|login| login.server);
        let marks: Vec<i32> = self
            .entries
            .borrow()
            .iter()
            .map(|entry| {
                let sent = server
                    .as_deref()
                    .and_then(|server| history::submission(&entry.folder, server));
                match sent {
                    Some(sent) if send::published(&sent) => match sent.status.as_str() {
                        "verified" => 2,
                        "hidden" | "rejected" => 3,
                        _ => 1,
                    },
                    _ => 0,
                }
            })
            .collect();
        self.window
            .global::<State>()
            .set_scan_marks(ModelRc::new(VecModel::from(marks)));
    }

    fn ask_delete_scan(&self, index: usize) {
        let entry = match self.entries.borrow().get(index) {
            Some(entry) if index > 0 => entry.clone(),
            _ => return,
        };
        let date = when(entry.made_at, &TimeZone::system());
        let stays = if history::submission(&entry.folder, &shared::server_url()).is_some() {
            send::SERVER_COPY_STAYS
        } else {
            ""
        };
        self.ask_delete(
            vec![entry.folder],
            format!("Delete the scan from {date}? This can't be undone.{stays}"),
            format!("Deleted the scan from {date}"),
        );
    }

    fn ask_delete_older(self: &Rc<Self>) {
        if let Some(dir) = history::scans_dir() {
            self.reload_scans(&dir);
        }
        let folders: Vec<PathBuf> = self
            .entries
            .borrow()
            .iter()
            .skip(1)
            .map(|entry| entry.folder.clone())
            .collect();
        if folders.is_empty() {
            return;
        }
        let bytes: u64 = folders.iter().map(|folder| history::size(folder)).sum();
        let count = folders.len();
        let server = shared::server_url();
        let sent = folders
            .iter()
            .filter(|folder| history::submission(folder, &server).is_some())
            .count();
        let prompt = format!(
            "{}{}",
            older_prompt(count, bytes),
            send::server_copies(sent)
        );
        self.ask_delete(folders, prompt, older_done(count));
    }

    fn ask_delete(&self, folders: Vec<PathBuf>, message: String, done: String) {
        let state = self.window.global::<State>();
        state.set_scans_open(false);
        *self.pending_delete.borrow_mut() = Some(Removal { folders, done });
        let (question, detail) = message
            .split_once("? ")
            .map_or((message.as_str(), ""), |(question, detail)| {
                (question, detail)
            });
        let mark = if detail.is_empty() { "" } else { "?" };
        state.set_delete_message(format!("{question}{mark}").into());
        state.set_delete_detail(detail.into());
        state.set_delete_confirm_open(true);
    }

    fn cancel_delete(&self) {
        *self.pending_delete.borrow_mut() = None;
        self.window.global::<State>().set_delete_confirm_open(false);
    }

    fn confirm_delete(self: &Rc<Self>) {
        self.window.global::<State>().set_delete_confirm_open(false);
        let Some(removal) = self.pending_delete.borrow_mut().take() else {
            return;
        };
        let Some(dir) = history::scans_dir() else {
            self.fail_removal("cannot find the scan history");
            return;
        };
        let weak = self.weak.clone();
        thread::spawn(move || {
            let result = history::remove(&dir, &removal.folders, delete_folders);
            on_ui(&weak, move |app| {
                match result {
                    Ok(()) => {
                        app.log(&removal.done);
                        app.toast("Deleted");
                    }
                    Err(error) => app.fail_removal(&format!("{error:#}")),
                }
                app.reload_scans(&dir);
            });
        });
    }

    fn fail_removal(&self, reason: &str) {
        self.log(&format!("Could not delete the scans: {reason}"));
        self.toast("Could not delete: see the log");
    }

    fn reload_scans(self: &Rc<Self>, dir: &Path) {
        let shown = self.folder.borrow().clone();
        let read = reread(dir, shown.as_deref());
        *self.entries.borrow_mut() = read.entries;
        self.relist(read.index);
        if read.shown_gone {
            self.select_scan(0);
        }
    }

    fn refresh_shared(&self) {
        let found = self
            .folder
            .borrow()
            .as_deref()
            .map(images_in)
            .unwrap_or_default();
        let state = self.window.global::<State>();
        state.set_has_images(!found.is_empty());
        state.set_pictures_count(found.len() as i32);
        self.choices.borrow_mut().replace(found);
        self.refresh_previews();
    }

    fn sending_login(&self) -> Option<Login> {
        if self.credentials.borrow().is_some() || !self.agreed() {
            return None;
        }
        self.login.borrow().clone()
    }

    fn shown_sent(&self) -> Option<history::Sent> {
        let login = self.sending_login()?;
        history::submission(self.folder.borrow().as_deref()?, &login.server)
    }

    fn show_sent(&self) {
        self.mark_scans();
        let sent = self.shown_sent();
        let state = self.window.global::<State>();
        state.set_sent_state(sent.as_ref().map(send::label).unwrap_or_default().into());
        state.set_sent_public(sent.as_ref().is_some_and(send::published));
        state.set_sent_verified(sent.as_ref().is_some_and(|sent| sent.status == "verified"));
        state.set_sent_blocked(
            sent.as_ref()
                .is_some_and(|sent| matches!(sent.status.as_str(), "hidden" | "rejected")),
        );
        let marks: Vec<(usize, i32)> = sent
            .iter()
            .flat_map(|sent| {
                let shared = sent.replays.keys().map(|&row| (row, 4));
                shared.chain(sent.queued.iter().map(|&row| (row, 3)))
            })
            .collect();
        if *self.marks.borrow() != marks {
            self.table.borrow_mut().set_replays(&marks);
            self.rows.refresh();
            *self.marks.borrow_mut() = marks;
        }
    }

    fn agreed(&self) -> bool {
        self.settings.borrow().terms_agreed.as_deref() == Some(setup::TERMS_VERSION)
    }

    fn ask_terms_if_needed(&self) {
        let waiting =
            self.login.borrow().is_some() && self.credentials.borrow().is_none() && !self.agreed();
        self.window.global::<State>().set_terms_open(waiting);
    }

    fn agree_terms(&self) {
        self.change_settings(|settings| {
            settings.terms_agreed = Some(setup::TERMS_VERSION.to_owned());
        });
        let state = self.window.global::<State>();
        state.set_terms_open(false);
        state.set_terms_ticked(false);
        self.log("Agreed to the terms: new scans, pictures and lost replays are public");
        self.report_agreement();
    }

    fn report_agreement(&self) {
        let reported =
            self.settings.borrow().terms_reported.as_deref() == Some(setup::TERMS_VERSION);
        let Some(login) = self.sending_login().filter(|_| !reported) else {
            return;
        };
        let agree = self.agreer.borrow().clone();
        let weak = self.weak.clone();
        thread::spawn(move || {
            if agree(login).is_ok() {
                on_ui(&weak, |app| {
                    app.change_settings(|settings| {
                        settings.terms_reported = Some(setup::TERMS_VERSION.to_owned());
                    });
                });
            }
        });
    }

    fn publish_after_scan(self: &Rc<Self>) {
        if self.window.global::<State>().get_offline_preview() {
            return;
        }
        let Some(login) = self.sending_login() else {
            return;
        };
        let Some(folder) = self.folder.borrow().clone() else {
            return;
        };
        let own = self.shown_player.get() == Some(login.osu_id);
        if self.shown_sent().is_some() {
            if own {
                self.send_pictures(&folder);
            }
            return;
        }
        let wanted = !self.top_rows.borrow().is_empty();
        self.quiet_next.set(true);
        self.publish_next.set(true);
        *self.pictures_next.borrow_mut() = own.then(|| folder.clone());
        *self.replays_next.borrow_mut() = wanted.then_some(folder);
        self.submit_scan();
        if !self.window.global::<State>().get_sending() {
            self.quiet_next.set(false);
            self.publish_next.set(false);
            self.replays_next.borrow_mut().take();
            self.pictures_next.borrow_mut().take();
        }
    }

    fn send_pictures(&self, folder: &Path) {
        let images = images_in(folder);
        if self.uploading.borrow().is_none() && !images.is_empty() {
            self.upload_all(images, true, folder);
        }
    }

    fn queue_top_replays(&self, folder: &Path) {
        let Some(login) = self.sending_login() else {
            return;
        };
        let Some(mut sent) = history::submission(folder, &login.server) else {
            return;
        };
        let shown = self.folder.borrow().as_deref() == Some(folder);
        let rows = if shown {
            self.top_rows.borrow().clone()
        } else {
            history::load(folder)
                .map(|scan| replays::in_top(&scan))
                .unwrap_or_default()
        };
        let fresh: Vec<usize> = rows
            .into_iter()
            .filter(|row| !sent.replays.contains_key(row))
            .collect();
        sent.queued.extend(fresh);
        match history::remember(folder, &sent) {
            Ok(()) => self.send_replays(folder),
            Err(error) => self.log(&format!("Could not keep the replays to share: {error:#}")),
        }
        if shown {
            self.show_sent();
        }
    }

    fn send_replays(&self, folder: &Path) {
        let Some(login) = self.sending_login() else {
            return;
        };
        let osu_dir = self.window.global::<State>().get_osu_dir().to_string();
        let lazer = self.settings.borrow().lazer_dir.clone();
        if osu_dir.is_empty() && lazer.is_none() {
            return;
        }
        if self.replays_running.borrow().is_some() {
            let mut turned_away = self.replays_turned_away.borrow_mut();
            if !turned_away.iter().any(|waiting| waiting == folder) {
                turned_away.push(folder.to_path_buf());
            }
            return;
        }
        let Some(id) = history::submission(folder, &login.server).map(|sent| sent.id) else {
            return;
        };
        let stop = Arc::new(AtomicBool::new(false));
        *self.replays_running.borrow_mut() = Some((folder.to_path_buf(), stop.clone()));
        let folders = replays::ReplayFolders {
            stable: PathBuf::from(osu_dir).join("Data").join("r"),
            lazer,
        };
        let courier = self.courier.borrow().clone();
        let weak = self.weak.clone();
        let folder = folder.to_path_buf();
        let now = pipeline::unix_now();
        thread::spawn(move || {
            let mut report = |change: &replays::Change| {
                let (folder, id, change) = (folder.clone(), id.clone(), change.clone());
                on_ui(&weak, move |app| app.replay_changed(&folder, &id, &change));
                !stop.load(Ordering::Relaxed)
            };
            let result = send::share_replays(&courier, &login, &folder, &folders, now, &mut report);
            on_ui(&weak, move |app| app.replayed(&folder, result));
        });
    }

    fn replay_changed(&self, folder: &Path, id: &str, change: &replays::Change) {
        let Some(login) = self.sending_login() else {
            return;
        };
        let Some(mut sent) =
            history::submission(folder, &login.server).filter(|sent| sent.id == id)
        else {
            return;
        };
        replays::apply(&mut sent, change);
        if let Err(error) = history::remember(folder, &sent) {
            self.log(&format!("Could not keep the shared replays: {error:#}"));
            return;
        }
        if self.folder.borrow().as_deref() == Some(folder) {
            self.show_sent();
        }
    }

    fn stop_share(&self, folder: &Path) {
        if let Some((running, stop)) = &*self.replays_running.borrow()
            && running == folder
        {
            stop.store(true, Ordering::Relaxed);
        }
        self.replays_turned_away
            .borrow_mut()
            .retain(|waiting| waiting != folder);
    }

    fn replayed(&self, folder: &Path, result: Result<send::Shared>) {
        self.replays_running.borrow_mut().take();
        match result {
            Ok(shared) => {
                for line in &shared.lines {
                    self.log(line);
                }
                if let Some(text) = shared.summary() {
                    self.toast(&text);
                }
            }
            Err(error) => self.log(&format!("Could not share the replays: {error:#}")),
        }
        if self.folder.borrow().as_deref() == Some(folder) {
            self.show_sent();
        }
        let next = {
            let mut turned_away = self.replays_turned_away.borrow_mut();
            (!turned_away.is_empty()).then(|| turned_away.remove(0))
        };
        if let Some(next) = next {
            self.send_replays(&next);
        }
    }

    fn submit_scan(&self) {
        if self.shown_sent().is_none() {
            self.send(|folder| Ok(Call::Submit(submission::body(&history::load(folder)?)?)));
        }
    }

    fn send_about(&self, call: fn(String) -> Call) {
        if let Some(sent) = self.shown_sent() {
            self.send(move |_| Ok(call(sent.id)));
        }
    }

    fn send(&self, call: impl FnOnce(&Path) -> Result<Call> + Send + 'static) {
        let state = self.window.global::<State>();
        let folder = self.folder.borrow().clone();
        let (Some(login), Some(folder)) = (self.sending_login(), folder) else {
            return;
        };
        if self.busy() || state.get_sending() {
            return;
        }
        state.set_sending(true);
        self.sent_epoch.set(self.sent_epoch.get() + 1);
        let courier = self.courier.borrow().clone();
        let weak = self.weak.clone();
        thread::spawn(move || {
            let result = call(&folder).and_then(|call| Ok(courier(&login, call)?));
            on_ui(&weak, move |app| app.answered(&folder, result));
        });
    }

    fn answered(&self, folder: &Path, result: Result<Reply>) {
        self.window.global::<State>().set_sending(false);
        let quiet = self.quiet_next.replace(false);
        let replays = self.replays_next.borrow_mut().take().as_deref() == Some(folder);
        let pictures = self.pictures_next.borrow_mut().take().as_deref() == Some(folder);
        let publish_next =
            self.publish_next.replace(false) && self.folder.borrow().as_deref() == Some(folder);
        let Some(login) = self.sending_login() else {
            return;
        };
        let before = history::submission(folder, &login.server);
        match result {
            Ok(Reply::Sent(answer)) => {
                let mut sent = before
                    .as_ref()
                    .filter(|old| old.id == answer.id)
                    .map_or_else(
                        || history::Sent::new(&answer, &login.server),
                        |old| old.answered(&answer),
                    );
                if !send::published(&sent) {
                    sent.queued.clear();
                    sent.retry_at = None;
                    self.stop_share(folder);
                }
                let done = send::done(before.as_ref(), &sent);
                match history::remember(folder, &sent) {
                    Ok(()) if publish_next && !send::published(&sent) => {
                        self.log(&format!("{done}: {}", sent.id));
                        if replays {
                            *self.replays_next.borrow_mut() = Some(folder.to_path_buf());
                        }
                        if pictures {
                            *self.pictures_next.borrow_mut() = Some(folder.to_path_buf());
                        }
                        self.quiet_next.set(quiet);
                        self.send_about(Call::Publish);
                    }
                    Ok(()) => {
                        self.log(&format!("{done}: {}", sent.id));
                        if !quiet {
                            self.toast(done);
                        }
                        if send::published(&sent) && pictures {
                            self.send_pictures(folder);
                        }
                        if send::published(&sent) && replays {
                            self.queue_top_replays(folder);
                        }
                    }
                    Err(error) => {
                        self.send_failed(&format!("Could not keep the answer: {error:#}"))
                    }
                }
            }
            Ok(Reply::Deleted) => {
                self.stop_share(folder);
                self.forget_sent(folder);
                self.log("Deleted the scan from the osu!Scans server");
                self.toast("Deleted from the server");
            }
            Ok(Reply::Listed(_) | Reply::Replayed(_) | Reply::Pictured(_)) => {}
            Err(error) => match error.downcast_ref::<ApiError>() {
                Some(ApiError::LoginRequired) => {
                    self.login_expired();
                    self.toast(LOGIN_EXPIRED);
                }
                Some(ApiError::NotOnServer) => {
                    self.forget_sent(folder);
                    self.send_failed(&sentence(&error.to_string()));
                }
                _ if quiet => self.log(&format!(
                    "Could not save the scan to your profile: {}",
                    sentence(&format!("{error:#}"))
                )),
                _ => self.send_failed(&sentence(&format!("{error:#}"))),
            },
        }
        if self.folder.borrow().as_deref() == Some(folder) {
            self.show_sent();
        }
    }

    fn refresh_sent(&self) {
        let folder = self.folder.borrow().clone();
        let (Some(login), Some(folder)) = (self.sending_login(), folder) else {
            return;
        };
        if history::submission(&folder, &login.server).is_none() {
            return;
        }
        let epoch = self.sent_epoch.get();
        let courier = self.courier.borrow().clone();
        let weak = self.weak.clone();
        thread::spawn(move || {
            let result = courier(&login, Call::List).map_err(anyhow::Error::from);
            on_ui(&weak, move |app| app.listed(&folder, epoch, result));
        });
    }

    fn listed(&self, folder: &Path, epoch: u64, result: Result<Reply>) {
        if self.sent_epoch.get() != epoch {
            return;
        }
        let Some(login) = self.sending_login() else {
            return;
        };
        let Some(sent) = history::submission(folder, &login.server) else {
            return;
        };
        match result {
            Ok(Reply::Listed(listed)) => match send::reconcile(&sent, &listed) {
                Some(fresh) if fresh == sent => {}
                Some(fresh) => {
                    if let Err(error) = history::remember(folder, &fresh) {
                        self.log(&format!("Could not keep the scan's state: {error:#}"));
                    }
                }
                None => {
                    self.forget_sent(folder);
                    self.log("The sent scan is no longer on the osu!Scans server");
                }
            },
            Ok(_) => {}
            Err(error) if matches!(error.downcast_ref(), Some(ApiError::LoginRequired)) => {
                self.login_expired();
                return;
            }
            Err(error) => self.log(&format!("Could not check the sent scan: {error:#}")),
        }
        if self.folder.borrow().as_deref() == Some(folder) {
            self.show_sent();
        }
    }

    fn forget_sent(&self, folder: &Path) {
        if let Err(error) = history::forget(folder) {
            self.log(&format!("Could not forget the sent scan: {error:#}"));
        }
    }

    fn send_failed(&self, text: &str) {
        self.log(&format!("Sending failed: {text}"));
        self.window.global::<State>().set_status(text.into());
        self.toast_for(text, PICTURES_FAILED_FOR);
    }

    fn toast(&self, text: &str) {
        self.toast_for(text, COPIED_FOR);
    }

    fn toast_for(&self, text: &str, hold: Duration) {
        let state = self.window.global::<State>();
        state.set_copied_text(text.into());
        state.set_copied(true);
        let weak = self.weak.clone();
        self.copied
            .start(slint::TimerMode::SingleShot, hold, move || {
                if let Some(window) = weak.upgrade() {
                    window.global::<State>().set_copied(false);
                }
            });
    }

    fn put_on_clipboard(
        &self,
        text: String,
        done: impl FnOnce(&Rc<Session>, Result<(), String>) + Send + 'static,
    ) {
        let weak = self.weak.clone();
        self.clipboard
            .borrow()
            .send(Request::Text(text), move |result| {
                on_ui(&weak, move |app| done(app, result));
            });
    }

    fn shared_image(&self, index: usize) -> Option<ShareImage> {
        self.choices.borrow().get(index)
    }

    fn copy_image(&self, index: usize) {
        let Some(image) = self.shared_image(index) else {
            return;
        };
        let weak = self.weak.clone();
        self.clipboard
            .borrow()
            .send(Request::Image(image.path), move |result| {
                on_ui(&weak, move |app| match result {
                    Ok(()) => app.toast("Image copied"),
                    Err(reason) => {
                        app.log(&format!("Could not copy the image: {reason}"));
                        app.toast("Could not copy the image: see the log");
                    }
                });
            });
    }

    fn open_image(&self, index: usize) {
        let Some(image) = self.shared_image(index) else {
            return;
        };
        self.launch("the image", image.path.into_os_string());
    }

    fn launch(&self, what: &'static str, target: OsString) {
        self.launch_or(what, target, None);
    }

    fn launch_or(&self, what: &'static str, target: OsString, fallback: Option<String>) {
        let opener = self.opener.borrow().clone();
        let weak = self.weak.clone();
        thread::spawn(move || {
            if let Err(error) = opener(&target) {
                let reason = error.to_string();
                on_ui(&weak, move |app| {
                    app.open_failed(what, &reason, fallback.as_deref());
                });
            }
        });
    }

    fn open_failed(&self, what: &str, reason: &str, fallback: Option<&str>) {
        self.log(&format!("Could not open {what}: {reason}"));
        if let Some(line) = fallback {
            self.log(line);
        }
        self.toast(&format!("Could not open {what}: see the log"));
    }

    fn copy_pictures_link(self: &Rc<Self>) {
        if self.uploading.borrow().is_some() {
            self.toast("The pictures are still uploading");
            return;
        }
        let Some(login) = self.sending_login() else {
            self.log(
                "Sharing pictures needs your osu! login in osu!Scans: log in on the account card",
            );
            self.toast("Log in with osu! to share pictures");
            return;
        };
        if self.shown_player.get() != Some(login.osu_id) {
            self.log(&format!(
                "These pictures are of another player's scan: only scans of {}, the account you logged in with, can be shared",
                login.username
            ));
            self.toast("Only pictures of your own scans can be shared");
            return;
        }
        let shown = self.folder.borrow().clone();
        let page = self
            .pictures_page
            .borrow()
            .clone()
            .filter(|(folder, _)| Some(folder) == shown.as_ref())
            .map(|(_, page)| page);
        if let Some(page) = page {
            let link = page.clone();
            self.put_on_clipboard(page, move |app, copied| match copied {
                Ok(()) => {
                    app.finish_pictures("Link copied", 1, "");
                    app.toast("Link to your pictures copied");
                }
                Err(error) => app.link_not_copied(&error, &link),
            });
            return;
        }
        let images = self.choices.borrow().all().to_vec();
        if !images.is_empty() {
            let folder = self.folder.borrow().clone().unwrap_or_default();
            self.upload_all(images, false, &folder);
        }
    }

    fn upload_all(&self, images: Vec<ShareImage>, quiet: bool, folder: &Path) {
        let Some(login) = self.sending_login() else {
            return;
        };
        *self.uploading.borrow_mut() = Some(Uploading {
            folder: folder.to_path_buf(),
            quiet,
        });
        let total = images.len();
        let count = match total {
            1 => "1 picture".to_owned(),
            many => format!("{many} pictures"),
        };
        self.log(&format!("Sharing {count} on {}\u{2026}", login.server));
        self.pictures_reset.stop();
        self.pictures_progress(&upload::progress_label(1, total));
        let courier = self.courier.borrow().clone();
        let weak = self.weak.clone();
        thread::spawn(move || {
            let mut results = Vec::with_capacity(total);
            for (index, image) in images.iter().enumerate() {
                let label = upload::progress_label(index + 1, total);
                on_ui(&weak, move |app| app.pictures_progress(&label));
                results.push((image.label, share_picture(&courier, &login, image)));
            }
            on_ui(&weak, move |app| app.uploaded_all(&results));
        });
    }

    fn uploaded_all(&self, results: &[(&'static str, Result<Picture, String>)]) {
        let Some(Uploading { folder, quiet }) = self.uploading.take() else {
            return;
        };
        for (label, result) in results {
            match result {
                Ok(picture) => self.log(&format!("{label}: {}", picture.url)),
                Err(error) => self.log(&format!("Could not share {label}: {error}")),
            }
        }
        let upload::Summary {
            link,
            message,
            label,
            tone,
            first_error,
        } = upload::pictures_summary(results);
        if link.is_empty() {
            self.finish_pictures(&label, tone, &first_error);
            if !quiet {
                self.toast(&message);
            }
            return;
        }
        self.log(&format!("Your pictures: {link}"));
        if tone > 0 {
            *self.pictures_page.borrow_mut() = Some((folder, link.clone()));
        }
        if quiet {
            self.finish_pictures("Pictures uploaded", tone, &first_error);
            return;
        }
        let shown = link.clone();
        self.put_on_clipboard(link, move |app, copied| match copied {
            Ok(()) => {
                app.finish_pictures(&label, tone, &first_error);
                app.toast(&message);
            }
            Err(error) => app.link_not_copied(&error, &shown),
        });
    }

    fn link_not_copied(&self, error: &str, link: &str) {
        self.log(&format!(
            "The link could not be copied: {error}. Link: {link}"
        ));
        self.finish_pictures(upload::LINK_OPENED, 1, "");
        self.launch("the pictures page", link.into());
        self.toast("Could not copy the link: your pictures open in the browser");
    }

    fn pictures_progress(&self, label: &str) {
        set_pictures(&self.window.global::<State>(), label, 0, true, "");
    }

    fn finish_pictures(&self, label: &str, tone: i32, error: &str) {
        set_pictures(&self.window.global::<State>(), label, tone, false, error);
        let hold = if tone > 0 {
            PICTURES_DONE_FOR
        } else {
            PICTURES_FAILED_FOR
        };
        let weak = self.weak.clone();
        self.pictures_reset
            .start(slint::TimerMode::SingleShot, hold, move || {
                if let Some(window) = weak.upgrade() {
                    set_pictures(&window.global::<State>(), "", 0, false, "");
                }
            });
    }

    fn clear_restore(&self) {
        let state = self.window.global::<State>();
        self.stop_restore.store(true, Ordering::Relaxed);
        if state.get_restored() {
            self.show_missing(None);
        }
        self.stop_downloads.store(true, Ordering::Relaxed);
        for id in self.profile_sets.borrow_mut().drain() {
            self.unpicked_maps.borrow_mut().remove(&id);
        }
        state.set_restored(false);
        state.set_restore_saved(false);
        state.set_restore_read(false);
        state.set_restore_snapshot("".into());
        state.set_restore_status("".into());
        state.set_restore_estimate("".into());
        state.set_restore_wait(0);
        state.set_restore_progress(0.0);
        state.set_restore_complete(false);
        self.restored_scores.replace(Rc::default());
        self.imports.borrow_mut().clear();
        state.set_import_count(0);
        state.set_import_confirm(false);
        state.set_restored_plays(ModelRc::default());
        state.set_maps_confirm(false);
        state.set_restore_maps_only(false);
        state.set_restore_configuring(false);
        state.set_restore_choice_maps(false);
        state.set_restore_added(0);
        state.invoke_clear_restore_scan();
        state.set_restore_progress(0.0);
        state.set_restore_scores_open(true);
        state.set_restore_search(false);
        state.set_restore_query("".into());
        state.set_restore_map_query("".into());
        state.set_filtered_sets(ModelRc::default());
        state.set_restore_highlight(0);
        state.set_restore_target(0);
        state.set_restore_retry(false);
        state.set_restore_sort(3);
        state.set_restore_desc(true);
        state.set_sets_desc(true);
        state.set_restore_checked("".into());
        state.set_restore_local_retry(false);
        state.set_restore_score_y(0.0);
        state.set_restore_map_y(0.0);
        state.set_download_detail("".into());
        if matches!(self.opened.get(), Opened::Restored) {
            state.set_score_open(false);
        }
        state.set_restore_score_count("".into());
        state.set_restored_history_available(false);
        self.restored_history.replace(None);
        self.pending_covers.stop();
        self.cancel_cards();
        self.visible_sets.set((0, 0));
        self.covers_requested.borrow_mut().clear();
        self.recent_covers.borrow_mut().clear();
        state.set_restore_maps_pending(false);
        if state.get_private_history() {
            self.choose_history(false);
        }
    }

    fn review_download(&self) {
        let state = self.window.global::<State>();
        if state.get_client() == 2 {
            state.set_download_detail("osu!lazer · Choose the application to open the sets".into());
            return;
        }
        state.set_download_detail(
            self.maps_folder()
                .as_deref()
                .map(show_path)
                .unwrap_or_default()
                .into(),
        );
    }

    fn sort_sets(&self) {
        let state = self.window.global::<State>();
        let counts: std::collections::HashMap<_, _> = self
            .maps
            .borrow()
            .iter()
            .map(|s| (s.set_id, s.plays))
            .collect();
        let mut rows: Vec<_> = state.get_maps().iter().collect();
        rows.sort_by(|a, b| {
            let order = counts
                .get(&(a.set_id as u32))
                .cmp(&counts.get(&(b.set_id as u32)));
            if state.get_sets_desc() {
                order.reverse()
            } else {
                order
            }
        });
        state.set_maps(ModelRc::new(VecModel::from(rows)));
    }

    fn filter_sets(&self) {
        let state = self.window.global::<State>();
        let query = state.get_restore_map_query().trim().to_lowercase();
        self.visible_sets.set((0, 0));
        self.covers_requested.borrow_mut().clear();
        if !state.get_restore_map_query().is_empty() {
            let rows = state.get_maps().filter(move |r| {
                r.title.to_lowercase().contains(&query) || r.set_id.to_string() == query
            });
            state.set_filtered_sets(ModelRc::new(rows));
        } else {
            state.set_filtered_sets(ModelRc::default());
        }
    }

    fn filter_restore(&self) {
        let state = self.window.global::<State>();
        if state.get_restore_scores_open() {
            self.restored_scores.borrow().show(
                &state.get_restore_query(),
                state.get_restore_sort(),
                state.get_restore_desc(),
            );
            state.set_restore_score_y(0.0);
        } else {
            self.filter_sets();
            self.show_picked_maps();
            self.visible_maps(0, 20);
            state.set_restore_highlight(0);
            state.set_restore_map_y(0.0);
        }
        state.set_restore_scroll(state.get_restore_scroll().wrapping_add(1));
    }

    fn show_score_set(&self) {
        let state = self.window.global::<State>();
        let target = state.get_restore_target();
        if target <= 0 || !matches!(self.opened.get(), Opened::Restored) {
            return;
        }
        let Some(index) = state.get_maps().iter().position(|row| row.set_id == target) else {
            return;
        };
        state.set_score_open(false);
        state.set_restore_scores_open(false);
        state.set_restore_search(false);
        state.set_restore_map_query("".into());
        self.filter_sets();
        self.show_picked_maps();
        state.set_restore_highlight(target);
        state.set_restore_map_y(-64.0 * index as f32);
        state.set_restore_scroll(state.get_restore_scroll().wrapping_add(1));
    }

    fn show_saved_scores(&self, rows: Vec<crate::restore::SavedScore>) {
        let state = self.window.global::<State>();
        state.set_restore_score_count(thousands(rows.len() as f64).into());
        state.set_restore_mods_width(
            rows.iter()
                .map(crate::restore::SavedScore::mod_count)
                .max()
                .unwrap_or_default()
                .clamp(2, 4) as f32
                * (view::MOD_PILL_WIDTH + view::MOD_PILL_GAP)
                - view::MOD_PILL_GAP,
        );
        let model = Rc::new(crate::restore::SavedRows {
            items: rows,
            ..Default::default()
        });
        model.show(
            &state.get_restore_query(),
            state.get_restore_sort(),
            state.get_restore_desc(),
        );
        self.restored_scores.replace(model.clone());
        state.set_restored_plays(ModelRc::from(model));
    }

    fn open_restored(&self, index: usize) {
        let scores = self.restored_scores.borrow();
        let Some(index) = scores.index(index) else {
            return;
        };
        let items = &scores.items;
        let Some(row) = items.get(index) else {
            return;
        };
        let (info, set) = row.details();
        let state = self.window.global::<State>();
        self.opened.set(Opened::Restored);
        state.set_restore_target(
            set.filter(|id| self.maps.borrow().iter().any(|m| m.set_id == *id))
                .unwrap_or_default() as i32,
        );
        state.set_score(info);
        self.show_banner(set, !state.get_offline_preview());
        state.set_score_open(true);
    }

    fn copy_restored(&self, index: usize) {
        let model = self.restored_scores.borrow();
        if let Some(index) = model.index(index)
            && let Some(row) = model.items.get(index)
        {
            self.copy_line(row.copy_text());
        }
    }

    fn read_saved_results(self: &Rc<Self>) {
        let state = self.window.global::<State>();
        if !state.get_restore_opening()
            || state.get_maps_busy()
            || state.get_busy()
            || state.get_feature() != 3
        {
            return;
        }
        let Some(login) = self.sending_login() else {
            return;
        };
        let owner = login.osu_id;
        let epoch = self.epoch.get();
        let task = self.restore_task(login, crate::restore::Action::View);
        let weak = self.weak.clone();
        state.set_maps_busy(true);
        thread::spawn(move || {
            let saved = task.saved_view();
            on_ui(&weak, move |app| {
                let state = app.window.global::<State>();
                state.set_maps_busy(false);
                if epoch != app.epoch.get()
                    || app
                        .sending_login()
                        .is_none_or(|login| login.osu_id != owner)
                {
                    return;
                }
                state.set_restore_read(true);
                match saved {
                    Ok(Some(view)) => app.display_restore(view, owner, true),
                    Ok(None) => (),
                    Err(error) => app.log(&format!("Saved comparison unavailable: {error}")),
                }
            });
        });
    }

    fn restore_task(&self, login: Login, action: crate::restore::Action) -> crate::restore::Task {
        let state = self.window.global::<State>();
        let client = client_at(state.get_client());
        let folder = |s: slint::SharedString| (!s.is_empty()).then(|| PathBuf::from(s.as_str()));
        crate::restore::Task {
            login,
            stable: folder(state.get_osu_dir()).filter(|_| client.is_none_or(Client::reads_stable)),
            lazer: folder(state.get_lazer_dir()).filter(|_| client.is_none_or(Client::reads_lazer)),
            stop: self.stop_restore.clone(),
            action,
        }
    }

    fn restore_history(&self, local: bool) {
        let state = self.window.global::<State>();
        if state.get_restoring() {
            if state.get_restore_reviewing() {
                return;
            }
            self.stop_restore.store(true, Ordering::Relaxed);
            state.set_restore_wait(0);
            state.set_restore_status("Pausing…".into());
            return;
        }
        if state.get_maps_busy() || state.get_busy() {
            return;
        }
        let Some(login) = self.sending_login() else {
            self.ask_terms_if_needed();
            return;
        };
        let epoch = self.epoch.get();
        let owner = login.osu_id;
        self.stop_restore.store(false, Ordering::Relaxed);
        state.set_restore_snapshot("".into());
        state.set_maps_summary("".into());
        state.set_maps_find_summary("".into());
        state.set_maps_restart(false);
        state.invoke_clear_restore_scan();
        let task = self.restore_task(
            login,
            if local {
                crate::restore::Action::View
            } else if state.get_restore_maps_only() {
                crate::restore::Action::Check {
                    refresh: state.get_restore_complete()
                        || !state.get_restore_estimate().is_empty(),
                }
            } else {
                crate::restore::Action::Restore {
                    refresh: state.get_restore_complete(),
                }
            },
        );
        if !local && state.get_restore_maps_only() && !state.get_restored() {
            state.invoke_restore_tab(false);
        }
        state.set_restore_local_retry(false);
        state.set_restore_estimate("".into());
        state.set_restore_retry(false);
        state.set_restore_progress(if local { 0.0 } else { -1.0 });
        state.set_restore_wait(0);
        state.set_restore_reviewing(local);
        state.set_restore_local_check(local);
        state.set_restoring(true);
        state.set_maps_busy(true);
        state.set_restore_status(
            if local {
                "Reading saved scores…"
            } else {
                "Checking Most Played…"
            }
            .into(),
        );
        let weak = self.weak.clone();
        thread::spawn(move || {
            let reporter = weak.clone();
            let result = task.run(move |update| {
                on_ui(&reporter, move |app| {
                    if app.epoch.get() != epoch {
                        return;
                    }
                    let state = app.window.global::<State>();
                    use crate::restore::Update;
                    match update {
                        Update::Reviewing(line, progress) => {
                            state.set_restore_reviewing(true);
                            let current = state.get_restore_progress();
                            let ratio = crate::restore::review_bar(
                                current,
                                progress,
                                local,
                                app.stop_restore.load(Ordering::Relaxed),
                            );
                            state.set_restore_progress(ratio);
                            state.set_restore_wait(0);
                            state.set_restore_status(line.into());
                        }
                        _ if app.stop_restore.load(Ordering::Relaxed) => (),
                        Update::Waiting(left) => state.set_restore_wait(left as i32),
                        Update::Working(line, progress) => {
                            state.set_restore_status(line.into());
                            state.set_restore_wait(0);
                            let ratio = if progress < 0.0 {
                                -1.0
                            } else {
                                state.get_restore_progress().max(progress * 0.85)
                            };
                            state.set_restore_progress(ratio);
                        }
                    }
                })
            });
            on_ui(&weak, move |app| {
                let state = app.window.global::<State>();
                state.set_maps_busy(false);
                state.set_restoring(false);
                state.set_restore_reviewing(false);
                state.set_restore_local_check(false);
                state.set_restore_wait(0);
                if app.epoch.get() != epoch {
                    return;
                }
                match result {
                    Ok(view) => app.display_restore(view, owner, local),
                    Err(error) => {
                        app.log(&format!("Restore: {error}"));
                        state.set_restore_local_retry(true);
                        state.set_restore_retry(true);
                        state.set_restore_status(
                            "Could not check local files. Check folder access and retry.".into(),
                        )
                    }
                }
            });
        });
    }

    fn display_restore(self: &Rc<Self>, view: crate::restore::ResultView, owner: u32, local: bool) {
        let state = self.window.global::<State>();

        if let Some(error) = &view.diagnostic {
            self.log(&format!("Restore: {error}"));
        }
        state.set_restore_retry(view.retry);
        state.set_restore_estimate(view.estimate.into());
        state.set_restore_complete(view.complete);
        state.set_restore_saved(crate::restore::saved(owner));
        let stage = view.stage;
        let unchecked = view.rows.is_empty()
            && !view.complete
            && !matches!(
                stage,
                osu_scans_app::restore::Progress::Scores { done: 1.., .. }
            );
        let follow = view.run_scan
            && !local
            && view.snapshot.is_none()
            && !self.stop_restore.load(Ordering::Relaxed)
            && self
                .sending_login()
                .is_some_and(|login| login.osu_id == owner);
        let include_history = !state.get_restore_maps_only() && view.review.added > 0;
        state.set_restore_added(view.review.added as i32);
        state.set_import_count(view.review.imports.len() as i32);
        self.imports.replace(view.review.imports);
        self.show_saved_scores(view.rows);
        if unchecked {
            state.set_restore_score_count("".into());
        }
        let model = self.restored_scores.borrow();
        if local && !state.get_restored() && view.maps_only {
            state.set_restore_maps_only(true);
            state.invoke_restore_tab(false);
        }
        state.set_restore_checked(
            match stage {
                osu_scans_app::restore::Progress::Maps(done) => {
                    format!("{} entries", thousands(done as f64))
                }
                osu_scans_app::restore::Progress::Scores { done, total, .. } => format!(
                    "{} / {} maps",
                    thousands(done as f64),
                    thousands(total as f64)
                ),
            }
            .into(),
        );
        state.set_restore_progress(match stage {
            osu_scans_app::restore::Progress::Scores { done, total, .. } if total > 0 => {
                done as f32 / total as f32
            }
            _ if view.complete => 1.0,
            _ => 0.0,
        });
        state.set_restore_maps_pending(matches!(stage, osu_scans_app::restore::Progress::Maps(_)));
        state.set_restore_status(view.status.into());
        self.restored_history.replace(view.review.timeline);
        let available = self.restored_history.borrow().is_some();
        state.set_restored_history_available(available);
        state.set_restored(true);
        let cached = view.snapshot.is_some();
        state.set_restore_snapshot(
            view.snapshot
                .map(|t| {
                    format!(
                        "Last folder check: {}",
                        crate::table::when_short(t, &TimeZone::system())
                    )
                })
                .unwrap_or_default()
                .into(),
        );
        self.show_missing(Some(&view.review.missing));
        if matches!(self.opened.get(), Opened::Restored) && state.get_score_open() {
            let page = state.get_score().page;
            let items = &model.items;
            if let Some((index, row)) = items
                .iter()
                .enumerate()
                .find(|(_, r)| r.has_page(page.as_str()))
            {
                let (info, set) = row.details();
                state.set_score(info);
                state.set_restore_target(
                    set.filter(|id| self.maps.borrow().iter().any(|m| m.set_id == *id))
                        .unwrap_or_default() as i32,
                );
                if let Some(visible) = model.visible.borrow().iter().position(|i| *i == index) {
                    let y = state.get_restore_score_y();
                    let target = -64.0 * visible as f32;
                    if target > y || target < y - 128.0 {
                        state.set_restore_score_y(target);
                        state.set_restore_scroll(state.get_restore_scroll().wrapping_add(1));
                    }
                }
            }
        }
        if cached {
            if available && !state.get_has_results() {
                state.set_private_history(true);
                self.redraw_history();
            }
        } else {
            self.choose_history(
                available && (state.get_private_history() || !state.get_has_results()),
            );
        }
        drop(model);
        if follow {
            self.start_with_restore(Some((owner, include_history)));
            if !state.get_restore_scanning() {
                state.set_restore_scan_result("Scan could not start".into());
            }
        }
    }

    fn stable_root(&self) -> Option<PathBuf> {
        let state = self.window.global::<State>();
        let osu = state.get_osu_dir();
        (!osu.is_empty() && client_at(state.get_client()) != Some(Client::Lazer))
            .then(|| PathBuf::from(osu.as_str()))
    }

    fn artwork_source(&self) -> impl FnOnce() -> rasters::LocalCovers + Send + 'static + use<> {
        let stable = self.stable_root();
        let state = self.window.global::<State>();
        let lazer = state.get_lazer_dir();
        let lazer = (!lazer.is_empty() && client_at(state.get_client()) != Some(Client::Stable))
            .then(|| PathBuf::from(lazer.as_str()));
        move || rasters::LocalCovers {
            songs: art_songs(stable.as_deref()),
            lazer: lazer.as_deref().and_then(detect::lazer_dir_of),
            ..Default::default()
        }
    }

    fn maps_folder(&self) -> Option<PathBuf> {
        art_songs(self.stable_root().as_deref())
    }

    fn show_maps(&self, scan: &history::SavedScan) {
        if self.window.global::<State>().get_restored() {
            self.clear_restore();
            if let Some(login) = self.sending_login() {
                self.window
                    .global::<State>()
                    .set_restore_saved(crate::restore::saved(login.osu_id));
            }
        }
        self.show_missing(scan.missing.as_ref());
    }

    fn show_missing(&self, missing: Option<&MissingMaps>) {
        let state = self.window.global::<State>();
        self.missing.replace(missing.cloned());
        let Some(missing) = missing else {
            self.maps.borrow_mut().clear();
            state.set_maps_ready(false);
            state.set_maps_count(0);
            state.set_tile_maps("".into());
            state.set_maps(ModelRc::default());
            state.set_filtered_sets(ModelRc::default());
            state.set_maps_picked(0);
            return;
        };
        *self.maps.borrow_mut() = missing.sets.clone();
        let count = missing.sets.len();
        state.set_maps_ready(true);
        state.set_maps_count(count as i32);
        state.set_tile_maps(thousands(count as f64).into());
        state.set_maps_empty_title(empty_maps(missing).into());
        state.set_maps_unknown(unknown_maps(missing).into());
        state.set_maps_lookup(lookup_line(missing).into());
        state.set_maps_left(missing.unlisted.len() as i32);
        state.set_maps_find_button(
            if begun(missing) {
                "Continue"
            } else {
                "Find maps"
            }
            .into(),
        );
        if !state.get_maps_busy() {
            state.set_maps_summary("".into());
            state.set_maps_find_summary("".into());
            state.set_maps_found(false);
            state.set_maps_restart(false);
        }
        if state.get_restored() || state.get_logged_in() {
            let mut seen = self.profile_sets.borrow_mut();
            let mut unpicked = self.unpicked_maps.borrow_mut();
            for set in &missing.sets {
                if seen.insert(set.set_id) {
                    unpicked.insert(set.set_id);
                }
            }
        }
        let rows: Vec<MapItem> = missing
            .sets
            .iter()
            .map(|set| {
                let title = missing
                    .title(set.set_id)
                    .map_or_else(|| format!("Beatmap set {}", set.set_id), str::to_owned);
                let (artist, song) = title.split_once(" - ").unwrap_or(("", &title));
                MapItem {
                    set_id: set.set_id as i32,
                    song: song.into(),
                    artist: artist.into(),
                    title: title.into(),
                    plays: if state.get_logged_in() {
                        thousands(set.plays as f64)
                    } else {
                        format!(
                            "{} {}",
                            set.plays,
                            if set.plays == 1 { "play" } else { "plays" }
                        )
                    }
                    .into(),
                    picked: !self.unpicked_maps.borrow().contains(&set.set_id),
                    ..Default::default()
                }
            })
            .collect();
        state.set_maps(ModelRc::new(VecModel::from(rows)));
        if state.get_logged_in() && !state.get_sets_desc() {
            self.sort_sets();
        }
        if state.get_logged_in() {
            self.filter_sets();
        }
        self.show_picked_maps();
        if state.get_restore_snapshot().is_empty() {
            self.mark_kept_maps();
        }
        self.covers_requested.borrow_mut().clear();
        let (first, count) = self.visible_sets.get();
        self.visible_maps(first, count);
        if !state.get_logged_in() && state.get_maps().row_count() <= 16 {
            self.map_covers_saved();
        }
    }

    fn map_covers_saved(&self) {
        let state = self.window.global::<State>();
        let dir = cache::covers_dir();
        let rows = state.get_maps();
        for index in 0..rows.row_count() {
            let Some(mut row) = rows.row_data(index) else {
                continue;
            };
            if row.has_cover {
                continue;
            }
            let found = dir
                .as_deref()
                .and_then(|dir| map_cards::saved(dir, row.set_id as u32))
                .map(Image::from_rgba8);
            if let Some(image) = found {
                row.cover = image;
                row.has_cover = true;
                rows.set_row_data(index, row);
            }
        }
    }

    fn cancel_cards(&self) {
        if let Some(stop) = self.card_stop.borrow().as_ref() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    fn visible_maps(&self, first: usize, count: usize) {
        let state = self.window.global::<State>();
        let rows = state.get_visible_sets();
        let start = first.min(rows.row_count());
        let end = (start + count.min(48)).min(rows.row_count());
        let (old, len) = self.visible_sets.replace((start, end - start));
        if (old, len) != (start, end - start) {
            self.cancel_cards();
        }
        for index in old..old + len {
            if !(start..end).contains(&index)
                && let Some(mut item) = rows.row_data(index)
            {
                self.covers_requested
                    .borrow_mut()
                    .remove(&(item.set_id as u32));
                if item.has_cover {
                    let mut recent = self.recent_covers.borrow_mut();
                    recent.push_front((item.set_id as u32, std::mem::take(&mut item.cover)));
                    recent.truncate(48);
                    item.has_cover = false;
                    rows.set_row_data(index, item);
                }
            }
        }
        for index in start..end {
            if (old..old + len).contains(&index) {
                continue;
            }
            let Some(mut item) = rows.row_data(index) else {
                continue;
            };
            let mut recent = self.recent_covers.borrow_mut();
            if !item.has_cover
                && let Some(entry) = recent.iter().position(|(id, _)| *id == item.set_id as u32)
                && let Some((_, image)) = recent.remove(entry)
            {
                item.cover = image;
                item.has_cover = true;
                rows.set_row_data(index, item);
            }
        }
        let weak = self.weak.clone();
        self.pending_covers
            .start(slint::TimerMode::SingleShot, map_cards::DELAY, move || {
                on_ui(&weak, |app| app.load_visible_covers());
            });
    }

    fn visible_cover_requests(&self) -> Vec<(usize, u32)> {
        let state = self.window.global::<State>();
        if state.get_feature() != 3 || (state.get_logged_in() && state.get_restore_scores_open()) {
            return Vec::new();
        }
        let (first, count) = self.visible_sets.get();
        let rows = state.get_visible_sets();
        let mut requested = self.covers_requested.borrow_mut();
        (first..first + count)
            .filter_map(|index| {
                let item = rows.row_data(index)?;
                let id = u32::try_from(item.set_id).ok()?;
                (!item.has_cover && id > 0 && requested.insert(id)).then_some((index, id))
            })
            .collect()
    }

    fn visible_cover_fetcher(&self) -> Option<map_cards::Source> {
        self.card_source
            .get()
            .filter(|_| !self.window.global::<State>().get_offline_preview())
    }

    fn load_visible_covers(&self) {
        if self.card_stop.borrow().is_some() || self.pending_covers.running() {
            return;
        }
        let Some(dir) = cache::covers_dir() else {
            return;
        };
        let batch = self.visible_cover_requests();
        if batch.is_empty() {
            return;
        }
        let fetcher = self.visible_cover_fetcher();
        let weak = self.weak.clone();
        let epoch = self.epoch.get();
        let stop = Arc::new(AtomicBool::new(false));
        self.card_stop.replace(Some(stop.clone()));
        let library = self.artwork_source();
        let saved = !self
            .window
            .global::<State>()
            .get_restore_snapshot()
            .is_empty();
        thread::spawn(move || {
            let local = (!saved).then(library);
            map_cards::load(
                &dir,
                &batch,
                fetcher,
                local.as_ref(),
                &stop,
                |index, id, pixels| {
                    on_ui(&weak, move |app| {
                        if app.epoch.get() != epoch {
                            return;
                        }
                        let state = app.window.global::<State>();
                        let rows = state.get_visible_sets();
                        let (first, count) = app.visible_sets.get();
                        if (first..first + count).contains(&index)
                            && let Some(mut row) = rows.row_data(index)
                            && row.set_id as u32 == id
                        {
                            row.cover = Image::from_rgba8(pixels);
                            row.has_cover = true;
                            rows.set_row_data(index, row);
                        }
                    });
                },
            );
            on_ui(&weak, move |app| {
                app.card_stop.take();
                if stop.load(Ordering::Relaxed) {
                    let mut requested = app.covers_requested.borrow_mut();
                    for (_, id) in batch {
                        requested.remove(&id);
                    }
                }
                app.load_visible_covers();
            });
        });
    }

    fn mark_kept_maps(&self) {
        let state = self.window.global::<State>();
        let folder = self.maps_folder();
        let kept = folder.as_deref().map(archives::sets_in).unwrap_or_default();
        let rows = state.get_maps();
        for index in 0..rows.row_count() {
            if let Some(mut row) = rows.row_data(index) {
                let here = kept.contains(&(row.set_id as u32));
                if here || row.state == "already downloaded" {
                    row.state = if here {
                        "already downloaded".into()
                    } else {
                        "".into()
                    };
                    row.tone = 0;
                    rows.set_row_data(index, row);
                }
            }
        }
    }

    fn picked_sets(&self) -> Vec<MissingSet> {
        let unpicked = self.unpicked_maps.borrow();
        self.maps
            .borrow()
            .iter()
            .filter(|set| !unpicked.contains(&set.set_id))
            .cloned()
            .collect()
    }

    fn show_picked_maps(&self) {
        let state = self.window.global::<State>();
        let unpicked = self.unpicked_maps.borrow();
        let picked = self
            .maps
            .borrow()
            .iter()
            .filter(|set| !unpicked.contains(&set.set_id))
            .count();
        state.set_maps_picked(picked as i32);
        let visible = if state.get_restore_map_query().is_empty() {
            picked
        } else {
            state
                .get_visible_sets()
                .iter()
                .filter(|row| row.picked)
                .count()
        };
        state.set_visible_picked(visible as i32);
        state.set_maps_button(
            match picked {
                0 => "Select the sets to download".to_owned(),
                1 => "Download 1 set".to_owned(),
                many => format!("Download {} sets", thousands(many as f64)),
            }
            .into(),
        );
    }

    fn pick_maps(&self, chosen: Option<u32>, on: bool) {
        let state = self.window.global::<State>();
        let rows = if chosen.is_none() && state.get_logged_in() {
            state.get_visible_sets()
        } else {
            state.get_maps()
        };
        for index in 0..rows.row_count() {
            let Some(mut row) = rows.row_data(index) else {
                continue;
            };
            let set_id = row.set_id as u32;
            if chosen.is_some_and(|chosen| chosen != set_id) || row.picked == on {
                continue;
            }
            if on {
                self.unpicked_maps.borrow_mut().remove(&set_id);
            } else {
                self.unpicked_maps.borrow_mut().insert(set_id);
            }
            row.picked = on;
            rows.set_row_data(index, row);
        }
        self.show_picked_maps();
    }

    fn import_scores(self: &Rc<Self>) {
        let state = self.window.global::<State>();
        if state.get_busy()
            || state.get_maps_busy()
            || state.get_offline_preview()
            || self.sending_login().is_none()
            || !state.get_restored()
        {
            return;
        }
        let rows = self.imports.borrow().clone();
        if rows.is_empty() {
            return;
        }
        let root = PathBuf::from(state.get_osu_dir().as_str());
        let lazer = state.get_client() == 2;
        if !matches!(state.get_client(), 1 | 2) {
            return;
        }
        let epoch = self.epoch.get();
        let weak = self.weak.clone();
        state.set_maps_busy(true);
        state.set_maps_summary("Preparing scores…".into());
        state.set_maps_restart(false);
        thread::spawn(move || {
            let result = (|| -> Result<String> {
                use osu_scans_app::import;
                if lazer {
                    let Some(exe) = crate::handoff::choose()? else {
                        return Ok("Import cancelled".into());
                    };
                    let files = import::lazer(&import::staging()?, &rows)?;
                    crate::handoff::send(&exe, &files)
                } else {
                    let (count, backup) = import::stable(&root, &rows)?;
                    if count == 0 {
                        return Ok("Already in scores.db".into());
                    }
                    let note = backup
                        .map(|p| {
                            format!(
                                " · Backup: {}",
                                p.file_name().unwrap_or_default().to_string_lossy()
                            )
                        })
                        .unwrap_or_default();
                    Ok(format!("Added {count} to scores.db{note}"))
                }
            })();
            on_ui(&weak, move |app| {
                let state = app.window.global::<State>();
                state.set_maps_busy(false);
                if epoch != app.epoch.get() {
                    return;
                }
                let line = result.unwrap_or_else(|e| format!("Import failed: {e:#}"));
                state.set_maps_summary(line.as_str().into());
                app.log(&line);
            });
        });
    }

    fn download_maps(self: &Rc<Self>) {
        let state = self.window.global::<State>();
        let sets = self.picked_sets();
        if state.get_offline_preview()
            || state.get_busy()
            || state.get_maps_busy()
            || sets.is_empty()
        {
            return;
        }
        let lazer = state.get_client() == 2;
        let folder = if lazer {
            match osu_scans_app::import::staging() {
                Ok(folder) => folder,
                Err(error) => {
                    state.set_maps_summary(format!("Cannot stage maps: {error}").into());
                    return;
                }
            }
        } else if let Some(folder) = self.maps_folder() {
            folder
        } else {
            state.set_maps_summary("Choose the osu! folder first".into());
            return;
        };
        if let Err(error) = std::fs::create_dir_all(&folder) {
            let line = format!("Cannot use {}: {error}", show_path(&folder));
            state.set_maps_summary(line.as_str().into());
            self.log(&line);
            return;
        }
        state.set_maps_busy(true);
        state.set_maps_restart(false);
        state.set_maps_downloading(true);
        state.set_maps_download_progress(0.0);
        state.set_maps_stopping(false);
        self.stop_downloads.store(false, Ordering::Relaxed);
        let stop = self.stop_downloads.clone();
        let epoch = self.epoch.get();
        self.maps_finished.set(0);
        state.set_maps_summary(
            match sets.len() {
                1 => "Downloading 1 set\u{2026}".to_owned(),
                many => format!("Downloading {} sets\u{2026}", thousands(many as f64)),
            }
            .into(),
        );
        let maker = self.mirror.borrow().clone();
        let weak = self.weak.clone();
        let reporter = std::sync::Mutex::new(weak.clone());
        let marks: Vec<(u32, bool)> = {
            let missing = self.missing.borrow();
            sets.iter()
                .map(|set| {
                    let disabled = missing
                        .as_ref()
                        .is_some_and(|missing| missing.is_download_disabled(set.set_id));
                    (set.set_id, disabled)
                })
                .collect()
        };
        thread::spawn(move || {
            let target = if lazer {
                match crate::handoff::choose() {
                    Ok(Some(exe)) => Some(exe),
                    outcome => {
                        let line = outcome
                            .err()
                            .map_or_else(|| "Download cancelled".to_owned(), |e| e.to_string());
                        on_ui(&weak, move |app| {
                            let state = app.window.global::<State>();
                            state.set_maps_busy(false);
                            state.set_maps_downloading(false);
                            state.set_maps_stopping(false);
                            if app.epoch.get() == epoch {
                                state.set_maps_summary(line.into());
                            }
                        });
                        return;
                    }
                }
            } else {
                None
            };
            let total = marks.len();
            let results = archives::deliver(
                &sets,
                if lazer {
                    archives::Destination::Lazer(&folder)
                } else {
                    archives::Destination::Songs(&folder)
                },
                MAP_WORKERS,
                &stop,
                &|| maker(),
                &|index, progress| {
                    let mark = marks[index];
                    if let Ok(weak) = reporter.lock() {
                        on_ui(&weak, move |app| {
                            if app.epoch.get() == epoch {
                                app.map_progress(mark, total, &progress);
                            }
                        });
                    }
                },
            );
            let handed = target.and_then(|exe| {
                let files = results
                    .iter()
                    .filter_map(|result| match result {
                        Fetched::Saved(path) => Some(path.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                (!files.is_empty()).then(|| {
                    crate::handoff::send(&exe, &files)
                        .unwrap_or_else(|error| format!("Could not launch lazer: {error}"))
                })
            });
            on_ui(&weak, move |app| {
                let state = app.window.global::<State>();
                state.set_maps_downloading(false);
                state.set_maps_stopping(false);
                state.set_maps_busy(false);
                if app.epoch.get() == epoch {
                    app.maps_done(&marks, &results);
                    if let Some(note) = handed {
                        state.set_maps_restart(false);
                        app.log(&note);
                        state.set_maps_summary(note.into());
                    } else if state.get_restored() && state.get_maps_restart() {
                        state.set_maps_summary(
                            format!(
                                "{} · Use Recheck folder to update your results.",
                                state.get_maps_summary()
                            )
                            .into(),
                        );
                    }
                }
            });
        });
    }

    fn set_finder(&self) -> Option<FinderMaker> {
        if let Some(maker) = self.finder.borrow().clone() {
            return Some(maker);
        }
        match (
            self.credentials.borrow().clone(),
            self.login.borrow().as_ref(),
        ) {
            (Some(credentials), _) => Some(Arc::new(move |_| {
                Box::new(Online::new(credentials.clone())) as Box<dyn MapSource<Error = ApiError>>
            })),
            (None, Some(login)) => {
                let token = login.token.clone();
                Some(Arc::new(move |stop| {
                    Box::new(
                        Shared::new()
                            .with_session(&token)
                            .stop_when(stop)
                            .naming_sets(),
                    ) as Box<dyn MapSource<Error = ApiError>>
                }))
            }
            (None, None) => None,
        }
    }

    fn find_sets(self: &Rc<Self>) {
        let state = self.window.global::<State>();
        let Some(missing) = self.missing.borrow().clone() else {
            return;
        };
        if missing.unlisted.is_empty() || state.get_busy() || state.get_maps_busy() {
            return;
        }
        let Some(maker) = self.set_finder() else {
            state.set_maps_find_summary("Log in to find them".into());
            return;
        };
        let Some(path) = setup::maps_file() else {
            return;
        };
        state.set_maps_busy(true);
        state.set_maps_finding(true);
        self.show_search(0, missing.unlisted.len());
        let weak = self.weak.clone();
        let folder = if state.get_restored() {
            None
        } else {
            self.folder.borrow().clone()
        };
        let before = (missing.unknown, missing.unlisted.len());
        self.logged_out.set(false);
        self.stop_finding.store(false, Ordering::Relaxed);
        let stop = self.stop_finding.clone();
        thread::spawn(move || {
            let mut unsaved = None;
            let mut source = Stoppable {
                inner: maker(stop.clone()),
                stop,
            };
            let reporter = weak.clone();
            let found = sets::find_sets(
                &missing,
                &mut source,
                pipeline::unix_now(),
                &mut |done, total| {
                    on_ui(&reporter, move |app| app.sets_progress(done, total));
                },
                &mut |catalog, left| {
                    unsaved = keep_answers(&path, folder.as_deref(), catalog, left)
                        .err()
                        .map(|error| format!("{error:#}"));
                },
            );
            let missing = found.missing;
            on_ui(&weak, move |app| {
                let ending = found.error.map(Ending::from);
                app.sets_found(
                    folder,
                    before,
                    missing,
                    ending.or(unsaved.map(Ending::Failed)),
                )
            });
        });
    }

    fn show_search(&self, done: usize, total: usize) {
        let state = self.window.global::<State>();
        state.set_maps_find_progress(done as f32 / total.max(1) as f32);
        state.set_maps_find_summary(format!("{done} of {total}").into());
    }

    fn sets_progress(&self, done: usize, total: usize) {
        let state = self.window.global::<State>();
        if state.get_maps_busy() {
            self.show_search(done, total);
        }
    }

    fn sets_found(
        &self,
        folder: Option<PathBuf>,
        (unknown, asked): (usize, usize),
        missing: MissingMaps,
        ending: Option<Ending>,
    ) {
        let state = self.window.global::<State>();
        state.set_maps_busy(false);
        state.set_maps_finding(false);
        let found = unknown.saturating_sub(missing.unknown);
        if let Some(folder) = &folder {
            let kept = history::load(folder).and_then(|mut scan| {
                scan.missing = Some(missing.clone());
                history::replace(folder, &scan)
            });
            if let Err(error) = kept {
                self.log(&format!("Could not keep the found sets: {error:#}"));
            }
        }
        let logged_out = self.logged_out.take();
        if !state.get_restored() && *self.folder.borrow() != folder {
            return;
        }
        self.show_missing(Some(&missing));
        let Some(ending) = ending else {
            let mut line = format!("Found sets for {found} {}", maps_word(found));
            let gone = missing.unknown.saturating_sub(missing.unlisted.len());
            if gone > 0 {
                line.push_str(&format!("; {gone} {} can't be restored", maps_word(gone)));
            }
            state.set_maps_find_summary(line.into());
            state.set_maps_found(missing.unlisted.is_empty());
            return;
        };
        let reason = match ending {
            Ending::LogIn => ": log in again".to_owned(),
            Ending::Stopped if logged_out => ": log in again".to_owned(),
            Ending::Stopped => String::new(),
            Ending::Failed(error) => format!(": {error}"),
        };
        let checked = asked.saturating_sub(missing.unlisted.len());
        let mut line = format!(
            "Search stopped{reason}. {checked} of {asked} {} checked",
            maps_word(asked)
        );
        if found > 0 {
            line.push_str(&format!(", sets found for {found}"));
        }
        self.log(&format!("Restore maps: {line}"));
        state.set_maps_find_summary(line.into());
    }

    fn map_progress(&self, (set_id, disabled): (u32, bool), total: usize, progress: &Progress) {
        let state = self.window.global::<State>();
        let rows = state.get_maps();
        if matches!(progress, Progress::Done(_)) && state.get_maps_busy() {
            let done = self.maps_finished.get() + 1;
            self.maps_finished.set(done);
            state.set_maps_download_progress((done as f32 / total.max(1) as f32).min(1.0));
            state.set_maps_summary(
                format!(
                    "Downloading {} sets\u{2026} {} done",
                    thousands(total as f64),
                    thousands(done as f64)
                )
                .into(),
            );
        }
        let Some((index, mut row)) = (0..rows.row_count())
            .filter_map(|index| rows.row_data(index).map(|row| (index, row)))
            .find(|(_, row)| row.set_id as u32 == set_id)
        else {
            return;
        };
        let (text, tone) = match progress {
            Progress::Trying { host, after: None } => (format!("from {host}\u{2026}"), 0),
            Progress::Trying {
                host,
                after: Some((before, skip)),
            } => {
                let why = match skip {
                    Skip::NotThere => format!("not on {before}"),
                    Skip::OtherVersions => format!("{before} has other versions only"),
                    Skip::NoAnswer => format!("{before} did not answer"),
                };
                (format!("{why}, trying {host}\u{2026}"), 0)
            }
            Progress::Busy { host, seconds } => {
                (format!("{host} is busy, waiting {seconds} s\u{2026}"), 0)
            }
            Progress::Done(fetched) => {
                let (text, tone) = match fetched {
                    Fetched::Saved(_) => ("downloaded", 1),
                    Fetched::Present => ("already downloaded", 0),
                    Fetched::Stopped => ("stopped", 0),
                    Fetched::NotOnMirrors | Fetched::WrongMaps if disabled => {
                        ("download disabled on osu!", 2)
                    }
                    Fetched::NotOnMirrors => ("not on mirrors", 2),
                    Fetched::WrongMaps => ("wrong map version", 2),
                    Fetched::Failed(_) => ("download failed", 2),
                };
                (text.to_owned(), tone)
            }
        };
        row.state = text.into();
        row.tone = tone;
        rows.set_row_data(index, row);
    }

    fn maps_done(&self, marks: &[(u32, bool)], results: &[Fetched]) {
        let state = self.window.global::<State>();
        state.set_maps_busy(false);
        let unavailable =
            |fetched: &Fetched| matches!(fetched, Fetched::NotOnMirrors | Fetched::WrongMaps);
        let disabled = results
            .iter()
            .zip(marks)
            .filter(|(fetched, (_, disabled))| unavailable(fetched) && *disabled)
            .count();
        let count =
            |wanted: fn(&Fetched) -> bool| results.iter().filter(|fetched| wanted(fetched)).count();
        let wrong = results
            .iter()
            .zip(marks)
            .filter(|(result, (_, disabled))| !disabled && matches!(result, Fetched::WrongMaps))
            .count();
        let parts: Vec<String> = [
            (
                count(|fetched| matches!(fetched, Fetched::Saved(_))),
                "downloaded",
            ),
            (
                count(|fetched| matches!(fetched, Fetched::Present)),
                "already downloaded",
            ),
            (
                count(|fetched| matches!(fetched, Fetched::NotOnMirrors | Fetched::WrongMaps))
                    - disabled
                    - wrong,
                "not on mirrors",
            ),
            (wrong, "wrong map version"),
            (
                disabled,
                if disabled == 1 {
                    "with its download disabled on osu!"
                } else {
                    "with their downloads disabled on osu!"
                },
            ),
            (
                count(|fetched| matches!(fetched, Fetched::Failed(_))),
                "failed",
            ),
            (
                count(|fetched| matches!(fetched, Fetched::Stopped)),
                "stopped",
            ),
        ]
        .into_iter()
        .filter(|(number, _)| *number > 0)
        .map(|(number, what)| format!("{} {what}", thousands(number as f64)))
        .collect();
        let mut summary = parts.join(", ");
        if results.iter().any(|f| matches!(f, Fetched::Stopped))
            && results.iter().any(|f| matches!(f, Fetched::Failed(_)))
        {
            summary.push_str(". Check your connection and free space, then retry.");
        }
        state.set_maps_summary(summary.as_str().into());
        let arrived: std::collections::HashSet<u32> = marks
            .iter()
            .zip(results)
            .filter(|(_, fetched)| matches!(fetched, Fetched::Saved(_) | Fetched::Present))
            .map(|((set_id, _), _)| *set_id)
            .collect();
        self.unpicked_maps.borrow_mut().extend(&arrived);
        let rows = state.get_maps();
        for index in 0..rows.row_count() {
            if let Some(mut row) = rows.row_data(index)
                && row.picked
                && arrived.contains(&(row.set_id as u32))
            {
                row.picked = false;
                rows.set_row_data(index, row);
            }
        }
        self.show_picked_maps();
        state.set_maps_restart(
            results
                .iter()
                .any(|fetched| matches!(fetched, Fetched::Saved(_))),
        );
        self.log(&format!("Restore maps: {summary}"));
        for reason in results.iter().filter_map(|fetched| match fetched {
            Fetched::Failed(reason) => Some(reason),
            _ => None,
        }) {
            self.log(&format!("A map could not be downloaded: {reason}"));
        }
    }

    fn refresh_history_covers(&self) {
        let state = self.window.global::<State>();
        let covers = cache::covers_dir();
        let shown = self.shown_timeline();
        let sheets = crate::milestones_panel::milestones(
            &state,
            shown.as_ref(),
            covers.as_deref(),
            &TimeZone::system(),
        );
        *self.sheets.borrow_mut() = sheets;
        self.redraw_chart();
        if self.window.global::<State>().get_about_open() {
            self.show_cache_size();
        }
    }

    fn toggle_source(&self, index: i32) {
        let Some(source) = PlaySource::from_index(index) else {
            return;
        };
        let tab = self.tab.get();
        self.table.borrow_mut().toggle(tab, source);
        self.chosen_sources
            .set(Some(self.table.borrow().all_sources()));
        self.show_rows(tab);
        if tab == Tab::UnrankedTop {
            self.unranked_top_changed();
        }
    }

    fn toggle_top_source(&self, index: i32) {
        let Some(source) = PlaySource::from_index(index) else {
            return;
        };
        self.table.borrow_mut().toggle(Tab::UnrankedTop, source);
        self.chosen_sources
            .set(Some(self.table.borrow().all_sources()));
        let tab = self.tab.get();
        if tab == Tab::UnrankedTop {
            self.show_rows(tab);
        } else {
            refresh_top_chips(
                &self.window.global::<State>(),
                chips(&self.table.borrow(), Tab::UnrankedTop),
            );
        }
        self.unranked_top_changed();
    }

    fn unranked_top_changed(&self) {
        let top = self.table.borrow().sources(Tab::UnrankedTop);
        self.change_settings(|settings| settings.unranked_top = top);
        if self.window.global::<State>().get_has_images() {
            self.draw_images();
        }
    }

    fn show_tab(&self, tab: Tab) {
        self.table.borrow_mut().clear_fresh();
        self.show_rows(tab);
        self.jump(0, false);
    }

    fn show_rows(&self, tab: Tab) {
        self.tab.set(tab);
        let state = self.window.global::<State>();
        state.set_tab(tab.index() as i32);
        state.set_foot(foot(&self.table.borrow(), tab));
        refresh_chips(&state, chips(&self.table.borrow(), tab));
        refresh_top_chips(&state, chips(&self.table.borrow(), Tab::UnrankedTop));
        let lost = self.table.borrow().lost_total();
        state.set_lost_count(lost as i32);
        self.show_empty(tab);
        state.set_tile_lost(thousands(lost as f64).into());
        self.rows.show(tab);
        self.show_sorting();
        state.set_mods_width(mods_width(self.table.borrow().rows(tab)));
        self.reset_search();
    }

    fn name_scan_player(&self) {
        let shown = self.shown_player.get();
        let mine = shown.is_none() || self.player.get() == shown;
        let name = self.shown_name.borrow();
        self.window
            .global::<State>()
            .set_scan_player(if mine { "" } else { name.as_str() }.into());
    }

    fn show_picks(&self) {
        let state = self.window.global::<State>();
        let table = self.table.borrow();
        let counts = table.status_counts();
        state.set_lost_ranked(counts.ranked as i32);
        state.set_lost_loved(counts.loved as i32);
        state.set_lost_unranked(counts.unranked as i32);
        let picked = table.statuses();
        state.set_pick_ranked(picked.ranked);
        state.set_pick_loved(picked.loved);
        state.set_pick_unranked(picked.unranked);
        let label = |name: &str, count: usize| match count {
            0 => slint::SharedString::from(name),
            count => format!("{name} \u{b7} {}", thousands(count as f64)).into(),
        };
        state.set_tab_labels(ModelRc::new(VecModel::from(vec![
            label("Lost plays", table.lost_total()),
            label("Potential Top", table.rows(Tab::Top).len()),
        ])));
        state.set_unranked_labels(ModelRc::new(VecModel::from(vec![
            label("All plays", table.extras_of(None)),
            label("Potential Top", table.rows(Tab::UnrankedTop).len()),
        ])));
    }

    fn show_empty(&self, tab: Tab) {
        let state = self.window.global::<State>();
        let table = self.table.borrow();
        let (title, text) = match tab {
            _ if !table.rows(tab).is_empty() => ("", String::new()),
            Tab::Lost if table.lost_total() > 0 => (
                "Nothing is ticked",
                "Tick a map status above to see its lost plays.".to_owned(),
            ),
            Tab::Lost => ("No lost plays", self.no_lost.borrow().clone()),
            Tab::UnrankedPlays => (
                "Nothing is ticked",
                "Tick a kind of plays above to see them.".to_owned(),
            ),
            Tab::Top | Tab::UnrankedTop => (
                "No Potential Top",
                "This scan was made without the online top.".to_owned(),
            ),
        };
        state.set_empty_title(title.into());
        state.set_empty_text(text.into());
    }

    fn pick_status(&self, status: i32, on: bool) {
        let mut picked = self.table.borrow().statuses();
        match status {
            0 => picked.ranked = on,
            1 => picked.loved = on,
            _ => picked.unranked = on,
        }
        self.table.borrow_mut().pick(picked);
        self.show_picks();
        self.show_rows(Tab::Lost);
        self.jump(0, false);
    }

    fn reset_search(&self) {
        self.query.borrow_mut().clear();
        self.window.global::<State>().set_search_text("".into());
        self.rerun_search(false);
    }

    fn show_sorting(&self) {
        let (column, descending) = self.table.borrow().sorting(self.tab.get());
        let state = self.window.global::<State>();
        state.set_sort_column(column.index());
        state.set_sort_desc(descending);
    }

    fn sort_by(&self, column: Column) {
        let tab = self.tab.get();
        self.table.borrow_mut().sort(tab, column);
        self.rows.refresh();
        self.show_sorting();
        self.rerun_search(false);
        self.jump(0, false);
    }

    fn jump(&self, row: i32, animated: bool) {
        self.jump_to(-(row as f32 * ROW_HEIGHT), animated);
    }

    fn jump_to(&self, y: f32, animated: bool) {
        let state = self.window.global::<State>();
        state.set_jump_y(y);
        state.set_jump_animated(animated);
        state.set_jump_serial(state.get_jump_serial() + 1);
    }

    fn search_changed(&self, text: &str) {
        *self.query.borrow_mut() = text.to_owned();
        self.rerun_search(true);
    }

    fn rerun_search(&self, jump: bool) {
        let query = self.query.borrow().clone();
        let found =
            (!query.trim().is_empty()).then(|| self.table.borrow().search(self.tab.get(), &query));
        let label = match &found {
            None => String::new(),
            Some(rows) if rows.is_empty() => "nothing found".to_owned(),
            Some(rows) => format!("{} found", rows.len()),
        };
        self.rows.narrow(found);
        self.window.global::<State>().set_search_label(label.into());
        if jump {
            self.jump(0, false);
        }
    }

    fn open_score(&self, index: usize) {
        let Some(source) = self.rows.source(index) else {
            return;
        };
        let shown = self
            .table
            .borrow()
            .rows(self.tab.get())
            .get(source)
            .map(score_info);
        if let Some(score) = shown {
            let set_id = self
                .table
                .borrow()
                .rows(self.tab.get())
                .get(source)
                .and_then(|item| item.beatmapset_id);
            self.opened.set(Opened::Row(index));
            let state = self.window.global::<State>();
            state.set_restore_target(0);
            state.set_score(score);
            self.show_banner(set_id, true);
            state.set_score_open(true);
        }
    }

    fn show_banner(&self, set_id: Option<u32>, fetch: bool) {
        let state = self.window.global::<State>();
        let set_id = set_id.filter(|id| *id > 0);
        self.banner.set(set_id);
        let covers = cache::covers_dir();
        let (image, shown) = set_id.map_or_else(
            || (slint::Image::default(), false),
            |id| crate::milestones_panel::cover(covers.as_deref(), id),
        );
        state.set_score_banner(image);
        state.set_score_has_banner(shown);
        let (Some(id), Some(fetcher), Some(dir), true, false) = (
            set_id,
            self.cover_fetcher.borrow().clone(),
            covers,
            fetch,
            shown,
        ) else {
            return;
        };
        let weak = self.weak.clone();
        let library = self.artwork_source();
        thread::spawn(move || {
            let local = library();
            fetcher(&[CoverKey::Set(id)], &dir, &local);
            on_ui(&weak, move |app| {
                if app.banner.get() == Some(id) {
                    app.show_banner(Some(id), false);
                }
            });
        });
    }

    fn order_lost(&self, by_loss: bool) {
        self.table.borrow_mut().order_lost(by_loss);
        self.rows.refresh();
        self.show_sorting();
        self.rerun_search(false);
        self.jump(0, false);
    }

    fn copy_row(&self, index: usize) {
        let Some(source) = self.rows.source(index) else {
            return;
        };
        let text = self.table.borrow().copy_text(self.tab.get(), source);
        self.copy_line(text);
    }

    fn copy_line(&self, text: String) {
        self.put_on_clipboard(text, |app, result| match result {
            Ok(()) => app.toast("Copied to clipboard"),
            Err(error) => app.log(&format!("Could not copy the row: {error}")),
        });
    }

    fn milestone(&self, sheet: i32) -> Option<crate::milestones_panel::Sheet> {
        let index = usize::try_from(sheet).ok()?.checked_sub(1)?;
        self.sheets.borrow().get(index).cloned()
    }

    fn open_milestone(&self, sheet: i32) {
        let Some(shown) = self.milestone(sheet) else {
            return;
        };
        self.opened.set(Opened::Milestone(sheet));
        let state = self.window.global::<State>();
        state.set_restore_target(0);
        state.set_score(milestone_info(&shown, &TimeZone::system()));
        self.show_banner(Some(shown.first.beatmapset_id), true);
        state.set_score_open(true);
    }

    fn copy_milestone(&self, sheet: i32) {
        if let Some(shown) = self.milestone(sheet) {
            self.copy_line(milestone_text(&shown, &TimeZone::system()));
        }
    }

    fn draw_images(&self) {
        let state = self.window.global::<State>();
        if state.get_drawing_images() {
            return;
        }
        let Some(folder) = self.folder.borrow().clone() else {
            return;
        };
        let renderer = self
            .renderer
            .borrow()
            .clone()
            .unwrap_or_else(|| std::env::current_exe().unwrap_or_default());
        if !renderer.exists() {
            self.log(&format!("Could not create the images: {}", worker::MOVED));
            return;
        }
        let scan = match history::load(&folder) {
            Ok(scan) => scan,
            Err(error) => {
                self.log(&format!(
                    "Could not open the scan to draw its pictures: {error:#}"
                ));
                return;
            }
        };
        let settings = self.settings.borrow();
        let job = Job {
            restored: None,
            source: Source {
                osu_dir: None,
                stable: true,
                lazer: LazerFolder::Off,
                player: None,
                songs_dir: None,
                check_missing: false,
                maps: None,
                stop_on_lookup_error: false,
                map_table: None,
            },
            scans_dir: folder.parent().map(Path::to_path_buf).unwrap_or_default(),
            include_all: scan.include_all,
            renderer,
            share_count: usize::from(clamped_scores(settings.scores_to_show)),
            show_lost_in_top: false,
        };
        drop(settings);
        state.set_drawing_images(true);
        let weak = self.weak.clone();
        let library = self.artwork_source();
        thread::spawn(move || {
            let local = library();
            let mut lines = Vec::new();
            worker::create_images(
                &job,
                &scan,
                &folder,
                Some(&local),
                &mut |event| {
                    if let pipeline::Event::Log(line) = event {
                        lines.push(line);
                    }
                },
                &mut crate::share::rasters::HttpFetch::new(),
            );
            on_ui(&weak, move |app| {
                app.window.global::<State>().set_drawing_images(false);
                for line in &lines {
                    app.log(line);
                }
                if app.folder.borrow().as_deref() == Some(folder.as_path()) {
                    app.refresh_shared();
                }
            });
        });
    }

    fn open_scan_folder(&self) {
        let folder = self.folder.borrow().clone();
        if let Some(folder) = folder {
            self.launch("the folder", folder.into_os_string());
        }
    }

    fn log(&self, text: &str) {
        self.add_log_line(&stamp(clock_now(), text));
    }

    fn add_log_line(&self, line: &str) {
        let (time, text) = crate::log::split(line);
        self.log.push(LogEntry {
            time: time.into(),
            text: text.into(),
        });
        while self.log.row_count() > crate::log::KEEP_LINES {
            self.log.remove(0);
        }
        let joined: Vec<String> = self
            .log
            .iter()
            .map(|entry| format!("{} {}", entry.time, entry.text).trim().to_owned())
            .collect();
        self.window
            .global::<State>()
            .set_log_text(joined.join("\n").into());
        if let Some(file) = &self.log_file {
            crate::log::append(file, line);
        }
    }

    fn close_popups(&self) {
        let state = self.window.global::<State>();
        state.set_scans_open(false);
    }

    fn open_keys(&self) {
        let state = self.window.global::<State>();
        let saved = self.saved_player();
        let from_config = saved.is_none();
        let name = saved.or_else(|| self.config_name()).unwrap_or_default();
        let credentials = self.credentials.borrow().clone();
        state.set_keys_user_from_config(from_config && !name.is_empty());
        state.set_keys_user(name.into());
        state.set_keys_id(credentials.as_ref().map_or("", |c| &c.client_id).into());
        state.set_keys_secret(credentials.as_ref().map_or("", |c| &c.client_secret).into());
        self.clear_key_errors(&state);
        self.close_popups();
        state.set_keys_open(true);
    }

    fn clear_key_errors(&self, state: &State<'_>) {
        state.set_keys_user_missing(false);
        state.set_keys_id_missing(false);
        state.set_keys_secret_missing(false);
        state.set_keys_error("".into());
    }

    fn save_keys(self: &Rc<Self>) {
        let state = self.window.global::<State>();
        let user = state.get_keys_user().to_string();
        let id = state.get_keys_id().trim().to_owned();
        let secret = state.get_keys_secret().trim().to_owned();
        self.clear_key_errors(&state);
        if let Err(missing) = check_fields(&user, &id, &secret) {
            state.set_keys_user_missing(missing.contains(&Field::Username));
            state.set_keys_id_missing(missing.contains(&Field::ClientId));
            state.set_keys_secret_missing(missing.contains(&Field::ClientSecret));
            return;
        }
        let account = parse_account(&user);
        let (_, shown) = account_key(&account);
        state.set_keys_busy(true);
        state.set_status(format!("Checking the API keys and the player '{shown}'\u{2026}").into());
        let credentials = Credentials {
            client_id: id,
            client_secret: secret,
        };
        let weak = self.weak.clone();
        thread::spawn(move || {
            let result = validate(&credentials, &account);
            on_ui(&weak, move |app| {
                app.window.global::<State>().set_keys_busy(false);
                app.keys_checked(credentials, result);
            });
        });
    }

    fn keys_checked(self: &Rc<Self>, credentials: Credentials, result: Result<Profile, KeysError>) {
        let state = self.window.global::<State>();
        state.set_status("".into());
        match result {
            Ok(profile) => {
                if let Some(path) = setup::credentials_file()
                    && let Err(error) = keys::save(&path, &credentials)
                {
                    state.set_keys_error(format!("Could not save the keys: {error:#}").into());
                    return;
                }
                *self.credentials.borrow_mut() = Some(credentials);
                self.login_epoch.set(self.login_epoch.get() + 1);
                state.set_logging_in(false);
                state.set_own_keys(true);
                state.set_keys_open(false);
                self.adopt_profile(&profile);
                self.log(&format!("Logged in as {}", profile.username));
            }
            Err(error) => state.set_keys_error(error.to_string().into()),
        }
    }

    fn change_player(self: &Rc<Self>, text: &str) {
        let state = self.window.global::<State>();
        let wanted = text.trim();
        if wanted.is_empty() || wanted == state.get_user_name().as_str() {
            state.set_editing_name(false);
            return;
        }
        let account = parse_account(wanted);
        let (_, shown) = account_key(&account);
        state.set_name_busy(true);
        state.set_status(format!("Looking up the player '{shown}'\u{2026}").into());
        let credentials = self.credentials.borrow().clone();
        let token = self
            .login
            .borrow()
            .as_ref()
            .map(|login| login.token.clone());
        let weak = self.weak.clone();
        thread::spawn(move || {
            let result = look_up(credentials.as_ref(), token.as_deref(), &account);
            on_ui(&weak, move |app| app.player_found(result));
        });
    }

    fn player_found(self: &Rc<Self>, result: Result<Profile, Lookup>) {
        let state = self.window.global::<State>();
        state.set_name_busy(false);
        state.set_editing_name(false);
        match result {
            Ok(profile) => {
                state.set_status("".into());
                self.adopt_profile(&profile);
                self.log(&format!("Player: {}", profile.username));
            }
            Err(Lookup::Failed(error)) => self.complain(&error),
            Err(Lookup::Expired) => {
                self.log(LOGIN_EXPIRED);
                self.login_expired();
            }
        }
    }

    fn adopt_profile(self: &Rc<Self>, profile: &Profile) {
        let state = self.window.global::<State>();
        let name = profile.username.clone();
        self.change_settings(|settings| settings.player = Some(name.clone()));
        self.dismiss_report();
        self.epoch.set(self.epoch.get() + 1);
        self.show_guest();
        state.set_connected(true);
        state.set_user_name(name.into());
        self.show_profile(profile);
        self.fetch_avatar(profile.player_id);
    }

    fn show_profile(&self, profile: &Profile) {
        self.player.set(Some(profile.player_id));
        self.name_scan_player();
        let state = self.window.global::<State>();
        state.set_restore_long(profile.played_maps.is_some_and(crate::restore::long_search));
        state.set_restore_maps_time(
            profile
                .played_maps
                .map(|n| crate::restore::first_estimate(n, true))
                .unwrap_or_default()
                .into(),
        );
        state.set_restore_scores_time(
            profile
                .played_maps
                .map(|n| crate::restore::first_estimate(n, false))
                .unwrap_or_default()
                .into(),
        );
        state.set_perf_now(profile.texts.performance.clone().into());
        state.set_rank(profile.texts.rank.clone().into());
        state.set_stats_ready(true);
        if self.card_player.get() != Some(profile.player_id) {
            self.clear_card();
            self.load_card(profile.player_id);
        }
    }

    fn fetch_profile(self: &Rc<Self>, account: Account) {
        let weak = self.weak.clone();
        let epoch = self.epoch.get();
        let credentials = self.credentials.borrow().clone();
        let token = self
            .login
            .borrow()
            .as_ref()
            .map(|login| login.token.clone());
        thread::spawn(move || {
            let result = look_up(credentials.as_ref(), token.as_deref(), &account);
            on_ui(&weak, move |app| app.profile_arrived(epoch, result));
        });
    }

    fn profile_arrived(self: &Rc<Self>, epoch: u64, result: Result<Profile, Lookup>) {
        if self.epoch.get() == epoch {
            self.profile_fetched(result);
        }
    }

    fn profile_fetched(self: &Rc<Self>, result: Result<Profile, Lookup>) {
        match result {
            Ok(profile) => {
                let state = self.window.global::<State>();
                if state.get_logged_in() {
                    state.set_user_name(profile.username.clone().into());
                }
                self.show_profile(&profile);
                self.fetch_avatar(profile.player_id);
            }
            Err(Lookup::Expired) => {
                self.log(LOGIN_EXPIRED);
                self.login_expired();
            }
            Err(Lookup::Failed(error)) => {
                let state = self.window.global::<State>();
                state.set_perf_now("".into());
                state.set_rank("".into());
                state.set_stats_ready(true);
                self.log(&error);
            }
        }
    }

    fn fetch_avatar(self: &Rc<Self>, player_id: u32) {
        let weak = self.weak.clone();
        thread::spawn(move || {
            let cache = cache::avatars_dir();
            let bytes = fetch(player_id, cache.as_deref()).ok();
            on_ui(&weak, move |app| app.avatar_arrived(player_id, bytes));
        });
    }

    fn avatar_arrived(&self, player_id: u32, bytes: Option<Vec<u8>>) {
        if let Some(bytes) = bytes
            && self.player.get() == Some(player_id)
        {
            *self.avatar.borrow_mut() = Some(bytes);
            self.rendered.set(0);
            self.refresh_avatar();
        }
    }

    fn show_guest(&self) {
        *self.avatar.borrow_mut() = None;
        self.rendered.set(0);
        self.refresh_avatar();
    }

    fn refresh_avatar(&self) {
        let pixels = avatar_pixels(AVATAR_LOGICAL, self.window.window().scale_factor());
        if pixels == self.rendered.get() {
            return;
        }
        let own = self
            .avatar
            .borrow()
            .as_deref()
            .map(|bytes| render_avatar(bytes, pixels));
        let rendered = match own {
            Some(Ok(buffer)) => Ok(buffer),
            Some(Err(error)) => {
                *self.avatar.borrow_mut() = None;
                self.log(&format!("Could not show the avatar: {error:#}"));
                render_avatar(GUEST, pixels)
            }
            None => render_avatar(GUEST, pixels),
        };
        if let Ok(buffer) = rendered {
            let state = self.window.global::<State>();
            state.set_avatar(slint::Image::from_rgba8(buffer));
            state.set_has_avatar(true);
            self.rendered.set(pixels);
        }
    }

    fn pick_folder(self: &Rc<Self>, title: &'static str) {
        if self.window.global::<State>().get_maps_busy()
            || self.dialog.swap(true, Ordering::Relaxed)
        {
            return;
        }
        let weak = self.weak.clone();
        let dialog = self.dialog.clone();
        let spawned = thread::Builder::new().spawn(move || {
            let picked =
                std::panic::catch_unwind(|| rfd::FileDialog::new().set_title(title).pick_folder());
            dialog.store(false, Ordering::Relaxed);
            on_ui(&weak, move |app| match picked {
                Ok(Some(dir)) => app.folder_picked(&dir),
                Ok(None) => {}
                Err(_) => app.log("Could not open the folder dialog"),
            });
        });
        if spawned.is_err() {
            self.dialog.store(false, Ordering::Relaxed);
            self.log("Could not open the folder dialog");
        }
    }

    fn folder_picked(self: &Rc<Self>, dir: &Path) {
        let state = self.window.global::<State>();
        if state.get_maps_busy() || state.get_busy() {
            return;
        }
        match choose_folder(dir) {
            Ok(chosen) => {
                self.forget_restore_view();
                match chosen {
                    Chosen::Stable(path) => {
                        self.settings.borrow_mut().osu_dir = Some(PathBuf::from(&path));
                        state.set_osu_dir(path.into());
                    }
                    Chosen::Lazer(path) => {
                        self.settings.borrow_mut().lazer_dir = Some(PathBuf::from(&path));
                        state.set_lazer_dir(path.into());
                    }
                }
                state.set_status("".into());
                if !state.get_connected() {
                    self.connect_with_keys();
                }
            }
            Err(error) => self.complain(&error.to_string()),
        }
    }

    fn busy(&self) -> bool {
        self.scan.borrow().phase == Phase::Scanning || self.refreshing.get()
    }

    fn start_scan(self: &Rc<Self>) {
        self.start_with_restore(None);
    }

    fn start_with_restore(self: &Rc<Self>, restored: Option<(u32, bool)>) {
        let Some((mut job, access)) = self.prepare_scan() else {
            return;
        };
        if let Some((owner, include)) = restored {
            if self
                .sending_login()
                .is_none_or(|login| login.osu_id != owner)
            {
                return;
            }
            if include {
                job.restored = self
                    .restored_history
                    .borrow()
                    .clone()
                    .map(|history| (owner, history));
            }
        }
        self.window
            .global::<State>()
            .set_restore_scanning(restored.is_some());
        self.begin_scan();
        let sink = self.sink();
        let queue = self.sink();
        let stop = self.cancel.borrow().clone();
        thread::spawn(move || {
            match access {
                Access::Keys(credentials) => {
                    worker::run(&job, &mut Online::new(credentials), &sink);
                }
                Access::Login(token) => {
                    let mut api = Shared::new()
                        .with_session(&token)
                        .stop_when(stop.clone())
                        .on_wait(move |seconds, maps| {
                            queue.send(Message::Queue(seconds, maps));
                        });
                    worker::run(&job, &mut api, &sink);
                }
            }
            if stop.load(Ordering::Relaxed) {
                sink.send(Message::Cancelled);
            }
        });
    }

    fn sink(&self) -> LoopSink {
        LoopSink {
            weak: self.weak.clone(),
            closed: self.closed.clone(),
            cancel: self.cancel.borrow().clone(),
        }
    }

    fn cancel_scan(&self) {
        if !self.busy() {
            return;
        }
        self.cancel.borrow().store(true, Ordering::Relaxed);
        self.scan.borrow_mut().cancelling();
        self.sync();
    }

    fn dismiss_report(&self) {
        self.report_generation
            .set(self.report_generation.get().wrapping_add(1));
        let state = self.window.global::<State>();
        state.set_report_available(false);
        state.set_report_sending(false);
    }

    fn report_scan(&self) {
        let state = self.window.global::<State>();
        if !state.get_report_available() || state.get_report_sending() || !state.get_status_failed()
        {
            return;
        }
        let Some(login) = self.sending_login() else {
            return;
        };
        let Some((stages, error)) = self.scan.borrow().failure_report() else {
            return;
        };
        let generation = self.report_generation.get();
        let weak = self.weak.clone();
        state.set_report_sending(true);
        thread::spawn(move || {
            let client = osu_api::Http::new(osu_scans_app::online::USER_AGENT);
            let result = osu_api::Server::new(client, &login.server)
                .with_session(&login.token)
                .report_scan(env!("CARGO_PKG_VERSION"), &stages, error);
            on_ui(&weak, move |app| {
                if app.report_generation.get() != generation {
                    return;
                }
                let state = app.window.global::<State>();
                state.set_report_sending(false);
                match result {
                    Ok(()) => {
                        app.dismiss_report();
                        app.toast("Report sent");
                    }
                    Err(ApiError::Status { status: 429, .. }) => {
                        app.toast("Wait a minute before sending another report")
                    }
                    Err(_) => app.toast("Could not send the report"),
                }
            });
        });
    }

    fn begin_scan(&self) {
        self.dismiss_report();
        self.window.global::<State>().invoke_clear_restore_scan();
        *self.cancel.borrow_mut() = Arc::new(AtomicBool::new(false));
        self.scan.borrow_mut().start(false);
        self.opens_milestones.set(!self.window.get_two_columns());
        self.sync();
    }

    fn prepare_scan(&self) -> Option<(Job, Access)> {
        if self.window.global::<State>().get_restoring() {
            self.complain("Pause Restore before starting a scan");
            return None;
        }
        if self.window.global::<State>().get_maps_busy() {
            return None;
        }
        self.commit_pending_scores();
        let state = self.window.global::<State>();
        let connected = state.get_connected();
        if !connected {
            self.complain(NEEDS_ACCOUNT);
            return None;
        }
        if self.refreshing.get() || !self.scan.borrow().can_start(connected) {
            return None;
        }
        let access = match (
            self.credentials.borrow().clone(),
            self.login.borrow().as_ref(),
        ) {
            (Some(credentials), _) => Access::Keys(credentials),
            (None, Some(login)) => Access::Login(login.token.clone()),
            (None, None) => {
                self.complain(NEEDS_ACCOUNT);
                return None;
            }
        };
        let Some(client) = client_at(state.get_client()) else {
            state.set_client_open(true);
            return None;
        };
        let osu_dir = if client.reads_stable() {
            state.get_osu_dir().to_string()
        } else {
            String::new()
        };
        let lazer_dir = if client.reads_lazer() {
            state.get_lazer_dir().to_string()
        } else {
            String::new()
        };
        if let Err(message) = check_folders(client, &osu_dir, &lazer_dir) {
            self.complain(&message);
            return None;
        }
        let Some(scans_dir) = history::scans_dir() else {
            self.complain("Scan failed: cannot find a folder for the scan history");
            self.log("Error: cannot find a folder for the scan history");
            return None;
        };
        let settings = self.settings.borrow();
        let job = Job {
            restored: None,
            source: Source {
                osu_dir: (!osu_dir.is_empty()).then(|| PathBuf::from(&osu_dir)),
                stable: client.reads_stable(),
                lazer: if lazer_dir.is_empty() {
                    LazerFolder::Off
                } else {
                    LazerFolder::Dir(PathBuf::from(&lazer_dir))
                },
                player: Some(state.get_user_name().to_string()),
                songs_dir: None,
                check_missing: false,
                maps: None,
                stop_on_lookup_error: true,
                map_table: osu_scans_app::map_table::table_file(),
            },
            scans_dir,
            include_all: true,
            renderer: self
                .renderer
                .borrow()
                .clone()
                .unwrap_or_else(|| std::env::current_exe().unwrap_or_default()),
            share_count: usize::from(clamped_scores(settings.scores_to_show)),
            show_lost_in_top: false,
        };
        Some((job, access))
    }

    fn sync(&self) {
        let state = self.window.global::<State>();
        let scan = self.scan.borrow();
        state.set_status(scan.status.clone().into());
        state.set_status_failed(scan.phase == Phase::Failed);
        state.set_status_done(scan.done);
        state.set_progress(scan.progress);
        state.set_progress_waiting(scan.waiting);
        state.set_busy(self.busy());
        let fresh: Vec<String> = scan.log[self.shown.get()..].to_vec();
        self.shown.set(scan.log.len());
        drop(scan);
        for line in &fresh {
            self.add_log_line(line);
        }
    }

    fn finish_restore_scan(&self, issue: Option<&str>) -> bool {
        let state = self.window.global::<State>();
        if !state.get_restore_scanning() {
            return false;
        }
        state.set_restore_scanning(false);
        self.opens_milestones.set(false);
        if let Some(reason) = issue {
            state.set_restore_scan_result(reason.into());
            return true;
        }
        let empty = state.get_tile_gone() == "no replays";
        state.set_restore_scan_done(true);
        state.set_restore_scan_result(
            if empty {
                "Scan complete · No local replays"
            } else {
                "Scan complete"
            }
            .into(),
        );
        state.set_new_milestones(
            state.get_history_ready()
                || state.get_restored_history_available()
                || state.get_profile_ready(),
        );
        state.set_new_unranked(state.get_has_extras());
        state.set_new_lost(self.counts.get().0 > 0);
        true
    }

    fn handle(self: &Rc<Self>, message: Message) {
        match message {
            Message::Event(event) => {
                let covers_ready = matches!(event, pipeline::Event::CoversReady);
                self.scan.borrow_mut().apply(&event, clock_now());
                if covers_ready {
                    self.refresh_history_covers();
                }
            }
            Message::Queue(seconds, maps) => self.scan.borrow_mut().queued(seconds, maps),
            Message::Saving => self.scan.borrow_mut().saving(),
            Message::Finished(done) => {
                self.refreshing.set(true);
                self.counts
                    .set((done.scan.lost_total, done.scan.lost_ranked));
                self.reason.replace(done.scan.zero_reason());
                self.show_results(&done.scan);
                self.register(&done.folder, &done.scan);
                self.window.global::<State>().set_history_busy(
                    done.scan.timeline.is_none()
                        && done
                            .scan
                            .coverage
                            .is_none_or(|found| found.kind != CoverageKind::None),
                );
            }
            Message::History(done) => {
                if self.folder.borrow().as_deref() == Some(done.folder.as_path()) {
                    self.show_history(&done.scan);
                }
            }
            Message::Refreshed(updated) => {
                self.refreshing.set(false);
                self.window.global::<State>().set_history_busy(false);
                if let Some(done) = updated {
                    self.counts
                        .set((done.scan.lost_total, done.scan.lost_ranked));
                    self.reason.replace(done.scan.zero_reason());
                    self.show_results(&done.scan);
                    self.register(&done.folder, &done.scan);
                }
                self.refresh_shared();
                let (total, ranked) = self.counts.get();
                let images = self.window.global::<State>().get_has_images();
                let reason = self.reason.borrow().clone();
                self.scan
                    .borrow_mut()
                    .finish(total, ranked, images, reason.as_deref());
                if !self.finish_restore_scan(None) {
                    self.open_milestones_after_scan();
                }
                self.publish_after_scan();
            }
            Message::Failed(error) => {
                self.finish_restore_scan(Some("Scan failed"));
                self.refreshing.set(false);
                self.window.global::<State>().set_history_busy(false);
                self.scan.borrow_mut().fail(&error, clock_now());
                self.dismiss_report();
                self.window.global::<State>().set_report_available(
                    !self.window.global::<State>().get_offline_preview()
                        && self.sending_login().is_some()
                        && self.scan.borrow().failure_report().is_some(),
                );
            }
            Message::Cancelled => {
                self.finish_restore_scan(Some("Scan cancelled"));
                self.refreshing.set(false);
                self.window.global::<State>().set_history_busy(false);
                self.scan.borrow_mut().cancelled();
                let said = self.scan.borrow().status.clone();
                self.log(&said);
            }
            Message::LoginExpired => {
                self.finish_restore_scan(Some("Sign in again"));
                self.refreshing.set(false);
                self.scan.borrow_mut().expired(clock_now());
                self.login_expired();
            }
        }
        self.sync();
    }

    fn open_milestones_after_scan(&self) {
        let narrow = !self.window.get_two_columns();
        if self.opens_milestones.replace(false) || !narrow {
            self.window.global::<State>().set_feature(2);
        }
    }

    fn images_scrolled(&self, top: f32, visible: f32, content: f32) {
        self.images_scroll.set((top, visible, content));
        self.update_arrows();
    }

    fn update_arrows(&self) {
        let (top, visible, content) = self.images_scroll.get();
        let tops = self.picture_tops.borrow();
        let state = self.window.global::<State>();
        state.set_prev_picture_ok(step_target(&tops, top, visible, content, false).is_some());
        state.set_next_picture_ok(step_target(&tops, top, visible, content, true).is_some());
    }

    fn step_picture(&self, direction: i32) {
        let (top, visible, content) = self.images_scroll.get();
        let target = step_target(
            &self.picture_tops.borrow(),
            top,
            visible,
            content,
            direction > 0,
        );
        if let Some(target) = target {
            self.jump_to(-target, true);
        }
    }

    fn preview_room_changed(&self, room: f32) {
        self.preview_room.set(room);
        self.refresh_previews();
    }

    fn refresh_previews(&self) {
        let wanted = plan(
            self.choices.borrow().all(),
            self.preview_room.get(),
            self.window.window().scale_factor(),
        );
        if wanted == *self.preview_wanted.borrow() {
            return;
        }
        self.preview_epoch.set(self.preview_epoch.get() + 1);
        *self.preview_wanted.borrow_mut() = wanted.clone();
        if wanted == *self.preview_shown.borrow() {
            self.preview_timer.stop();
            return;
        }
        if wanted.is_empty() {
            self.preview_timer.stop();
            self.previews_ready(Vec::new());
            return;
        }
        self.preview_timer
            .start(slint::TimerMode::SingleShot, PREVIEW_DEBOUNCE, || {
                if let Some(app) = SESSION.with(|slot| slot.borrow().clone()) {
                    app.start_previews();
                }
            });
    }

    fn start_previews(&self) {
        let wanted = self.preview_wanted.borrow().clone();
        let epoch = self.preview_epoch.get();
        let weak = self.weak.clone();
        thread::spawn(move || {
            let made = render_all(&wanted);
            on_ui(&weak, move |app| app.previews_arrived(epoch, made));
        });
    }

    fn previews_arrived(
        &self,
        epoch: u64,
        made: Vec<(Wanted, Result<slint::SharedPixelBuffer<slint::Rgba8Pixel>>)>,
    ) {
        if epoch != self.preview_epoch.get() {
            return;
        }
        for (item, result) in &made {
            if let Err(error) = result {
                self.log(&format!(
                    "Could not show the {} preview: {error:#}",
                    item.label
                ));
            }
        }
        self.previews_ready(made);
    }

    fn folds(&self, group: &str) -> bool {
        group != SUMMARY_SECTION && !self.open_groups.borrow().contains(group)
    }

    fn toggle_group(&self, group: &str) {
        if group == SUMMARY_SECTION {
            return;
        }
        {
            let mut open = self.open_groups.borrow_mut();
            if !open.remove(group) {
                open.insert(group.to_owned());
            }
        }
        let previews = self.window.global::<State>().get_previews();
        for index in 0..previews.row_count() {
            if let Some(mut item) = previews.row_data(index) {
                let hidden = self.folds(item.group.as_str());
                if item.hidden != hidden {
                    item.hidden = hidden;
                    previews.set_row_data(index, item);
                }
            }
        }
        let cards: Vec<(f32, bool, bool)> = previews
            .iter()
            .map(|item| (item.height, !item.section.is_empty(), item.hidden))
            .collect();
        *self.picture_tops.borrow_mut() = picture_tops(&cards);
        self.update_arrows();
    }

    fn previews_ready(
        &self,
        made: Vec<(Wanted, Result<slint::SharedPixelBuffer<slint::Rgba8Pixel>>)>,
    ) {
        let scale = self.window.window().scale_factor();
        let mut shown = Vec::new();
        let mut items = Vec::new();
        let mut previous = None;
        for (item, result) in made {
            let section = if previous == Some(item.section) || item.section == SUMMARY_SECTION {
                ""
            } else {
                item.section
            };
            previous = Some(item.section);
            let preview = match result {
                Ok(buffer) => Preview {
                    label: item.label.into(),
                    section: section.into(),
                    group: item.section.into(),
                    hidden: self.folds(item.section),
                    width: buffer.width() as f32 / scale,
                    height: buffer.height() as f32 / scale,
                    image: slint::Image::from_rgba8(buffer),
                    ready: true,
                },
                Err(_) => Preview {
                    label: item.label.into(),
                    section: section.into(),
                    group: item.section.into(),
                    hidden: self.folds(item.section),
                    image: slint::Image::default(),
                    width: 0.0,
                    height: 0.0,
                    ready: false,
                },
            };
            items.push(preview);
            shown.push(item);
        }
        let cards: Vec<(f32, bool, bool)> = items
            .iter()
            .map(|item| (item.height, !item.section.is_empty(), item.hidden))
            .collect();
        *self.picture_tops.borrow_mut() = picture_tops(&cards);
        *self.preview_shown.borrow_mut() = shown;
        self.window
            .global::<State>()
            .set_previews(ModelRc::new(VecModel::from(items)));
        self.update_arrows();
    }

    fn show_history(&self, scan: &history::SavedScan) {
        self.window.global::<State>().set_private_history(false);
        *self.timeline.borrow_mut() = scan.timeline.clone();
        self.show_card(scan);
        self.show_coverage(scan);
        self.redraw_history();
        self.fetch_history_covers();
        self.window.global::<State>().set_history_busy(false);
    }

    fn show_coverage(&self, scan: &history::SavedScan) {
        let state = self.window.global::<State>();
        let partial = scan
            .timeline
            .as_ref()
            .is_some_and(|timeline| timeline.partial);
        let gone = scan
            .coverage
            .filter(|found| found.kind == CoverageKind::None)
            .map(|found| {
                if found.first.is_some() {
                    "Too few replays"
                } else {
                    "No replays"
                }
            });
        state.set_history_first(first_label(partial).into());
        state.set_history_note(coverage_note(scan.coverage, &TimeZone::system()).into());
        state.set_history_gone(gone.map_or_else(slint::SharedString::new, |gone| {
            format!("{gone} of {} in this folder", scan.player_name).into()
        }));
        state.set_tile_gone(gone.unwrap_or_default().to_lowercase().into());
        let facts = gone.and_then(|_| crate::profile_view::profile_view(scan, &TimeZone::system()));
        crate::milestones_panel::profile(&state, facts.as_ref());
        *self.profile_rows.borrow_mut() = if facts.is_some() {
            scan.online().to_vec()
        } else {
            Vec::new()
        };
        crate::milestones_panel::year_plays(&state, None, None);
    }

    fn open_profile_year(&self, year: &str) {
        let state = self.window.global::<State>();
        if state.get_profile_year() == year {
            crate::milestones_panel::year_plays(&state, None, None);
            return;
        }
        let lane =
            crate::profile_view::year_lane(&self.profile_rows.borrow(), year, &TimeZone::system());
        crate::milestones_panel::year_plays(&state, lane.as_ref(), cache::covers_dir().as_deref());
    }

    fn show_card(&self, scan: &history::SavedScan) {
        if self
            .player
            .get()
            .is_some_and(|player| player != scan.player_id)
        {
            return;
        }
        let state = self.window.global::<State>();
        let summary = crate::share::model::player_summary(scan);
        if !summary.rank.is_empty() {
            state.set_rank(summary.rank.as_str().into());
        }
        if !summary.pp.is_empty() {
            state.set_perf_now(summary.pp.as_str().into());
        }
        state.set_summary_lost(summary.lost.as_str().into());
        state.set_summary_earned(summary.earned.as_str().into());
        state.set_summary_unranked(summary.unranked.as_str().into());
        state.set_summary_reworks(summary.reworks.as_str().into());
        state.set_summary_reworks_tone(match summary.reworks_tone {
            crate::share::milestones::Tone::Plain => 0,
            crate::share::milestones::Tone::Up => 1,
            crate::share::milestones::Tone::Down => 3,
        });
        self.card_player.set(Some(scan.player_id));
    }

    fn clear_card(&self) {
        let state = self.window.global::<State>();
        state.set_summary_lost("".into());
        state.set_summary_earned("".into());
        state.set_summary_unranked("".into());
        state.set_summary_reworks("".into());
        self.card_player.set(None);
    }

    fn load_card(&self, player_id: u32) {
        let Some(dir) = history::scans_dir() else {
            return;
        };
        let weak = self.weak.clone();
        thread::spawn(move || {
            let entries = history::list(&dir);
            let saved = newest_of_player(&entries, player_id, history::load);
            on_ui(&weak, move |app| {
                if let Some(scan) = saved
                    && app.player.get() == Some(player_id)
                    && app.card_player.get().is_none()
                {
                    app.show_card(&scan);
                }
            });
        });
    }

    fn choose_history(&self, private: bool) {
        let state = self.window.global::<State>();
        state.set_private_history(private && state.get_restored_history_available());
        state.set_history_view(0);
        if !matches!(self.opened.get(), Opened::Restored) {
            state.set_score_open(false);
        }
        state.set_medal_card_show(false);
        self.redraw_history();
        self.fetch_history_covers();
    }

    fn shown_timeline(&self) -> Option<osu_scans_app::timeline::SavedTimeline> {
        if self.window.global::<State>().get_private_history() {
            self.restored_history.borrow().clone()
        } else {
            self.timeline.borrow().clone()
        }
    }

    fn redraw_history(&self) {
        let zone = TimeZone::system();
        let state = self.window.global::<State>();
        let shown = self.shown_timeline();
        let history = shown
            .as_ref()
            .and_then(|timeline| crate::timeline_view::view(timeline, &zone));
        let covers = cache::covers_dir();
        crate::milestones_panel::show(&state, history.as_ref());
        let sheets =
            crate::milestones_panel::milestones(&state, shown.as_ref(), covers.as_deref(), &zone);
        *self.sheets.borrow_mut() = sheets;
        *self.history.borrow_mut() = history;
        self.redraw_chart();
    }

    fn redraw_chart(&self) {
        let state = self.window.global::<State>();
        let covers = cache::covers_dir();
        let shown = self.shown_timeline();
        let chart = crate::milestones_panel::chart(
            &state,
            shown.as_ref(),
            self.history.borrow().as_ref(),
            covers.as_deref(),
            &self.sheets.borrow(),
            self.chart_width.get(),
        );
        *self.history_chart.borrow_mut() = chart;
    }

    fn show_results(&self, scan: &history::SavedScan) {
        self.show_card(scan);
        self.window.global::<State>().set_stats_ready(true);
    }

    fn log_out(&self) {
        let state = self.window.global::<State>();
        state.set_confirm_open(false);
        state.set_terms_open(false);
        if self.busy() {
            self.cancel.borrow().store(true, Ordering::Relaxed);
            self.scan.borrow_mut().logged_out();
        }
        if state.get_maps_finding() {
            self.logged_out.set(true);
            self.stop_finding.store(true, Ordering::Relaxed);
            state.set_maps_find_summary("Stopping the search\u{2026}".into());
        }
        let login = self
            .login
            .borrow()
            .clone()
            .or_else(|| setup::session_file().and_then(|path| stored::load(&path)));
        if let Some(path) = setup::credentials_file()
            && let Err(error) = keys::delete(&path)
        {
            self.log(&format!("Could not delete the saved keys: {error:#}"));
            return;
        }
        if let Some(path) = setup::session_file()
            && let Err(error) = stored::delete(&path)
        {
            self.log(&format!("Could not delete the saved login: {error:#}"));
            return;
        }
        *self.login.borrow_mut() = None;
        if let Some(login) = login {
            let revoke = self.revoker.borrow().clone();
            revoke(login);
        }
        self.disconnect();
        self.log("Logged out");
        self.sync();
    }

    fn disconnect(&self) {
        self.clear_restore();
        let state = self.window.global::<State>();
        *self.credentials.borrow_mut() = None;
        self.change_settings(|settings| settings.player = None);
        state.set_own_keys(false);
        state.set_logged_in(false);
        state.set_restore_maps_time("".into());
        state.set_restore_scores_time("".into());
        self.dismiss_report();
        self.epoch.set(self.epoch.get() + 1);
        self.player.set(None);
        self.show_guest();
        state.set_editing_name(false);
        state.set_stats_ready(false);
        state.set_connected(false);
        state.set_user_name("".into());
        self.show_sent();
    }
}

thread_local! {
    static SESSION: RefCell<Option<Rc<Session>>> = const { RefCell::new(None) };
}

fn set_pictures(state: &State, label: &str, tone: i32, busy: bool, error: &str) {
    state.set_pictures_label(label.into());
    state.set_pictures_tone(tone);
    state.set_pictures_busy(busy);
    state.set_pictures_error(error.into());
}

fn login_fallback(url: &str) -> String {
    format!("Open this address in a browser to log in: {url}")
}

fn share_picture(courier: &Courier, login: &Login, image: &ShareImage) -> Result<Picture, String> {
    let png = std::fs::read(&image.path)
        .map_err(|error| format!("cannot read {}: {error}", image.path.display()))?;
    let bytes = upload::webp_of(&png).map_err(|error| format!("{error:#}"))?;
    match courier(
        login,
        Call::Picture {
            kind: image.kind,
            bytes,
        },
    ) {
        Ok(Reply::Pictured(picture)) => Ok(picture),
        Ok(_) => Err("the osu!Scans server gave an unexpected answer".to_owned()),
        Err(error) => Err(error.to_string()),
    }
}

type FinderMaker =
    Arc<dyn Fn(Arc<AtomicBool>) -> Box<dyn MapSource<Error = ApiError>> + Send + Sync>;

fn art_songs(root: Option<&Path>) -> Option<PathBuf> {
    let osu = root?;
    setup::songs_dir(osu, &setup::read_user_config(osu)).ok()
}

fn maps_word(count: usize) -> &'static str {
    if count == 1 { "map" } else { "maps" }
}

fn on_ui(weak: &Weak<MainWindow>, action: impl FnOnce(&Rc<Session>) + Send + 'static) {
    let _ = weak.upgrade_in_event_loop(move |_| {
        if let Some(app) = SESSION.with(|slot| slot.borrow().clone()) {
            action(&app);
        }
    });
}

fn account_key(account: &Account) -> (UserKey, String) {
    match account {
        Account::Name(name) => (UserKey::Username, name.clone()),
        Account::Id(id) => (UserKey::Id, id.to_string()),
    }
}

fn validate(credentials: &Credentials, account: &Account) -> Result<Profile, KeysError> {
    let mut online = Online::new(credentials.clone());
    online.check().map_err(|error| keys_error(&error))?;
    let (key, value) = account_key(account);
    let player = online
        .account(key, &value)
        .map_err(|error| keys_error(&error))?;
    Ok(Profile::from_player(&player))
}

fn look_up(
    credentials: Option<&Credentials>,
    token: Option<&str>,
    account: &Account,
) -> Result<Profile, Lookup> {
    let (key, value) = account_key(account);
    let mut ask = |key: UserKey, value: &str| match (credentials, token) {
        (Some(credentials), _) => Online::new(credentials.clone()).account(key, value),
        (None, Some(token)) => Shared::new().with_session(token).account(key, value),
        (None, None) => Err(ApiError::LoginRequired),
    };
    by_id_then_name(key, &value, &mut ask)
        .map(|player| Profile::from_player(&player))
        .map_err(|error| match error {
            ApiError::LoginRequired => Lookup::Expired,
            error => Lookup::Failed(lookup_failure(&value, &error)),
        })
}

fn by_id_then_name(
    key: UserKey,
    value: &str,
    ask: &mut impl FnMut(UserKey, &str) -> Result<Player, ApiError>,
) -> Result<Player, ApiError> {
    match ask(key, value) {
        Err(ApiError::Status { status: 404, .. }) if key == UserKey::Id => {
            ask(UserKey::Username, value)
        }
        other => other,
    }
}

fn client_index(client: Client) -> i32 {
    match client {
        Client::Stable => 1,
        Client::Lazer => 2,
        Client::Both => 3,
    }
}

fn client_at(index: i32) -> Option<Client> {
    match index {
        1 => Some(Client::Stable),
        2 => Some(Client::Lazer),
        3 => Some(Client::Both),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use osu_api::{ApiError, Credentials, Submission, SubmissionInfo, UserKey};
    use osu_scans_app::history::{self, Sent};
    use osu_scans_app::setup;
    use slint::{ComponentHandle, LogicalSize, Model, SharedString};
    use tempfile::TempDir;

    use osu_scans_app::login::LoginError;
    use osu_scans_app::online::Player;
    use osu_scans_app::pipeline::PotentialResult;
    use osu_scans_app::session::{self as stored, Session as Login};

    use super::{
        Access, Ending, Fetched, Lookup, Progress, Session, Skip, Uploading, login_fallback,
    };
    use crate::account::Profile;
    use crate::scan::{LOGIN_EXPIRED, NEEDS_ACCOUNT};
    use crate::send::{Call, Reply};
    use crate::share::render::ShareImage;
    use crate::table::Tab;
    use crate::worker::{Finished, Message};
    use crate::{MainWindow, State};

    static HOME: Mutex<(usize, Option<TempDir>)> = Mutex::new((0, None));
    static FILES: Mutex<()> = Mutex::new(());

    fn files() -> std::sync::MutexGuard<'static, ()> {
        FILES
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    struct Home;

    fn isolate_environment() -> Home {
        let mut state = HOME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.0 == 0 {
            let home = tempfile::tempdir().unwrap();
            for (name, folder) in [
                ("XDG_CONFIG_HOME", "config"),
                ("XDG_DATA_HOME", "data"),
                ("XDG_CACHE_HOME", "cache"),
            ] {
                unsafe { std::env::set_var(name, home.path().join(folder)) };
            }
            unsafe { std::env::set_var("OSU_SCANS_SERVER", "http://127.0.0.1:9") };
            unsafe { std::env::set_var("USER", "nobody-plays-here") };
            state.1 = Some(home);
        }
        state.0 += 1;
        Home
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let mut state = HOME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            state.0 -= 1;
            if state.0 == 0 {
                state.1 = None;
            }
        }
    }

    struct Fixture {
        dir: TempDir,
        _home: Home,
    }

    impl Fixture {
        fn path(&self) -> &Path {
            self.dir.path()
        }
    }

    fn osu_folder(root: &Path) -> String {
        let osu = root.join("osu");
        std::fs::create_dir_all(osu.join("Data/r")).unwrap();
        std::fs::create_dir_all(osu.join("Songs")).unwrap();
        osu.display().to_string()
    }

    fn session(width: f32) -> (MainWindow, std::rc::Rc<Session>, Fixture) {
        let home = isolate_environment();
        i_slint_backend_testing::init_no_event_loop();
        let window = MainWindow::new().unwrap();
        window.show().unwrap();
        window.window().set_size(LogicalSize::new(width, 800.0));
        slint::platform::update_timers_and_animations();
        let root = tempfile::tempdir().unwrap();
        let session = Session::create(&window);
        session.bind(&window.global::<State>());
        *session.credentials.borrow_mut() = Some(Credentials {
            client_id: "1".into(),
            client_secret: "x".into(),
        });
        let state = window.global::<State>();
        state.set_connected(true);
        state.set_user_name("Synthetic".into());
        state.set_osu_dir(osu_folder(root.path()).into());
        state.set_client(1);
        let root = Fixture {
            dir: root,
            _home: home,
        };
        (window, session, root)
    }

    fn png() -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(16, 16, image::Rgba([200, 120, 40, 255]));
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    }

    #[test]
    fn a_profile_fetched_before_a_login_or_logout_is_dropped() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        let stale = session.epoch.get();
        session.epoch.set(stale + 1);
        session.profile_arrived(
            stale,
            Err(Lookup::Failed("Could not reach the osu! API".into())),
        );
        assert_eq!(state.get_perf_now(), "");
        assert!(!state.get_stats_ready());
        session.profile_arrived(
            stale + 1,
            Err(Lookup::Failed("Could not reach the osu! API".into())),
        );
        assert_eq!(state.get_perf_now(), "");
        assert!(state.get_stats_ready());
    }

    fn keyless(width: f32) -> (MainWindow, std::rc::Rc<Session>, Fixture) {
        let (window, session, root) = session(width);
        *session.credentials.borrow_mut() = None;
        *session.login.borrow_mut() = Some(login());
        session.settings.borrow_mut().terms_agreed = Some(setup::TERMS_VERSION.to_owned());
        let state = window.global::<State>();
        state.set_own_keys(false);
        state.set_logged_in(true);
        (window, session, root)
    }

    fn nobody(width: f32) -> (MainWindow, std::rc::Rc<Session>, Fixture) {
        let (window, session, root) = keyless(width);
        *session.login.borrow_mut() = None;
        let state = window.global::<State>();
        state.set_logged_in(false);
        state.set_connected(false);
        state.set_user_name("".into());
        (window, session, root)
    }

    fn login() -> Login {
        Login {
            token: "tok".into(),
            osu_id: 9,
            username: "Logged".into(),
            server: "http://127.0.0.1:9".into(),
        }
    }

    #[test]
    fn only_a_failed_signed_in_scan_offers_a_report() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        session.begin_scan();
        session.handle(super::Message::Failed("offline".into()));
        assert!(!state.get_report_available());
        session.credentials.take();
        session.login.replace(Some(login()));
        session.settings.borrow_mut().terms_agreed = Some(setup::TERMS_VERSION.to_owned());
        state.set_logged_in(true);
        session.begin_scan();
        session.handle(super::Message::Failed("offline".into()));
        assert!(state.get_report_available());
        assert!(!state.get_report_sending());
        session.complain("Choose a folder");
        assert!(!state.get_report_available());
        session.begin_scan();
        session.handle(super::Message::Cancelled);
        assert!(!state.get_report_available());
    }

    #[test]
    fn a_saved_login_for_another_server_is_not_restored() {
        let _files = files();
        let _home = isolate_environment();
        let path = setup::session_file().unwrap();
        stored::save(
            &path,
            &Login {
                server: "https://elsewhere.test".into(),
                ..login()
            },
        )
        .unwrap();
        assert_eq!(super::stored_login(), None);
        stored::save(&path, &login()).unwrap();
        assert_eq!(super::stored_login(), Some(login()));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_login_that_finishes_after_keys_were_saved_is_dropped() {
        let _files = files();
        let (window, session, _root) = nobody(650.0);
        let state = window.global::<State>();
        state.set_logging_in(true);
        let epoch = session.login_epoch.get();
        let keys = Credentials {
            client_id: "1".into(),
            client_secret: "x".into(),
        };
        session.keys_checked(keys, Ok(profile("Keyed", 3)));
        assert!(!state.get_logging_in());
        session.login_finished(epoch, Ok(login()));
        assert!(state.get_own_keys());
        assert!(!state.get_logged_in());
        assert_eq!(state.get_user_name(), "Keyed");
        assert!(!setup::session_file().unwrap().exists());
        osu_scans_app::keys::delete(&setup::credentials_file().unwrap()).unwrap();
    }

    #[test]
    fn logging_out_revokes_a_session_left_by_the_command_line() {
        let _files = files();
        let (window, session, _root) = session(650.0);
        let path = setup::session_file().unwrap();
        stored::save(&path, &login()).unwrap();
        let revoked = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = revoked.clone();
        *session.revoker.borrow_mut() =
            std::sync::Arc::new(move |login: Login| seen.lock().unwrap().push(login));
        session.log_out();
        assert_eq!(*revoked.lock().unwrap(), vec![login()]);
        assert!(!path.exists());
        assert!(!window.global::<State>().get_connected());
    }

    fn write_config(state: &State<'_>) {
        let osu = PathBuf::from(state.get_osu_dir().to_string());
        std::fs::write(osu.join("osu!.Someone.cfg"), "Username = FromConfig\r\n").unwrap();
    }

    fn profile(name: &str, id: u32) -> Profile {
        let avatars = osu_scans_app::cache::avatars_dir().unwrap();
        std::fs::create_dir_all(&avatars).unwrap();
        std::fs::write(avatars.join(id.to_string()), png()).unwrap();
        Profile::from_player(&Player {
            id,
            played_maps: None,
            names: vec![name.into()],
            pp: Some(1.0),
            accuracy: Some(99.0),
            global_rank: Some(1),
            playcounts: Vec::new(),
            rank_highest: None,
            rank_before: None,
        })
    }

    #[test]
    fn after_an_update_the_window_keeps_to_its_own_version_until_restart() {
        let (window, session, _root) = keyless(650.0);
        let state = window.global::<State>();
        let old = PathBuf::from("/programs/osu-scans-gui.old");
        *session.updated.borrow_mut() = Some("9.9.9".to_owned());
        *session.renderer.borrow_mut() = Some(old.clone());
        session.check_updates(true);
        assert!(!state.get_checking_updates());
        assert_eq!(
            last_log(&session),
            "Version 9.9.9 is installed; restart the program to use it"
        );
        let (job, _) = session.prepare_scan().unwrap();
        assert_eq!(job.renderer, old);
    }

    #[test]
    fn a_scan_with_a_session_goes_through_the_server() {
        let (_window, session, _root) = keyless(650.0);
        let (job, access) = session.prepare_scan().unwrap();
        assert!(matches!(access, Access::Login(token) if token == "tok"));
        assert_eq!(job.source.player.as_deref(), Some("Synthetic"));
        *session.login.borrow_mut() = None;
        assert!(session.prepare_scan().is_none());
    }

    #[test]
    fn the_chosen_osu_decides_which_folders_a_scan_reads() {
        let _files = files();
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        let lazer = root.dir.path().join("lazer");
        std::fs::create_dir_all(lazer.join("files")).unwrap();
        std::fs::write(lazer.join("client.realm"), b"realm").unwrap();
        state.set_lazer_dir(lazer.display().to_string().into());
        let read = |index: i32| {
            session.choose_client(index);
            let (job, _) = session.prepare_scan().unwrap();
            (
                job.source.stable,
                job.source.osu_dir.is_some(),
                matches!(
                    job.source.lazer,
                    osu_scans_app::pipeline::LazerFolder::Dir(_)
                ),
            )
        };
        assert_eq!(read(1), (true, true, false));
        assert_eq!(read(2), (false, false, true));
        assert_eq!(read(3), (true, true, true));
        assert_eq!(session.settings.borrow().client, Some(super::Client::Both));
        assert!(!state.get_client_open());
        state.set_lazer_dir("".into());
        session.choose_client(2);
        assert!(session.prepare_scan().is_none());
        assert_eq!(state.get_status(), "Choose your osu!lazer folder above");
        state.set_client(0);
        assert!(session.prepare_scan().is_none());
        assert!(state.get_client_open());
    }

    #[test]
    fn a_scan_with_keys_asks_osu_itself() {
        let (_window, session, _root) = session(650.0);
        let (_, access) = session.prepare_scan().unwrap();
        assert!(matches!(access, Access::Keys(_)));
    }

    #[test]
    fn without_a_player_a_scan_asks_for_one() {
        let (window, session, _root) = keyless(650.0);
        let state = window.global::<State>();
        state.set_connected(false);
        assert!(session.prepare_scan().is_none());
        assert_eq!(state.get_status(), NEEDS_ACCOUNT);
        assert_eq!(NEEDS_ACCOUNT, "Log in first, or add your own API keys");
    }

    #[test]
    fn a_saved_session_starts_logged_in_without_the_pen() {
        let (window, session, _root) = nobody(650.0);
        let state = window.global::<State>();
        session.restore(Some(login()), None);
        assert!(state.get_connected());
        assert!(state.get_logged_in());
        assert!(!state.get_own_keys());
        assert_eq!(state.get_user_name(), "Logged");
        assert_eq!(
            session.login.borrow().as_ref().map(|login| login.osu_id),
            Some(9)
        );
    }

    #[test]
    fn without_session_or_keys_the_window_shows_connect_even_with_an_osu_config() {
        let (window, session, _root) = nobody(650.0);
        let state = window.global::<State>();
        write_config(&state);
        session.restore(None, None);
        assert!(!state.get_connected());
        assert_eq!(state.get_user_name(), "");
        session.open_keys();
        assert_eq!(state.get_keys_user(), "FromConfig");
    }

    #[test]
    fn with_keys_the_player_comes_from_the_osu_config_and_wins_over_a_session() {
        let (window, session, _root) = nobody(650.0);
        let state = window.global::<State>();
        write_config(&state);
        let keys = Credentials {
            client_id: "1".into(),
            client_secret: "x".into(),
        };
        session.restore(Some(login()), Some(keys));
        assert!(state.get_connected());
        assert!(state.get_own_keys());
        assert!(!state.get_logged_in());
        assert_eq!(state.get_user_name(), "FromConfig");
    }

    #[test]
    fn a_finished_login_saves_the_session_and_shows_the_profile() {
        let _files = files();
        let (window, session, _root) = nobody(650.0);
        let state = window.global::<State>();
        state.set_logging_in(true);
        session.login_epoch.set(2);
        session.login_finished(1, Ok(login()));
        assert!(!state.get_connected());
        assert!(state.get_logging_in());
        session.login_finished(2, Ok(login()));
        assert!(!state.get_logging_in());
        assert!(state.get_connected());
        assert!(state.get_logged_in());
        assert_eq!(state.get_user_name(), "Logged");
        assert!(!state.get_stats_ready());
        let path = setup::session_file().unwrap();
        assert_eq!(stored::load(&path), Some(login()));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_login_keeps_its_address_out_of_the_log_when_the_browser_opens() {
        let (window, session, _root) = nobody(650.0);
        let (sent, received) = std::sync::mpsc::channel();
        *session.opener.borrow_mut() = std::sync::Arc::new(move |target| {
            sent.send(target.to_owned()).unwrap();
            Ok(())
        });
        session.log_in();
        let opened = received
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(opened.to_string_lossy().contains("/api/v1/auth/start"));
        let lines: Vec<String> = (0..session.log.row_count())
            .map(|i| session.log.row_data(i).unwrap().text.to_string())
            .collect();
        assert!(
            !lines.iter().any(|line| line.contains("/api/v1/auth/start")),
            "{lines:?}"
        );
        let state = window.global::<State>();
        assert!(state.get_logging_in());
        assert_eq!(state.get_status(), "");
    }

    #[test]
    fn a_browser_that_did_not_open_gets_the_login_address_in_the_log() {
        let (window, session, _root) = nobody(650.0);
        let address = "https://lost.test/api/v1/auth/start?challenge=00&port=1";
        session.open_failed(
            "the browser",
            "no browser installed",
            Some(&login_fallback(address)),
        );
        let lines: Vec<String> = (0..session.log.row_count())
            .map(|i| session.log.row_data(i).unwrap().text.to_string())
            .collect();
        let reason = lines
            .iter()
            .position(|line| line.contains("Could not open the browser: no browser installed"))
            .unwrap();
        assert!(lines[reason + 1].contains(address), "{lines:?}");
        assert_eq!(
            window.global::<State>().get_copied_text(),
            "Could not open the browser: see the log"
        );
    }

    #[test]
    fn what_stops_the_player_is_told_in_red_until_the_next_message() {
        let _files = files();
        let (window, session, _root) = nobody(1400.0);
        let state = window.global::<State>();
        state.set_logging_in(true);
        let epoch = session.login_epoch.get();
        session.login_finished(epoch, Err(osu_scans_app::login::LoginError::TimedOut));
        assert!(state.get_status_failed());
        assert!(
            state.get_status().contains("in time"),
            "{}",
            state.get_status()
        );
        session.say("Starting the scan\u{2026}");
        assert!(!state.get_status_failed());
        assert!(session.prepare_scan().is_none());
        assert!(state.get_status_failed());
        assert_eq!(state.get_status(), super::NEEDS_ACCOUNT);
    }

    #[test]
    fn a_link_that_cannot_be_copied_opens_in_the_browser() {
        struct Broken;
        impl crate::clipboard::Pasteboard for Broken {
            fn put_image(&mut self, _path: &Path) -> Result<(), String> {
                Err("no clipboard".into())
            }
            fn put_text(&mut self, _text: &str) -> Result<(), String> {
                Err("no clipboard".into())
            }
        }
        let (window, session, _root) = keyless(650.0);
        let (opened, pages) = std::sync::mpsc::channel();
        *session.opener.borrow_mut() = std::sync::Arc::new(move |target| {
            opened.send(target.to_string_lossy().into_owned()).unwrap();
            Ok(())
        });
        *session.clipboard.borrow_mut() = crate::clipboard::Clipboard::spawn(|| Some(Broken));
        session.link_not_copied("no clipboard", "https://lost.test/pictures/9");
        let page = pages
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(page, "https://lost.test/pictures/9");
        assert_eq!(
            window.global::<State>().get_copied_text(),
            "Could not copy the link: your pictures open in the browser"
        );
    }

    #[test]
    fn a_cancelled_login_frees_the_card_and_drops_a_late_answer() {
        let _files = files();
        let (window, session, _root) = nobody(1400.0);
        let state = window.global::<State>();
        state.set_logging_in(true);
        state.set_status("Could not start the login".into());
        let epoch = session.login_epoch.get();
        let stop = session.renew_login_stop();
        session.cancel_login();
        assert!(stop.load(std::sync::atomic::Ordering::Relaxed));
        assert!(!state.get_logging_in());
        assert_eq!(state.get_status(), "");
        session.login_finished(epoch, Ok(login()));
        assert!(!state.get_logged_in());
        assert!(!setup::session_file().unwrap().exists());
    }

    #[test]
    fn a_failed_login_says_why_and_stays_on_connect() {
        let _files = files();
        let (window, session, _root) = nobody(650.0);
        let state = window.global::<State>();
        state.set_logging_in(true);
        session.login_finished(session.login_epoch.get(), Err(LoginError::Cancelled));
        assert!(!state.get_logging_in());
        assert!(!state.get_connected());
        assert_eq!(state.get_status(), "The login was cancelled on osu!");
    }

    #[test]
    fn logging_out_deletes_the_session_and_returns_to_connect() {
        let _files = files();
        let (window, session, _root) = nobody(650.0);
        let state = window.global::<State>();
        let path = setup::session_file().unwrap();
        stored::save(&path, &login()).unwrap();
        session.restore(Some(login()), None);
        session.log_out();
        assert!(!path.exists());
        assert!(session.login.borrow().is_none());
        assert!(!state.get_logged_in());
        assert!(!state.get_connected());
        assert_eq!(state.get_user_name(), "");
    }

    #[test]
    fn an_expired_session_returns_to_connect_with_a_message() {
        let _files = files();
        let (window, session, _root) = keyless(650.0);
        let state = window.global::<State>();
        let path = setup::session_file().unwrap();
        stored::save(&path, &login()).unwrap();
        begin(&session);
        session.handle(Message::LoginExpired);
        assert!(!state.get_connected());
        assert!(!state.get_logged_in());
        assert!(session.login.borrow().is_none());
        assert!(!path.exists());
        assert_eq!(state.get_status(), LOGIN_EXPIRED);
        stored::save(&path, &login()).unwrap();
        session.restore(Some(login()), None);
        state.set_status("".into());
        session.profile_arrived(session.epoch.get(), Err(Lookup::Expired));
        assert!(!state.get_connected());
        assert!(!path.exists());
        assert_eq!(state.get_status(), LOGIN_EXPIRED);
    }

    #[test]
    fn a_found_player_replaces_the_name_and_is_remembered() {
        let _files = files();
        let (window, session, _root) = keyless(650.0);
        let state = window.global::<State>();
        state.set_editing_name(true);
        session.player_found(Ok(profile("Other", 9)));
        assert!(!state.get_editing_name());
        assert_eq!(state.get_user_name(), "Other");
        assert_eq!(session.settings.borrow().player.as_deref(), Some("Other"));
    }

    #[test]
    fn a_player_that_is_not_found_leaves_the_previous_name() {
        let (window, session, _root) = keyless(650.0);
        let state = window.global::<State>();
        state.set_editing_name(true);
        session.player_found(Err(Lookup::Failed(
            "The osu! API does not know the player Nobody".into(),
        )));
        assert!(!state.get_editing_name());
        assert_eq!(state.get_user_name(), "Synthetic");
        assert_eq!(
            state.get_status(),
            "The osu! API does not know the player Nobody"
        );
    }

    #[test]
    fn an_empty_or_unchanged_name_closes_the_field_without_a_lookup() {
        let (window, _session, _root) = keyless(650.0);
        let state = window.global::<State>();
        for text in ["   ", "Synthetic"] {
            state.set_editing_name(true);
            state.invoke_change_player(text.into());
            assert!(!state.get_editing_name(), "{text}");
            assert!(!state.get_name_busy(), "{text}");
        }
    }

    #[test]
    fn digits_are_tried_as_an_id_first_then_as_a_name() {
        let player = |id| Player {
            id,
            played_maps: None,
            names: vec!["Found".into()],
            pp: None,
            accuracy: None,
            global_rank: None,
            playcounts: Vec::new(),
            rank_highest: None,
            rank_before: None,
        };
        let mut asked = Vec::new();
        let found = super::by_id_then_name(UserKey::Id, "727", &mut |key, value: &str| {
            asked.push((key, value.to_owned()));
            match key {
                UserKey::Id => Err(ApiError::Status {
                    status: 404,
                    url: "u".into(),
                }),
                UserKey::Username => Ok(player(5)),
            }
        });
        assert_eq!(found.unwrap().id, 5);
        assert_eq!(
            asked,
            [
                (UserKey::Id, "727".to_owned()),
                (UserKey::Username, "727".to_owned())
            ]
        );
        let mut calls = 0;
        let by_id = super::by_id_then_name(UserKey::Id, "727", &mut |_, _: &str| {
            calls += 1;
            Ok(player(727))
        });
        assert_eq!((by_id.unwrap().id, calls), (727, 1));
    }

    #[test]
    fn logging_out_with_keys_removes_them_and_returns_to_the_connect_card() {
        let _files = files();
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        state.set_own_keys(true);
        session.settings.borrow_mut().player = Some("Synthetic".into());
        session.log_out();
        assert!(session.credentials.borrow().is_none());
        assert!(!state.get_own_keys());
        assert!(!state.get_connected());
        assert_eq!(state.get_user_name(), "");
        assert_eq!(session.settings.borrow().player, None);
    }

    #[test]
    fn logging_out_of_osu_asks_nothing() {
        let _files = files();
        let (window, session, _root) = keyless(650.0);
        let state = window.global::<State>();
        state.set_terms_open(true);
        state.invoke_ask_logout();
        assert!(!state.get_confirm_open() && !state.get_terms_open());
        assert!(!state.get_connected());
        assert!(session.login.borrow().is_none());
    }

    #[test]
    fn logging_out_with_own_keys_asks_before_it_forgets_them() {
        let _files = files();
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        state.set_own_keys(true);
        state.invoke_ask_logout();
        assert!(state.get_confirm_open());
        assert!(session.credentials.borrow().is_some() && state.get_connected());
        state.invoke_cancel_logout();
        assert!(!state.get_confirm_open() && state.get_connected());
        state.invoke_ask_logout();
        state.invoke_confirm_logout();
        assert!(!state.get_confirm_open() && !state.get_connected());
        assert!(session.credentials.borrow().is_none());
    }

    #[test]
    fn logging_out_stops_the_running_scan_and_says_so() {
        let _files = files();
        let (window, session, _root) = keyless(650.0);
        let state = window.global::<State>();
        begin(&session);
        let stop = session.cancel.borrow().clone();
        state.invoke_ask_logout();
        assert!(stop.load(std::sync::atomic::Ordering::Relaxed));
        assert!(!state.get_connected());
        assert_eq!(state.get_status(), "Stopping the scan\u{2026}");
        session.handle(Message::Cancelled);
        assert!(!state.get_busy());
        assert_eq!(state.get_status(), "Logged out: the scan was stopped");
        let last = session.log.row_data(session.log.row_count() - 1).unwrap();
        assert!(
            last.text.contains("Logged out: the scan was stopped"),
            "{}",
            last.text
        );
        session.scan.borrow_mut().start(false);
        session.cancel_scan();
        session.handle(Message::Cancelled);
        assert_eq!(state.get_status(), "Scan cancelled");
    }

    #[test]
    fn logging_out_without_keys_returns_to_the_connect_card_too() {
        let _files = files();
        let (window, session, _root) = keyless(650.0);
        let state = window.global::<State>();
        session.log_out();
        assert!(!state.get_connected());
        assert_eq!(state.get_user_name(), "");
    }

    #[test]
    fn a_wait_in_the_shared_queue_reaches_the_status_line() {
        let (window, session, _root) = keyless(650.0);
        begin(&session);
        session.handle(Message::Queue(42, None));
        assert_eq!(
            window.global::<State>().get_status(),
            "Server is busy: your turn in about 42 s"
        );
    }

    fn middle_pixel(state: &State<'_>) -> (u8, u8, u8) {
        let image = state.get_avatar();
        let buffer = image.to_rgba8().unwrap();
        let size = buffer.width() as usize;
        let pixel = buffer.as_slice()[size / 2 * size + size / 2];
        (pixel.r, pixel.g, pixel.b)
    }

    #[test]
    fn the_guest_avatar_stands_in_until_the_player_avatar_arrives() {
        let _files = files();
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        session.refresh_avatar();
        assert!(state.get_has_avatar());
        let (r, g, b) = middle_pixel(&state);
        assert!(r.abs_diff(g) < 12 && g.abs_diff(b) < 12, "{r} {g} {b}");
        session.player.set(Some(2));
        session.avatar_arrived(2, Some(png()));
        assert_eq!(middle_pixel(&state), (200, 120, 40));
        session.log_out();
        let (r, g, b) = middle_pixel(&state);
        assert!(r.abs_diff(g) < 12 && g.abs_diff(b) < 12, "{r} {g} {b}");
    }

    #[test]
    fn an_avatar_for_another_player_is_dropped() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        session.player.set(Some(2));
        session.avatar_arrived(1, Some(png()));
        assert!(!state.get_has_avatar());
        assert!(session.avatar.borrow().is_none());
        session.avatar_arrived(2, Some(png()));
        assert!(state.get_has_avatar());
        *session.avatar.borrow_mut() = None;
        session.player.set(None);
        session.avatar_arrived(2, Some(png()));
        assert!(session.avatar.borrow().is_none());
    }

    #[test]
    fn scores_to_show_typed_above_the_limit_becomes_the_limit() {
        let _files = files();
        let (window, session, _root) = nobody(650.0);
        let state = window.global::<State>();
        state.set_scores_pending("999".into());
        session.commit_pending_scores();
        assert_eq!(state.get_scores_to_show(), 100);
        assert_eq!(session.settings.borrow().scores_to_show, 100);
    }

    #[test]
    fn start_scan_applies_the_pending_scores_to_show() {
        let _files = files();
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        state.set_scores_pending("3".into());
        let (job, _) = session.prepare_scan().unwrap();
        assert_eq!(job.share_count, 3);
        assert_eq!(session.settings.borrow().scores_to_show, 3);
        assert_eq!(state.get_scores_to_show(), 3);
        let saved = setup::load_settings(&setup::config_file().unwrap());
        assert_eq!(saved.scores_to_show, 3);
        assert_eq!(state.get_scores_pending(), "");
    }

    #[test]
    fn start_scan_resets_a_pending_value_that_is_not_valid() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        session.settings.borrow_mut().scores_to_show = 7;
        state.set_scores_pending("abc".into());
        let (job, _) = session.prepare_scan().unwrap();
        assert_eq!(job.share_count, 7);
        assert_eq!(state.get_scores_pending(), "");
    }

    fn begin(session: &Session) {
        session.prepare_scan().unwrap();
        session.begin_scan();
    }

    fn finish(session: &std::rc::Rc<Session>) {
        session.handle(Message::Refreshed(None));
    }

    #[test]
    fn a_scan_started_in_one_column_opens_milestones_when_it_ends() {
        let (window, session, _root) = session(650.0);
        assert!(!window.get_two_columns());
        begin(&session);
        assert_eq!(window.global::<State>().get_feature(), 1);
        finish(&session);
        assert_eq!(window.global::<State>().get_feature(), 2);
        assert!(!window.window().is_maximized());
    }

    #[test]
    fn two_columns_do_not_open_the_results_view() {
        let (window, session, _root) = session(1600.0);
        assert!(window.get_two_columns());
        begin(&session);
        finish(&session);
        assert!(!window.global::<State>().get_show_results());
    }

    fn shared(session: &Session, root: &Path) -> Vec<PathBuf> {
        let images: Vec<ShareImage> = ["lost_scores.png", "badge.png"]
            .into_iter()
            .map(|file| ShareImage {
                label: "x",
                kind: "lost",
                section: "",
                path: root.join(file),
            })
            .collect();
        let paths = images.iter().map(|image| image.path.clone()).collect();
        session.choices.borrow_mut().replace(images);
        paths
    }

    #[test]
    fn open_hands_the_image_path_to_the_opener_off_the_ui_thread() {
        let (_window, session, root) = session(650.0);
        let paths = shared(&session, root.path());
        let (sent, received) = std::sync::mpsc::channel();
        let ui = std::thread::current().id();
        *session.opener.borrow_mut() = std::sync::Arc::new(move |target| {
            sent.send((target.to_owned(), std::thread::current().id()))
                .unwrap();
            Ok(())
        });
        session.open_image(1);
        session.open_image(0);
        session.open_image(9);
        let timeout = std::time::Duration::from_secs(5);
        let mut seen = vec![received.recv_timeout(timeout).unwrap()];
        seen.push(received.recv_timeout(timeout).unwrap());
        seen.sort_by(|a, b| a.0.cmp(&b.0));
        assert!(seen.iter().all(|(_, thread)| *thread != ui));
        let mut expected = vec![paths[0].clone(), paths[1].clone()];
        expected.sort();
        let targets: Vec<_> = seen.into_iter().map(|(target, _)| target).collect();
        assert_eq!(targets, expected);
        assert!(
            received
                .recv_timeout(std::time::Duration::from_millis(200))
                .is_err()
        );
    }

    #[test]
    fn the_footer_opens_the_hall_and_the_profile_on_the_site() {
        let (window, session, _root) = keyless(650.0);
        let (sent, received) = std::sync::mpsc::channel();
        *session.opener.borrow_mut() = std::sync::Arc::new(move |target| {
            sent.send(target.to_owned()).unwrap();
            Ok(())
        });
        let state = window.global::<State>();
        session.bind_extras(&state);
        state.invoke_open_hall();
        state.invoke_open_profile();
        let timeout = std::time::Duration::from_secs(5);
        let mut opened: Vec<String> = (0..2)
            .map(|_| {
                received
                    .recv_timeout(timeout)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        opened.sort();
        assert_eq!(
            opened,
            [
                format!("https://osu.scans.moe/rankings?me={}", login().osu_id),
                format!("https://osu.scans.moe/u/{}", login().osu_id),
            ]
        );
    }

    #[test]
    fn a_slow_opener_does_not_hold_the_window() {
        let (_window, session, root) = session(650.0);
        shared(&session, root.path());
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Mutex::new(wait);
        *session.opener.borrow_mut() = std::sync::Arc::new(move |_| {
            let _ = wait
                .lock()
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(10));
            Ok(())
        });
        let started = std::time::Instant::now();
        session.open_image(0);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        release.send(()).unwrap();
    }

    #[test]
    fn a_sheet_that_opens_closes_the_popups_under_it() {
        let (window, session, _root) = session(1600.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        state.set_own_keys(true);
        let asks: [fn(&State); 3] = [
            |state| state.invoke_ask_logout(),
            |state| state.invoke_open_about(),
            |state| state.invoke_open_keys(),
        ];
        for (index, ask) in asks.into_iter().enumerate() {
            state.set_scans_open(true);
            ask(&state);
            assert!(!state.get_scans_open(), "ask {index}");
        }
        assert!(state.get_confirm_open());
        assert!(state.get_about_open() && state.get_keys_open());
    }

    #[test]
    fn pictures_go_to_the_server_as_webp_only_with_a_login() {
        let (window, session, root) = nobody(650.0);
        let state = window.global::<State>();
        let received = record_calls(&session);
        for path in shared(&session, root.path()) {
            image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]))
                .save(&path)
                .unwrap();
        }
        session.copy_pictures_link();
        assert_eq!(
            state.get_copied_text(),
            "Log in with osu! to share pictures"
        );
        *session.login.borrow_mut() = Some(login());
        session.shown_player.set(Some(login().osu_id));
        session.copy_pictures_link();
        assert_eq!(
            calls(&received, 2),
            ["tok picture lost true", "tok picture lost true"]
        );
    }

    #[test]
    fn copy_link_copies_the_page_of_uploaded_pictures_and_uploads_only_when_missing() {
        struct Board(std::sync::mpsc::Sender<String>);
        impl crate::clipboard::Pasteboard for Board {
            fn put_image(&mut self, _path: &Path) -> Result<(), String> {
                Ok(())
            }
            fn put_text(&mut self, text: &str) -> Result<(), String> {
                self.0.send(text.to_owned()).unwrap();
                Ok(())
            }
        }
        let (_window, session, root) = keyless(650.0);
        let received = record_calls(&session);
        let (pasted, board) = std::sync::mpsc::channel();
        *session.clipboard.borrow_mut() =
            crate::clipboard::Clipboard::spawn(move || Some(Board(pasted.clone())));
        let folder = shown_replay_scan(&session, root.path(), None);
        session.shown_player.set(Some(login().osu_id));
        for path in shared(&session, root.path()) {
            image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]))
                .save(&path)
                .unwrap();
        }
        session.copy_pictures_link();
        assert_eq!(
            calls(&received, 2),
            ["tok picture lost true", "tok picture lost true"]
        );
        let page = "https://lost.test/pictures/9";
        session.uploaded_all(&[(
            "Lost Scores",
            Ok(osu_api::Picture {
                url: "https://lost.test/p/1.webp".into(),
                page: page.into(),
            }),
        )]);
        assert!(session.uploading.borrow().is_none());
        assert_eq!(
            session.pictures_page.borrow().as_ref().unwrap().0,
            folder,
            "the page belongs to the scan whose pictures went up"
        );
        let timeout = std::time::Duration::from_secs(5);
        assert_eq!(board.recv_timeout(timeout).unwrap(), page);
        session.copy_pictures_link();
        assert_eq!(board.recv_timeout(timeout).unwrap(), page);
        assert_eq!(calls(&received, 0), Vec::<String>::new());
    }

    #[test]
    fn pictures_of_another_players_scan_are_not_shared() {
        let (window, session, root) = nobody(650.0);
        let state = window.global::<State>();
        let received = record_calls(&session);
        for path in shared(&session, root.path()) {
            image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]))
                .save(&path)
                .unwrap();
        }
        *session.login.borrow_mut() = Some(login());
        session.shown_player.set(Some(5));
        session.copy_pictures_link();
        assert_eq!(
            state.get_copied_text(),
            "Only pictures of your own scans can be shared"
        );
        assert!(calls(&received, 0).is_empty());
    }

    #[test]
    fn a_failed_upload_marks_the_button_with_the_reason_until_it_resets() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        state.set_pictures_busy(true);
        *session.uploading.borrow_mut() = Some(upload_of("/scans/1"));
        session.uploaded_all(&[("Badge", Err("cannot reach the osu!Scans server".to_owned()))]);
        assert_eq!(state.get_pictures_label(), "Sharing failed");
        assert_eq!(state.get_pictures_tone(), -1);
        assert!(!state.get_pictures_busy());
        assert_eq!(
            state.get_pictures_error(),
            "Badge: cannot reach the osu!Scans server"
        );
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(5));
        assert_eq!(state.get_pictures_label(), "Sharing failed");
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_secs(2));
        assert_eq!(state.get_pictures_label(), "");
        assert_eq!(state.get_pictures_tone(), 0);
        assert_eq!(state.get_pictures_error(), "");
    }

    #[test]
    fn a_failed_open_is_logged_and_toasted() {
        let (window, session, _root) = session(650.0);
        session.open_failed("the image", "no viewer installed", None);
        let state = window.global::<State>();
        assert!(state.get_copied());
        assert_eq!(
            state.get_copied_text(),
            "Could not open the image: see the log"
        );
        let last = session.log.row_data(session.log.row_count() - 1).unwrap();
        assert!(
            last.text
                .contains("Could not open the image: no viewer installed")
        );
    }

    #[test]
    fn a_finished_scan_reports_ready_images_only_when_the_folder_has_them() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        let folder = root.path().join("scan");
        std::fs::create_dir_all(&folder).unwrap();
        *session.folder.borrow_mut() = Some(folder.clone());
        begin(&session);
        finish(&session);
        assert!(!state.get_status().contains("images ready"));
        std::fs::write(folder.join("lost_scores.png"), png()).unwrap();
        begin(&session);
        finish(&session);
        assert!(
            state
                .get_status()
                .ends_with("on ranked maps \u{b7} pictures ready"),
            "{}",
            state.get_status()
        );
    }

    fn let_the_panel_open() {
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(300));
        slint::platform::update_timers_and_animations();
    }

    fn nudge_the_width(window: &MainWindow, width: f32) {
        window
            .window()
            .set_size(LogicalSize::new(width + 10.0, 800.0));
        let_the_panel_open();
        window.window().set_size(LogicalSize::new(width, 800.0));
        let_the_panel_open();
    }

    fn picture(path: &Path, width: u32, height: u32) {
        image::RgbaImage::from_fn(width, height, |x, y| {
            image::Rgba([(x % 251) as u8, (y % 241) as u8, 60, 255])
        })
        .save(path)
        .unwrap();
    }

    fn scan_folder(root: &Path, with_images: bool) -> PathBuf {
        let folder = root.join("scan");
        std::fs::create_dir_all(&folder).unwrap();
        if with_images {
            picture(&folder.join("lost_scores.png"), 1960, 1200);
            picture(&folder.join("potential_top.png"), 1960, 900);
            picture(&folder.join("summary_badge.png"), 1040, 280);
        }
        folder
    }

    fn open_scan(session: &Session, folder: &Path) {
        *session.folder.borrow_mut() = Some(folder.to_path_buf());
        session.refresh_shared();
    }

    fn make_previews(session: &Session) {
        let wanted = session.preview_wanted.borrow().clone();
        let epoch = session.preview_epoch.get();
        session.previews_arrived(epoch, crate::previews::render_all(&wanted));
    }

    #[test]
    fn drawing_pictures_needs_an_open_scan() {
        let (window, session, _fixture) = session(1100.0);
        let before = session.log.row_count();
        window.global::<State>().invoke_draw_images();
        assert!(!window.global::<State>().get_drawing_images());
        assert_eq!(session.log.row_count(), before);
    }

    #[test]
    fn drawing_pictures_after_the_program_moved_says_what_to_do() {
        let (window, session, _fixture) = session(1100.0);
        let root = tempfile::tempdir().unwrap();
        let folder = history::save(root.path(), &saved_scan()).unwrap();
        open_scan(&session, &folder);
        *session.renderer.borrow_mut() = Some(root.path().join("moved-away"));
        window.global::<State>().invoke_draw_images();
        assert!(!window.global::<State>().get_drawing_images());
        let last = session.log.row_data(session.log.row_count() - 1).unwrap();
        assert_eq!(
            last.text.to_string(),
            format!("Could not create the images: {}", crate::worker::MOVED)
        );
    }

    fn pictures_shown_with_a_missing_renderer(
        images_shown: bool,
    ) -> (MainWindow, std::rc::Rc<Session>, Fixture, tempfile::TempDir) {
        let (window, session, fixture) = session(1100.0);
        let root = tempfile::tempdir().unwrap();
        let folder = history::save(root.path(), &saved_scan()).unwrap();
        open_scan(&session, &folder);
        *session.renderer.borrow_mut() = Some(root.path().join("moved-away"));
        let state = window.global::<State>();
        state.set_has_images(true);
        state.set_feature(if images_shown { 4 } else { 1 });
        (window, session, fixture, root)
    }

    #[test]
    fn new_plays_in_the_pictures_view_draw_the_pictures_again() {
        let _files = files();
        let (window, session, _fixture, _root) = pictures_shown_with_a_missing_renderer(true);
        window.global::<State>().set_scores_pending("20".into());
        session.commit_pending_scores();
        let last = session.log.row_data(session.log.row_count() - 1).unwrap();
        assert_eq!(
            last.text.to_string(),
            format!("Could not create the images: {}", crate::worker::MOVED)
        );
        assert_eq!(session.settings.borrow().scores_to_show, 20);
    }

    fn commit_draws_nothing(images_shown: bool, typed: &str) {
        let (window, session, _fixture, _root) =
            pictures_shown_with_a_missing_renderer(images_shown);
        let before = session.log.row_count();
        window.global::<State>().set_scores_pending(typed.into());
        session.commit_pending_scores();
        assert_eq!(session.log.row_count(), before);
    }

    #[test]
    fn the_same_plays_in_the_pictures_view_draw_nothing() {
        let _files = files();
        commit_draws_nothing(true, "10");
    }

    #[test]
    fn new_plays_in_the_table_view_draw_nothing() {
        let _files = files();
        commit_draws_nothing(false, "20");
    }

    fn saved_scan() -> osu_scans_app::history::SavedScan {
        osu_scans_app::history::SavedScan {
            version: osu_scans_app::history::VERSION,
            made_at: 1_794_649_471,
            player_id: 1,
            player_name: "Player".into(),
            include_all: false,
            check_missing: false,
            lost: Vec::new(),
            lost_total: 0,
            lost_ranked: 0,
            before_cutoff: None,
            timeline: None,
            restored_timeline: None,
            coverage: None,
            profile: None,
            potential: None,
            missing: None,
        }
    }

    #[test]
    fn the_window_opens_on_the_milestones_of_the_newest_scan() {
        let (window, session, _root) = session(1600.0);
        let mut scan = saved_scan();
        scan.timeline = Some(small_timeline());
        session.open_newest(0, None, &scan);
        assert_eq!(window.global::<State>().get_feature(), 2);
    }

    #[test]
    fn the_first_start_without_scans_opens_on_the_milestones() {
        let (window, session, _root) = session(1600.0);
        session.start_on_milestones();
        assert_eq!(window.global::<State>().get_feature(), 2);
    }

    #[test]
    fn a_window_that_widens_after_the_first_start_opens_on_the_milestones() {
        let (window, session, _root) = session(650.0);
        session.start_on_milestones();
        assert_eq!(window.global::<State>().get_feature(), 1);
        window.window().set_size(LogicalSize::new(1_600.0, 800.0));
        slint::platform::update_timers_and_animations();
        assert!(window.get_two_columns());
        assert_eq!(window.global::<State>().get_feature(), 2);
        window.window().set_size(LogicalSize::new(650.0, 800.0));
        slint::platform::update_timers_and_animations();
        window.global::<State>().set_feature(1);
        window.window().set_size(LogicalSize::new(1_600.0, 800.0));
        slint::platform::update_timers_and_animations();
        assert_eq!(window.global::<State>().get_feature(), 1);
    }

    #[test]
    fn a_newest_scan_without_milestones_opens_on_the_lost_scores() {
        let (window, session, _root) = session(1600.0);
        session.open_newest(0, None, &saved_scan());
        assert_eq!(window.global::<State>().get_feature(), 1);
    }

    #[test]
    fn the_window_in_one_column_starts_on_its_tiles() {
        let (window, session, _root) = session(650.0);
        let mut scan = saved_scan();
        scan.timeline = Some(small_timeline());
        session.open_newest(0, None, &scan);
        assert_eq!(window.global::<State>().get_feature(), 1);
    }

    #[test]
    fn a_scan_started_in_one_column_opens_milestones() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        open_scan(&session, &scan_folder(root.path(), true));
        begin(&session);
        finish(&session);
        assert_eq!(state.get_feature(), 2);
        assert!(!state.get_show_results());
    }

    #[test]
    fn a_scan_in_two_columns_switches_the_right_panel_to_milestones() {
        let (window, session, root) = session(1600.0);
        let state = window.global::<State>();
        state.set_feature(4);
        open_scan(&session, &scan_folder(root.path(), true));
        begin(&session);
        finish(&session);
        assert!(!state.get_show_results());
        assert_eq!(state.get_feature(), 2);
    }

    #[test]
    fn the_pictures_open_from_the_hub_and_back_returns_to_it_in_one_column() {
        let (window, _session, _root) = with_layout(650.0);
        let state = window.global::<State>();
        state.invoke_see_pictures();
        assert_eq!(state.get_feature(), 4);
        state.invoke_back();
        assert_eq!(state.get_feature(), 1);
        assert!(!state.get_show_results());
    }

    fn with_layout(width: f32) -> (MainWindow, std::rc::Rc<Session>, Fixture) {
        let (window, session, root) = session(width);
        crate::layout::bind(&window);
        (window, session, root)
    }

    fn potential_scan() -> osu_scans_app::history::SavedScan {
        let mut scan = saved_scan();
        scan.potential = Some(PotentialResult {
            current_pp: 1000.0,
            potential_pp: 1000.0,
            current_accuracy: 98.0,
            potential_accuracy: 98.0,
            global_rank: None,
            lost_in_top: 0,
            extras_counted: false,
            rows: Vec::new(),
            online: Vec::new(),
            extras: Vec::new(),
        });
        scan
    }

    fn extras_scan() -> osu_scans_app::history::SavedScan {
        use osu_scans_app::rows::{Hits, PotentialRow};
        use osu_scans_core::grade::Grade;
        use osu_scans_core::maps::MapStatus;
        use osu_scans_core::unranked_pp::Extra;

        let row = |extra: Extra, beatmap_id: u32, pp: f64| PotentialRow {
            kept: None,
            place: 1,
            pp,
            weight: 0.0,
            weighted: 0.0,
            lost: false,
            beatmap_id,
            beatmapset_id: None,
            artist: "A".into(),
            title: format!("Map {beatmap_id}"),
            version: "x".into(),
            creator: "m".into(),
            mods: String::new(),
            accuracy: 97.0,
            unix_time: 1_700_000_000,
            played: "2023-11-14 22:13".into(),
            hits: Hits {
                n300: 100,
                n100: 1,
                n50: 0,
                misses: 0,
            },
            score: 1_000_000,
            grade: Grade::A,
            status: if extra == Extra::Loved {
                MapStatus::Loved
            } else {
                MapStatus::Graveyard
            },
            kept_pp: None,
            extra: Some(extra),
            lazer: false,
        };
        let mut scan = saved_scan();
        scan.potential = Some(PotentialResult {
            current_pp: 1000.0,
            potential_pp: 1000.0,
            current_accuracy: 98.0,
            potential_accuracy: 98.0,
            global_rank: None,
            lost_in_top: 0,
            extras_counted: false,
            rows: Vec::new(),
            online: Vec::new(),
            extras: vec![
                row(Extra::Practice, 8, 400.0),
                row(Extra::Loved, 5, 300.0),
                row(Extra::Unranked, 6, 250.0),
            ],
        });
        scan
    }

    fn small_timeline() -> osu_scans_app::timeline::SavedTimeline {
        use osu_scans_app::timeline::{SavedFirst, SavedSystem, SavedTimeline};
        use osu_scans_core::timeline::TimelinePoint;

        SavedTimeline {
            made_at: 1_794_649_471,
            first_play: Some(1_500_000_000),
            systems: vec![SavedSystem {
                start: 1_400_000_000,
                name: "Live".into(),
                approximate: false,
            }],
            points: vec![
                TimelinePoint {
                    time: 1_500_000_000,
                    kept: 100.0,
                    all: 100.0,
                    today: 0.0,
                },
                TimelinePoint {
                    time: 1_794_649_471,
                    kept: 1_200.0,
                    all: 1_200.0,
                    today: 0.0,
                },
            ],
            reworks: Vec::new(),
            firsts_then: vec![SavedFirst {
                milestone: 100,
                time: 1_500_000_000,
                then: 100.0,
                now: 90.0,
                deleted: false,
                overweighted: false,
                title: "Song".into(),
                version: "Insane".into(),
                beatmap_id: 5,
                beatmapset_id: 4242,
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
            formulas: vec![1_200.0],
            playcounts: Vec::new(),
            partial: false,
            first_lazer: None,
            lazer_since: None,
        }
    }

    #[test]
    fn the_milestones_chart_is_the_picture_chart_drawn_at_the_window_width() {
        use osu_scans_core::timeline::TotalMark;

        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        let mut scan = saved_scan();
        let mut timeline = small_timeline();
        timeline.totals_then = vec![TotalMark {
            milestone: 1_000,
            time: 1_700_000_000,
        }];
        scan.timeline = Some(timeline);
        session.show_scan(0, None, &scan);
        state.invoke_chart_resized(1_200.0);
        let (_, height) = crate::milestones_panel::chart_size(1_200.0);
        assert_eq!(state.get_chart_plot_height(), height as f32);
        assert!(!state.get_chart_path().is_empty());
        let firsts: Vec<(f32, f32, SharedString)> = state
            .get_chart_firsts()
            .iter()
            .map(|mark| (mark.x, mark.y, mark.label))
            .collect();
        assert_eq!(firsts.len(), 1);
        assert_eq!(firsts[0].2, "100");
        assert!(firsts[0].0 > 40.0 && firsts[0].0 < 1_200.0);
        let medal = state.get_chart_medals().row_data(0).unwrap();
        assert_eq!((medal.x, medal.y), (firsts[0].0, firsts[0].1));
        assert!(medal.beatmap_id > 0);
        state.invoke_chart_hover(1_150.0);
        let chart = session.history_chart.borrow().clone().unwrap();
        let (x, y) = chart.on_line(chart.end);
        assert!((f64::from(state.get_chart_hover_x()) - x).abs() < 0.01);
        assert!((f64::from(state.get_chart_hover_y()) - y).abs() < 0.01);
        state.invoke_history_view_picked(1);
        assert!(state.get_chart_path().is_empty());
        assert_eq!(state.get_chart_firsts().row_count(), 0);
        assert_eq!(state.get_chart_medals().row_count(), 0);
        assert_eq!(state.get_chart_hover_x(), -1.0);
        state.invoke_history_view_picked(2);
        assert!(state.get_chart_path().is_empty());
    }

    #[test]
    fn the_milestones_tab_shows_play_lanes_account_rows_and_star_lanes() {
        use osu_scans_app::timeline::SavedFirst;
        use osu_scans_core::timeline::TotalMark;

        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        let mut scan = saved_scan();
        let mut timeline = small_timeline();
        let base = timeline.firsts_then[0].clone();
        let star = |milestone: u32, value: f64| SavedFirst {
            milestone,
            time: 1_600_000_000,
            then: value,
            now: value,
            ..base.clone()
        };
        timeline.totals_then = vec![TotalMark {
            milestone: 1_000,
            time: 1_700_000_000,
        }];
        timeline.totals_now = vec![TotalMark {
            milestone: 1_000,
            time: 1_690_000_000,
        }];
        timeline.stars.then.pass = vec![star(1, 1.5), star(2, 2.3)];
        timeline.stars.now.pass = timeline.stars.then.pass.clone();
        timeline.stars.then.full_combo = vec![star(1, 1.2)];
        timeline.stars.now.full_combo = timeline.stars.then.full_combo.clone();
        scan.timeline = Some(timeline);
        session.show_scan(0, None, &scan);
        let lanes = state.get_history_lanes();
        assert_eq!(lanes.row_count(), 1);
        assert_eq!(lanes.row_data(0).unwrap().plays.row_count(), 2);
        let account = state.get_history_account();
        assert_eq!(account.row_count(), 1);
        assert_eq!(account.row_data(0).unwrap().gap, "115 days earlier");
        let kinds: Vec<SharedString> = state.get_history_star_kinds().iter().collect();
        assert_eq!(kinds, ["Pass", "Full combo"]);
        assert_eq!(state.get_history_star_lanes().row_count(), 2);
        state.invoke_history_star_kind_picked(1);
        assert_eq!(state.get_history_star_kind(), 1);
        let picked = state.get_history_star_lanes();
        assert_eq!(picked.row_count(), 1);
        assert_eq!(picked.row_data(0).unwrap().pp, "1\u{2605}");
    }

    #[test]
    fn a_best_star_opens_the_score_behind_it() {
        use osu_scans_app::timeline::{FirstDetails, SavedFirst};

        let (window, session, _root) = session(1440.0);
        let state = window.global::<State>();
        let mut scan = saved_scan();
        let mut timeline = small_timeline();
        let base = SavedFirst {
            details: Some(Box::new(FirstDetails {
                artist: "Artist".into(),
                creator: "Mapper".into(),
                accuracy: 99.0,
                hits: osu_scans_app::rows::Hits {
                    n300: 100,
                    n100: 0,
                    n50: 0,
                    misses: 0,
                },
                max_combo: 100,
                score: 1_000_000,
                grade: osu_scans_core::grade::Grade::S,
                score_page: None,
                loved: false,
                unranked: false,
                without: None,
            })),
            ..timeline.firsts_then[0].clone()
        };
        let star = |milestone: u32, value: f64, title: &str| SavedFirst {
            milestone,
            time: 1_600_000_000 + i64::from(milestone),
            then: value,
            now: value,
            title: title.into(),
            ..base.clone()
        };
        timeline.stars.then.pass = vec![star(5, 5.5, "Five"), star(7, 7.24, "Seven")];
        timeline.stars.now.pass = timeline.stars.then.pass.clone();
        timeline.stars.then.perfect = vec![star(6, 6.1, "Perfect")];
        timeline.stars.now.perfect = timeline.stars.then.perfect.clone();
        scan.timeline = Some(timeline);
        session.show_scan(0, None, &scan);
        let best: Vec<(String, String, i32)> = state
            .get_history_star_best()
            .iter()
            .map(|item| (item.label.to_string(), item.value.to_string(), item.sheet))
            .collect();
        assert_eq!(
            best.iter()
                .map(|(label, value, _)| (label.as_str(), value.as_str()))
                .collect::<Vec<_>>(),
            [
                ("best pass", "7.24\u{2605}"),
                ("best perfect", "6.10\u{2605}")
            ]
        );
        assert!(best.iter().all(|(_, _, sheet)| *sheet > 0), "{best:?}");
        for (picked, title) in [(1, "Seven"), (0, "Perfect")] {
            state.invoke_history_star_kind_picked(picked);
            let sheets: Vec<i32> = state
                .get_history_star_best()
                .iter()
                .map(|item| item.sheet)
                .collect();
            state.invoke_open_milestone(sheets[if title == "Seven" { 0 } else { 1 }]);
            assert!(state.get_score_open());
            assert_eq!(state.get_score().title, title);
            state.set_score_open(false);
        }
    }

    #[test]
    fn milestone_cards_fill_the_row_show_their_notes_and_the_legend_shows_covers() {
        let (window, session, _root) = session(1400.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        let mut timeline = small_timeline();
        timeline.firsts_then[0].overweighted = true;
        let mut second = timeline.firsts_then[0].clone();
        second.overweighted = false;
        second.beatmap_id = 6;
        second.title = "Other".into();
        timeline.firsts_now = vec![second];
        let mut scan = saved_scan();
        scan.timeline = Some(timeline);
        session.show_scan(0, None, &scan);
        state.set_feature(2);
        state.set_history_ready(true);
        let find = |name: &str| {
            i_slint_backend_testing::ElementHandle::find_by_element_type_name(&window, name)
                .collect::<Vec<_>>()
        };
        let lanes = find("WindowLanes");
        assert_eq!(lanes.len(), 1);
        let room = lanes[0].size().width - 84.0;
        let per_row = ((room + 10.0) / 310.0).floor().max(1.0);
        let wide = (room - (per_row - 1.0) * 10.0) / per_row;
        let cards = find("MilestoneCard");
        assert_eq!(cards.len(), 2);
        for card in &cards {
            assert!(
                (card.size().width - wide).abs() < 0.5,
                "{} {wide}",
                card.size().width
            );
        }
        let notes = i_slint_backend_testing::ElementHandle::find_by_accessible_label(
            &window,
            "Overweighted map",
        )
        .count();
        assert_eq!(notes, 1);
        assert_eq!(find("LegendSwatch").len(), 3);
    }

    #[test]
    fn the_window_opens_wide_and_comes_back_at_the_size_it_was_left() {
        let _files = files();
        let (window, session, _root) = session(1100.0);
        let fresh = MainWindow::new().unwrap();
        fresh.show().unwrap();
        let size = fresh
            .window()
            .size()
            .to_logical(fresh.window().scale_factor());
        assert_eq!((size.width, size.height), (1_440.0, 820.0));
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
        assert!(fresh.get_two_columns());
        window.window().set_size(LogicalSize::new(1_480.0, 900.0));
        session.remember_size();
        assert_eq!(session.settings.borrow().window_size, Some((1_480, 900)));
        window.window().set_size(LogicalSize::new(700.0, 700.0));
        session.restore_size();
        let size = window
            .window()
            .size()
            .to_logical(window.window().scale_factor());
        assert_eq!((size.width, size.height), (1_480.0, 900.0));
    }

    #[test]
    fn the_strict_star_choice_is_kept_and_redraws_the_stars() {
        let _files = files();
        let (window, session, _root) = session(1400.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        let star = |milestone: u32, then: f64| osu_scans_app::timeline::SavedFirst {
            milestone,
            then,
            now: then,
            ..small_timeline().firsts_then[0].clone()
        };
        let mut timeline = small_timeline();
        timeline.stars.then.pass = vec![star(5, 5.2), star(6, 6.1)];
        timeline.stars.now.pass = timeline.stars.then.pass.clone();
        timeline.stars.then_strict.pass = vec![star(5, 5.2)];
        timeline.stars.now_strict.pass = vec![star(5, 5.2)];
        let mut scan = saved_scan();
        scan.timeline = Some(timeline);
        session.show_scan(0, None, &scan);
        assert!(state.get_has_strict_stars());
        assert_eq!(state.get_history_star_lanes().row_count(), 2);
        state.invoke_stars_strict_picked(true);
        assert!(state.get_stars_strict());
        assert_eq!(state.get_history_star_lanes().row_count(), 1);
        assert!(setup::load_settings(&setup::config_file().unwrap()).strict_stars);
        state.invoke_stars_strict_picked(false);
        assert_eq!(state.get_history_star_lanes().row_count(), 2);
    }

    #[test]
    fn the_loved_star_choice_is_kept_and_redraws_the_stars() {
        let _files = files();
        let (_window, session, _root) = session(1400.0);
        let state = session.window.global::<State>();
        session.bind_extras(&state);
        let star = |milestone: u32, then: f64| osu_scans_app::timeline::SavedFirst {
            milestone,
            then,
            now: then,
            ..small_timeline().firsts_then[0].clone()
        };
        let mut timeline = small_timeline();
        timeline.stars.then.pass = vec![star(5, 5.2)];
        timeline.stars.now.pass = timeline.stars.then.pass.clone();
        let mut scan = saved_scan();
        scan.timeline = Some(timeline.clone());
        session.show_scan(0, None, &scan);
        assert!(!state.get_has_loved_stars());
        timeline.stars.then_loved.pass = vec![star(5, 5.2), star(6, 6.1)];
        timeline.stars.now_loved.pass = timeline.stars.then_loved.pass.clone();
        scan.timeline = Some(timeline);
        session.show_scan(0, None, &scan);
        assert!(state.get_has_loved_stars());
        assert!(!state.get_stars_loved());
        assert_eq!(state.get_history_star_lanes().row_count(), 1);
        state.invoke_stars_loved_picked(true);
        assert!(state.get_stars_loved());
        assert_eq!(state.get_history_star_lanes().row_count(), 2);
        assert!(setup::load_settings(&setup::config_file().unwrap()).loved_stars);
        state.invoke_stars_loved_picked(false);
        assert_eq!(state.get_history_star_lanes().row_count(), 1);
    }

    #[test]
    fn the_first_without_overweighted_is_marked_on_its_card_and_told_in_its_sheet() {
        let _files = files();
        let (_window, session, _root) = session(1400.0);
        let state = session.window.global::<State>();
        session.bind_extras(&state);
        let mut timeline = small_timeline();
        let mut first = crate::milestones_panel::tests::detailed(&timeline.firsts_then[0]);
        let mut fair = first.clone();
        fair.title = "Fair".into();
        fair.time += 86_400;
        first.overweighted = true;
        first.details.as_mut().unwrap().without = Some(fair);
        timeline.firsts_then = vec![first];
        timeline.firsts_now = Vec::new();
        timeline.regains = Vec::new();
        let mut scan = saved_scan();
        scan.timeline = Some(timeline);
        session.show_scan(0, None, &scan);
        let plays = state.get_history_lanes().row_data(0).unwrap().plays;
        let marks = |index: usize| {
            let play = plays.row_data(index).unwrap();
            (play.title.to_string(), play.overweighted, play.fair)
        };
        assert_eq!(marks(0), ("Song".to_owned(), true, false));
        assert_eq!(marks(1), ("Fair".to_owned(), false, true));
        state.invoke_open_milestone(plays.row_data(0).unwrap().sheet);
        assert_eq!(state.get_score().kept, "Overweighted map");
        state.invoke_open_milestone(plays.row_data(1).unwrap().sheet);
        assert_eq!(state.get_score().kept, "First without overweighted");
    }

    #[test]
    fn a_new_start_shows_the_ticks_of_the_last_one() {
        let _files = files();
        let (window, session, _root) = session(1400.0);
        let ticks = |strict: bool, loved: bool, unranked: bool| {
            let path = setup::config_file().unwrap();
            let settings = setup::Settings {
                strict_stars: strict,
                loved_stars: loved,
                unranked_stars: unranked,
                ..setup::load_settings(&path)
            };
            setup::save_settings(&path, &settings).unwrap();
            session.setup(&window);
            let state = window.global::<State>();
            (
                state.get_stars_strict(),
                state.get_stars_loved(),
                state.get_stars_unranked(),
            )
        };
        assert_eq!(ticks(true, false, false), (true, false, false));
        assert_eq!(ticks(false, true, false), (false, true, false));
        assert_eq!(ticks(false, false, true), (false, false, true));
    }

    #[test]
    fn the_unranked_star_choice_is_kept_and_redraws_the_stars() {
        let _files = files();
        let (_window, session, _root) = session(1400.0);
        let state = session.window.global::<State>();
        session.bind_extras(&state);
        let star = |milestone: u32, then: f64| osu_scans_app::timeline::SavedFirst {
            milestone,
            then,
            now: then,
            ..small_timeline().firsts_then[0].clone()
        };
        let mut timeline = small_timeline();
        timeline.stars.then.pass = vec![star(5, 5.2)];
        timeline.stars.now.pass = timeline.stars.then.pass.clone();
        let mut scan = saved_scan();
        scan.timeline = Some(timeline.clone());
        session.show_scan(0, None, &scan);
        assert!(!state.get_has_unranked_stars());
        timeline.stars.then_unranked.pass = vec![star(6, 6.1)];
        timeline.stars.now_unranked.pass = timeline.stars.then_unranked.pass.clone();
        scan.timeline = Some(timeline);
        session.show_scan(0, None, &scan);
        assert!(state.get_has_unranked_stars());
        assert!(!state.get_stars_unranked());
        assert_eq!(state.get_history_star_lanes().row_count(), 1);
        state.invoke_stars_unranked_picked(true);
        assert!(state.get_stars_unranked());
        assert_eq!(state.get_history_star_lanes().row_count(), 2);
        assert!(setup::load_settings(&setup::config_file().unwrap()).unranked_stars);
        state.invoke_stars_unranked_picked(false);
        assert_eq!(state.get_history_star_lanes().row_count(), 1);
        assert!(!setup::load_settings(&setup::config_file().unwrap()).unranked_stars);
        scan.timeline = None;
        session.show_scan(0, None, &scan);
        assert!(!state.get_has_unranked_stars());
    }

    #[test]
    fn a_milestone_opens_the_sheet_of_its_score_and_copies_it() {
        let _files = files();
        let (_window, session, _root) = session(1400.0);
        let state = session.window.global::<State>();
        session.bind_extras(&state);
        let mut timeline = small_timeline();
        timeline.firsts_then[0] =
            crate::milestones_panel::tests::detailed(&timeline.firsts_then[0]);
        let mut star = timeline.firsts_then[0].clone();
        star.milestone = 8;
        star.then = 8.256;
        star.now = 8.6;
        star.title = "Star".into();
        timeline.stars.then.pass = vec![star];
        let mut scan = saved_scan();
        scan.timeline = Some(timeline.clone());
        session.show_scan(0, None, &scan);
        let play = |lanes: slint::ModelRc<crate::ShareMilestoneLane>| {
            lanes.row_data(0).unwrap().plays.row_data(0).unwrap()
        };
        let sheet = play(state.get_history_lanes()).sheet;
        assert!(sheet > 0);
        assert_eq!(state.get_chart_medals().row_data(0).unwrap().sheet, sheet);
        state.invoke_open_milestone(sheet);
        assert!(state.get_score_open());
        assert_eq!(state.get_score().title, "Song");
        assert_eq!(state.get_score().page, "osu/77");
        struct Board(std::sync::mpsc::Sender<String>);
        impl crate::clipboard::Pasteboard for Board {
            fn put_image(&mut self, _path: &std::path::Path) -> Result<(), String> {
                Ok(())
            }
            fn put_text(&mut self, text: &str) -> Result<(), String> {
                self.0.send(text.to_owned()).unwrap();
                Ok(())
            }
        }
        let (put, copies) = std::sync::mpsc::channel();
        *session.clipboard.borrow_mut() =
            crate::clipboard::Clipboard::spawn(move || Some(Board(put.clone())));
        state.invoke_copy_score();
        state.set_score_open(false);
        let star = play(state.get_history_star_lanes()).sheet;
        assert!(star > 0 && star != sheet);
        state.invoke_copy_milestone(star);
        let wait = std::time::Duration::from_secs(5);
        let copied = || copies.recv_timeout(wait).unwrap();
        assert!(copied().starts_with("Artist - Song [Insane] +NM | 98.65% | 100.00pp | "));
        assert!(copied().starts_with("Artist - Star [Insane] +NM | 98.65% | 8.25\u{2605} | "));
        assert!(!state.get_score_open());
        state.invoke_open_milestone(9_999);
        assert!(!state.get_score_open());
    }

    #[test]
    fn a_milestone_saved_before_the_sheets_still_opens_its_map() {
        let (_window, session, _root) = session(1400.0);
        let state = session.window.global::<State>();
        session.bind_extras(&state);
        let mut scan = saved_scan();
        scan.timeline = Some(small_timeline());
        session.show_scan(0, None, &scan);
        let lane = state.get_history_lanes().row_data(0).unwrap();
        let card = lane.plays.row_data(0).unwrap();
        assert_eq!((card.sheet, card.beatmap_id), (0, 5));
    }

    #[test]
    fn the_agreement_is_told_to_the_server_until_it_is_kept() {
        let _files = files();
        let (_window, session, _root) = keyless(1400.0);
        let (told, seen) = std::sync::mpsc::channel();
        *session.agreer.borrow_mut() = std::sync::Arc::new(move |login: Login| {
            told.send(login.token).unwrap();
            Err(ApiError::Status {
                status: 404,
                url: "https://lost.test/api/v1/terms".into(),
            })
        });
        let wait = std::time::Duration::from_millis(300);
        session.agree_terms();
        assert_eq!(seen.recv_timeout(wait).unwrap(), "tok");
        session.report_agreement();
        assert_eq!(seen.recv_timeout(wait).unwrap(), "tok");
        session.settings.borrow_mut().terms_reported = Some(setup::TERMS_VERSION.to_owned());
        session.report_agreement();
        assert!(seen.recv_timeout(wait).is_err());
        session.settings.borrow_mut().terms_reported = None;
        session.settings.borrow_mut().terms_agreed = None;
        session.report_agreement();
        assert!(seen.recv_timeout(wait).is_err(), "nothing was agreed to");
    }

    #[test]
    fn an_update_names_what_is_new_in_it() {
        assert_eq!(
            super::new_in("7.27.1"),
            Some("Unranked PP and osu!lazer support")
        );
        assert_eq!(super::new_in("7.27.2"), Some("Restore maps and scores"));
        assert_eq!(super::new_in("7.27.0"), None);
        assert_eq!(
            super::update_note("7.27.1"),
            "Updated to 7.27.1: Unranked PP and osu!lazer support, scan again to see them"
        );
        assert_eq!(
            super::update_note("7.27.0"),
            "Updated to 7.27.0: a new scan shows everything it brings"
        );
    }

    #[test]
    fn an_updated_program_says_so_once() {
        let _files = files();
        let (window, session, _root) = session(1400.0);
        let state = window.global::<State>();
        let current = env!("CARGO_PKG_VERSION");
        session.note_update(false);
        assert_eq!(state.get_status(), "", "a first start is no update");
        session.settings.borrow_mut().version_seen = None;
        session.note_update(true);
        assert!(
            state.get_status().contains(current),
            "{}",
            state.get_status()
        );
        session.say("");
        session.note_update(true);
        assert_eq!(state.get_status(), "");
        session.settings.borrow_mut().version_seen = Some("0.7.27".into());
        session.note_update(false);
        assert!(state.get_status().contains(current));
    }

    #[test]
    fn a_first_start_that_finds_osu_by_itself_is_no_update() {
        let _files = files();
        let (window, session, root) = session(1400.0);
        let state = window.global::<State>();
        let data = std::path::PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap());
        let known = data.join("osuconfig").join("osupath");
        let _ = std::fs::remove_file(setup::config_file().unwrap());
        std::fs::create_dir_all(known.parent().unwrap()).unwrap();
        std::fs::write(&known, osu_folder(&root.path().join("found"))).unwrap();
        session.open_settings();
        let found = session.settings.borrow().osu_dir.clone();
        let first = state.get_status();
        session.say("");
        session.settings.borrow_mut().version_seen = None;
        setup::save_settings(&setup::config_file().unwrap(), &session.settings.borrow()).unwrap();
        session.open_settings();
        let second = state.get_status();
        std::fs::remove_file(&known).unwrap();
        std::fs::remove_file(setup::config_file().unwrap()).unwrap();
        assert!(found.is_some(), "the folder was not found");
        assert_eq!(first, "", "a first start is no update");
        assert!(second.contains(env!("CARGO_PKG_VERSION")), "{second}");
    }

    #[test]
    fn pictures_of_an_older_version_are_drawn_anew_once() {
        let _files = files();
        let (_window, session, root) = session(1400.0);
        let folder = root.path().join("old scan");
        std::fs::create_dir_all(&folder).unwrap();
        *session.folder.borrow_mut() = Some(folder.clone());
        *session.renderer.borrow_mut() = Some(folder.join("no renderer"));
        session.window.global::<State>().set_has_images(true);
        let redrawn = || session.redrawn.borrow().contains(&folder);
        session.redraw_old_pictures();
        assert!(!redrawn(), "only the running program redraws");
        session.redraws.set(true);
        let version = folder.join("pictures.version");
        std::fs::write(&version, super::PICTURES_VERSION.to_string()).unwrap();
        session.redraw_old_pictures();
        assert!(!redrawn(), "these pictures are new enough");
        std::fs::remove_file(version).unwrap();
        session.redraw_old_pictures();
        assert!(redrawn());
    }

    #[test]
    fn the_card_never_shows_the_numbers_of_another_player() {
        use osu_scans_app::pipeline::PotentialResult;

        let _files = files();
        let (window, session, _root) = session(1400.0);
        let state = window.global::<State>();
        let scan_of = |player_id: u32, potential_pp: f64| {
            let mut scan = saved_scan();
            scan.player_id = player_id;
            scan.potential = Some(PotentialResult {
                current_pp: 1_000.0,
                potential_pp,
                current_accuracy: 98.0,
                potential_accuracy: 98.0,
                global_rank: Some(500),
                lost_in_top: 0,
                extras_counted: false,
                rows: Vec::new(),
                online: Vec::new(),
                extras: Vec::new(),
            });
            scan
        };
        session.show_scan(0, None, &scan_of(1, 1_010.0));
        assert_eq!(state.get_summary_lost(), "10.0");
        session.show_profile(&profile("Two", 2));
        assert_eq!(state.get_summary_lost(), "");
        session.show_scan(0, None, &scan_of(1, 1_010.0));
        assert_eq!(state.get_summary_lost(), "");
        session.show_scan(0, None, &scan_of(2, 1_022.5));
        assert_eq!(state.get_summary_lost(), "22.5");
    }

    #[test]
    fn the_player_card_sums_up_the_player_in_one_line_of_numbers() {
        use osu_scans_app::pipeline::PotentialResult;
        use osu_scans_core::timeline::ReworkChange;

        let (window, session, _root) = session(1400.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        let mut timeline = small_timeline();
        timeline.systems.push(osu_scans_app::timeline::SavedSystem {
            start: 1_600_000_000,
            name: "Rework".into(),
            approximate: false,
        });
        timeline.reworks = vec![ReworkChange {
            system: 1,
            time: 1_600_000_000,
            before: 900.0,
            after: 820.0,
            moved: Vec::new(),
        }];
        let mut scan = saved_scan();
        scan.timeline = Some(timeline);
        scan.potential = Some(PotentialResult {
            current_pp: 1_200.0,
            potential_pp: 1_258.4,
            current_accuracy: 98.0,
            potential_accuracy: 97.9,
            global_rank: Some(14_856),
            lost_in_top: 3,
            extras_counted: false,
            rows: Vec::new(),
            online: Vec::new(),
            extras: Vec::new(),
        });
        session.show_scan(0, None, &scan);
        state.set_feature(1);
        state.set_logged_in(true);
        assert_eq!(
            (
                state.get_summary_lost().to_string(),
                state.get_summary_reworks().to_string(),
                state.get_summary_reworks_tone(),
                state.get_summary_earned().to_string(),
            ),
            (
                "58.4".to_owned(),
                "\u{2212}80".to_owned(),
                3,
                "1,280".to_owned()
            )
        );
        let shown = |label: &str| {
            i_slint_backend_testing::ElementHandle::find_by_accessible_label(&window, label).count()
        };
        for label in [
            "pp lost", "reworks", "earned", "1,280", "Pictures", "My page",
        ] {
            assert_eq!(shown(label), 1, "{label}");
        }
        for label in [
            "Performance",
            "Accuracy",
            "Hall of Copium",
            "Clear cache",
            "#14,856",
            "1,200 pp",
        ] {
            assert_eq!(shown(label), 0, "{label}");
        }
        let place = |label: &str| {
            let found =
                i_slint_backend_testing::ElementHandle::find_by_accessible_label(&window, label)
                    .next()
                    .unwrap();
            (found.absolute_position(), found.size())
        };
        let card = i_slint_backend_testing::ElementHandle::find_by_element_type_name(
            &window,
            "AccountCard",
        )
        .next()
        .unwrap();
        let end = card.absolute_position().x + card.size().width;
        let order = ["earned", "reworks", "pp lost"].map(place);
        for two in order.windows(2) {
            assert!(two[0].0.x + two[0].1.width < two[1].0.x);
            assert!((two[0].0.y - two[1].0.y).abs() < 1.0);
        }
        assert!(order[2].0.x + order[2].1.width <= end);
        let pictures: Vec<_> =
            i_slint_backend_testing::ElementHandle::find_by_accessible_label(&window, "Pictures")
                .collect();
        pictures[0].invoke_accessible_default_action();
        assert_eq!(state.get_feature(), 4);
    }

    #[test]
    fn a_player_under_a_thousand_pp_still_sees_the_reworks_in_account() {
        use osu_scans_core::timeline::ReworkChange;

        let (window, session, _root) = session(1400.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        let mut timeline = small_timeline();
        timeline.points[1].kept = 900.0;
        timeline.systems.push(osu_scans_app::timeline::SavedSystem {
            start: 1_600_000_000,
            name: "Rework".into(),
            approximate: false,
        });
        timeline.reworks = vec![ReworkChange {
            system: 1,
            time: 1_600_000_000,
            before: 600.0,
            after: 640.0,
            moved: Vec::new(),
        }];
        let mut scan = saved_scan();
        scan.timeline = Some(timeline);
        session.show_scan(0, None, &scan);
        state.set_feature(2);
        state.invoke_history_view_picked(1);
        let shown = |text: &str| {
            i_slint_backend_testing::ElementHandle::find_by_accessible_label(&window, text).count()
        };
        assert_eq!(shown("Your total has not reached 1,000 pp yet"), 1);
        assert!(state.get_rework_bars().row_count() > 0);
        assert_eq!(
            i_slint_backend_testing::ElementHandle::find_by_element_type_name(
                &window,
                "ReworkBars"
            )
            .count(),
            1
        );
    }

    #[test]
    fn only_the_plays_view_of_milestones_has_the_chart() {
        let (window, session, _root) = session(1400.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        let mut scan = saved_scan();
        scan.timeline = Some(small_timeline());
        session.show_scan(0, None, &scan);
        state.set_feature(2);
        state.set_history_ready(true);
        let charts = || {
            i_slint_backend_testing::ElementHandle::find_by_element_type_name(
                &window,
                "HistoryChart",
            )
            .count()
        };
        let mut shown = Vec::new();
        for view in 0..3 {
            state.invoke_history_view_picked(view);
            shown.push(charts());
        }
        assert_eq!(shown, [1, 0, 0]);
    }

    #[test]
    fn an_older_scan_opens_with_every_play_and_the_overweighted_mark_on_its_card() {
        let (window, session, _root) = session(1400.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        let mut stored = serde_json::to_value(small_timeline()).unwrap();
        stored["firsts_then"][0]["overweighted"] = true.into();
        stored["fair"] = serde_json::json!({
            "points": stored["points"].clone(),
            "firsts_then": [],
            "firsts_now": [],
            "regains": [],
            "totals_then": [],
            "totals_now": [],
            "reworks": [],
            "formulas": [],
        });
        let mut scan = saved_scan();
        scan.timeline = Some(serde_json::from_value(stored).unwrap());
        session.show_scan(0, None, &scan);
        state.set_feature(2);
        state.set_history_ready(true);
        let switch = i_slint_backend_testing::ElementHandle::find_by_accessible_label(
            &window,
            "Leave out overweighted maps",
        )
        .next();
        assert!(switch.is_none());
        let lanes = state.get_history_lanes();
        assert_eq!(lanes.row_count(), 1);
        let card = lanes.row_data(0).unwrap().plays.row_data(0).unwrap();
        assert!(card.overweighted && card.note.is_empty());
    }

    #[test]
    fn a_milestone_opens_its_map_page_on_osu() {
        let (window, session, _root) = session(650.0);
        let (sent, received) = std::sync::mpsc::channel();
        *session.opener.borrow_mut() = std::sync::Arc::new(move |target| {
            sent.send(target.to_owned()).unwrap();
            Ok(())
        });
        let state = window.global::<State>();
        session.bind_extras(&state);
        state.invoke_open_map(5);
        let opened = received
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert_eq!(opened.to_string_lossy(), "https://osu.ppy.sh/b/5");
    }

    #[test]
    fn the_history_is_counted_after_the_lost_plays_are_shown() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        begin(&session);
        let folder = scan_folder(root.path(), false);
        session.handle(Message::Finished(Box::new(Finished {
            scan: saved_scan(),
            folder: folder.clone(),
        })));
        assert!(state.get_history_busy());
        assert!(!state.get_history_ready());
        let mut scan = saved_scan();
        scan.timeline = Some(small_timeline());
        session.handle(Message::History(Box::new(Finished { scan, folder })));
        assert!(!state.get_history_busy());
        assert!(state.get_history_ready());
    }

    fn covered(
        kind: osu_scans_app::timeline::CoverageKind,
        late: bool,
    ) -> osu_scans_app::history::SavedScan {
        let mut scan = saved_scan();
        scan.coverage = Some(osu_scans_app::timeline::Coverage {
            kind,
            first: Some(1_625_140_800),
            missing: 0.4,
            late,
        });
        let mut timeline = small_timeline();
        timeline.partial = kind == osu_scans_app::timeline::CoverageKind::Partial;
        timeline.playcounts = vec![osu_scans_app::timeline::MonthPlays {
            time: 1_448_928_000,
            count: 257,
        }];
        scan.timeline = Some(timeline);
        scan
    }

    #[test]
    fn a_year_of_the_profile_opens_its_top_plays_and_closes_again() {
        let (window, session, _root) = session(1440.0);
        let state = window.global::<State>();
        let mut scan = crate::profile_view::sample_profile_scan();
        scan.coverage = Some(osu_scans_app::timeline::Coverage::NONE);
        session.show_scan(0, None, &scan);
        state.set_feature(2);
        slint::platform::update_timers_and_animations();
        let shown = |label: &str| {
            i_slint_backend_testing::ElementHandle::find_by_accessible_label(&window, label).count()
        };
        assert_eq!(state.get_profile_year(), "");
        state.invoke_open_profile_year("2024".into());
        slint::platform::update_timers_and_animations();
        assert_eq!(state.get_profile_year(), "2024");
        let lanes = state.get_profile_year_lanes();
        assert_eq!(lanes.row_count(), 1);
        let lane = lanes.row_data(0).unwrap();
        assert_eq!(lane.pp, "2024");
        let pps: Vec<String> = lane
            .plays
            .iter()
            .map(|play| play.then.to_string())
            .collect();
        assert_eq!(pps, ["1,632 pp", "1,310 pp"]);
        assert_eq!(shown("Top plays of 2024"), 1);
        assert_eq!(shown("2024: 2 plays"), 1);
        assert_eq!(shown("2022: 0 plays"), 0, "an empty year opens nothing");
        assert_eq!(
            shown("Open T [V] on osu!"),
            2,
            "both plays of the year are cards"
        );
        state.invoke_open_profile_year("2021".into());
        assert_eq!(state.get_profile_year(), "2021");
        state.invoke_open_profile_year("2021".into());
        assert_eq!(state.get_profile_year(), "");
        assert_eq!(state.get_profile_year_lanes().row_count(), 0);
        state.invoke_open_profile_year("2024".into());
        session.show_scan(0, None, &scan);
        assert_eq!(state.get_profile_year(), "", "another scan starts closed");
        assert_eq!(state.get_profile_year_lanes().row_count(), 0);
    }

    #[test]
    fn a_scan_without_replays_of_the_player_says_so_in_milestones() {
        let (window, session, root) = session(1440.0);
        let state = window.global::<State>();
        let mut scan = saved_scan();
        scan.player_name = "Synthetic".into();
        scan.coverage = Some(osu_scans_app::timeline::Coverage::NONE);
        session.show_scan(0, None, &scan);
        state.set_feature(2);
        slint::platform::update_timers_and_animations();
        let shown = |label: &str| {
            i_slint_backend_testing::ElementHandle::find_by_accessible_label(&window, label).count()
        };
        assert_eq!(shown("No replays of Synthetic in this folder"), 1);
        assert_eq!(shown("Scan again"), 0);
        assert_eq!(shown("no replays"), 1);
        assert_eq!(shown("From the osu! profile"), 0);
        assert!(!state.get_profile_ready());
        let mut known = scan.clone();
        known.profile = Some(history::SavedProfile {
            playcounts: vec![
                osu_scans_app::timeline::MonthPlays {
                    time: 1_451_606_400,
                    count: 100,
                },
                osu_scans_app::timeline::MonthPlays {
                    time: 1_483_228_800,
                    count: 1_200,
                },
            ],
            rank_highest: Some(history::RankAt {
                rank: 1,
                time: 1_646_301_600,
            }),
            rank_before: None,
        });
        session.show_scan(0, None, &known);
        slint::platform::update_timers_and_animations();
        assert_eq!(shown("From the osu! profile"), 1);
        assert_eq!(shown("No replays of Synthetic in this folder"), 1);
        assert_eq!(shown("playing since"), 1);
        assert_eq!(shown("best rank, 3 Mar 2022"), 1);
        assert_eq!(shown("Plays a month"), 1);
        let mut counted = covered(osu_scans_app::timeline::CoverageKind::Full, false);
        counted.profile = known.profile.clone();
        session.show_scan(0, None, &counted);
        slint::platform::update_timers_and_animations();
        assert!(!state.get_profile_ready());
        assert_eq!(shown("From the osu! profile"), 0);
        let mut few = scan.clone();
        few.coverage = Some(osu_scans_app::timeline::Coverage {
            first: Some(1_741_161_777),
            ..osu_scans_app::timeline::Coverage::NONE
        });
        session.show_scan(0, None, &few);
        slint::platform::update_timers_and_animations();
        assert_eq!(shown("Too few replays of Synthetic in this folder"), 1);
        assert_eq!(shown("too few replays"), 1);
        session.show_scan(0, None, &scan);
        assert_eq!(state.get_summary_earned(), "");
        assert_eq!(state.get_summary_reworks(), "");
        begin(&session);
        session.handle(Message::Finished(Box::new(Finished {
            scan,
            folder: scan_folder(root.path(), false),
        })));
        assert!(!state.get_history_busy(), "there is nothing to count");
    }

    fn scan_of_every_status() -> history::SavedScan {
        let mut scan = saved_scan();
        let base = osu_scans_app::rows::LostRow {
            pp: 500.0,
            kept_pp: 400.0,
            counted_pp: None,
            score: 900_000,
            kept_score: 1_000_000,
            mods: "HD".into(),
            unix_time: 1_700_000_000,
            played: "2023-11-14".into(),
            status: osu_scans_core::maps::MapStatus::Ranked,
            beatmap_md5: "0b577cbe9bc774600d20cfa17c0aa94c".into(),
            beatmap_id: Some(5),
            beatmapset_id: None,
            artist: "Artist".into(),
            title: "Title".into(),
            version: "Insane".into(),
            file: "a.osr".into(),
            creator: "Mapper".into(),
            hits: osu_scans_app::rows::Hits {
                n300: 400,
                n100: 12,
                n50: 3,
                misses: 1,
            },
            accuracy: 98.5,
            grade: osu_scans_core::grade::Grade::A,
            max_combo: 500,
        };
        let play = |status, pp: f64| osu_scans_app::rows::LostRow {
            status,
            pp,
            unix_time: base.unix_time + pp as i64,
            ..base.clone()
        };
        use osu_scans_core::maps::MapStatus::{Approved, Graveyard, Loved, Ranked, Unknown};
        scan.lost = vec![
            play(Ranked, 500.0),
            play(Approved, 490.0),
            play(Loved, 480.0),
            play(Graveyard, 470.0),
            play(Unknown, 460.0),
        ];
        scan.lost_total = 5;
        scan.lost_ranked = 2;
        scan
    }

    #[test]
    fn lost_plays_are_picked_by_status_and_the_tile_does_not_change() {
        let (_window, session, _root) = session(1440.0);
        let state = session.window.global::<State>();
        session.bind_extras(&state);
        session.show_scan(0, None, &scan_of_every_status());
        assert_eq!(
            (
                state.get_lost_ranked(),
                state.get_lost_loved(),
                state.get_lost_unranked()
            ),
            (2, 1, 2)
        );
        let rows = || session.rows.row_count();
        assert_eq!(rows(), 5);
        let tile = state.get_tile_lost();
        assert_eq!(tile, "5");
        for (status, left) in [(0, 3), (1, 2), (2, 0)] {
            state.invoke_pick_status(status, false);
            assert_eq!(rows(), left, "{status}");
            assert_eq!(state.get_tile_lost(), tile);
            assert_eq!(
                state.get_tab_labels().row_data(0).unwrap(),
                "Lost plays \u{b7} 5"
            );
        }
        assert!(!state.get_pick_ranked() && !state.get_pick_loved() && !state.get_pick_unranked());
        assert_eq!(state.get_empty_title(), "Nothing is ticked");
        state.invoke_pick_status(1, true);
        assert!(state.get_pick_loved());
        assert_eq!((rows(), state.get_empty_title().as_str()), (1, ""));
        session.show_scan(0, None, &scan_of_every_status());
        assert!(state.get_pick_ranked() && state.get_pick_loved() && state.get_pick_unranked());
        assert_eq!(rows(), 5);
    }

    #[test]
    fn a_scan_without_lost_plays_says_why() {
        let (_window, session, _root) = session(1440.0);
        let state = session.window.global::<State>();
        let mut scan = saved_scan();
        scan.lost.clear();
        scan.lost_total = 0;
        scan.lost_ranked = 0;
        scan.before_cutoff = Some(812);
        session.show_scan(0, None, &scan);
        assert_eq!(state.get_empty_title(), "No lost plays");
        assert_eq!(
            state.get_empty_text(),
            "No lost plays among your 812 osu!stable replays from before 9 October 2024"
        );
        scan.before_cutoff = None;
        session.show_scan(0, None, &scan);
        assert_eq!(
            state.get_empty_text(),
            "This scan found no plays that a higher score replaced."
        );
        scan.potential = None;
        session.show_scan(0, None, &scan);
        session.show_tab(Tab::Top);
        assert_eq!(state.get_empty_title(), "No Potential Top");
        assert_eq!(state.get_tab_labels().row_data(0).unwrap(), "Lost plays");
        assert_eq!(state.get_tab_labels().row_data(1).unwrap(), "Potential Top");
        session.show_scan(0, None, &replay_scan());
        assert_eq!(
            state.get_tab_labels().row_data(1).unwrap(),
            "Potential Top \u{b7} 2"
        );
        session.show_scan(0, None, &scan_of_every_status());
        session.show_tab(Tab::Lost);
        assert_eq!(state.get_empty_title(), "");
    }

    #[test]
    fn the_scan_of_another_player_is_named_next_to_its_date() {
        let (_window, session, _root) = session(1440.0);
        let state = session.window.global::<State>();
        let mut scan = saved_scan();
        scan.player_name = "Synthetic".into();
        session.player.set(Some(scan.player_id));
        session.show_scan(0, None, &scan);
        assert_eq!(state.get_scan_player(), "");
        session.player.set(Some(scan.player_id + 1));
        session.show_scan(0, None, &scan);
        assert_eq!(state.get_scan_player(), "Synthetic");
        session.player.set(None);
        session.show_scan(0, None, &scan);
        assert_eq!(state.get_scan_player(), "Synthetic");
        let mut profile = Profile::from_player(&Player {
            id: scan.player_id,
            played_maps: None,
            names: vec!["Synthetic".into()],
            pp: Some(1.0),
            accuracy: Some(99.0),
            global_rank: None,
            playcounts: Vec::new(),
            rank_highest: None,
            rank_before: None,
        });
        session.show_profile(&profile);
        assert_eq!(state.get_scan_player(), "");
        profile.player_id += 1;
        session.show_profile(&profile);
        assert_eq!(state.get_scan_player(), "Synthetic");
    }

    #[test]
    fn a_scan_whose_replays_start_late_says_when_and_calls_nothing_first() {
        use osu_scans_app::timeline::CoverageKind;

        let (window, session, _root) = session(1440.0);
        let state = window.global::<State>();
        session.show_scan(0, None, &covered(CoverageKind::Partial, true));
        state.set_feature(2);
        slint::platform::update_timers_and_animations();
        let shown = |label: &str| {
            i_slint_backend_testing::ElementHandle::find_by_accessible_label(&window, label).count()
        };
        assert_eq!(shown("Replays here start in Jul 2021"), 1);
        assert!(shown("earliest known") > 0);
        assert_eq!(shown("first"), 0);
        let kpis: Vec<(String, String)> = state
            .get_history_kpis()
            .iter()
            .map(|kpi| (kpi.label.to_string(), kpi.value.to_string()))
            .collect();
        assert_eq!(kpis[0], ("playing since".into(), "2015".into()));
        assert_eq!(kpis[1], ("peak pp".into(), "\u{2248}1,200".into()));
        assert_eq!(kpis[2], ("pp earned".into(), "\u{2248}1,200".into()));
        assert_eq!(state.get_summary_earned(), "\u{2248}1,200");
        session.show_scan(0, None, &covered(CoverageKind::Partial, false));
        slint::platform::update_timers_and_animations();
        assert_eq!(shown("Replays of some months are missing"), 1);
    }

    #[test]
    fn a_scan_with_every_replay_says_nothing_about_them() {
        use osu_scans_app::timeline::CoverageKind;

        let (window, session, _root) = session(1440.0);
        let state = window.global::<State>();
        session.show_scan(0, None, &covered(CoverageKind::Full, false));
        state.set_feature(2);
        slint::platform::update_timers_and_animations();
        let shown = |label: &str| {
            i_slint_backend_testing::ElementHandle::find_by_accessible_label(&window, label).count()
        };
        assert!(shown("first") > 0);
        assert_eq!(shown("earliest known"), 0);
        assert_eq!(state.get_history_note(), "");
        assert_eq!(state.get_summary_earned(), "1,200");
    }

    #[test]
    fn the_history_of_a_scan_does_not_replace_the_scan_picked_meanwhile() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        begin(&session);
        let newer = scan_folder(root.path(), false);
        session.handle(Message::Finished(Box::new(Finished {
            scan: saved_scan(),
            folder: newer.clone(),
        })));
        let older = root.path().join("older");
        std::fs::create_dir_all(&older).unwrap();
        open_scan(&session, &older);
        let mut scan = saved_scan();
        scan.timeline = Some(small_timeline());
        session.handle(Message::History(Box::new(Finished {
            scan,
            folder: newer,
        })));
        assert!(!state.get_history_ready());
    }

    fn still_counting_after(last: Message) -> bool {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        begin(&session);
        session.handle(Message::Finished(Box::new(Finished {
            scan: saved_scan(),
            folder: scan_folder(root.path(), false),
        })));
        assert!(state.get_history_busy());
        session.handle(last);
        state.get_history_busy()
    }

    #[test]
    fn the_history_stops_counting_when_the_scan_ends_without_it() {
        assert!(!still_counting_after(Message::Refreshed(None)));
    }

    #[test]
    fn the_history_stops_counting_when_the_scan_fails() {
        assert!(!still_counting_after(Message::Failed("lost".into())));
    }

    fn card_centre(state: &State) -> [u8; 3] {
        let lane = state.get_history_lanes().row_data(0).unwrap();
        let card = lane.plays.row_data(0).unwrap();
        let pixels = card.cover.to_rgba8().unwrap();
        let centre =
            pixels.as_slice()[(pixels.width() * pixels.height() / 2 + pixels.width() / 2) as usize];
        [centre.r, centre.g, centre.b]
    }

    #[test]
    fn history_picks_up_milestone_covers_once_they_are_ready() {
        let _files = files();
        let (window, session, _root) = session(650.0);
        forget_covers();
        let state = window.global::<State>();
        let mut scan = saved_scan();
        scan.timeline = Some(small_timeline());
        session.show_scan(0, None, &scan);
        assert_eq!(card_centre(&state), [91, 72, 147]);
        let dir = osu_scans_app::cache::covers_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbImage::from_pixel(64, 18, image::Rgb([120, 90, 200]))
            .save(dir.join("4242.jpg"))
            .unwrap();
        session.handle(Message::Event(osu_scans_app::pipeline::Event::CoversReady));
        assert_ne!(card_centre(&state), [91, 72, 147]);
        assert!(state.get_chart_medals().row_data(0).unwrap().has_cover);
    }

    fn forget_covers() {
        let dir = osu_scans_app::cache::covers_dir().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    type Asked = std::sync::mpsc::Receiver<Vec<crate::share::rasters::CoverKey>>;

    fn covers_from_a_stub(session: &Session) -> Asked {
        let (sent, asked) = std::sync::mpsc::channel();
        *session.cover_fetcher.borrow_mut() = Some(std::sync::Arc::new(
            move |keys: &[crate::share::rasters::CoverKey], dir: &Path, _| {
                std::fs::create_dir_all(dir).unwrap();
                for key in keys {
                    image::RgbImage::from_pixel(64, 18, image::Rgb([120, 90, 200]))
                        .save(key.file(dir))
                        .unwrap();
                }
                sent.send(keys.to_vec()).unwrap();
            },
        ));
        asked
    }

    #[test]
    fn the_score_card_shows_the_cover_of_its_map() {
        let _files = files();
        let (window, session, _root) = session(650.0);
        forget_covers();
        let state = window.global::<State>();
        let dir = osu_scans_app::cache::covers_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbImage::from_pixel(64, 18, image::Rgb([120, 90, 200]))
            .save(dir.join("4242.jpg"))
            .unwrap();
        let mut scan = saved_scan();
        let mut timeline = small_timeline();
        timeline.firsts_then = timeline
            .firsts_then
            .iter()
            .map(crate::milestones_panel::tests::detailed)
            .collect();
        scan.timeline = Some(timeline);
        session.show_scan(0, None, &scan);
        let sheet = state
            .get_history_lanes()
            .row_data(0)
            .unwrap()
            .plays
            .row_data(0)
            .unwrap()
            .sheet;
        session.open_milestone(sheet);
        assert!(state.get_score_open());
        assert!(state.get_score_has_banner());
        assert_eq!(state.get_score_banner().size().width, 64);
        assert_eq!(
            i_slint_backend_testing::ElementHandle::find_by_accessible_label(
                &window,
                "Background of the map"
            )
            .count(),
            1
        );
    }

    #[test]
    fn score_banners_and_milestones_accept_a_restore_card_without_fetching() {
        let _files = files();
        let (window, session, _root) = session(650.0);
        forget_covers();
        let dir = osu_scans_app::cache::covers_dir().unwrap();
        std::fs::create_dir_all(dir.join("cards")).unwrap();
        image::RgbImage::from_pixel(400, 140, image::Rgb([140, 65, 123]))
            .save(dir.join("cards/4242.jpg"))
            .unwrap();
        let asked = covers_from_a_stub(&session);
        let mut scan = saved_scan();
        scan.timeline = Some(small_timeline());
        session.show_scan(0, None, &scan);
        session.show_banner(Some(4242), true);
        assert!(window.global::<State>().get_score_has_banner());
        assert!(
            asked
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err()
        );
        assert!(!dir.join("4242.jpg").exists());
    }

    #[test]
    fn a_score_card_without_its_cover_fetches_it() {
        use crate::share::rasters::CoverKey;

        let _files = files();
        let (window, session, _root) = session(650.0);
        forget_covers();
        let state = window.global::<State>();
        let mut scan = saved_scan();
        let mut timeline = small_timeline();
        timeline.firsts_then = timeline
            .firsts_then
            .iter()
            .map(crate::milestones_panel::tests::detailed)
            .collect();
        scan.timeline = Some(timeline);
        session.show_scan(0, None, &scan);
        let asked = covers_from_a_stub(&session);
        let sheet = state
            .get_history_lanes()
            .row_data(0)
            .unwrap()
            .plays
            .row_data(0)
            .unwrap()
            .sheet;
        session.open_milestone(sheet);
        assert!(!state.get_score_has_banner());
        let wait = std::time::Duration::from_secs(5);
        assert_eq!(asked.recv_timeout(wait).unwrap(), [CoverKey::Set(4242)]);
    }

    #[test]
    fn a_scan_shown_without_its_covers_fetches_the_missing_ones_once() {
        use crate::share::rasters::CoverKey;

        let _files = files();
        let (_window, session, _root) = session(650.0);
        forget_covers();
        let asked = covers_from_a_stub(&session);
        let wait = std::time::Duration::from_secs(5);
        let mut scan = saved_scan();
        scan.timeline = Some(small_timeline());
        session.show_scan(0, None, &scan);
        assert_eq!(asked.recv_timeout(wait).unwrap(), [CoverKey::Set(4242)]);
        session.show_scan(0, None, &scan);
        assert!(
            asked
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err(),
            "the cover is there already"
        );
    }

    #[test]
    fn clearing_the_cache_fetches_the_covers_of_the_shown_scan_again() {
        use crate::share::rasters::CoverKey;

        let _files = files();
        let (window, session, _root) = session(650.0);
        forget_covers();
        let state = window.global::<State>();
        let dir = osu_scans_app::cache::covers_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbImage::from_pixel(64, 18, image::Rgb([120, 90, 200]))
            .save(dir.join("4242.jpg"))
            .unwrap();
        let mut scan = saved_scan();
        scan.timeline = Some(small_timeline());
        session.show_scan(0, None, &scan);
        assert_ne!(card_centre(&state), [91, 72, 147]);
        let asked = covers_from_a_stub(&session);
        session.bind_extras(&state);
        let root = osu_scans_app::setup::cache_root().unwrap();
        std::fs::write(dir.join("big.jpg"), vec![0; 3 << 20]).unwrap();
        state.invoke_open_about();
        let shown = || osu_scans_app::cache::size(&root);
        assert!(shown() >= 3 << 20);
        assert_eq!(state.get_cache_size(), crate::scans::size_text(shown()));
        state.invoke_clear_cache();
        assert_eq!(state.get_cache_size(), "0.0 MB");
        let wait = std::time::Duration::from_secs(5);
        assert_eq!(asked.recv_timeout(wait).unwrap(), [CoverKey::Set(4242)]);
        std::fs::write(dir.join("big.jpg"), vec![0; 2 << 20]).unwrap();
        session.refresh_history_covers();
        assert_ne!(card_centre(&state), [91, 72, 147]);
        assert_eq!(state.get_cache_size(), crate::scans::size_text(shown()));
    }

    #[test]
    fn a_running_scan_fetches_its_own_covers() {
        let _files = files();
        let (_window, session, root) = session(650.0);
        forget_covers();
        let asked = covers_from_a_stub(&session);
        begin(&session);
        let mut scan = saved_scan();
        scan.timeline = Some(small_timeline());
        let folder = scan_folder(root.path(), false);
        session.handle(Message::Finished(Box::new(Finished {
            scan: scan.clone(),
            folder: folder.clone(),
        })));
        session.handle(Message::History(Box::new(Finished { scan, folder })));
        assert!(
            asked
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err()
        );
    }

    fn maps_scan() -> osu_scans_app::history::SavedScan {
        use osu_scans_core::missing::{MissingMaps, MissingSet};

        let mut scan = saved_scan();
        scan.missing = Some(MissingMaps {
            sets: vec![
                MissingSet {
                    set_id: 77,
                    beatmap_ids: Vec::new(),
                    md5s: vec!["a".repeat(32)],
                    plays: 3,
                },
                MissingSet {
                    set_id: 88,
                    beatmap_ids: Vec::new(),
                    md5s: vec!["b".repeat(32)],
                    plays: 1,
                },
            ],
            unknown: 4,
            unlisted: Vec::new(),
            titles: [(77, "Camellia - Ghost".to_owned())].into(),
            download_disabled: Default::default(),
        });
        scan
    }

    #[test]
    fn restore_maps_saves_into_the_songs_folder_of_the_osu_config() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        let osu = root.path().join("osu");
        std::fs::create_dir_all(osu.join("Maps")).unwrap();
        std::fs::write(osu.join("osu!.Lemon.cfg"), "BeatmapDirectory = Maps\r\n").unwrap();
        state.set_osu_dir(osu.to_string_lossy().as_ref().into());
        assert_eq!(session.maps_folder(), Some(osu.join("Maps")));
        state.set_osu_dir("".into());
        assert_eq!(session.maps_folder(), None);
        session.show_scan(0, None, &maps_scan());
        session.download_maps();
        assert!(!state.get_maps_busy());
        assert_eq!(state.get_maps_summary(), "Choose the osu! folder first");
    }

    #[test]
    fn changing_client_drops_stale_map_rows_and_lazer_never_writes_to_stable() {
        let _guard = files();
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        let songs = songs_in(root.path(), &state);
        state.set_client(1);
        state.set_restore_saved(true);
        state.set_restored(true);
        session.show_missing(maps_scan().missing.as_ref());
        state.set_maps_busy(true);
        session.choose_client(2);
        assert_eq!(state.get_client(), 1);
        state.set_maps_busy(false);
        session.choose_client(2);
        assert_eq!(state.get_client(), 2);
        assert_eq!(state.get_maps_count(), 0);
        assert!(state.get_restore_saved() && !state.get_restored());
        assert_eq!(session.maps_folder(), None);
        session.choose_client(3);
        assert_eq!(session.maps_folder(), Some(songs));
    }

    #[test]
    fn restore_filters_and_set_navigation_preserve_the_download_selection() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        state.set_logged_in(true);
        state.set_feature(3);
        state.set_restored(true);
        state.set_osu_dir("/game".into());
        session.show_missing(maps_scan().missing.as_ref());
        assert_eq!(state.get_maps().row_count(), 2);
        state.invoke_pick_map(77, true);
        assert_eq!(state.get_maps_picked(), 1);
        state.set_restore_scores_open(false);
        state.set_restore_map_query("ghost".into());
        state.invoke_filter_restore();
        assert_eq!(state.get_filtered_sets().row_count(), 1);
        assert_eq!(state.get_visible_sets().row_count(), 1);
        assert_eq!(state.get_visible_sets().row_data(0).unwrap().set_id, 77);
        state.set_restore_map_query("missing title".into());
        state.invoke_filter_restore();
        assert_eq!(state.get_visible_sets().row_count(), 0);
        session.opened.set(super::Opened::Restored);
        state.set_restore_target(88);
        state.set_score_open(true);
        session.choose_history(false);
        assert!(state.get_score_open());
        state.invoke_show_score_set();
        assert!(!state.get_score_open());
        assert_eq!(state.get_restore_highlight(), 88);
        assert_eq!(state.get_restore_map_y(), -64.0);
        assert!(!state.get_restore_scores_open());
        assert_eq!(state.get_maps_picked(), 1);
        state.invoke_review_download();
        assert!(!state.get_download_detail().contains("Camellia - Ghost"));
        assert!(state.get_download_detail().ends_with("Songs"));
        assert!(!state.get_download_detail().contains("Beatmap set 88"));
        assert!(!state.get_maps_downloading());
        state.set_restore_map_query("gHoSt".into());
        state.invoke_filter_restore();
        assert_eq!(state.get_visible_sets().row_count(), 1);
        state.invoke_pick_map(77, false);
        assert!(!state.get_visible_sets().row_data(0).unwrap().picked);
        state.invoke_pick_all_maps(true);
        assert_eq!(state.get_maps_picked(), 1);
        assert_eq!(state.get_visible_picked(), 1);
        state.set_restore_map_query("".into());
        state.invoke_sort_sets();
        assert_eq!(state.get_visible_sets().row_data(0).unwrap().set_id, 88);
        assert!(state.get_visible_sets().row_data(1).unwrap().picked);
        session.clear_restore();
        assert!(state.get_restore_query().is_empty());
        assert_eq!(state.get_restore_target(), 0);
        assert_eq!(state.get_visible_sets().row_count(), 0);
    }

    #[test]
    fn moving_the_viewport_restarts_the_delay_and_stops_pending_cards() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        state.set_feature(3);
        state.set_logged_in(true);
        session.show_missing(maps_scan().missing.as_ref());
        session.visible_maps(0, 1);
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(220));
        assert!(session.pending_covers.running());
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        session.card_stop.replace(Some(stop.clone()));
        session.visible_maps(1, 1);
        assert!(stop.load(std::sync::atomic::Ordering::Relaxed));
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(220));
        assert!(session.pending_covers.running());
        i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(81));
        assert!(!session.pending_covers.running());
    }

    #[test]
    fn restored_map_covers_follow_the_viewport_and_never_repeat_visible_ids() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        state.set_feature(3);
        state.set_logged_in(true);
        state.set_restored(true);
        let mut missing = maps_scan().missing.unwrap();
        missing.sets = (1..=2472)
            .map(|id| osu_scans_core::missing::MissingSet {
                set_id: id,
                beatmap_ids: Vec::new(),
                md5s: Vec::new(),
                plays: 1,
            })
            .collect();
        session.show_missing(Some(&missing));
        session.visible_maps(0, 5);
        assert_eq!(
            session.visible_cover_requests(),
            [(0, 1), (1, 2), (2, 3), (3, 4), (4, 5)]
        );
        assert!(session.visible_cover_requests().is_empty());
        let rows = state.get_maps();
        let mut first = rows.row_data(0).unwrap();
        first.has_cover = true;
        rows.set_row_data(0, first);
        session.visible_maps(3, 5);
        assert!(!rows.row_data(0).unwrap().has_cover);
        assert_eq!(session.visible_cover_requests(), [(5, 6), (6, 7), (7, 8)]);
        session.visible_maps(0, 5);
        assert!(rows.row_data(0).unwrap().has_cover);
        assert_eq!(session.visible_cover_requests(), [(1, 2), (2, 3)]);
        session
            .card_source
            .set(Some(|| panic!("unexpected request")));
        assert!(session.visible_cover_fetcher().is_some());
        state.set_offline_preview(true);
        assert!(session.visible_cover_fetcher().is_none());
        session.visible_maps(2471, 6);
        assert_eq!(session.visible_cover_requests(), [(2471, 2472)]);
        state.set_logged_in(false);
        state.set_restore_scores_open(true);
        session.visible_maps(100, 5);
        assert_eq!(session.visible_cover_requests().len(), 5);
        state.set_feature(2);
        session.visible_maps(0, 7);
        assert!(session.visible_cover_requests().is_empty());
        session.clear_restore();
        assert!(session.covers_requested.borrow().is_empty());
    }

    #[test]
    fn restored_history_uses_the_milestones_view_without_overwriting_a_scan() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        let mut scan = maps_scan();
        let normal = small_timeline();
        let mut private = normal.clone();
        private.firsts_then[0].title = "Restored only".into();
        private.partial = true;
        scan.timeline = Some(normal.clone());
        session.show_history(&scan);
        session.restored_history.replace(Some(private));
        state.set_restored_history_available(true);
        session.choose_history(true);
        assert!(state.get_private_history() && state.get_history_ready());
        assert!(
            session.shown_timeline().unwrap().firsts_then[0]
                .title
                .starts_with("Restored only")
        );
        assert_eq!(session.timeline.borrow().as_ref(), Some(&normal));
        assert_eq!(scan.timeline.as_ref(), Some(&normal));
        session.choose_history(false);
        assert!(!state.get_private_history());
        assert!(
            session.shown_timeline().unwrap().firsts_then[0]
                .title
                .starts_with("Song")
        );
        session.choose_history(true);
        session.clear_restore();
        assert!(!state.get_private_history());
        assert!(!state.get_restored_history_available());
        assert_eq!(session.shown_timeline(), Some(normal));
    }

    #[test]
    fn a_missing_set_shows_its_cover_once_the_cover_is_saved() {
        let _files = files();
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        let dir = osu_scans_app::cache::covers_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbImage::from_pixel(900, 250, image::Rgb([120, 90, 200]))
            .save(dir.join("77.jpg"))
            .unwrap();
        session.show_scan(0, None, &maps_scan());
        let covers: Vec<(i32, bool)> = state
            .get_maps()
            .iter()
            .map(|row| (row.set_id, row.has_cover))
            .collect();
        assert_eq!(covers, [(77, true), (88, false)]);
        let strip = state.get_maps().row_data(0).unwrap().cover.size();
        assert_eq!(
            (strip.width, strip.height),
            (
                crate::share::rasters::STRIP_WIDTH,
                crate::share::rasters::STRIP_HEIGHT
            )
        );
        image::RgbImage::from_pixel(900, 250, image::Rgb([40, 90, 200]))
            .save(dir.join("88.jpg"))
            .unwrap();
        session.map_covers_saved();
        assert!(state.get_maps().row_data(1).unwrap().has_cover);
    }

    fn songs_in(root: &Path, state: &State) -> PathBuf {
        let songs = root.join("osu").join("Songs");
        std::fs::create_dir_all(&songs).unwrap();
        state.set_osu_dir(root.join("osu").to_string_lossy().as_ref().into());
        songs
    }

    #[test]
    fn a_scan_lists_its_missing_sets_on_maps() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        let osu = songs_in(root.path(), &state);
        std::fs::create_dir_all(osu.join("88 Artist - Title")).unwrap();
        session.show_scan(0, None, &maps_scan());
        assert!(state.get_maps_ready());
        assert_eq!(state.get_tile_maps(), "2");
        assert_eq!(state.get_maps_empty_title(), "");
        assert_eq!(
            state.get_maps_unknown(),
            "4 maps can't be restored: deleted or changed on osu!"
        );
        assert_eq!(state.get_maps_lookup(), "");
        assert_eq!(state.get_maps_button(), "Download 2 sets");
        let rows: Vec<(i32, String, String, String)> = state
            .get_maps()
            .iter()
            .map(|row| {
                (
                    row.set_id,
                    row.title.to_string(),
                    row.plays.to_string(),
                    row.state.to_string(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (77, "Camellia - Ghost".into(), "3 plays".into(), "".into()),
                (
                    88,
                    "Beatmap set 88".into(),
                    "1 play".into(),
                    "already downloaded".into()
                )
            ]
        );
        session.show_scan(0, None, &saved_scan());
        assert!(!state.get_maps_ready());
        assert_eq!(state.get_tile_maps(), "");
    }

    #[test]
    fn a_set_whose_download_osu_disabled_says_so_when_no_mirror_has_it() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        let mut scan = maps_scan();
        scan.missing.as_mut().unwrap().download_disabled = [88].into();
        session.show_scan(0, None, &scan);
        state.set_maps_busy(true);
        session.map_progress((77, false), 2, &Progress::Done(Fetched::NotOnMirrors));
        session.map_progress((88, true), 2, &Progress::Done(Fetched::NotOnMirrors));
        let rows: Vec<(String, i32)> = state
            .get_maps()
            .iter()
            .map(|row| (row.state.to_string(), row.tone))
            .collect();
        assert_eq!(
            rows,
            [
                ("not on mirrors".into(), 2),
                ("download disabled on osu!".into(), 2)
            ]
        );
        session.maps_done(
            &[(77, false), (88, true)],
            &[Fetched::NotOnMirrors, Fetched::NotOnMirrors],
        );
        assert_eq!(
            state.get_maps_summary(),
            "1 not on mirrors, 1 with its download disabled on osu!"
        );
        session.maps_done(
            &[(77, true), (88, true)],
            &[Fetched::NotOnMirrors, Fetched::WrongMaps],
        );
        assert_eq!(
            state.get_maps_summary(),
            "2 with their downloads disabled on osu!"
        );
    }

    struct NoMirror;

    impl osu_scans_app::archives::Mirror for NoMirror {
        fn fetch(&mut self, _url: &str) -> anyhow::Result<osu_scans_app::archives::Answer> {
            Err(anyhow::anyhow!("offline"))
        }
    }

    #[test]
    fn profile_only_download_requires_a_pick_and_installs_the_chosen_difficulty() {
        use osu_scans_app::archives::{Answer, Mirror};
        use std::io::{Cursor, Write};
        struct Download;
        impl Mirror for Download {
            fn fetch(&mut self, url: &str) -> anyhow::Result<Answer> {
                assert!(url.ends_with("/77"));
                let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
                writer.start_file("song.osu", zip::write::SimpleFileOptions::default())?;
                writer.write_all(b"osu file format v14\n[Metadata]\nArtist:Artist\nTitle:Demo\nBeatmapSetID:77\nBeatmapID:171\n")?;
                Ok(Answer::Archive(writer.finish()?.into_inner()))
            }
        }
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        state.set_restored(true);
        state.set_logged_in(true);
        let songs = songs_in(root.path(), &state);
        *session.mirror.borrow_mut() =
            std::sync::Arc::new(|| Box::new(Download) as Box<dyn Mirror>);
        let mut missing = maps_scan().missing.unwrap();
        for set in &mut missing.sets {
            set.md5s.clear();
            set.beatmap_ids.push(171);
        }
        session.show_missing(Some(&missing));
        missing.sets[1].md5s.push("a".repeat(32));
        session.show_missing(Some(&missing));
        assert_eq!(state.get_maps_picked(), 0);
        state.invoke_download_maps();
        assert!(!state.get_maps_busy());
        state.invoke_pick_map(77, true);
        session.show_missing(Some(&missing));
        assert_eq!(state.get_maps_picked(), 1);
        state.invoke_download_maps();
        assert!(state.get_maps_downloading());
        assert!(session.prepare_scan().is_none());
        let target = songs.join("77 Artist - Demo/song.osu");
        for _ in 0..200 {
            if target.is_file() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(target.is_file());
        assert_eq!(songs.read_dir().unwrap().count(), 1);
    }

    #[test]
    fn only_the_ticked_sets_are_downloaded_and_counted_on_the_button() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        songs_in(root.path(), &state);
        *session.mirror.borrow_mut() =
            std::sync::Arc::new(|| Box::new(NoMirror) as Box<dyn osu_scans_app::archives::Mirror>);
        session.show_scan(0, None, &maps_scan());
        assert_eq!(state.get_maps_button(), "Download 2 sets");
        state.invoke_pick_map(77, false);
        let ticks: Vec<(i32, bool)> = state
            .get_maps()
            .iter()
            .map(|row| (row.set_id, row.picked))
            .collect();
        assert_eq!(ticks, [(77, false), (88, true)]);
        assert_eq!(state.get_maps_picked(), 1);
        assert_eq!(state.get_maps_button(), "Download 1 set");
        session.show_scan(0, None, &maps_scan());
        assert!(!state.get_maps().row_data(0).unwrap().picked);
        let picked: Vec<u32> = session.picked_sets().iter().map(|set| set.set_id).collect();
        assert_eq!(picked, [88]);
        session.download_maps();
        assert_eq!(state.get_maps_summary(), "Downloading 1 set\u{2026}");
        state.set_maps_busy(false);
        state.invoke_pick_all_maps(false);
        assert_eq!(state.get_maps_picked(), 0);
        assert_eq!(state.get_maps_button(), "Select the sets to download");
        state.invoke_pick_all_maps(true);
        assert_eq!(state.get_maps_picked(), 2);
        assert_eq!(state.get_maps_button(), "Download 2 sets");
    }

    #[test]
    fn fetched_sets_update_their_rows_and_the_summary() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        session.show_scan(0, None, &maps_scan());
        state.set_maps_busy(true);
        session.map_progress(
            (77, false),
            2,
            &Progress::Done(Fetched::Saved(PathBuf::from("77 Song"))),
        );
        session.map_progress((88, false), 2, &Progress::Done(Fetched::NotOnMirrors));
        let rows: Vec<(String, i32)> = state
            .get_maps()
            .iter()
            .map(|row| (row.state.to_string(), row.tone))
            .collect();
        assert_eq!(
            rows,
            [("downloaded".into(), 1), ("not on mirrors".into(), 2)]
        );
        assert!(!state.get_maps_restart());
        session.maps_done(
            &[(77, false), (88, false)],
            &[
                Fetched::Saved(PathBuf::from("77 Song")),
                Fetched::NotOnMirrors,
            ],
        );
        assert!(!state.get_maps_busy());
        assert_eq!(state.get_maps_summary(), "1 downloaded, 1 not on mirrors");
        assert!(state.get_maps_restart());
        let ticks: Vec<(i32, bool)> = state
            .get_maps()
            .iter()
            .map(|row| (row.set_id, row.picked))
            .collect();
        assert_eq!(ticks, [(77, false), (88, true)]);
        assert_eq!(state.get_maps_button(), "Download 1 set");
    }

    #[test]
    fn a_running_download_survives_showing_another_scan() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        session.show_scan(0, None, &maps_scan());
        state.set_maps_busy(true);
        let mut other = maps_scan();
        other.missing.as_mut().unwrap().sets.remove(0);
        session.show_scan(0, None, &other);
        assert!(state.get_maps_busy());
        session.map_progress((77, false), 2, &Progress::Done(Fetched::NotOnMirrors));
        session.map_progress((88, false), 2, &Progress::Done(Fetched::Present));
        let rows: Vec<(i32, String)> = state
            .get_maps()
            .iter()
            .map(|row| (row.set_id, row.state.to_string()))
            .collect();
        assert_eq!(rows, [(88, "already downloaded".into())]);
        assert_eq!(
            state.get_maps_summary(),
            "Downloading 2 sets\u{2026} 2 done"
        );
    }

    fn unlisted_scan() -> osu_scans_app::history::SavedScan {
        use osu_scans_core::missing::UnlistedMap;

        let mut scan = maps_scan();
        let missing = scan.missing.as_mut().unwrap();
        missing.unknown = 3;
        missing.unlisted = ["x", "y"]
            .map(|md5| UnlistedMap {
                md5: md5.repeat(32),
                beatmap_id: None,
                plays: 1,
            })
            .to_vec();
        scan
    }

    #[test]
    fn found_sets_join_the_maps_list_and_the_saved_scan() {
        use osu_scans_core::missing::{MissingMaps, MissingSet};

        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        let scan = unlisted_scan();
        let folder = history::save(root.path(), &scan).unwrap();
        session.show_scan(0, Some(folder.clone()), &scan);
        let mut sets = scan.missing.as_ref().unwrap().sets.clone();
        sets.push(MissingSet {
            set_id: 90,
            beatmap_ids: Vec::new(),
            md5s: vec!["x".repeat(32)],
            plays: 1,
        });
        let found = MissingMaps {
            sets,
            unknown: 1,
            unlisted: Vec::new(),
            titles: scan.missing.as_ref().unwrap().titles.clone(),
            download_disabled: Default::default(),
        };
        session.sets_found(Some(folder.clone()), (3, 2), found.clone(), None);
        assert_eq!(state.get_maps().row_count(), 3);
        assert_eq!(state.get_maps_count(), 3);
        assert!(!state.get_maps_busy());
        assert_eq!(
            state.get_maps_find_summary(),
            "Found sets for 2 maps; 1 map can't be restored"
        );
        assert_eq!(
            state.get_maps_unknown(),
            "1 map can't be restored: deleted or changed on osu!"
        );
        assert_eq!(history::load(&folder).unwrap().missing, Some(found));
    }

    #[test]
    fn a_search_that_ends_early_says_why_and_how_far_it_came() {
        use osu_scans_core::missing::{MissingMaps, UnlistedMap};

        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        let scan = unlisted_scan();
        let folder = history::save(root.path(), &scan).unwrap();
        session.show_scan(0, Some(folder.clone()), &scan);
        let left = |count: usize, unknown: usize| MissingMaps {
            unknown,
            unlisted: (0..count)
                .map(|index| UnlistedMap {
                    md5: format!("{index:032}"),
                    beatmap_id: None,
                    plays: 1,
                })
                .collect(),
            ..MissingMaps::default()
        };
        let ends = [
            (Ending::Stopped, "Search stopped. 349 of 548 maps checked"),
            (
                Ending::LogIn,
                "Search stopped: log in again. 349 of 548 maps checked",
            ),
            (
                Ending::Failed("osu! did not answer".into()),
                "Search stopped: osu! did not answer. 349 of 548 maps checked",
            ),
        ];
        for (ending, said) in ends {
            session.sets_found(
                Some(folder.clone()),
                (548, 548),
                left(199, 548),
                Some(ending),
            );
            assert_eq!(state.get_maps_find_summary(), said);
            assert!(!state.get_maps_busy() && !state.get_maps_finding());
        }
        session.sets_found(
            Some(folder.clone()),
            (548, 548),
            left(199, 547),
            Some(Ending::Stopped),
        );
        assert_eq!(
            state.get_maps_find_summary(),
            "Search stopped. 349 of 548 maps checked, sets found for 1"
        );
        let saved = history::load(&folder).unwrap().missing.unwrap();
        assert_eq!(saved.unlisted.len(), 199);
        session.sets_found(
            Some(folder),
            (199, 199),
            left(0, 199),
            Some(Ending::Stopped),
        );
        assert_eq!(state.get_maps_lookup(), "");
    }

    #[test]
    fn logging_out_stops_the_search_for_sets_and_asks_to_log_in_again() {
        let _files = files();
        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        let scan = unlisted_scan();
        let folder = history::save(root.path(), &scan).unwrap();
        session.show_scan(0, Some(folder.clone()), &scan);
        *session.finder.borrow_mut() = Some(std::sync::Arc::new(|_| Box::new(NoSets)));
        state.invoke_find_sets();
        assert!(state.get_maps_finding());
        state.invoke_ask_logout();
        assert!(
            session
                .stop_finding
                .load(std::sync::atomic::Ordering::Relaxed)
        );
        let missing = scan.missing.clone().unwrap();
        session.sets_found(Some(folder), (3, 2), missing, Some(Ending::Stopped));
        assert_eq!(
            state.get_maps_find_summary(),
            "Search stopped: log in again. 0 of 2 maps checked"
        );
        *session.finder.borrow_mut() = None;
        state.invoke_find_sets();
        assert!(!state.get_maps_busy());
        assert_eq!(state.get_maps_find_summary(), "Log in to find them");
    }

    #[test]
    fn answers_are_kept_while_the_search_still_runs() {
        use osu_scans_core::missing::MissingMaps;

        let (_window, session, root) = session(650.0);
        let scan = unlisted_scan();
        let folder = history::save(root.path(), &scan).unwrap();
        session.show_scan(0, Some(folder.clone()), &scan);
        let path = root.path().join("maps.json");
        let mut catalog = osu_scans_core::maps::MapCatalog::default();
        catalog.insert("x".repeat(32), osu_scans_core::maps::MapInfo::unknown());
        let left = MissingMaps {
            unknown: 3,
            unlisted: scan.missing.as_ref().unwrap().unlisted[1..].to_vec(),
            ..MissingMaps::default()
        };
        super::keep_answers(&path, Some(&folder), &catalog, &left).unwrap();
        let saved = osu_scans_core::maps::MapCatalog::load(&path).unwrap();
        assert!(saved.get(&"x".repeat(32)).is_some());
        assert_eq!(history::load(&folder).unwrap().missing, Some(left));
        super::keep_answers(&path, None, &catalog, &MissingMaps::default()).unwrap();
    }

    #[test]
    fn found_sets_go_to_the_scan_they_were_looked_up_for() {
        use osu_scans_core::missing::{MissingMaps, MissingSet};

        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        let scan = unlisted_scan();
        let first = history::save(&root.path().join("a"), &scan).unwrap();
        let other = maps_scan();
        let second = history::save(&root.path().join("b"), &other).unwrap();
        session.show_scan(0, Some(second.clone()), &other);
        let rows_before = state.get_maps().row_count();
        let found = MissingMaps {
            sets: vec![MissingSet {
                set_id: 90,
                beatmap_ids: Vec::new(),
                md5s: vec!["x".repeat(32)],
                plays: 1,
            }],
            unknown: 0,
            unlisted: Vec::new(),
            titles: Default::default(),
            download_disabled: Default::default(),
        };
        session.sets_found(Some(first.clone()), (3, 2), found.clone(), None);
        assert_eq!(history::load(&first).unwrap().missing, Some(found));
        assert_eq!(history::load(&second).unwrap().missing, other.missing);
        assert_eq!(state.get_maps().row_count(), rows_before);
        assert!(!state.get_maps_busy());
    }

    #[test]
    fn the_search_of_maps_goes_from_find_to_found() {
        use osu_scans_core::missing::MissingMaps;

        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        let mut scan = unlisted_scan();
        scan.missing.as_mut().unwrap().unknown = 2;
        let folder = history::save(root.path(), &scan).unwrap();
        session.show_scan(0, Some(folder.clone()), &scan);
        assert_eq!(state.get_maps_left(), 2);
        assert_eq!(state.get_maps_find_button(), "Find maps");
        assert!(!state.get_maps_found());
        *session.finder.borrow_mut() = Some(std::sync::Arc::new(|_| Box::new(NoSets)));
        state.invoke_find_sets();
        assert_eq!(state.get_maps_find_progress(), 0.0);
        session.sets_progress(1, 2);
        assert_eq!(state.get_maps_find_progress(), 0.5);
        assert_eq!(state.get_maps_find_summary(), "1 of 2");
        let gone = MissingMaps {
            unlisted: Vec::new(),
            ..scan.missing.clone().unwrap()
        };
        session.sets_found(Some(folder), (2, 2), gone, None);
        assert_eq!(state.get_maps_left(), 0);
        assert!(state.get_maps_found());
        assert_eq!(state.get_maps_lookup(), "");
        session.show_scan(0, None, &maps_scan());
        assert!(!state.get_maps_found(), "another scan starts over");
    }

    #[test]
    fn one_map_is_one_map() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        let mut scan = unlisted_scan();
        let missing = scan.missing.as_mut().unwrap();
        missing.unlisted.truncate(1);
        missing.unknown = 1;
        session.show_scan(0, None, &scan);
        assert_eq!(
            state.get_maps_lookup(),
            "1 map you played is not in Songs. Find out if osu! still has it."
        );
        scan.missing.as_mut().unwrap().unknown = 2;
        session.show_scan(0, None, &scan);
        assert_eq!(state.get_maps_lookup(), "1 map is left to find.");
        let state_of = |unknown: usize, sets: bool| {
            let mut scan = maps_scan();
            let missing = scan.missing.as_mut().unwrap();
            missing.unknown = unknown;
            if !sets {
                missing.sets.clear();
            }
            session.show_scan(0, None, &scan);
            (
                state.get_maps_empty_title().to_string(),
                state.get_maps_unknown().to_string(),
            )
        };
        assert_eq!(state_of(0, true), (String::new(), String::new()));
        assert_eq!(state_of(0, false).0, "Every map you played is in Songs");
        let (title, gone) = state_of(3, false);
        assert_eq!(title, "Nothing to restore");
        assert_eq!(gone, "3 maps can't be restored: deleted or changed on osu!");
    }

    #[test]
    fn maps_still_to_look_up_are_told_apart_from_maps_osu_does_not_have() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        session.show_scan(0, None, &unlisted_scan());
        assert_eq!(
            state.get_maps_unknown(),
            "1 map can't be restored: deleted or changed on osu!"
        );
        assert_eq!(state.get_maps_lookup(), "2 maps are left to find.");
        assert_eq!(state.get_maps_find_button(), "Continue");
        let mut waiting = unlisted_scan();
        waiting.missing.as_mut().unwrap().unknown = 2;
        session.show_scan(0, None, &waiting);
        assert_eq!(state.get_maps_unknown(), "");
        assert_eq!(
            state.get_maps_lookup(),
            "2 maps you played are not in Songs. Find the ones osu! still has."
        );
    }

    #[test]
    fn the_lookup_of_sets_waits_for_the_button_and_can_be_stopped() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        session.bind_extras(&state);
        *session.finder.borrow_mut() = Some(std::sync::Arc::new(|_| Box::new(NoSets)));
        session.show_scan(0, None, &maps_scan());
        state.invoke_find_sets();
        assert!(!state.get_maps_busy());
        session.show_scan(0, None, &unlisted_scan());
        state.invoke_maps_opened();
        assert!(!state.get_maps_busy());
        state.invoke_find_sets();
        assert!(state.get_maps_busy());
        assert!(state.get_maps_finding());
        assert_eq!(state.get_maps_find_summary(), "0 of 2");
        state.invoke_stop_finding();
        assert!(
            session
                .stop_finding
                .load(std::sync::atomic::Ordering::Relaxed)
        );
    }

    #[test]
    fn a_stopped_lookup_asks_osu_nothing_more() {
        use osu_scans_core::maps::MapSource;

        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut source = super::Stoppable {
            inner: Box::new(NoSets),
            stop: stop.clone(),
        };
        assert!(source.lookup("x").is_ok());
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(matches!(source.lookup("x"), Err(super::SetLookup::Stopped)));
        assert!(source.batch(&[1]).is_err());
        struct Cancelled;
        impl MapSource for Cancelled {
            type Error = osu_api::ApiError;
            fn batch(
                &mut self,
                _: &[u32],
            ) -> Result<Vec<osu_scans_core::maps::FetchedMap>, osu_api::ApiError> {
                Err(osu_api::ApiError::Cancelled)
            }
            fn lookup(
                &mut self,
                _: &str,
            ) -> Result<Option<osu_scans_core::maps::FetchedMap>, osu_api::ApiError> {
                Err(osu_api::ApiError::LoginRequired)
            }
        }
        let mut source = super::Stoppable {
            inner: Box::new(Cancelled),
            stop: Default::default(),
        };
        let ending = |error| super::Ending::from(error);
        assert_eq!(ending(source.batch(&[1]).unwrap_err()), Ending::Stopped);
        assert_eq!(ending(source.lookup("x").unwrap_err()), Ending::LogIn);
    }

    #[test]
    fn the_search_passes_on_the_names_its_source_knows() {
        use osu_scans_core::maps::MapSource;

        struct Named;
        impl osu_scans_core::maps::MapSource for Named {
            type Error = osu_api::ApiError;

            fn batch(
                &mut self,
                _: &[u32],
            ) -> Result<Vec<osu_scans_core::maps::FetchedMap>, osu_api::ApiError> {
                Ok(Vec::new())
            }

            fn lookup(
                &mut self,
                _: &str,
            ) -> Result<Option<osu_scans_core::maps::FetchedMap>, osu_api::ApiError> {
                Ok(None)
            }

            fn set_name(&self, set_id: u32) -> Option<String> {
                (set_id == 88).then(|| "Yooh - MariannE".to_owned())
            }
        }
        let source = super::Stoppable {
            inner: Box::new(Named),
            stop: Default::default(),
        };
        assert_eq!(source.set_name(88).as_deref(), Some("Yooh - MariannE"));
        assert_eq!(source.set_name(89), None);
    }

    struct NoSets;

    impl osu_scans_core::maps::MapSource for NoSets {
        type Error = osu_api::ApiError;

        fn batch(
            &mut self,
            _: &[u32],
        ) -> Result<Vec<osu_scans_core::maps::FetchedMap>, osu_api::ApiError> {
            Ok(Vec::new())
        }

        fn lookup(
            &mut self,
            _: &str,
        ) -> Result<Option<osu_scans_core::maps::FetchedMap>, osu_api::ApiError> {
            Ok(None)
        }
    }

    #[test]
    fn the_maps_rows_say_which_mirror_is_tried_and_what_happened() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        session.show_scan(0, None, &maps_scan());
        state.set_maps_busy(true);
        let row = |state: &State<'_>| state.get_maps().row_data(0).unwrap().state.to_string();
        session.map_progress(
            (77, false),
            2,
            &Progress::Trying {
                host: "catboy.best",
                after: None,
            },
        );
        assert_eq!(row(&state), "from catboy.best\u{2026}");
        session.map_progress(
            (77, false),
            2,
            &Progress::Trying {
                host: "hinamizawa.ai",
                after: Some(("catboy.best", Skip::NotThere)),
            },
        );
        assert_eq!(
            row(&state),
            "not on catboy.best, trying hinamizawa.ai\u{2026}"
        );
        session.map_progress(
            (77, false),
            2,
            &Progress::Busy {
                host: "hinamizawa.ai",
                seconds: 30,
            },
        );
        assert_eq!(row(&state), "hinamizawa.ai is busy, waiting 30 s\u{2026}");
        session.map_progress(
            (77, false),
            2,
            &Progress::Trying {
                host: "osu.direct",
                after: Some(("hinamizawa.ai", Skip::NoAnswer)),
            },
        );
        assert_eq!(
            row(&state),
            "hinamizawa.ai did not answer, trying osu.direct\u{2026}"
        );
        session.map_progress(
            (77, false),
            2,
            &Progress::Trying {
                host: "beatconnect.io",
                after: Some(("osu.direct", Skip::OtherVersions)),
            },
        );
        assert_eq!(
            row(&state),
            "osu.direct has other versions only, trying beatconnect.io\u{2026}"
        );
        session.map_progress(
            (77, false),
            2,
            &Progress::Done(Fetched::Saved(PathBuf::from("77 Song"))),
        );
        assert_eq!(row(&state), "downloaded");
        assert_eq!(
            state.get_maps_summary(),
            "Downloading 2 sets\u{2026} 1 done"
        );
    }

    #[test]
    fn lost_stands_apart_and_swaps_lost_plays_for_the_kept_ones() {
        let _files = files();
        use osu_scans_core::unranked_pp::Extra;
        let (window, session, _root) = session(1440.0);
        let state = window.global::<State>();
        let mut scan = scan_of_every_status();
        for (map, row) in (100..).zip(scan.lost.iter_mut()) {
            row.beatmap_id = Some(map);
        }
        scan.potential = extras_scan().potential;
        let extras = &mut scan.potential.as_mut().unwrap().extras;
        let loved = extras
            .iter_mut()
            .find(|row| row.extra == Some(Extra::Loved))
            .unwrap();
        let mut kept = loved.clone();
        kept.title = "Kept 5".into();
        kept.pp = 120.0;
        loved.pp = 320.0;
        loved.lost = true;
        loved.kept_pp = Some(120.0);
        loved.kept = Some(Box::new(kept));
        let chips = |state: &State| {
            let chips = state.get_chips();
            (0..chips.row_count())
                .map(|index| chips.row_data(index).unwrap())
                .map(|chip| (chip.label.to_string(), chip.on, chip.apart))
                .collect::<Vec<_>>()
        };
        let owned = |list: &[(&str, bool, bool)]| {
            list.iter()
                .map(|(label, on, apart)| ((*label).to_owned(), *on, *apart))
                .collect::<Vec<_>>()
        };
        let titles = |tab: Tab| {
            session
                .table
                .borrow()
                .rows(tab)
                .iter()
                .map(|item| item.title.clone())
                .collect::<Vec<_>>()
        };
        session.show_scan(0, None, &scan);
        assert_eq!(state.get_tile_unranked(), "+120");
        state.invoke_set_tab(3);
        assert_eq!(
            chips(&state),
            owned(&[
                ("Loved \u{b7} 1", true, false),
                ("Unranked \u{b7} 1", true, false),
                ("Practice \u{b7} 1", true, false),
                ("Lost \u{b7} 1", false, true),
            ])
        );
        assert_eq!(titles(Tab::UnrankedPlays), ["Map 8", "Map 6", "Kept 5"]);
        let places = session
            .table
            .borrow()
            .rows(Tab::UnrankedPlays)
            .iter()
            .map(|item| match item.detail {
                crate::table::Detail::Weighted { place, .. } => place,
                crate::table::Detail::Lost { .. } => 0,
            })
            .collect::<Vec<_>>();
        assert_eq!(places, [1, 2, 3], "a kept play takes the place of its pp");
        let shown = state.get_chips();
        state.invoke_toggle_source(1);
        assert!(
            state.get_chips() == shown,
            "the ticks stay while their counts change"
        );
        assert_eq!(titles(Tab::UnrankedPlays), ["Map 8", "Map 5", "Map 6"]);
        state.invoke_toggle_source(2);
        assert_eq!(chips(&state)[3], ("Lost \u{b7} 0".to_owned(), true, true));
        state.invoke_set_tab(2);
        assert_eq!(
            chips(&state),
            owned(&[
                ("Loved \u{b7} 1", true, false),
                ("Unranked", false, false),
                ("Practice", false, false),
                ("Lost", false, true),
            ])
        );
        assert_eq!(titles(Tab::UnrankedTop), ["Kept 5"]);
        state.invoke_toggle_source(1);
        assert_eq!(
            chips(&state),
            owned(&[
                ("Loved \u{b7} 1", true, false),
                ("Unranked", false, false),
                ("Practice", false, false),
                ("Lost \u{b7} 3", true, true),
            ])
        );
        let top = titles(Tab::UnrankedTop);
        assert_eq!(top.len(), 3);
        assert!(top.contains(&"Map 5".to_owned()) && !top.contains(&"Kept 5".to_owned()));
        assert_eq!(
            state.get_tile_unranked(),
            "+120",
            "the tile counts the kept plays"
        );
    }

    #[test]
    fn the_top_ticks_of_unranked_pp_are_kept_for_the_pictures_and_the_next_start() {
        let _files = files();
        let (window, session, _root) = session(1440.0);
        let state = window.global::<State>();
        let saved = || setup::load_settings(&setup::config_file().unwrap()).unranked_top;
        session.show_scan(0, None, &extras_scan());
        state.invoke_set_tab(2);
        state.invoke_toggle_source(4);
        let kept = saved();
        assert!(kept.loved && kept.practice && !kept.unranked && !kept.lost);
        state.invoke_set_tab(3);
        state.invoke_toggle_source(3);
        assert_eq!(saved(), kept, "All plays has ticks of its own");
        session.chosen_sources.set(None);
        session.show_scan(0, None, &extras_scan());
        assert_eq!(session.table.borrow().sources(Tab::UnrankedTop), kept);
    }

    #[test]
    fn the_pictures_page_ticks_the_same_top_as_the_window() {
        let _files = files();
        let (window, session, _root) = session(1440.0);
        let state = window.global::<State>();
        let labels = |chips: slint::ModelRc<crate::SourceChip>| {
            (0..chips.row_count())
                .map(|index| chips.row_data(index).unwrap())
                .map(|chip| (chip.label.to_string(), chip.on))
                .collect::<Vec<_>>()
        };
        session.show_scan(0, None, &extras_scan());
        assert_eq!(
            labels(state.get_top_chips()),
            [
                ("Loved \u{b7} 1".to_owned(), true),
                ("Unranked".to_owned(), false),
                ("Practice".to_owned(), false),
            ]
        );
        state.invoke_toggle_top_source(4);
        assert!(
            setup::load_settings(&setup::config_file().unwrap())
                .unranked_top
                .practice
        );
        assert_eq!(
            labels(state.get_top_chips())[2],
            ("Practice \u{b7} 1".to_owned(), true)
        );
        state.invoke_set_tab(2);
        assert_eq!(labels(state.get_chips()), labels(state.get_top_chips()));
        state.invoke_toggle_source(4);
        assert_eq!(
            labels(state.get_top_chips())[2],
            ("Practice".to_owned(), false)
        );
    }

    #[test]
    fn toggled_sources_count_the_top_again_and_stay_for_the_next_scan() {
        let _files = files();
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        let scan = extras_scan();
        let labels = |state: &State| {
            let chips = state.get_chips();
            (0..chips.row_count())
                .map(|index| chips.row_data(index).unwrap())
                .map(|chip| (chip.label.to_string(), chip.on))
                .collect::<Vec<_>>()
        };
        session.show_scan(0, None, &scan);
        assert!(state.get_has_extras());
        assert_eq!(state.get_tile_unranked(), "+300");
        assert_eq!(state.get_summary_unranked(), "+300.0");
        state.invoke_set_tab(2);
        assert_eq!(state.get_tab(), 2);
        assert_eq!(session.table.borrow().rows(Tab::UnrankedTop).len(), 1);
        assert_eq!(
            labels(&state),
            [
                ("Loved \u{b7} 1".to_owned(), true),
                ("Unranked".to_owned(), false),
                ("Practice".to_owned(), false),
            ]
        );
        let tabs = |state: &State| {
            let labels = state.get_unranked_labels();
            (0..labels.row_count())
                .map(|index| labels.row_data(index).unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            tabs(&state),
            ["All plays \u{b7} 3", "Potential Top \u{b7} 1"]
        );
        state.invoke_set_tab(3);
        assert_eq!(
            labels(&state),
            [
                ("Loved \u{b7} 1".to_owned(), true),
                ("Unranked \u{b7} 1".to_owned(), true),
                ("Practice \u{b7} 1".to_owned(), true),
            ]
        );
        state.invoke_set_tab(2);
        let shown = state.get_chips();
        state.invoke_toggle_source(4);
        assert!(
            state.get_chips() == shown,
            "the switches stay, only their state changes"
        );
        assert_eq!(session.table.borrow().rows(Tab::UnrankedTop).len(), 2);
        assert_eq!(state.get_tile_unranked(), "+300");
        assert_eq!(state.get_summary_unranked(), "+300.0");
        for tab in [2, 3] {
            state.invoke_set_tab(tab);
            for source in [2, 3, 4] {
                state.invoke_toggle_source(source);
                assert_eq!(state.get_tile_unranked(), "+300");
            }
            for source in [2, 3, 4] {
                state.invoke_toggle_source(source);
            }
        }
        state.invoke_set_tab(2);
        assert!(labels(&state)[2].1);
        session.show_scan(0, None, &scan);
        assert_eq!(state.get_tab(), 2);
        assert_eq!(session.table.borrow().rows(Tab::UnrankedTop).len(), 2);
        assert!(!state.get_extras_counted());
        let mut none = extras_scan();
        let top = none.potential.as_mut().unwrap();
        top.extras.clear();
        top.extras_counted = true;
        session.show_scan(0, None, &none);
        assert!(!state.get_has_extras() && state.get_extras_counted());
        session.show_scan(0, None, &saved_scan());
        assert!(!state.get_has_extras() && !state.get_extras_counted());
        assert_eq!(state.get_tile_unranked(), "");
        assert_eq!(state.get_summary_unranked(), "");
        assert_eq!(state.get_tab(), 0);
        assert_eq!(state.get_chips().row_count(), 0);
        session.show_scan(0, None, &scan);
        assert_eq!(session.table.borrow().rows(Tab::UnrankedTop).len(), 2);
    }

    fn scan_ends(session: &std::rc::Rc<Session>, folder: &Path) {
        session.handle(Message::Finished(Box::new(Finished {
            scan: saved_scan(),
            folder: folder.to_path_buf(),
        })));
        session.handle(Message::Refreshed(None));
    }

    #[test]
    fn a_scan_that_ends_in_one_column_opens_milestones_from_any_table() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        session.show_tab(Tab::Top);
        begin(&session);
        scan_ends(&session, &scan_folder(root.path(), true));
        assert_eq!(state.get_feature(), 2);
    }

    #[test]
    fn a_scan_that_ends_with_the_table_open_puts_milestones_over_it() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        session.show_tab(Tab::Top);
        state.set_show_results(true);
        begin(&session);
        scan_ends(&session, &scan_folder(root.path(), true));
        assert_eq!(state.get_feature(), 2);
    }

    #[test]
    fn a_scan_that_ends_without_pictures_still_opens_milestones() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        session.show_tab(Tab::Lost);
        begin(&session);
        scan_ends(&session, &scan_folder(root.path(), false));
        assert_eq!(state.get_feature(), 2);
        assert!(!state.get_has_images());
    }

    #[test]
    fn a_scan_that_fails_leaves_the_panel_as_it_was() {
        let (window, session, _root) = session(1600.0);
        let state = window.global::<State>();
        session.show_tab(Tab::Lost);
        begin(&session);
        session.handle(Message::Failed("the scan failed".into()));
        assert_eq!(state.get_feature(), 1);
    }

    #[test]
    fn the_previews_come_in_the_order_badge_lost_scores_potential_top() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        open_scan(&session, &scan_folder(root.path(), true));
        session.preview_room_changed(584.0);
        make_previews(&session);
        let labels: Vec<_> = (0..state.get_previews().row_count())
            .map(|index| {
                state
                    .get_previews()
                    .row_data(index)
                    .unwrap()
                    .label
                    .to_string()
            })
            .collect();
        assert_eq!(labels, ["Badge", "Lost scores", "Potential Top"]);
    }

    #[test]
    fn groups_of_pictures_start_folded_under_the_badge_and_stay_open_once_opened() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        open_scan(&session, &scan_folder(root.path(), true));
        session.preview_room_changed(584.0);
        make_previews(&session);
        let groups = |state: &State| {
            (0..state.get_previews().row_count())
                .map(|index| {
                    let item = state.get_previews().row_data(index).unwrap();
                    (
                        item.section.to_string(),
                        item.group.to_string(),
                        item.hidden,
                    )
                })
                .collect::<Vec<_>>()
        };
        let named = |list: &[(&str, &str, bool)]| {
            list.iter()
                .map(|(section, group, hidden)| {
                    ((*section).to_owned(), (*group).to_owned(), *hidden)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            groups(&state),
            named(&[
                ("", "Summary", false),
                ("Lost scores", "Lost scores", true),
                ("", "Lost scores", true)
            ]),
            "the badge stands without a heading and the groups start folded"
        );
        let folded = session.picture_tops.borrow().clone();
        assert_eq!(folded[2], folded[1] + 46.0);
        state.invoke_toggle_group("Summary".into());
        assert!(!groups(&state)[0].2, "the badge never folds");
        state.invoke_toggle_group("Lost scores".into());
        assert_eq!(
            groups(&state),
            named(&[
                ("", "Summary", false),
                ("Lost scores", "Lost scores", false),
                ("", "Lost scores", false)
            ])
        );
        let open = session.picture_tops.borrow().clone();
        assert_eq!(open[1], folded[1]);
        assert!(open[2] > folded[2]);
        make_previews(&session);
        assert!(!groups(&state)[2].2, "a new drawing keeps the group open");
        state.invoke_toggle_group("Lost scores".into());
        assert!(groups(&state)[2].2);
    }

    #[test]
    fn next_from_the_top_lands_on_the_second_picture_and_previous_is_off_there() {
        let (window, session, root) = session(650.0);
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
                scale_factor: 1.25,
            });
        window.window().set_size(LogicalSize::new(650.0, 740.0));
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_feature(4);
        let_the_panel_open();
        open_scan(&session, &scan_folder(root.path(), true));
        make_previews(&session);
        session.toggle_group("Lost scores");
        let_the_panel_open();
        let tops = session.picture_tops.borrow().clone();
        assert_eq!(tops.len(), 3);
        let (top, visible, content) = session.images_scroll.get();
        assert_eq!(top, 0.0);
        assert!(content > visible, "{content} {visible}");
        assert!(!state.get_prev_picture_ok());
        assert!(state.get_next_picture_ok());

        session.step_picture(-1);
        assert_eq!(state.get_jump_y(), 0.0);
        session.step_picture(1);
        assert_eq!(state.get_jump_y(), -tops[1]);
        assert!(state.get_jump_animated());
        let_the_panel_open();
        let_the_panel_open();
        let (top, _, _) = session.images_scroll.get();
        assert_eq!(top, tops[1]);
        assert!(state.get_prev_picture_ok());
    }

    #[test]
    fn choosing_another_scan_keeps_the_panel_and_the_tab_the_user_is_on() {
        let (window, session, root) = session(1600.0);
        let state = window.global::<State>();
        let folder = scan_folder(root.path(), true);
        state.set_feature(4);
        session.show_tab(Tab::Top);
        session.show_scan(0, Some(folder), &potential_scan());
        assert_eq!(state.get_feature(), 4);
        assert_eq!(state.get_tab(), Tab::Top.index() as i32);
    }

    fn drawn_previews(window: &MainWindow, scale: f32) -> Vec<(f32, f32, (u32, u32))> {
        let state = window.global::<State>();
        let mut seen = Vec::new();
        for index in 0..state.get_previews().row_count() {
            let item = state.get_previews().row_data(index).unwrap();
            let size = item.image.size();
            assert!(item.ready);
            let pixels = (size.width, size.height);
            assert_eq!(
                (item.width * scale).round() as u32,
                pixels.0,
                "{}",
                item.label
            );
            assert_eq!(
                (item.height * scale).round() as u32,
                pixels.1,
                "{}",
                item.label
            );
            seen.push((item.width, item.height, pixels));
        }
        seen
    }

    #[test]
    fn each_preview_is_as_many_pixels_as_it_is_drawn_at_in_one_column() {
        each_preview_is_as_many_pixels_as_it_is_drawn_at(650.0);
    }

    #[test]
    fn each_preview_is_as_many_pixels_as_it_is_drawn_at_in_two_columns() {
        each_preview_is_as_many_pixels_as_it_is_drawn_at(1600.0);
    }

    fn each_preview_is_as_many_pixels_as_it_is_drawn_at(width: f32) {
        {
            let (window, session, root) = session(width);
            window
                .window()
                .dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
                    scale_factor: 1.25,
                });
            window.window().set_size(LogicalSize::new(width, 800.0));
            let state = window.global::<State>();
            state.set_has_results(true);
            state.set_feature(4);
            nudge_the_width(&window, width);
            let room = session.preview_room.get();
            let panel = i_slint_backend_testing::ElementHandle::find_by_element_type_name(
                &window,
                "PicturesPanel",
            )
            .next()
            .unwrap();
            assert_eq!(room, panel.size().width - 66.0, "{width}");
            open_scan(&session, &scan_folder(root.path(), true));
            make_previews(&session);

            let big = (980.0_f32.min(room) * 1.25).round() as u32;
            let badge = (520.0_f32.min(room) * 1.25).round() as u32;
            let seen = drawn_previews(&window, 1.25);
            assert_eq!(seen.len(), 3, "{width}");
            assert_eq!(seen[0].2.0, badge, "{width} badge");
            assert_eq!(seen[1].2.0, big, "{width} lost");
            assert_eq!(seen[2].2.0, big, "{width} potential");
            assert_eq!(
                seen[1].2.1,
                (1200.0 * f64::from(big) / 1960.0).round() as u32
            );
            assert_eq!(
                seen[0].2.1,
                (280.0 * f64::from(badge) / 1040.0).round() as u32
            );
        }
    }

    #[test]
    fn the_images_are_drawn_at_their_own_logical_size() {
        let (window, session, root) = session(650.0);
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
                scale_factor: 1.25,
            });
        window.window().set_size(LogicalSize::new(650.0, 800.0));
        let state = window.global::<State>();
        state.set_has_results(true);
        state.set_feature(4);
        let_the_panel_open();
        open_scan(&session, &scan_folder(root.path(), true));
        make_previews(&session);
        session.toggle_group("Lost scores");
        let_the_panel_open();
        let expected = drawn_previews(&window, 1.25);
        let handles = i_slint_backend_testing::ElementHandle::find_by_element_type_name;
        let tops: Vec<f32> = handles(&window, "PreviewCard")
            .zip(&expected)
            .map(|(card, picture)| {
                let head = card.size().height - picture.1 - crate::previews::CARD_FOOT;
                card.absolute_position().y + head
            })
            .collect();
        assert!(!tops.is_empty());
        let images: Vec<_> = handles(&window, "Image").collect();
        let mut checked = 0;
        for (index, top) in tops.iter().enumerate() {
            let Some(drawn) = images.iter().find(|image| {
                (image.absolute_position().y - top).abs() < 0.5 && image.size().width > 100.0
            }) else {
                continue;
            };
            let size = drawn.size();
            assert_eq!(
                (size.width, size.height),
                (expected[index].0, expected[index].1),
                "picture {index}"
            );
            checked += 1;
        }
        assert!(checked >= 2);
    }

    #[test]
    fn a_new_width_asks_for_new_previews_after_a_pause_and_drops_the_old_ones() {
        let (window, session, root) = session(650.0);
        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged {
                scale_factor: 1.25,
            });
        let state = window.global::<State>();
        open_scan(&session, &scan_folder(root.path(), true));
        session.preview_room_changed(584.0);
        let first_epoch = session.preview_epoch.get();
        let first = crate::previews::render_all(&session.preview_wanted.borrow());
        assert!(session.preview_timer.running());
        assert_eq!(state.get_previews().row_count(), 0);

        session.preview_room_changed(500.0);
        assert!(session.preview_epoch.get() > first_epoch);
        session.previews_arrived(first_epoch, first);
        assert_eq!(state.get_previews().row_count(), 0);
        make_previews(&session);
        let widths: Vec<_> = drawn_previews(&window, 1.25)
            .iter()
            .map(|seen| seen.2.0)
            .collect();
        assert_eq!(widths, [625, 625, 625]);

        window
            .window()
            .dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor: 1.5 });
        session.refresh_previews();
        assert!(session.preview_timer.running());
        make_previews(&session);
        let widths: Vec<_> = drawn_previews(&window, 1.5)
            .iter()
            .map(|seen| seen.2.0)
            .collect();
        assert_eq!(widths, [750, 750, 750]);
    }

    #[test]
    fn a_picture_that_cannot_be_read_gets_a_notice_and_does_not_stop_the_rest() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        let folder = scan_folder(root.path(), true);
        std::fs::write(folder.join("potential_top.png"), b"broken").unwrap();
        open_scan(&session, &folder);
        session.preview_room_changed(584.0);
        make_previews(&session);
        let ready: Vec<_> = (0..state.get_previews().row_count())
            .map(|index| state.get_previews().row_data(index).unwrap().ready)
            .collect();
        assert_eq!(ready, [true, true, false]);
        let last = session.log.row_data(session.log.row_count() - 1).unwrap();
        assert!(
            last.text
                .contains("Could not show the Potential Top preview")
        );
    }

    #[test]
    fn a_scan_without_pictures_clears_the_previews() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        open_scan(&session, &scan_folder(root.path(), true));
        session.preview_room_changed(584.0);
        make_previews(&session);
        assert_eq!(state.get_previews().row_count(), 3);
        open_scan(&session, &scan_folder(&root.path().join("other"), false));
        assert_eq!(state.get_previews().row_count(), 0);
    }

    #[test]
    fn cancel_asks_the_running_scan_to_stop_and_frees_the_button_when_it_does() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        begin(&session);
        let stop = session.cancel.borrow().clone();
        assert!(!stop.load(std::sync::atomic::Ordering::Relaxed));
        state.invoke_cancel_scan();
        assert!(stop.load(std::sync::atomic::Ordering::Relaxed));
        assert!(state.get_busy());
        assert_eq!(state.get_status(), "Cancelling the scan\u{2026}");
        session.handle(Message::Cancelled);
        assert!(!state.get_busy());
        assert_eq!(state.get_status(), "Scan cancelled");
        assert!(session.prepare_scan().is_some());
    }

    #[test]
    fn a_failed_scan_says_why_and_lets_the_next_one_start() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        begin(&session);
        assert!(state.get_busy());
        session.handle(Message::Failed(
            "Could not reach the osu! API: timeout: global. osu! may be having problems; try again in a few minutes.".into(),
        ));
        assert_eq!(
            state.get_status(),
            "Scan failed: Could not reach the osu! API: timeout: global. osu! may be having problems; try again in a few minutes."
        );
        assert!(state.get_status_failed());
        assert!(!state.get_busy());
        let last = session.log.row_data(session.log.row_count() - 1).unwrap();
        assert!(last.text.starts_with("Error: Could not reach the osu! API"));
        assert!(session.prepare_scan().is_some());
    }

    #[test]
    fn a_results_view_that_is_already_shown_stays_as_it_is() {
        let (window, session, _root) = session(650.0);
        window.global::<State>().set_show_results(true);
        begin(&session);
        finish(&session);
        assert!(window.global::<State>().get_show_results());
    }

    fn record_calls(session: &Session) -> std::sync::mpsc::Receiver<String> {
        let (sent, received) = std::sync::mpsc::channel();
        let sent = Mutex::new(sent);
        *session.courier.borrow_mut() = std::sync::Arc::new(move |login: &Login, call: Call| {
            let call = match call {
                Call::Submit(body) => {
                    let body = String::from_utf8_lossy(&body);
                    let shown = body.contains(r#""made_at":1794649471"#);
                    format!(
                        "submit {}",
                        if shown {
                            "the shown scan"
                        } else {
                            "another body"
                        }
                    )
                }
                Call::Publish(id) => format!("publish {id}"),
                Call::Unpublish(id) => format!("unpublish {id}"),
                Call::Delete(id) => format!("delete {id}"),
                Call::List => "list".to_owned(),
                Call::Replay { id, row, .. } => format!("replay {id} {row}"),
                Call::Picture { kind, bytes } => {
                    format!("picture {kind} {}", &bytes[..4] == b"RIFF")
                }
            };
            sent.lock()
                .unwrap()
                .send(format!("{} {call}", login.token))
                .unwrap();
            Err(ApiError::Network("not in tests".into()))
        });
        received
    }

    fn calls(received: &std::sync::mpsc::Receiver<String>, count: usize) -> Vec<String> {
        let timeout = std::time::Duration::from_secs(5);
        let mut seen: Vec<String> = (0..count)
            .map(|_| received.recv_timeout(timeout).unwrap())
            .collect();
        seen.sort();
        assert!(
            received
                .recv_timeout(std::time::Duration::from_millis(200))
                .is_err()
        );
        seen
    }

    fn answer(visibility: &str, status: &str) -> Submission {
        Submission {
            id: "abc".into(),
            visibility: visibility.into(),
            status: status.into(),
        }
    }

    fn replay_bytes() -> Vec<u8> {
        let mut out = vec![0];
        out.extend(20210520i32.to_le_bytes());
        for text in [
            "0b577cbe9bc774600d20cfa17c0aa94c",
            "Lemon",
            "fedcba9876543210fedcba9876543210",
        ] {
            if text.is_empty() {
                out.push(0x00);
            } else {
                out.push(0x0b);
                out.push(u8::try_from(text.len()).unwrap());
                out.extend(text.as_bytes());
            }
        }
        for count in [300u16, 20, 1, 0, 0, 2] {
            out.extend(count.to_le_bytes());
        }
        out.extend(1_234_567u32.to_le_bytes());
        out.extend(500u16.to_le_bytes());
        out.push(0);
        out.extend(72u32.to_le_bytes());
        out.push(0x00);
        out.extend(638_357_968_000_000_000i64.to_le_bytes());
        let frames = include_bytes!("../../osu-formats/testdata/frames.lzma");
        out.extend(i32::try_from(frames.len()).unwrap().to_le_bytes());
        out.extend(frames);
        out.extend(1i64.to_le_bytes());
        out
    }

    fn replay_scan() -> osu_scans_app::history::SavedScan {
        use osu_scans_app::rows::{Hits, LostRow, PotentialRow};
        use osu_scans_core::grade::Grade;
        use osu_scans_core::maps::MapStatus;
        let hits = Hits {
            n300: 300,
            n100: 20,
            n50: 1,
            misses: 2,
        };
        let row = |file: &str, beatmap_id: u32, pp: f64| LostRow {
            pp,
            kept_pp: 150.0,
            counted_pp: None,
            score: 1_234_567,
            kept_score: 1_300_000,
            mods: "HDDT".into(),
            unix_time: 1_700_000_000,
            played: "2023-11-14 22:13".into(),
            status: MapStatus::Ranked,
            beatmap_md5: "0b577cbe9bc774600d20cfa17c0aa94c".into(),
            beatmap_id: Some(beatmap_id),
            beatmapset_id: None,
            artist: "A".into(),
            title: format!("Map {beatmap_id}"),
            version: "x".into(),
            file: file.into(),
            creator: "m".into(),
            hits,
            accuracy: 96.5,
            grade: Grade::S,
            max_combo: 500,
        };
        let place = |pp: f64, beatmap_id: u32| PotentialRow {
            kept: None,
            place: 1,
            pp,
            weight: 1.0,
            weighted: pp,
            lost: true,
            beatmap_id,
            beatmapset_id: None,
            artist: "A".into(),
            title: format!("Map {beatmap_id}"),
            version: "x".into(),
            creator: "m".into(),
            mods: "HDDT".into(),
            accuracy: 96.5,
            unix_time: 1_700_000_000,
            played: "2023-11-14 22:13".into(),
            hits,
            score: 1_234_567,
            grade: Grade::S,
            status: MapStatus::Ranked,
            kept_pp: Some(150.0),
            extra: None,
            lazer: false,
        };
        let mut scan = saved_scan();
        scan.lost = vec![row("a.osr", 11, 321.5), row("b.osr", 12, 200.0)];
        scan.potential = Some(PotentialResult {
            current_pp: 1000.0,
            potential_pp: 1100.0,
            current_accuracy: 98.0,
            potential_accuracy: 98.0,
            global_rank: None,
            lost_in_top: 2,
            extras_counted: false,
            rows: vec![place(321.5, 11), place(200.0, 12)],
            online: Vec::new(),
            extras: Vec::new(),
        });
        scan
    }

    fn shown_replay_scan(session: &Session, root: &Path, sent: Option<Sent>) -> PathBuf {
        let scan = replay_scan();
        let folder = history::save(root, &scan).unwrap();
        for name in ["a.osr", "b.osr"] {
            std::fs::write(root.join("osu/Data/r").join(name), replay_bytes()).unwrap();
        }
        if let Some(sent) = sent {
            history::remember(&folder, &sent).unwrap();
        }
        session.show_scan(0, Some(folder.clone()), &scan);
        folder
    }

    fn marks(session: &Session) -> Vec<i32> {
        use slint::Model;
        session.show_tab(Tab::Lost);
        (0..session.rows.row_count())
            .map(|i| session.rows.row_data(i).unwrap().replay)
            .collect()
    }

    fn titles(session: &Session) -> Vec<String> {
        use slint::Model;
        (0..session.rows.row_count())
            .map(|i| session.rows.row_data(i).unwrap().title.to_string())
            .collect()
    }

    #[test]
    fn the_scan_button_shows_a_short_date() {
        use crate::table::when_short;
        use jiff::tz::TimeZone;
        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        shown_replay_scan(&session, root.path(), None);
        assert_eq!(
            state.get_scan_date(),
            when_short(replay_scan().made_at, &TimeZone::system())
        );
    }

    #[test]
    fn searching_shows_only_the_matching_rows() {
        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        shown_replay_scan(&session, root.path(), None);
        session.show_tab(Tab::Lost);
        session.search_changed("Map 12");
        assert_eq!(titles(&session), ["Map 12"]);
        assert_eq!(state.get_search_label(), "1 found");
        assert_eq!(session.rows.source(0), Some(1));
        session.search_changed("zzz");
        assert!(titles(&session).is_empty());
        assert_eq!(state.get_search_label(), "nothing found");
        session.search_changed("");
        assert_eq!(titles(&session), ["Map 11", "Map 12"]);
        assert_eq!(state.get_search_label(), "");
    }

    #[test]
    fn sorting_keeps_the_found_rows() {
        let (_window, session, root) = keyless(650.0);
        shown_replay_scan(&session, root.path(), None);
        session.show_tab(Tab::Lost);
        session.search_changed("Map 1");
        assert_eq!(titles(&session), ["Map 11", "Map 12"]);
        session.sort_by(crate::table::Column::Pp);
        assert_eq!(titles(&session), ["Map 12", "Map 11"]);
        session.search_changed("Map 11");
        assert_eq!(titles(&session), ["Map 11"]);
    }

    #[test]
    fn a_shown_scan_marks_its_replays_and_sends_the_waiting_ones() {
        let (_window, session, root) = keyless(650.0);
        let received = record_calls(&session);
        let mut sent = Sent::new(&answer("public", "unverified"), &login().server);
        sent.replays.insert(0, "aa".into());
        sent.queued.insert(1);
        shown_replay_scan(&session, root.path(), Some(sent));
        assert_eq!(marks(&session), [4, 3]);
        assert_eq!(calls(&received, 2), ["tok list", "tok replay abc 1"]);
    }

    #[test]
    fn a_new_answer_keeps_the_replays_of_the_scan() {
        let (_window, session, root) = keyless(650.0);
        let _received = record_calls(&session);
        let mut sent = Sent::new(&answer("private", "unverified"), &login().server);
        sent.replays.insert(0, "aa".into());
        let folder = shown_replay_scan(&session, root.path(), Some(sent));
        session.answered(&folder, Ok(Reply::Sent(answer("public", "unverified"))));
        let kept = history::submission(&folder, &login().server).unwrap();
        assert_eq!(kept.visibility, "public");
        assert_eq!(kept.replays.get(&0).map(String::as_str), Some("aa"));
        assert!(kept.queued.is_empty());
    }

    #[test]
    fn waiting_replays_stay_queued_while_the_osu_folder_is_unknown() {
        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        let received = record_calls(&session);
        state.set_osu_dir("".into());
        let mut sent = Sent::new(&answer("public", "unverified"), &login().server);
        sent.queued.extend([0, 1]);
        let folder = shown_replay_scan(&session, root.path(), Some(sent));
        assert_eq!(calls(&received, 1), ["tok list"]);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let kept = history::submission(&folder, &login().server).unwrap();
        assert_eq!(kept.queued.into_iter().collect::<Vec<_>>(), [0, 1]);
    }

    #[test]
    fn a_replay_that_went_out_is_marked_at_once() {
        use osu_scans_app::replays::Change;
        let (_window, session, root) = keyless(650.0);
        let _received = record_calls(&session);
        let mut sent = Sent::new(&answer("public", "unverified"), &login().server);
        sent.queued.extend([0, 1]);
        let folder = shown_replay_scan(&session, root.path(), Some(sent));
        session.replay_changed(
            &folder,
            "abc",
            &Change::Shared {
                row: 0,
                sha256: "aa".into(),
            },
        );
        let kept = history::submission(&folder, &login().server).unwrap();
        assert_eq!(kept.replays.get(&0).map(String::as_str), Some("aa"));
        assert_eq!(kept.queued.into_iter().collect::<Vec<_>>(), [1]);
        assert_eq!(marks(&session), [4, 3]);
        session.replay_changed(&folder, "another", &Change::Dropped { row: 1 });
        let kept = history::submission(&folder, &login().server).unwrap();
        assert_eq!(kept.queued.into_iter().collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn a_share_turned_away_while_another_runs_starts_when_it_ends() {
        use std::sync::Arc;
        use std::sync::atomic::AtomicBool;
        let (_window, session, root) = keyless(650.0);
        let received = record_calls(&session);
        let other = root.path().join("other");
        *session.replays_running.borrow_mut() =
            Some((other.clone(), Arc::new(AtomicBool::new(false))));
        let mut sent = Sent::new(&answer("public", "unverified"), &login().server);
        sent.queued.insert(0);
        shown_replay_scan(&session, root.path(), Some(sent));
        assert_eq!(calls(&received, 1), ["tok list"]);
        session.replayed(&other, Ok(crate::send::Shared::default()));
        assert_eq!(calls(&received, 1), ["tok replay abc 0"]);
    }

    #[test]
    fn unpublishing_stops_only_that_scans_replays() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let (_window, session, root) = keyless(650.0);
        let _received = record_calls(&session);
        let mut sent = Sent::new(&answer("public", "unverified"), &login().server);
        sent.queued.extend([0, 1]);
        let folder = shown_replay_scan(&session, root.path(), Some(sent));
        let other = Arc::new(AtomicBool::new(false));
        *session.replays_running.borrow_mut() = Some((root.path().join("other"), other.clone()));
        session.answered(&folder, Ok(Reply::Sent(answer("private", "unverified"))));
        let kept = history::submission(&folder, &login().server).unwrap();
        assert!(kept.queued.is_empty());
        assert!(!other.load(Ordering::Relaxed));
        let stop = Arc::new(AtomicBool::new(false));
        *session.replays_running.borrow_mut() = Some((folder.clone(), stop.clone()));
        session.answered(&folder, Ok(Reply::Sent(answer("private", "unverified"))));
        assert!(stop.load(Ordering::Relaxed));
    }

    #[test]
    fn deleting_stops_that_scans_replays() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let (_window, session, root) = keyless(650.0);
        let _received = record_calls(&session);
        let mut sent = Sent::new(&answer("public", "unverified"), &login().server);
        sent.queued.insert(0);
        let folder = shown_replay_scan(&session, root.path(), Some(sent));
        let stop = Arc::new(AtomicBool::new(false));
        *session.replays_running.borrow_mut() = Some((folder.clone(), stop.clone()));
        session.answered(&folder, Ok(Reply::Deleted));
        assert!(stop.load(Ordering::Relaxed));
    }

    fn shown_scan(session: &Session, root: &Path, sent: Option<Submission>) -> PathBuf {
        let scan = saved_scan();
        let folder = history::save(root, &scan).unwrap();
        if let Some(sent) = sent {
            history::remember(&folder, &Sent::new(&sent, &login().server)).unwrap();
        }
        session.show_scan(0, Some(folder.clone()), &scan);
        folder
    }

    #[test]
    fn submitting_keeps_the_id_next_to_the_scan_and_shows_private() {
        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        let received = record_calls(&session);
        let folder = shown_scan(&session, root.path(), None);
        assert_eq!(state.get_sent_state(), "");
        session.submit_scan();
        assert!(state.get_sending());
        assert_eq!(calls(&received, 1), ["tok submit the shown scan"]);
        session.answered(&folder, Ok(Reply::Sent(answer("private", "unverified"))));
        assert!(!state.get_sending());
        assert_eq!(
            history::submission(&folder, &login().server),
            Some(Sent::new(&answer("private", "unverified"), &login().server))
        );
        assert_eq!(state.get_sent_state(), "Private");
        assert!(!state.get_sent_public());
    }

    #[test]
    fn with_own_keys_sending_is_off() {
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        state.set_own_keys(true);
        let received = record_calls(&session);
        shown_scan(&session, root.path(), None);
        session.submit_scan();
        assert!(!state.get_sending());
        assert_eq!(calls(&received, 0), Vec::<String>::new());
    }

    #[test]
    fn the_lost_tab_counts_plays_on_every_status() {
        use osu_scans_app::rows::{Hits, LostRow};
        use osu_scans_core::grade::Grade;
        use osu_scans_core::maps::MapStatus;
        let (window, session, root) = session(650.0);
        let state = window.global::<State>();
        let row = |beatmap_id: u32, status: MapStatus| LostRow {
            pp: 300.0,
            kept_pp: 150.0,
            counted_pp: None,
            score: 1_234_567,
            kept_score: 1_300_000,
            mods: "HD".into(),
            unix_time: 1_700_000_000,
            played: "2023-11-14 22:13".into(),
            status,
            beatmap_md5: format!("{beatmap_id:032x}"),
            beatmap_id: Some(beatmap_id),
            beatmapset_id: None,
            artist: "A".into(),
            title: format!("Map {beatmap_id}"),
            version: "x".into(),
            file: format!("{beatmap_id}.osr"),
            creator: "m".into(),
            hits: Hits {
                n300: 300,
                n100: 20,
                n50: 1,
                misses: 2,
            },
            accuracy: 96.5,
            grade: Grade::S,
            max_combo: 500,
        };
        let mut scan = saved_scan();
        scan.lost = vec![
            row(11, MapStatus::Ranked),
            row(12, MapStatus::Ranked),
            row(13, MapStatus::Loved),
        ];
        let folder = history::save(root.path(), &scan).unwrap();
        session.show_scan(0, Some(folder), &scan);
        assert_eq!(state.get_lost_count(), 3);
    }

    #[test]
    fn a_too_soon_answer_says_when() {
        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        let received = record_calls(&session);
        let folder = shown_scan(&session, root.path(), None);
        session.submit_scan();
        calls(&received, 1);
        session.answered(&folder, Err(ApiError::TooSoon { retry_after: 1790 }.into()));
        let said = "You can send five new scans an hour; try again in 30 min";
        assert!(state.get_copied());
        assert_eq!(state.get_copied_text(), said);
        assert_eq!(state.get_status(), said);
        assert!(!state.get_sending());
        assert_eq!(history::submission(&folder, &login().server), None);
    }

    #[test]
    fn an_expired_login_while_sending_returns_to_the_connect_card() {
        let _files = files();
        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        let received = record_calls(&session);
        let folder = shown_scan(&session, root.path(), None);
        session.submit_scan();
        calls(&received, 1);
        session.answered(&folder, Err(ApiError::LoginRequired.into()));
        assert!(!state.get_connected());
        assert_eq!(state.get_status(), LOGIN_EXPIRED);
        assert!(session.sending_login().is_none());
    }

    #[test]
    fn the_own_list_updates_the_shown_state_and_drops_a_deleted_scan() {
        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        let received = record_calls(&session);
        let folder = shown_scan(&session, root.path(), Some(answer("private", "unverified")));
        calls(&received, 1);
        let epoch = session.sent_epoch.get();
        let listed = SubmissionInfo {
            id: "abc".into(),
            made_at: 1_794_649_471,
            visibility: "public".into(),
            status: "verified".into(),
            lost_pp: Some(1.5),
        };
        session.listed(&folder, epoch, Ok(Reply::Listed(vec![listed])));
        assert_eq!(state.get_sent_state(), "Published \u{b7} verified");
        session.listed(&folder, epoch + 1, Ok(Reply::Listed(Vec::new())));
        assert_eq!(state.get_sent_state(), "Published \u{b7} verified");
        session.listed(&folder, epoch, Ok(Reply::Listed(Vec::new())));
        assert_eq!(state.get_sent_state(), "");
        assert_eq!(history::submission(&folder, &login().server), None);
    }

    #[test]
    fn a_scan_a_moderator_hid_or_rejected_is_marked_apart() {
        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        let received = record_calls(&session);
        let folder = shown_scan(&session, root.path(), Some(answer("private", "unverified")));
        calls(&received, 1);
        let epoch = session.sent_epoch.get();
        for (status, blocked) in [
            ("hidden", true),
            ("rejected", true),
            ("verified", false),
            ("unverified", false),
        ] {
            let listed = SubmissionInfo {
                id: "abc".into(),
                made_at: 1_794_649_471,
                visibility: "public".into(),
                status: status.into(),
                lost_pp: Some(1.5),
            };
            session.listed(&folder, epoch, Ok(Reply::Listed(vec![listed])));
            assert_eq!(state.get_sent_blocked(), blocked, "{status}");
        }
    }

    #[test]
    fn a_scan_gone_from_the_server_can_be_sent_again() {
        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        let received = record_calls(&session);
        let folder = shown_scan(&session, root.path(), Some(answer("private", "unverified")));
        session.send_about(Call::Publish);
        calls(&received, 2);
        session.answered(&folder, Err(ApiError::NotOnServer.into()));
        assert_eq!(state.get_sent_state(), "");
        assert_eq!(history::submission(&folder, &login().server), None);
        assert_eq!(
            state.get_copied_text(),
            "This scan is no longer on the osu!Scans server"
        );
    }

    fn finished_scan(session: &std::rc::Rc<Session>, root: &Path, lost: f64) -> PathBuf {
        let mut scan = saved_scan();
        scan.potential = Some(PotentialResult {
            current_pp: 8_557.4,
            potential_pp: 8_557.4 + lost,
            current_accuracy: 98.38,
            potential_accuracy: 97.95,
            global_rank: Some(14_856),
            lost_in_top: 3,
            extras_counted: false,
            rows: Vec::new(),
            online: Vec::new(),
            extras: Vec::new(),
        });
        let folder = history::save(root, &scan).unwrap();
        session.handle(Message::Finished(Box::new(Finished {
            scan,
            folder: folder.clone(),
        })));
        session.handle(Message::Refreshed(None));
        folder
    }

    fn last_log(session: &Session) -> String {
        session
            .log
            .row_data(session.log.row_count() - 1)
            .unwrap()
            .text
            .to_string()
    }

    #[test]
    fn a_follow_up_scan_keeps_restore_open_and_publishes_only_online() {
        let (window, session, root) = keyless(1600.0);
        let state = window.global::<State>();
        let received = record_calls(&session);
        state.set_feature(3);
        state.set_restored(true);
        state.set_restore_scan_done(false);
        state.set_restore_scanning(true);
        state.set_restore_complete(true);
        state.set_restore_added(7);
        begin(&session);
        finished_scan(&session, root.path(), 110.8);
        assert!(state.get_restored());
        assert!(!state.get_restore_scanning());
        assert!(state.get_restore_scan_done());
        assert_eq!(state.get_feature(), 3);
        assert_eq!(state.get_restore_added(), 7);
        assert_eq!(calls(&received, 1), ["tok submit the shown scan"]);
    }

    #[test]
    fn a_cancelled_follow_up_does_not_report_completion_or_publish() {
        let (window, session, _root) = keyless(650.0);
        let state = window.global::<State>();
        let received = record_calls(&session);
        state.set_feature(3);
        state.set_restored(true);
        state.set_restore_scanning(true);
        begin(&session);
        session.handle(Message::Cancelled);
        assert_eq!(state.get_feature(), 3);
        assert_eq!(state.get_restore_scan_result(), "Scan cancelled");
        assert!(!state.get_restore_scan_done());
        assert!(!state.get_restore_scanning());
        assert!(calls(&received, 0).is_empty());
    }

    #[test]
    fn offline_preview_never_queues_a_scan_for_publication() {
        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        state.set_offline_preview(true);
        let received = record_calls(&session);
        begin(&session);
        finished_scan(&session, root.path(), 110.8);
        assert!(calls(&received, 0).is_empty());
        assert!(!state.get_sending());
        assert!(state.get_sent_state().is_empty());
    }

    #[test]
    fn a_finished_scan_is_published_quietly() {
        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        let received = record_calls(&session);
        begin(&session);
        let folder = finished_scan(&session, root.path(), 110.8);
        assert_eq!(calls(&received, 1), ["tok submit the shown scan"]);
        session.answered(&folder, Ok(Reply::Sent(answer("private", "unverified"))));
        assert_eq!(calls(&received, 1), ["tok publish abc"]);
        session.answered(&folder, Ok(Reply::Sent(answer("public", "unverified"))));
        assert_eq!(state.get_sent_state(), "Published \u{b7} checking");
        assert!(!state.get_copied());
    }

    #[test]
    fn a_finished_scan_is_published_with_the_replays_and_pictures_of_its_top() {
        let (_window, session, root) = keyless(650.0);
        let received = record_calls(&session);
        let folder = shown_replay_scan(&session, root.path(), None);
        std::fs::write(folder.join(crate::share::render::LOST_FILE), png()).unwrap();
        std::fs::write(folder.join(crate::share::render::BADGE_FILE), png()).unwrap();
        session.shown_player.set(Some(login().osu_id));
        session.publish_after_scan();
        assert_eq!(calls(&received, 1), ["tok submit the shown scan"]);
        session.answered(&folder, Ok(Reply::Sent(answer("private", "unverified"))));
        assert_eq!(calls(&received, 1), ["tok publish abc"]);
        session.answered(&folder, Ok(Reply::Sent(answer("public", "unverified"))));
        let sent = history::submission(&folder, &login().server).unwrap();
        assert_eq!(sent.queued.into_iter().collect::<Vec<_>>(), [0, 1]);
        assert_eq!(
            calls(&received, 3),
            [
                "tok picture badge true",
                "tok picture lost true",
                "tok replay abc 0"
            ]
        );
    }

    fn scan_with_a_badge(session: &std::rc::Rc<Session>, root: &Path) -> PathBuf {
        let folder = shown_replay_scan(session, root, None);
        std::fs::write(folder.join(crate::share::render::BADGE_FILE), png()).unwrap();
        session.shown_player.set(Some(login().osu_id));
        session.publish_after_scan();
        folder
    }

    #[test]
    fn the_pictures_of_a_scan_the_server_did_not_take_stay_here() {
        let (_window, session, root) = keyless(650.0);
        let received = record_calls(&session);
        let folder = scan_with_a_badge(&session, root.path());
        assert_eq!(calls(&received, 1), ["tok submit the shown scan"]);
        session.answered(
            &folder,
            Err(ApiError::Server("the server is away".to_owned()).into()),
        );
        assert!(calls(&received, 0).is_empty());
        let folder = scan_with_a_badge(&session, root.path());
        assert_eq!(calls(&received, 1), ["tok submit the shown scan"]);
        session.answered(&folder, Ok(Reply::Sent(answer("private", "unverified"))));
        assert_eq!(calls(&received, 1), ["tok publish abc"]);
        session.answered(
            &folder,
            Err(ApiError::Server("the server is away".to_owned()).into()),
        );
        assert!(calls(&received, 0).is_empty());
        session.answered(&folder, Ok(Reply::Sent(answer("public", "unverified"))));
        assert!(
            calls(&received, 0).is_empty(),
            "a later publish is not the end of a scan"
        );
    }

    fn upload_of(folder: &str) -> Uploading {
        Uploading {
            folder: PathBuf::from(folder),
            quiet: false,
        }
    }

    fn no_pictures_after(before: impl Fn(&Session, &Path)) {
        let (_window, session, root) = keyless(650.0);
        let received = record_calls(&session);
        let folder = scan_with_a_badge(&session, root.path());
        assert_eq!(calls(&received, 1), ["tok submit the shown scan"]);
        before(&session, &folder);
        session.answered(&folder, Ok(Reply::Sent(answer("public", "unverified"))));
        std::thread::sleep(std::time::Duration::from_millis(200));
        let seen: Vec<String> = received
            .try_iter()
            .filter(|call| call.contains("picture"))
            .collect();
        assert!(seen.is_empty(), "{seen:?}");
    }

    #[test]
    fn no_pictures_go_up_while_others_do() {
        no_pictures_after(|session, _| {
            *session.uploading.borrow_mut() = Some(upload_of("/scans/1"));
        });
    }

    #[test]
    fn no_pictures_go_up_for_a_scan_kept_private() {
        no_pictures_after(|session, folder| {
            session.publish_next.set(false);
            session.answered(folder, Ok(Reply::Sent(answer("private", "unverified"))));
        });
    }

    #[test]
    fn no_pictures_go_up_for_the_answer_about_another_scan() {
        no_pictures_after(|session, folder| {
            let elsewhere = folder.with_file_name("2020-01-01_00-00-00Z");
            std::fs::create_dir(&elsewhere).unwrap();
            std::fs::write(elsewhere.join(crate::share::render::BADGE_FILE), png()).unwrap();
            session.answered(&elsewhere, Ok(Reply::Sent(answer("public", "unverified"))));
        });
    }

    #[test]
    fn the_pictures_of_another_players_scan_do_not_wait_for_it() {
        let (_window, session, root) = keyless(650.0);
        let _received = record_calls(&session);
        shown_replay_scan(&session, root.path(), None);
        session.shown_player.set(Some(login().osu_id + 1));
        session.publish_after_scan();
        assert!(session.pictures_next.borrow().is_none());
    }

    #[test]
    fn a_scan_that_could_not_be_sent_leaves_no_pictures_waiting() {
        let (window, session, root) = keyless(650.0);
        shown_replay_scan(&session, root.path(), None);
        session.shown_player.set(Some(login().osu_id));
        begin(&session);
        session.publish_after_scan();
        assert!(!window.global::<State>().get_sending());
        assert!(session.pictures_next.borrow().is_none());
    }

    #[test]
    fn the_pictures_of_a_scan_already_sent_go_up_at_once() {
        let (_window, session, root) = keyless(650.0);
        let received = record_calls(&session);
        let sent = history::Sent::new(&answer("public", "verified"), &login().server);
        let folder = shown_replay_scan(&session, root.path(), Some(sent));
        std::fs::write(folder.join(crate::share::render::BADGE_FILE), png()).unwrap();
        session.shown_player.set(Some(login().osu_id));
        assert_eq!(calls(&received, 1), ["tok list"]);
        session.publish_after_scan();
        assert_eq!(calls(&received, 1), ["tok picture badge true"]);
        session.uploading.take();
        session.shown_player.set(Some(login().osu_id + 1));
        session.publish_after_scan();
        assert!(calls(&received, 0).is_empty(), "another player's pictures");
    }

    #[test]
    fn the_link_is_not_copied_and_nothing_goes_up_twice_while_pictures_go_up() {
        let (window, session, root) = keyless(650.0);
        let received = record_calls(&session);
        let folder = scan_with_a_badge(&session, root.path());
        for path in shared(&session, root.path()) {
            std::fs::write(path, png()).unwrap();
        }
        session.send_pictures(&folder);
        assert!(calls(&received, 2).contains(&"tok picture badge true".to_owned()));
        session.copy_pictures_link();
        let state = window.global::<State>();
        assert_eq!(state.get_copied_text(), "The pictures are still uploading");
        assert!(calls(&received, 0).is_empty());
        assert_eq!(
            session.uploading.borrow().as_ref().unwrap().folder,
            folder,
            "the first upload goes on"
        );
    }

    #[test]
    fn pictures_that_go_up_with_the_scan_say_nothing_and_copy_nothing() {
        let (window, session, root) = keyless(650.0);
        let received = record_calls(&session);
        let folder = scan_with_a_badge(&session, root.path());
        session.send_pictures(&folder);
        assert!(calls(&received, 2).contains(&"tok picture badge true".to_owned()));
        let state = window.global::<State>();
        state.set_copied(false);
        session.uploaded_all(&[(
            "Badge",
            Ok(osu_api::Picture {
                url: "http://server/i/7/badge.webp".to_owned(),
                page: "http://server/pictures/7".to_owned(),
            }),
        )]);
        assert_eq!(state.get_pictures_label(), "Pictures uploaded");
        assert!(!state.get_copied(), "{}", state.get_copied_text());
        assert!(session.uploading.borrow().is_none());
    }

    #[test]
    fn the_pictures_belong_to_the_scan_that_was_sent_whatever_is_open_by_then() {
        let (_window, session, root) = keyless(650.0);
        let received = record_calls(&session);
        let folder = scan_with_a_badge(&session, root.path());
        assert_eq!(calls(&received, 1), ["tok submit the shown scan"]);
        session.answered(&folder, Ok(Reply::Sent(answer("private", "unverified"))));
        assert_eq!(calls(&received, 1), ["tok publish abc"]);
        let mut other = replay_scan();
        other.made_at += 60;
        let elsewhere = history::save(root.path(), &other).unwrap();
        session.show_scan(0, Some(elsewhere.clone()), &other);
        session.answered(&folder, Ok(Reply::Sent(answer("public", "unverified"))));
        let seen = calls(&received, 2);
        assert_eq!(seen[0], "tok picture badge true");
        session.uploaded_all(&[(
            "Badge",
            Ok(osu_api::Picture {
                url: "http://server/i/7/badge.webp".to_owned(),
                page: "http://server/pictures/7".to_owned(),
            }),
        )]);
        assert_eq!(
            session
                .pictures_page
                .borrow()
                .as_ref()
                .map(|(of, _)| of.clone()),
            Some(folder)
        );
    }

    #[test]
    fn an_earlier_login_sends_nothing_until_the_new_terms_are_agreed() {
        let _files = files();
        let (window, session, root) = keyless(650.0);
        session.settings.borrow_mut().terms_agreed = None;
        let state = window.global::<State>();
        let received = record_calls(&session);
        session.ask_terms_if_needed();
        assert!(state.get_terms_open());
        begin(&session);
        finished_scan(&session, root.path(), 110.8);
        assert_eq!(calls(&received, 0), Vec::<String>::new());
        state.invoke_agree_terms();
        assert!(!state.get_terms_open());
        assert_eq!(
            session.settings.borrow().terms_agreed.as_deref(),
            Some(setup::TERMS_VERSION)
        );
    }

    #[test]
    fn a_login_after_ticking_the_terms_keeps_the_agreement() {
        let _files = files();
        let (window, session, _root) = nobody(650.0);
        session.settings.borrow_mut().terms_agreed = None;
        let state = window.global::<State>();
        state.set_terms_ticked(true);
        session.login_finished(session.login_epoch.get(), Ok(login()));
        assert_eq!(
            session.settings.borrow().terms_agreed.as_deref(),
            Some(setup::TERMS_VERSION)
        );
        assert!(!state.get_terms_open());
        std::fs::remove_file(setup::session_file().unwrap()).unwrap();
    }

    #[test]
    fn the_scan_list_marks_published_scans_with_their_check_state() {
        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        let received = record_calls(&session);
        begin(&session);
        let folder = finished_scan(&session, root.path(), 110.8);
        calls(&received, 1);
        *session.entries.borrow_mut() = history::list(root.path());
        let marks = || state.get_scan_marks().iter().collect::<Vec<i32>>();
        session.answered(&folder, Ok(Reply::Sent(answer("private", "unverified"))));
        assert_eq!(marks(), [0]);
        session.answered(&folder, Ok(Reply::Sent(answer("public", "unverified"))));
        assert_eq!(marks(), [1]);
        session.answered(&folder, Ok(Reply::Sent(answer("public", "verified"))));
        assert_eq!(marks(), [2]);
        session.answered(&folder, Ok(Reply::Sent(answer("public", "hidden"))));
        assert_eq!(marks(), [3]);
        session.answered(&folder, Ok(Reply::Sent(answer("private", "hidden"))));
        assert_eq!(marks(), [0]);
    }

    #[test]
    fn the_log_is_one_selectable_text_kept_in_a_file() {
        let (window, session, _root) = session(650.0);
        let state = window.global::<State>();
        session.log("first line");
        session.log("second line");
        let text = state.get_log_text().to_string();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[lines.len() - 2].ends_with("] first line"), "{text}");
        assert!(lines[lines.len() - 1].ends_with("] second line"), "{text}");
        let saved = std::fs::read_to_string(setup::data_root().unwrap().join("log.txt")).unwrap();
        assert!(saved.contains("] first line\n"), "{saved}");
        for line in 0..crate::log::KEEP_LINES {
            session.log(&format!("line {line}"));
        }
        assert_eq!(session.log.row_count(), crate::log::KEEP_LINES);
        assert_eq!(state.get_log_text().lines().count(), crate::log::KEEP_LINES);
    }

    #[test]
    fn with_own_keys_a_finished_scan_stays_on_the_computer() {
        let (_window, session, root) = session(650.0);
        let received = record_calls(&session);
        begin(&session);
        finished_scan(&session, root.path(), 110.8);
        assert_eq!(calls(&received, 0), Vec::<String>::new());
    }

    #[test]
    fn a_refused_save_after_a_scan_only_goes_to_the_log() {
        let (window, session, root) = keyless(650.0);
        let state = window.global::<State>();
        let received = record_calls(&session);
        begin(&session);
        let folder = finished_scan(&session, root.path(), 110.8);
        calls(&received, 1);
        let status = state.get_status();
        session.answered(&folder, Err(ApiError::TooSoon { retry_after: 1790 }.into()));
        assert!(!state.get_copied());
        assert_eq!(state.get_status(), status);
        assert!(
            last_log(&session).starts_with("Could not save the scan to your profile"),
            "{}",
            last_log(&session)
        );
        assert_eq!(state.get_sent_state(), "");
    }

    #[test]
    fn deleting_a_sent_scan_says_its_server_copy_stays() {
        let _files = files();
        let (window, session, _root) = keyless(650.0);
        let state = window.global::<State>();
        let dir = history::scans_dir().unwrap();
        let mut older = saved_scan();
        older.made_at -= 600;
        let older = history::save(&dir, &older).unwrap();
        let newer = history::save(&dir, &saved_scan()).unwrap();
        history::remember(
            &older,
            &Sent::new(&answer("public", "unverified"), &login().server),
        )
        .unwrap();
        session.reload_scans(&dir);
        let index = session
            .entries
            .borrow()
            .iter()
            .position(|entry| entry.folder == older)
            .unwrap();
        session.ask_delete_scan(index);
        assert!(state.get_delete_confirm_open());
        assert!(
            state
                .get_delete_message()
                .starts_with("Delete the scan from ")
                && state.get_delete_message().ends_with('?')
                && state.get_delete_detail().contains("This can't be undone."),
            "{} {}",
            state.get_delete_message(),
            state.get_delete_detail()
        );
        assert!(
            state
                .get_delete_detail()
                .contains("Its page on the osu!Scans site stays"),
            "{}",
            state.get_delete_detail()
        );
        session.cancel_delete();
        session.ask_delete_older();
        assert!(
            state
                .get_delete_detail()
                .contains("1 of them stays on the osu!Scans site"),
            "{}",
            state.get_delete_detail()
        );
        session.cancel_delete();
        std::fs::remove_dir_all(older).unwrap();
        std::fs::remove_dir_all(newer).unwrap();
    }
}
