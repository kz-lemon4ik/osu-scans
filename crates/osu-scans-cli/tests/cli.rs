use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn osu_scans(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_osu-scans"))
        .args(args)
        .env("HOME", home)
        .env("USER", "osu-scans-test")
        .env_remove("APPDATA")
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env_remove("OSU_SCANS_CLIENT_ID")
        .env_remove("OSU_SCANS_CLIENT_SECRET")
        .env("OSU_SCANS_SERVER", "http://127.0.0.1:9")
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn osu_folder(home: &Path) -> PathBuf {
    let osu = home.join("osu!");
    fs::create_dir_all(osu.join("Data").join("r")).unwrap();
    fs::create_dir_all(osu.join("Songs")).unwrap();
    osu
}

fn save_keys(home: &Path) {
    let dir = home.join("config").join("osu-scans");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("credentials.json"),
        r#"{"client_id":"1","client_secret":"s"}"#,
    )
    .unwrap();
}

fn save_session(home: &Path, server: &str) {
    let dir = home.join("config").join("osu-scans");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("session.json"),
        format!(r#"{{"token":"t","osu_id":7,"username":"p","server":"{server}"}}"#),
    )
    .unwrap();
}

fn potential(home: &Path, extra: &[&str]) -> Output {
    let osu = osu_folder(home);
    let osu = osu.to_str().unwrap();
    let mut args = vec!["potential", "--osu-dir", osu, "--player", "p"];
    args.extend(extra);
    osu_scans(home, &args)
}

#[test]
fn help_says_what_the_bare_command_does_and_shows_examples() {
    let home = tempfile::tempdir().unwrap();
    let help = text(&osu_scans(home.path(), &["--help"]).stdout);
    assert!(help.contains("Without a command, lists your lost plays"));
    assert!(help.contains("osu-scans potential"));
}

#[test]
fn help_names_the_files_it_keeps() {
    let home = tempfile::tempdir().unwrap();
    let help = text(&osu_scans(home.path(), &["--help"]).stdout);
    let config = home.path().join("config").join("osu-scans");
    for file in [
        config.join("config.json"),
        config.join("credentials.json"),
        config.join("session.json"),
        home.path().join("data").join("osu-scans").join("maps.json"),
    ] {
        let file = file.display().to_string();
        assert!(help.contains(&file), "{file} is not in the help");
    }
}

#[test]
fn login_help_lists_no_scan_options() {
    let home = tempfile::tempdir().unwrap();
    let help = text(&osu_scans(home.path(), &["login", "--help"]).stdout);
    assert!(!help.contains("--osu-dir"));
    assert!(!help.contains("--check-missing"));
}

#[test]
fn potential_offline_with_saved_keys_says_to_drop_offline() {
    let home = tempfile::tempdir().unwrap();
    save_keys(home.path());
    let output = potential(home.path(), &["--offline"]);
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("run without --offline"));
}

#[test]
fn without_keys_or_session_the_cli_says_to_log_in() {
    let home = tempfile::tempdir().unwrap();
    let output = potential(home.path(), &[]);
    let log = text(&output.stderr);
    assert!(!output.status.success());
    assert!(log.contains("run `osu-scans login --agree` first"), "{log}");
}

#[test]
fn a_saved_session_picks_the_shared_server() {
    let home = tempfile::tempdir().unwrap();
    save_session(home.path(), "http://127.0.0.1:9");
    let output = potential(home.path(), &[]);
    let log = text(&output.stderr);
    assert!(!output.status.success());
    assert!(log.contains("cannot reach the osu!Scans server"), "{log}");
}

#[test]
fn a_failed_player_lookup_says_why_and_stops_at_once() {
    let home = tempfile::tempdir().unwrap();
    save_session(home.path(), "http://127.0.0.1:9");
    let output = potential(home.path(), &[]);
    let log = text(&output.stderr);
    assert!(!output.status.success());
    let last = log
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    assert!(last.contains("could not look the player p up"), "{log}");
    assert!(last.contains("cannot reach the osu!Scans server"), "{log}");
    assert!(!log.contains("needs the player's profile"), "{log}");
}

#[test]
fn a_session_from_another_server_is_not_sent() {
    let home = tempfile::tempdir().unwrap();
    save_session(home.path(), "https://elsewhere.test");
    let output = potential(home.path(), &[]);
    let log = text(&output.stderr);
    assert!(!output.status.success());
    assert!(log.contains("run `osu-scans login --agree` first"), "{log}");
}

fn submit(home: &Path, extra: &[&str]) -> Output {
    let osu = osu_folder(home);
    let osu = osu.to_str().unwrap();
    let mut args = vec!["submit", "--osu-dir", osu, "--player", "p"];
    args.extend(extra);
    osu_scans(home, &args)
}

