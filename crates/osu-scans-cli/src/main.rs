mod dump;
mod progress;
mod table;

use std::cmp::Reverse;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand, ValueEnum};
use osu_api::{Credentials, Http, Server, Submission, Transport};
use osu_scans_app::history::{self, SavedScan, Sent};
use osu_scans_app::keys;
use osu_scans_app::login;
use osu_scans_app::map_table;
use osu_scans_app::online::{Online, USER_AGENT};
use osu_scans_app::pipeline::{self, Api, Event, LazerFolder};
use osu_scans_app::replays;
use osu_scans_app::rows;
use osu_scans_app::session::{self, Session};
use osu_scans_app::setup;
use osu_scans_app::shared::{self, Shared};
use osu_scans_app::submission;
use osu_scans_app::timeline::Profile;
use osu_scans_app::timings::Timings;
use serde::Serialize;

use crate::dump::Dump;
use crate::progress::{Notes, Printer};

const OFFLINE_HINT: &str = "run without --offline";
const LOGIN_HINT: &str = "run `osu-scans login --agree` first";

#[derive(Parser)]
#[command(
    name = "osu-scans",
    version,
    about = "Find osu!stable plays that ScoreV1 overwrote and the pp they were worth",
    after_help = guide(),
    args_conflicts_with_subcommands = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    view: View,
    #[command(flatten)]
    source: Source,
}

#[derive(Args)]
struct Source {
    #[arg(
        long,
        help = "osu! folder; found automatically and remembered once given"
    )]
    osu_dir: Option<PathBuf>,
    #[arg(
        long,
        help = "osu!lazer data folder; found automatically and remembered once given"
    )]
    lazer_dir: Option<PathBuf>,
    #[arg(
        long,
        conflicts_with_all = ["lazer_dir", "client"],
        help = "Do not read the osu!lazer folder"
    )]
    no_lazer: bool,
    #[arg(
        long,
        value_enum,
        help = "Which osu! you play: stable, lazer or both; remembered once given, both by default"
    )]
    client: Option<ClientArg>,
    #[arg(
        long,
        help = "Player name; read from the osu! config, or from osu!lazer's settings, by default"
    )]
    player: Option<String>,
    #[arg(long, help = "Songs folder; read from the osu! config by default")]
    songs_dir: Option<PathBuf>,
    #[arg(
        long,
        help = "Do not go online: use only the map statuses saved earlier, without the profile"
    )]
    offline: bool,
    #[arg(long, hide = true)]
    server: Option<String>,
    #[arg(
        long,
        help = "Also find lost plays on maps missing from Songs by downloading them (slow the first time)"
    )]
    check_missing: bool,
    #[arg(long, help = "Print how long each step took")]
    timings: bool,
}

#[derive(Args)]
struct View {
    #[arg(long, hide = true)]
    maps: Option<PathBuf>,
    #[arg(long, help = "Also show plays on loved and unranked maps")]
    all: bool,
    #[arg(long, value_enum, default_value_t = SortBy::Pp, help = "Order of the table")]
    sort: SortBy,
    #[arg(long, default_value_t = 50, help = "Rows to show, 0 shows all")]
    limit: usize,
    #[arg(long, help = "Print JSON instead of a table")]
    json: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum ClientArg {
    Stable,
    Lazer,
    Both,
}

impl From<ClientArg> for setup::Client {
    fn from(client: ClientArg) -> Self {
        match client {
            ClientArg::Stable => setup::Client::Stable,
            ClientArg::Lazer => setup::Client::Lazer,
            ClientArg::Both => setup::Client::Both,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum SortBy {
    Pp,
    Date,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Show your top 200 as it would be if ScoreV1 had kept your best plays")]
    Potential {
        #[arg(long, hide = true)]
        maps: Option<PathBuf>,
        #[arg(long, default_value_t = 50, help = "Rows to show, 0 shows all")]
        limit: usize,
        #[arg(long, help = "Print JSON instead of a table")]
        json: bool,
        #[command(flatten)]
        source: Source,
    },
    #[command(
        about = "Scan and publish the scan, with the replays of the lost plays in your Potential Top, on the osu!Scans site"
    )]
    Submit {
        #[arg(long, hide = true)]
        replays_to: Option<PathBuf>,
        #[command(flatten)]
        source: Source,
    },
    #[command(
        about = "Log in with your osu! account in the browser to scan through the shared server"
    )]
    Login {
        #[arg(
            long,
            help = "Save the keys of your own osu! OAuth application instead"
        )]
        keys: bool,
        #[arg(
            long,
            help = "Agree to the terms: the scans you send, their pictures and lost replays are public on the osu!Scans site"
        )]
        agree: bool,
    },
    #[command(about = "Log out of osu! and delete the saved osu! OAuth keys")]
    Logout,
    #[command(about = "Send the replays that wait for your sent scans")]
    Replays {
        #[command(flatten)]
        source: Source,
    },
    #[command(
        about = "Dump every replay of the player with its beatmap and pp as JSON, for checks"
    )]
    Scan {
        #[arg(long, help = "Write the JSON to this file instead of standard output")]
        output: Option<PathBuf>,
        #[command(flatten)]
        source: Source,
    },
}

const EXAMPLES: [(&str, &str); 7] = [
    ("osu-scans", "lost plays on ranked maps"),
    (
        "osu-scans --all --sort date",
        "with loved and unranked maps, newest first",
    ),
    (
        "osu-scans --check-missing",
        "also maps that are no longer in Songs",
    ),
    (
        "osu-scans potential",
        "your top 200 with the lost plays put back",
    ),
    (
        "osu-scans login --agree",
        "agree to the terms and log in with osu!",
    ),
    ("osu-scans submit", "publish the scan in the Hall of Copium"),
    (
        "osu-scans login --keys",
        "use your own osu! API keys instead of the shared server",
    ),
];

fn guide() -> String {
    let mut text = String::from(
        "Without a command, lists your lost plays on ranked maps, best first.\n\nExamples:\n",
    );
    for (command, what) in EXAMPLES {
        text.push_str(&format!("  {command:<31}{what}\n"));
    }
    text.push_str("\nFiles:\n");
    let files = [
        ("settings", setup::config_file()),
        ("API keys", setup::credentials_file()),
        ("osu! login", setup::session_file()),
        ("map data", setup::maps_file()),
        ("map cache", setup::osu_cache_dir()),
    ];
    for (name, path) in files {
        let path = path.map_or_else(
            || "no folder found".to_owned(),
            |path| rows::printable(&path.display().to_string()),
        );
        text.push_str(&format!("  {name:<11}{path}\n"));
    }
    text.trim_end().to_owned()
}

#[derive(Serialize)]
struct PotentialReport<'a> {
    current_pp: f64,
    potential_pp: f64,
    current_accuracy: f64,
    potential_accuracy: f64,
    global_rank: Option<u32>,
    lost_in_top: usize,
    top: &'a [rows::PotentialRow],
}

#[derive(Serialize)]
struct LostReport<'a> {
    lost_total: usize,
    lost_ranked: usize,
    lost: &'a [rows::LostRow],
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    setup::move_earlier_folders();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {}", rows::printable(&format!("{err:#}")));
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    let mut timings = Timings::new();
    let mut printer = Printer::new();
    let notes = printer.notes();
    let mut events = |event| printer.handle(event);
    let (result, source) = match &cli.command {
        Some(Command::Scan { output, source }) => (
            dump_replays(source, output.as_deref(), &notes, &mut timings, &mut events),
            Some(source),
        ),
        Some(Command::Potential {
            maps,
            limit,
            json,
            source,
        }) => (
            show_potential(
                source,
                maps.as_deref(),
                (*limit, *json),
                &notes,
                &mut timings,
                &mut events,
            ),
            Some(source),
        ),
        Some(Command::Submit { replays_to, source }) => (
            submit(
                source,
                replays_to.as_deref(),
                &notes,
                &mut timings,
                &mut events,
            ),
            Some(source),
        ),
        Some(Command::Login { keys, agree }) => (
            if *keys {
                save_keys()
            } else {
                agree_first(*agree).and_then(|()| log_in())
            },
            None,
        ),
        Some(Command::Logout) => (logout(), None),
        Some(Command::Replays { source }) => (send_waiting_replays(source), Some(source)),
        None => (
            show_lost(&cli.source, &cli.view, &notes, &mut timings, &mut events),
            Some(&cli.source),
        ),
    };
    finish_run(
        &mut printer,
        &timings.report(),
        source.is_some_and(|source| source.timings),
    );
    result
}

fn finish_run(printer: &mut Printer, timings: &str, show_timings: bool) {
    printer.clear();
    if show_timings {
        eprintln!("{timings}");
    }
}

fn saved_keys() -> Option<Credentials> {
    keys::from_env().or_else(|| setup::credentials_file().and_then(|path| keys::load(&path)))
}

fn saved_session() -> Option<Session> {
    setup::session_file().and_then(|path| session::load(&path))
}

fn connect(source: &Source, notes: &Notes) -> (Option<Box<dyn Api>>, &'static str) {
    client(
        saved_keys(),
        saved_session(),
        source.offline,
        source.server.as_deref(),
        notes.clone(),
    )
}

fn client(
    keys: Option<Credentials>,
    session: Option<Session>,
    offline: bool,
    server: Option<&str>,
    notes: Notes,
) -> (Option<Box<dyn Api>>, &'static str) {
    if offline {
        return (None, OFFLINE_HINT);
    }
    if let (Some(keys), None) = (&keys, server) {
        return (Some(Box::new(Online::new(keys.clone()))), OFFLINE_HINT);
    }
    let base = server.map_or_else(shared::server_url, str::to_owned);
    let Some(session) = session.filter(|session| session.server == base.trim_end_matches('/'))
    else {
        return (None, LOGIN_HINT);
    };
    let api = Shared::at(&base)
        .with_session(&session.token)
        .on_wait(move |seconds, maps| notes.waiting(seconds, maps));
    (Some(Box::new(api)), OFFLINE_HINT)
}