#[test]
fn submit_without_a_session_says_to_log_in() {
    let home = tempfile::tempdir().unwrap();
    save_keys(home.path());
    let output = submit(home.path(), &[]);
    let log = text(&output.stderr);
    assert!(!output.status.success());
    assert!(log.contains("run `osu-scans login --agree` first"), "{log}");
    assert!(
        !home
            .path()
            .join("data")
            .join("osu-scans")
            .join("scans")
            .exists()
    );
}

fn replays(home: &Path) -> Output {
    let osu = osu_folder(home);
    osu_scans(home, &["replays", "--osu-dir", osu.to_str().unwrap()])
}

#[test]
fn replays_without_a_session_says_to_log_in() {
    let home = tempfile::tempdir().unwrap();
    let output = replays(home.path());
    let log = text(&output.stderr);
    assert!(!output.status.success());
    assert!(log.contains("run `osu-scans login --agree` first"), "{log}");
}

#[test]
fn replays_with_nothing_waiting_says_so() {
    let home = tempfile::tempdir().unwrap();
    save_session(home.path(), "http://127.0.0.1:9");
    let output = replays(home.path());
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stdout).trim(), "no replays wait");
}

#[test]
fn submit_offline_says_to_drop_offline() {
    let home = tempfile::tempdir().unwrap();
    save_session(home.path(), "http://127.0.0.1:9");
    let output = submit(home.path(), &["--offline"]);
    let log = text(&output.stderr);
    assert!(!output.status.success());
    assert!(log.contains("run without --offline"), "{log}");
}