fn table_for(source: &Source, events: &mut dyn FnMut(Event)) -> Option<PathBuf> {
    let path = map_table::table_file()?;
    if !source.offline
        && let Some(line) = map_table::note(&map_table::update(&path, pipeline::unix_now()))
    {
        events(Event::Log(line));
    }
    Some(path)
}

fn client_of(source: &Source) -> Result<setup::Client> {
    let client = match (source.client, source.no_lazer) {
        (Some(client), _) => setup::Client::from(client),
        (None, true) => setup::Client::Stable,
        (None, false) => setup::saved_client().unwrap_or(setup::Client::Both),
    };
    ensure!(
        client.reads_stable() || source.osu_dir.is_none(),
        "--osu-dir does not go with --client lazer"
    );
    ensure!(
        client.reads_lazer() || source.lazer_dir.is_none(),
        "--lazer-dir does not go with --client stable"
    );
    if source.client.is_some() {
        setup::remember_client(client)?;
    }
    Ok(client)
}

fn pipeline_source(source: &Source, maps: Option<&Path>) -> Result<pipeline::Source> {
    let client = client_of(source)?;
    Ok(pipeline::Source {
        osu_dir: source.osu_dir.clone(),
        stable: client.reads_stable(),
        lazer: match &source.lazer_dir {
            _ if !client.reads_lazer() => LazerFolder::Off,
            Some(dir) => LazerFolder::Dir(dir.clone()),
            None => LazerFolder::Auto,
        },
        player: source.player.clone(),
        songs_dir: source.songs_dir.clone(),
        check_missing: source.check_missing,
        maps: maps.map(Path::to_path_buf),
        stop_on_lookup_error: false,
        map_table: None,
    })
}

fn dump_replays(
    source: &Source,
    output: Option<&Path>,
    notes: &Notes,
    timings: &mut Timings,
    events: &mut dyn FnMut(Event),
) -> Result<()> {
    let (mut api, hint) = connect(source, notes);
    let read = pipeline::read(
        &pipeline_source(source, None)?,
        api.as_deref_mut().map(|api| api as &mut dyn Api),
        hint,
        timings,
        events,
    )?;
    let dump = Dump::new(&read.scan, read.pp_failed);
    eprintln!("{}", dump.stats);
    match output {
        Some(path) => {
            let file =
                File::create(path).with_context(|| format!("cannot create {}", path.display()))?;
            write_json(BufWriter::new(file), &dump)
        }
        None => write_json(io::stdout().lock(), &dump),
    }
}

fn show_lost(
    source: &Source,
    view: &View,
    notes: &Notes,
    timings: &mut Timings,
    events: &mut dyn FnMut(Event),
) -> Result<()> {
    let (mut api, hint) = connect(source, notes);
    let read = pipeline::read(
        &pipeline_source(source, view.maps.as_deref())?,
        api.as_deref_mut().map(|api| api as &mut dyn Api),
        hint,
        timings,
        events,
    )?;
    let mut catalog = pipeline::load_catalog(
        view.maps.as_deref(),
        &read,
        api.as_deref_mut().map(|api| api as &mut dyn Api),
        hint,
        pipeline::unix_now(),
        timings,
        events,
    )?;
    if let Some(api) = api.as_deref_mut().map(|api| api as &mut dyn Api) {
        pipeline::refresh_statuses(
            view.maps.as_deref(),
            &mut catalog,
            api,
            pipeline::unix_now(),
            timings,
            events,
        )?;
    }
    let scores = pipeline::find(&read.scan, &catalog, timings);
    let found = pipeline::lost(&read.scan, &scores, &catalog);
    let show_all = view.all || catalog.is_empty();
    let mut rows = found.rows;
    rows.retain(|row| show_all || row.status.gives_pp());
    if let SortBy::Date = view.sort {
        rows.sort_by_key(|row| Reverse(row.unix_time));
    }
    if view.json {
        return write_json(
            io::stdout().lock(),
            &LostReport {
                lost_total: found.total,
                lost_ranked: found.ranked,
                lost: &rows,
            },
        );
    }
    println!("{}", table::table(&rows, view.limit, show_all));
    if catalog.is_empty() {
        eprintln!("no map catalog yet: map statuses are unknown, so every map is shown");
    } else if view.all {
        eprintln!(
            "{} lost plays, {} of them on ranked maps",
            found.total, found.ranked
        );
    } else {
        eprintln!(
            "{} lost plays on ranked maps; {} with loved and unranked maps (--all)",
            found.ranked, found.total
        );
    }
    if let Some(reason) = history::zero_reason(
        found.total,
        found.ranked,
        show_all,
        Some(found.before_cutoff),
        None,
    ) {
        eprintln!("{reason}");
    }
    Ok(())
}

fn show_potential(
    source: &Source,
    maps: Option<&Path>,
    (limit, json): (usize, bool),
    notes: &Notes,
    timings: &mut Timings,
    events: &mut dyn FnMut(Event),
) -> Result<()> {
    let (api, hint) = connect(source, notes);
    let mut api = api.with_context(|| format!("the potential top needs the osu! API: {hint}"))?;
    let mut from = pipeline_source(source, maps)?;
    from.map_table = table_for(source, events);
    from.stop_on_lookup_error = true;
    let mut read = pipeline::read(
        &from,
        Some(api.as_mut() as &mut dyn Api),
        hint,
        timings,
        events,
    )?;
    let player = read
        .player
        .take()
        .context("the potential top needs the player's profile from the osu! API")?;
    let mut catalog = pipeline::load_catalog(
        maps,
        &read,
        Some(api.as_mut() as &mut dyn Api),
        hint,
        pipeline::unix_now(),
        timings,
        events,
    )?;
    pipeline::refresh_statuses(
        maps,
        &mut catalog,
        api.as_mut(),
        pipeline::unix_now(),
        timings,
        events,
    )?;
    let scores = pipeline::find(&read.scan, &catalog, timings);
    let result = pipeline::potential(
        api.as_mut(),
        &player,
        (&read.osu_dir, &read.scan.replays),
        &scores,
        &catalog,
        timings,
        events,
    )?;
    if json {
        write_json(
            io::stdout().lock(),
            &PotentialReport {
                current_pp: result.current_pp,
                potential_pp: result.potential_pp,
                current_accuracy: result.current_accuracy,
                potential_accuracy: result.potential_accuracy,
                global_rank: result.global_rank,
                lost_in_top: result.lost_in_top,
                top: &result.rows,
            },
        )?;
    } else {
        println!("{}", table::potential_table(&result.rows, limit));
    }
    eprintln!(
        "{} → {}pp ({:+.1}), {:.2}% → {:.2}% ({:+.2}%), {} lost plays in the top 200",
        rows::thousands(result.current_pp),
        rows::thousands(result.potential_pp),
        result.potential_pp - result.current_pp,
        result.current_accuracy,
        result.potential_accuracy,
        result.potential_accuracy - result.current_accuracy,
        result.lost_in_top
    );
    Ok(())
}

fn agree_first(agree: bool) -> Result<()> {
    ensure!(
        agree,
        "logging in with osu! needs your agreement to the terms ({}) and the privacy policy ({}): the scans you send, their pictures and lost replays are public on the osu!Scans site. Run `osu-scans login --agree` to agree",
        login::TERMS_URL,
        login::PRIVACY_URL
    );
    Ok(())
}

fn agreed(settings: &setup::Settings) -> Result<()> {
    ensure!(
        settings.terms_agreed.as_deref() == Some(setup::TERMS_VERSION),
        "sending a scan needs your agreement to the new terms: run `osu-scans login --agree`"
    );
    Ok(())
}

fn remember_agreement() -> Result<()> {
    let path = setup::config_file().context("cannot find a folder for the settings")?;
    let mut settings = setup::load_settings(&path);
    settings.terms_agreed = Some(setup::TERMS_VERSION.to_owned());
    setup::save_settings(&path, &settings)
}