#[test]
fn logout_deletes_the_session_and_the_keys() {
    let home = tempfile::tempdir().unwrap();
    save_keys(home.path());
    save_session(home.path(), "http://127.0.0.1:9");
    let output = osu_scans(home.path(), &["logout"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let dir = home.path().join("config").join("osu-scans");
    assert!(!dir.join("credentials.json").exists());
    assert!(!dir.join("session.json").exists());
}

#[test]
fn a_folder_without_replays_is_not_taken_for_osu() {
    let home = tempfile::tempdir().unwrap();
    let empty = home.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let output = osu_scans(
        home.path(),
        &["--offline", "--osu-dir", empty.to_str().unwrap()],
    );
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("is not an osu! folder"));
}

#[test]
fn an_empty_osu_folder_lists_no_lost_plays() {
    let home = tempfile::tempdir().unwrap();
    let osu = osu_folder(home.path());
    let output = osu_scans(
        home.path(),
        &[
            "--offline",
            "--timings",
            "--osu-dir",
            osu.to_str().unwrap(),
            "--player",
            "p",
        ],
    );
    assert!(output.status.success());
    let log = text(&output.stderr);
    assert!(log.contains("0 replays read"));
    assert!(log.contains("total"));
    assert!(
        log.contains(
            "No osu!stable replays from before 9 October 2024, when osu! stopped deleting beaten scores. osu!lazer never deleted any"
        ),
        "{log}"
    );
}

fn check_missing_offline(home: &Path) -> String {
    let osu = osu_folder(home);
    let output = osu_scans(
        home,
        &[
            "--offline",
            "--check-missing",
            "--osu-dir",
            osu.to_str().unwrap(),
            "--player",
            "p",
        ],
    );
    assert!(output.status.success());
    text(&output.stderr)
}

#[test]
fn check_offline_with_saved_keys_says_to_drop_offline_not_to_log_in() {
    let home = tempfile::tempdir().unwrap();
    save_keys(home.path());
    let log = check_missing_offline(home.path());
    assert!(
        log.contains("needs the osu! API: run without --offline"),
        "{log}"
    );
    assert!(!log.contains("login"), "{log}");
}

#[test]
fn check_offline_without_keys_says_to_drop_offline() {
    let home = tempfile::tempdir().unwrap();
    let log = check_missing_offline(home.path());
    assert!(
        log.contains("needs the osu! API: run without --offline"),
        "{log}"
    );
}

#[test]
fn the_first_start_moves_the_earlier_folders_with_everything_in_them() {
    let home = tempfile::tempdir().unwrap();
    for (kind, file) in [
        ("config", "config.json"),
        ("data", "maps.json"),
        ("cache", "history-pp.json"),
    ] {
        let earlier = home.path().join(kind).join("lost-scores");
        fs::create_dir_all(&earlier).unwrap();
        fs::write(earlier.join(file), "{}").unwrap();
    }
    osu_scans(home.path(), &["logout"]);
    for (kind, file) in [
        ("config", "config.json"),
        ("data", "maps.json"),
        ("cache", "history-pp.json"),
    ] {
        let folder = home.path().join(kind);
        assert!(folder.join("osu-scans").join(file).is_file(), "{kind}");
        assert!(!folder.join("lost-scores").exists(), "{kind}");
    }
}

#[test]
fn a_lazer_folder_given_by_a_relative_path_still_finds_its_maps() {
    let home = tempfile::tempdir().unwrap();
    let map = include_bytes!("../../osu-scans-core/tests/fixtures/sample.osu");
    let md5 = "0b577cbe9bc774600d20cfa17c0aa94c";
    let mut replay = vec![0];
    replay.extend(20_190_906i32.to_le_bytes());
    for text in [md5, "Lemon", "fedcba9876543210fedcba9876543210"] {
        replay.extend([0x0b, u8::try_from(text.len()).unwrap()]);
        replay.extend(text.as_bytes());
    }
    for count in [10u16, 0, 0, 0, 0, 0] {
        replay.extend(count.to_le_bytes());
    }
    replay.extend(1_000u32.to_le_bytes());
    replay.extend(10u16.to_le_bytes());
    replay.push(1);
    replay.extend(0u32.to_le_bytes());
    replay.push(0);
    replay.extend(638_657_110_200_000_000i64.to_le_bytes());
    replay.extend(0i32.to_le_bytes());
    replay.extend(0i64.to_le_bytes());
    let lazer = home.path().join("lazer");
    for (hash, data) in [("a".repeat(64), &replay[..]), ("b".repeat(64), &map[..])] {
        let folder = lazer.join("files").join(&hash[..1]).join(&hash[..2]);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(&hash), data).unwrap();
    }
    fs::write(lazer.join("client.realm"), b"realm").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_osu-scans"))
        .args([
            "scan",
            "--offline",
            "--lazer-dir",
            "lazer",
            "--player",
            "Lemon",
            "--output",
            "out.json",
        ])
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("USER", "osu-scans-test")
        .env_remove("APPDATA")
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_CACHE_HOME", home.path().join("cache"))
        .env("OSU_SCANS_SERVER", "http://127.0.0.1:9")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    let dump: serde_json::Value =
        serde_json::from_slice(&fs::read(home.path().join("out.json")).unwrap()).unwrap();
    assert_eq!(dump["stats"]["selected_with_beatmap"], 1);
    assert_eq!(dump["stats"]["pp_failed_beatmaps"], 0);
    let path = dump["replays"][0]["beatmap"]["path"].as_str().unwrap();
    assert!(Path::new(path).is_absolute(), "{path}");
    let nameless = Command::new(env!("CARGO_BIN_EXE_osu-scans"))
        .args([
            "scan",
            "--offline",
            "--lazer-dir",
            "lazer",
            "--output",
            "out.json",
        ])
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("USER", "osu-scans-test")
        .env_remove("APPDATA")
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_CACHE_HOME", home.path().join("cache"))
        .env("OSU_SCANS_SERVER", "http://127.0.0.1:9")
        .output()
        .unwrap();
    assert!(!nameless.status.success());
    let mixed = Command::new(env!("CARGO_BIN_EXE_osu-scans"))
        .args([
            "scan",
            "--offline",
            "--client",
            "lazer",
            "--osu-dir",
            "osu",
            "--output",
            "out.json",
        ])
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("USER", "osu-scans-test")
        .env_remove("APPDATA")
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_CACHE_HOME", home.path().join("cache"))
        .output()
        .unwrap();
    assert!(!mixed.status.success());
    assert!(
        text(&mixed.stderr).contains("--osu-dir does not go with --client lazer"),
        "{}",
        text(&mixed.stderr)
    );
    let saved =
        || fs::read_to_string(home.path().join("config/osu-scans/config.json")).unwrap_or_default();
    assert!(saved().contains("\"client\": null"), "{}", saved());
    let chosen = Command::new(env!("CARGO_BIN_EXE_osu-scans"))
        .args([
            "scan",
            "--offline",
            "--client",
            "lazer",
            "--lazer-dir",
            "lazer",
            "--player",
            "Lemon",
            "--output",
            "out.json",
        ])
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("USER", "osu-scans-test")
        .env_remove("APPDATA")
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env("XDG_CACHE_HOME", home.path().join("cache"))
        .env("OSU_SCANS_SERVER", "http://127.0.0.1:9")
        .output()
        .unwrap();
    assert!(chosen.status.success(), "{}", text(&chosen.stderr));
    assert!(saved().contains("\"client\": \"lazer\""), "{}", saved());
    assert!(
        text(&nameless.stderr)
            .contains("no player name in the osu!lazer settings, pass --player <name>"),
        "{}",
        text(&nameless.stderr)
    );
}