fn submit(
    source: &Source,
    replays_to: Option<&Path>,
    notes: &Notes,
    timings: &mut Timings,
    events: &mut dyn FnMut(Event),
) -> Result<()> {
    ensure!(
        !source.offline,
        "sending a scan needs the osu!Scans server: {OFFLINE_HINT}"
    );
    let base = source.server.clone().unwrap_or_else(shared::server_url);
    let session = saved_session()
        .filter(|session| session.server == base.trim_end_matches('/'))
        .with_context(|| format!("sending a scan needs your osu! login: {LOGIN_HINT}"))?;
    agreed(
        &setup::config_file()
            .map(|path| setup::load_settings(&path))
            .unwrap_or_default(),
    )?;
    let scans_dir = history::scans_dir().context("cannot find a folder for the scans")?;
    let (api, hint) = connect(source, notes);
    let mut api = api.with_context(|| format!("sending a scan needs the osu! API: {hint}"))?;
    let mut from = pipeline_source(source, None)?;
    from.map_table = table_for(source, events);
    from.stop_on_lookup_error = true;
    let mut read = pipeline::read(
        &from,
        Some(api.as_mut() as &mut dyn Api),
        hint,
        timings,
        events,
    )?;
    let player = read
        .player
        .take()
        .context("sending a scan needs the player's profile from the osu! API")?;
    let mut catalog = pipeline::load_catalog(
        None,
        &read,
        Some(api.as_mut() as &mut dyn Api),
        hint,
        pipeline::unix_now(),
        timings,
        events,
    )?;
    pipeline::refresh_statuses(
        None,
        &mut catalog,
        api.as_mut(),
        pipeline::unix_now(),
        timings,
        events,
    )?;
    let scores = pipeline::find(&read.scan, &catalog, timings);
    let found = pipeline::lost(&read.scan, &scores, &catalog);
    let known = catalog.with_fallback(&read.local);
    let top = pipeline::potential_top(
        api.as_mut(),
        &player,
        (&read.osu_dir, &read.scan.replays),
        &scores,
        &known,
        timings,
        events,
    )?;
    let include_all =
        setup::config_file().is_some_and(|path| setup::load_settings(&path).include_all);
    let mut scan = pipeline::saved(&from, include_all, &player, found, top);
    scan.coverage = pipeline::coverage(&read.scan.replays, &player);
    let mut missing = osu_scans_core::missing::missing_sets(
        &read.scan.replays,
        &known,
        &read.osu_dir,
        &read.songs_dir,
    );
    map_table::name_sets(&mut missing, from.map_table.as_deref());
    scan.missing = Some(missing);
    scan.timeline = pipeline::history(
        &read.osu_dir,
        &read.scan.replays,
        Profile {
            rows: scan.online(),
            songs: &read.scan.beatmaps,
            playcounts: &player.playcounts,
        },
        &known,
        timings,
        events,
    );
    let folder = history::save(&scans_dir, &scan)?;
    let mut server = Server::new(Http::new(USER_AGENT), &base).with_session(&session.token);
    let (body, left_out) = submission::fitted(&scan)?;
    if left_out > 0 {
        eprintln!("{left_out} uncounted plays were left out to fit the 4 MB the server takes");
    }
    let mut sent = server.submit(&body)?;
    let mut record = Sent::new(&sent, server.base());
    history::remember(&folder, &record)?;
    let id = sent.id.clone();
    sent = server
        .publish(&id)
        .with_context(|| format!("scan {id} was sent but stays private"))?;
    record = record.answered(&sent);
    history::remember(&folder, &record)?;
    println!("sent scan {}: {}", sent.id, state(&sent));
    if let Some(reason) = scan.zero_reason() {
        eprintln!("{reason}");
    }
    record.queued.extend(replays::in_top(&scan));
    if let Some(path) = replays_to {
        history::remember(&folder, &record)?;
        return write_waiting(path, &folder, &record, &scan);
    }
    let folders = replays::ReplayFolders {
        stable: read.osu_dir.join("Data").join("r"),
        lazer: read.lazer_dir.clone(),
    };
    send_replays(&mut server, &folder, &mut record, &scan, &folders)?;
    if !record.queued.is_empty() {
        eprintln!(
            "{} replays wait; `osu-scans replays` or the window sends them later",
            record.queued.len()
        );
    }
    Ok(())
}

#[derive(Debug, PartialEq, Serialize)]
struct Waiting<'a> {
    id: &'a str,
    folder: String,
    replays: Vec<WaitingReplay<'a>>,
}

#[derive(Debug, PartialEq, Serialize)]
struct WaitingReplay<'a> {
    row: usize,
    file: &'a str,
}

fn waiting<'a>(folder: &Path, record: &'a Sent, scan: &'a SavedScan) -> Waiting<'a> {
    Waiting {
        id: &record.id,
        folder: folder.display().to_string(),
        replays: record
            .queued
            .iter()
            .filter_map(|&row| {
                scan.lost.get(row).map(|lost| WaitingReplay {
                    row,
                    file: &lost.file,
                })
            })
            .collect(),
    }
}

fn write_waiting(path: &Path, folder: &Path, record: &Sent, scan: &SavedScan) -> Result<()> {
    let file = File::create(path).with_context(|| format!("cannot write {}", path.display()))?;
    write_json(BufWriter::new(file), &waiting(folder, record, scan))
}

fn send_replays(
    server: &mut Server<Http>,
    folder: &Path,
    record: &mut Sent,
    scan: &SavedScan,
    folders: &replays::ReplayFolders,
) -> Result<()> {
    let mut upload = |id: &str, row: usize, bytes: &[u8]| server.upload_replay(id, row, bytes);
    replays::send_and_keep(
        &mut upload,
        folder,
        record,
        scan,
        folders,
        pipeline::unix_now(),
        &mut |outcome| eprintln!("{}", replays::describe(outcome, scan)),
    )
}

fn send_waiting_replays(source: &Source) -> Result<()> {
    ensure!(
        !source.offline,
        "sending replays needs the osu!Scans server: {OFFLINE_HINT}"
    );
    let base = source.server.clone().unwrap_or_else(shared::server_url);
    let session = saved_session()
        .filter(|session| session.server == base.trim_end_matches('/'))
        .with_context(|| format!("sending replays needs your osu! login: {LOGIN_HINT}"))?;
    let scans_dir = history::scans_dir().context("cannot find a folder for the scans")?;
    let client = client_of(source)?;
    let lazer = match &source.lazer_dir {
        _ if !client.reads_lazer() => None,
        Some(dir) => setup::resolve_lazer_dir(Some(dir))?,
        None => setup::resolve_lazer_dir(None).ok().flatten(),
    };
    let stable = if client.reads_stable() {
        match setup::resolve_osu_dir(source.osu_dir.as_deref()) {
            Ok(dir) => dir.join("Data").join("r"),
            Err(_) if source.osu_dir.is_none() && lazer.is_some() => PathBuf::new(),
            Err(error) => return Err(error),
        }
    } else {
        PathBuf::new()
    };
    let folders = replays::ReplayFolders { stable, lazer };
    let mut server = Server::new(Http::new(USER_AGENT), &base).with_session(&session.token);
    let mut waiting = 0;
    for entry in history::list(&scans_dir) {
        let Some(mut record) = history::submission(&entry.folder, server.base()) else {
            continue;
        };
        if record.queued.is_empty() {
            continue;
        }
        let scan = history::load(&entry.folder)?;
        send_replays(&mut server, &entry.folder, &mut record, &scan, &folders)?;
        waiting += record.queued.len();
    }
    match waiting {
        0 => println!("no replays wait"),
        count => println!("{count} replays still wait; run this again later"),
    }
    Ok(())
}

fn state(sent: &Submission) -> String {
    if sent.visibility == "public" {
        format!("published, {}", sent.status)
    } else {
        sent.visibility.clone()
    }
}

fn log_in() -> Result<()> {
    let path = setup::session_file().context("cannot find a folder for the settings")?;
    let server = Server::new(Http::new(USER_AGENT), &shared::server_url());
    let session = log_in_with(server, |url: &str| open::that_detached(url))?;
    session::save(&path, &session)?;
    remember_agreement()?;
    report_agreement(&session);
    eprintln!("logged in as {}", rows::printable(&session.username));
    Ok(())
}

fn report_agreement(session: &Session) {
    let mut server =
        Server::new(Http::new(USER_AGENT), &session.server).with_session(&session.token);
    if server.agree(setup::TERMS_VERSION).is_ok()
        && let Some(path) = setup::config_file()
    {
        let mut settings = setup::load_settings(&path);
        settings.terms_reported = Some(setup::TERMS_VERSION.to_owned());
        let _ = setup::save_settings(&path, &settings);
    }
}

fn log_in_with<T: Transport>(
    mut server: Server<T>,
    open: impl FnOnce(&str) -> io::Result<()> + Send + 'static,
) -> Result<Session> {
    let pending = login::begin(&server).context("cannot listen for the browser")?;
    eprintln!("{}", login_prompt(&pending.url));
    let url = pending.url.clone();
    thread::spawn(move || {
        if open(&url).is_err() {
            eprintln!("cannot open the browser; open the address above yourself");
        }
    });
    Ok(login::wait(&mut server, pending, login::LIMIT)?)
}

fn login_prompt(url: &str) -> String {
    format!(
        "You agreed to the terms ({}) and the privacy policy ({}): the scans you send, their pictures and lost replays are public on the osu!Scans site.\nLog in with osu! in the browser. If it does not open, go to:\n  {url}",
        login::TERMS_URL,
        login::PRIVACY_URL
    )
}

fn save_keys() -> Result<()> {
    let path = setup::credentials_file().context("cannot find a folder for the settings")?;
    eprintln!(
        "Create an OAuth application at https://osu.ppy.sh/home/account/edit (OAuth section, any name, callback URL http://localhost) and paste its keys."
    );
    eprint!("Client ID: ");
    io::stderr().flush()?;
    let mut client_id = String::new();
    io::stdin().read_line(&mut client_id)?;
    let client_secret = rpassword::prompt_password("Client secret: ")?;
    let credentials = Credentials {
        client_id: client_id.trim().to_owned(),
        client_secret: client_secret.trim().to_owned(),
    };
    ensure!(
        !credentials.client_id.is_empty() && !credentials.client_secret.is_empty(),
        "both the client ID and the client secret are needed"
    );
    Online::new(credentials.clone())
        .check()
        .context("the osu! API did not accept these keys")?;
    keys::save(&path, &credentials)?;
    eprintln!(
        "keys checked and saved to {}",
        rows::printable(&path.display().to_string())
    );
    Ok(())
}

fn logout() -> Result<()> {
    let keys_path = setup::credentials_file().context("cannot find a folder for the settings")?;
    let session_path = setup::session_file().context("cannot find a folder for the settings")?;
    if let Some(saved) = session::load(&session_path) {
        let revoked = Server::new(Http::new(USER_AGENT), &saved.server)
            .with_session(&saved.token)
            .logout();
        if let Err(error) = revoked {
            eprintln!(
                "cannot end the session on the server ({}); it expires by itself",
                rows::printable(&error.to_string())
            );
        }
    }
    let logged_out = session::delete(&session_path)?;
    if logged_out {
        eprintln!("logged out of osu!");
    }
    let keys_deleted = keys::delete(&keys_path)?;
    if keys_deleted {
        eprintln!(
            "keys deleted from {}",
            rows::printable(&keys_path.display().to_string())
        );
    }
    if !logged_out && !keys_deleted {
        eprintln!("not logged in and no saved keys");
    }
    Ok(())
}

fn write_json(mut writer: impl Write, value: &impl Serialize) -> Result<()> {
    serde_json::to_writer_pretty(&mut writer, value)?;
    writeln!(writer)?;
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use std::path::Path;

    use clap::{CommandFactory, Parser};
    use osu_api::{ApiError, Credentials, Response, Server, Submission, Transport};
    use osu_scans_app::history::{self, SavedScan, Sent};
    use osu_scans_app::session::Session;

    use super::{Cli, Command, LOGIN_HINT, OFFLINE_HINT, client, log_in_with, login_prompt};
    use crate::progress::Notes;

    #[test]
    fn arguments_are_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn submit_always_publishes_and_takes_no_flags_for_it() {
        assert!(Cli::try_parse_from(["osu-scans", "submit", "--publish"]).is_err());
        assert!(Cli::try_parse_from(["osu-scans", "submit", "--replays"]).is_err());
        let cli = Cli::try_parse_from(["osu-scans", "submit"]).unwrap();
        assert!(matches!(cli.command, Some(Command::Submit { .. })));
    }

    #[test]
    fn replays_to_is_a_hidden_submit_option() {
        let cli = Cli::try_parse_from(["osu-scans", "submit", "--replays-to", "w.json"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Command::Submit { replays_to: Some(ref path), .. }) if path == Path::new("w.json")
        ));
        let help = Cli::command()
            .find_subcommand_mut("submit")
            .unwrap()
            .render_help()
            .to_string();
        assert!(!help.contains("replays-to"), "{help}");
    }

    #[test]
    fn waiting_replays_name_their_rows_and_files() {
        let row = |file: &str| -> osu_scans_app::rows::LostRow {
            serde_json::from_value(serde_json::json!({
                "pp": 300.0, "kept_pp": 200.0, "counted_pp": null, "score": 2, "kept_score": 3,
                "mods": "HD", "unix_time": 1_600_000_000, "played": "2020-09-13 12:26",
                "status": "ranked", "beatmap_md5": "0b577cbe9bc774600d20cfa17c0aa94c",
                "beatmap_id": 11, "beatmapset_id": 12, "artist": "A", "title": "B",
                "version": "x", "file": file, "creator": "m",
                "hits": {"n300": 1, "n100": 0, "n50": 0, "misses": 0},
                "accuracy": 100.0, "grade": "X", "max_combo": 1
            }))
            .unwrap()
        };
        let scan: SavedScan = serde_json::from_value(serde_json::json!({
            "version": history::VERSION,
            "made_at": 1_790_000_000,
            "player_id": 7,
            "player_name": "Lemon",
            "include_all": true,
            "check_missing": false,
            "lost": [row("a.osr"), row("b.osr"), row("c.osr")],
            "lost_total": 3,
            "lost_ranked": 3,
            "potential": null
        }))
        .unwrap();
        let answer = Submission {
            id: "AAAAAAAAAAAAAAAAAAAAAA".into(),
            visibility: "public".into(),
            status: "unverified".into(),
        };
        let mut record = Sent::new(&answer, "http://api.scans");
        record.queued.extend([2, 0, 9]);
        let waiting = super::waiting(Path::new("/scans/1"), &record, &scan);
        assert_eq!(waiting.id, "AAAAAAAAAAAAAAAAAAAAAA");
        assert_eq!(waiting.folder, "/scans/1");
        assert_eq!(
            waiting.replays,
            [
                super::WaitingReplay {
                    row: 0,
                    file: "a.osr"
                },
                super::WaitingReplay {
                    row: 2,
                    file: "c.osr"
                },
            ]
        );
    }

    #[test]
    fn sending_waits_for_the_agreement_to_the_terms() {
        let mut settings = osu_scans_app::setup::Settings::default();
        let refused = super::agreed(&settings).unwrap_err().to_string();
        assert!(refused.contains("osu-scans login --agree"), "{refused}");
        settings.terms_agreed = Some(osu_scans_app::setup::TERMS_VERSION.to_owned());
        assert!(super::agreed(&settings).is_ok());
        let refused = super::agree_first(false).unwrap_err().to_string();
        assert!(refused.contains("--agree"), "{refused}");
        assert!(refused.contains("public"), "{refused}");
        assert!(super::agree_first(true).is_ok());
    }

    fn keys() -> Credentials {
        Credentials {
            client_id: "1".into(),
            client_secret: "x".into(),
        }
    }

    const SERVER: &str = "http://127.0.0.1:9";

    fn session() -> Session {
        Session {
            token: "t".into(),
            osu_id: 7,
            username: "p".into(),
            server: SERVER.into(),
        }
    }

    #[test]
    fn without_keys_or_session_nothing_is_asked_and_the_hint_says_to_log_in() {
        let (api, hint) = client(None, None, false, None, Notes::default());
        assert!(api.is_none());
        assert_eq!(hint, LOGIN_HINT);
    }

    #[test]
    fn a_saved_session_picks_the_shared_server() {
        let (api, _) = client(None, Some(session()), false, Some(SERVER), Notes::default());
        assert!(api.unwrap().shared());
    }

    #[test]
    fn a_session_from_another_server_is_not_used() {
        let elsewhere = Session {
            server: "https://elsewhere.test".into(),
            ..session()
        };
        let (api, hint) = client(None, Some(elsewhere), false, Some(SERVER), Notes::default());
        assert!(api.is_none());
        assert_eq!(hint, LOGIN_HINT);
    }

    #[test]
    fn keys_still_win_over_a_session() {
        let (own, _) = client(Some(keys()), Some(session()), false, None, Notes::default());
        assert!(!own.unwrap().shared());
        let server = Some(SERVER);
        let (shared, _) = client(
            Some(keys()),
            Some(session()),
            false,
            server,
            Notes::default(),
        );
        assert!(shared.unwrap().shared());
        let (none, hint) = client(Some(keys()), None, false, server, Notes::default());
        assert!(none.is_none());
        assert_eq!(hint, LOGIN_HINT);
    }

    #[test]
    fn offline_goes_nowhere() {
        for (keys, session) in [(Some(keys()), Some(session())), (None, None)] {
            let (api, hint) = client(keys, session, true, None, Notes::default());
            assert!(api.is_none());
            assert_eq!(hint, OFFLINE_HINT);
        }
    }

    struct Redeeming;

    impl Transport for Redeeming {
        fn post_form(&mut self, url: &str, _: &[(&str, &str)]) -> Result<Response, ApiError> {
            panic!("unexpected form to {url}")
        }

        fn get(&mut self, url: &str, _: &str) -> Result<Response, ApiError> {
            panic!("unexpected GET {url}")
        }

        fn delete(&mut self, url: &str, _: &str) -> Result<Response, ApiError> {
            panic!("unexpected DELETE {url}")
        }

        fn put(&mut self, url: &str, _: &[u8], _: &str) -> Result<Response, ApiError> {
            panic!("unexpected PUT {url}")
        }

        fn post_json(&mut self, url: &str, _: &[u8], _: &str) -> Result<Response, ApiError> {
            assert!(url.ends_with("/api/v1/auth/token"), "{url}");
            Ok(Response {
                status: 200,
                retry_after: None,
                body: br#"{"token":"t","osu_id":7,"username":"p"}"#.to_vec(),
            })
        }
    }

    #[test]
    fn the_login_waits_for_the_browser_even_while_the_opener_hangs() {
        let (stop, hang) = mpsc::channel::<()>();
        let opener = move |url: &str| {
            let port: u16 = url.rsplit("port=").next().unwrap().parse().unwrap();
            let challenge = url
                .split("challenge=")
                .nth(1)
                .unwrap()
                .split('&')
                .next()
                .unwrap()
                .to_owned();
            thread::spawn(move || {
                let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
                write!(
                    stream,
                    "GET /?code=abc&challenge={challenge} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n"
                )
                .unwrap();
                let mut reply = String::new();
                let _ = stream.read_to_string(&mut reply);
            });
            let _ = hang.recv();
            Ok(())
        };
        let (done, finished) = mpsc::channel();
        thread::spawn(move || {
            let result = log_in_with(Server::new(Redeeming, "https://api.test"), opener);
            let _ = done.send(
                result
                    .map(|session| session.osu_id)
                    .map_err(|error| error.to_string()),
            );
        });
        let outcome = finished.recv_timeout(Duration::from_secs(10));
        drop(stop);
        assert_eq!(outcome, Ok(Ok(7)), "the login waited for the opener");
    }

    #[test]
    fn the_login_prompt_names_the_terms_and_the_privacy_policy() {
        let prompt = login_prompt("http://127.0.0.1:1/start");
        assert!(prompt.contains("http://127.0.0.1:1/start"));
        assert!(prompt.contains("https://osu.scans.moe/terms"));
        assert!(prompt.contains("https://osu.scans.moe/privacy"));
    }

    #[test]
    fn login_keys_keeps_the_old_prompt() {
        let parsed = Cli::try_parse_from(["osu-scans", "login", "--keys"]).unwrap();
        assert!(matches!(
            parsed.command,
            Some(Command::Login { keys: true, .. })
        ));
        let parsed = Cli::try_parse_from(["osu-scans", "login", "--agree"]).unwrap();
        assert!(matches!(
            parsed.command,
            Some(Command::Login {
                keys: false,
                agree: true
            })
        ));
    }
}
