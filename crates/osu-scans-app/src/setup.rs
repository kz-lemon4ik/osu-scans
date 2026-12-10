use std::env;
use std::fs;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use osu_scans_core::files::write_atomic;
use serde::{Deserialize, Serialize};

use crate::combined::Sources;

use crate::detect;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct UserConfig {
    pub usernames: Vec<String>,
    pub beatmap_directory: Option<String>,
}

pub const TERMS_VERSION: &str = "2026-12-01";
pub const SCORES_TO_SHOW: RangeInclusive<u16> = 1..=100;
const DEFAULT_SCORES_TO_SHOW: u16 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Client {
    Stable,
    Lazer,
    Both,
}

impl Client {
    pub fn reads_stable(self) -> bool {
        self != Client::Lazer
    }

    pub fn reads_lazer(self) -> bool {
        self != Client::Stable
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub osu_dir: Option<PathBuf>,
    pub lazer_dir: Option<PathBuf>,
    pub client: Option<Client>,
    pub player: Option<String>,
    pub include_all: bool,
    pub check_missing: bool,
    pub show_lost_in_top_image: bool,
    pub scores_to_show: u16,
    pub update_checked_at: Option<i64>,
    pub update_leftovers: Vec<PathBuf>,
    pub window_size: Option<(u32, u32)>,
    pub terms_agreed: Option<String>,
    pub terms_reported: Option<String>,
    pub strict_stars: bool,
    pub loved_stars: bool,
    pub unranked_stars: bool,
    pub unranked_top: Sources,
    pub version_seen: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            osu_dir: None,
            lazer_dir: None,
            client: None,
            player: None,
            include_all: false,
            check_missing: false,
            show_lost_in_top_image: false,
            scores_to_show: DEFAULT_SCORES_TO_SHOW,
            update_checked_at: None,
            update_leftovers: Vec::new(),
            window_size: None,
            terms_agreed: None,
            terms_reported: None,
            strict_stars: false,
            loved_stars: false,
            unranked_stars: false,
            unranked_top: Sources {
                loved: true,
                ..Sources::default()
            },
            version_seen: None,
        }
    }
}

pub fn scores_to_show_typed(text: &str) -> Option<u16> {
    let typed: i128 = text.trim().parse().ok()?;
    let low = i128::from(*SCORES_TO_SHOW.start());
    let high = i128::from(*SCORES_TO_SHOW.end());
    u16::try_from(typed.clamp(low, high)).ok()
}

pub fn parse_scores_to_show(text: &str) -> Option<u16> {
    text.trim()
        .parse()
        .ok()
        .filter(|count| SCORES_TO_SHOW.contains(count))
}

pub fn read_user_config(osu_dir: &Path) -> UserConfig {
    let mut config = UserConfig::default();
    let Ok(entries) = fs::read_dir(osu_dir) else {
        return config;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            name.starts_with("osu!.") && name.ends_with(".cfg") && name != "osu!.cfg"
        })
        .collect();
    files.sort();
    for path in files {
        let Ok(data) = fs::read(&path) else {
            continue;
        };
        for line in String::from_utf8_lossy(&data).lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            match key.trim() {
                "Username" if !config.usernames.iter().any(|known| known == value) => {
                    config.usernames.push(value.to_owned())
                }
                "BeatmapDirectory" if config.beatmap_directory.is_none() => {
                    config.beatmap_directory = Some(value.to_owned())
                }
                _ => {}
            }
        }
    }
    config
}

pub fn player(config: &UserConfig) -> Result<String> {
    match config.usernames.as_slice() {
        [name] => Ok(name.clone()),
        [] => bail!("no player name in the osu! config, pass --player <name>"),
        names => bail!(
            "several players in the osu! config ({}), pass --player <name>",
            names.join(", ")
        ),
    }
}

pub fn songs_dir(osu_dir: &Path, config: &UserConfig) -> Result<PathBuf> {
    let Some(value) = &config.beatmap_directory else {
        return Ok(osu_dir.join("Songs"));
    };
    let path = Path::new(value);
    if !path.is_absolute() {
        return Ok(osu_dir.join(path));
    }
    ensure!(
        path.is_dir(),
        "the Songs folder from the osu! config does not exist: {}, pass --songs-dir <path>",
        path.display()
    );
    Ok(path.to_path_buf())
}

pub fn load_settings(path: &Path) -> Settings {
    let mut settings: Settings = fs::read(path)
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default();
    settings.scores_to_show = settings
        .scores_to_show
        .clamp(*SCORES_TO_SHOW.start(), *SCORES_TO_SHOW.end());
    settings
}

pub fn save_settings(path: &Path, settings: &Settings) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create {}", parent.display()))?;
    }
    write_atomic(path, &serde_json::to_vec_pretty(settings)?)
        .with_context(|| format!("cannot write {}", path.display()))
}

pub fn saved_client() -> Option<Client> {
    config_file().and_then(|path| load_settings(&path).client)
}

pub fn remember_client(client: Client) -> Result<()> {
    let path = config_file().context("cannot find a folder for the settings")?;
    let mut settings = load_settings(&path);
    if settings.client == Some(client) {
        return Ok(());
    }
    settings.client = Some(client);
    save_settings(&path, &settings)
}

pub fn config_file() -> Option<PathBuf> {
    config_root().map(|dir| dir.join("config.json"))
}

pub fn credentials_file() -> Option<PathBuf> {
    config_root().map(|dir| dir.join("credentials.json"))
}

pub fn session_file() -> Option<PathBuf> {
    config_root().map(|dir| dir.join("session.json"))
}

pub fn cache_root() -> Option<PathBuf> {
    cache_home().map(|base| own_folder(&base))
}

fn cache_home() -> Option<PathBuf> {
    base_dir(&["XDG_CACHE_HOME", "LOCALAPPDATA"], ".cache")
}

fn config_home() -> Option<PathBuf> {
    base_dir(&["XDG_CONFIG_HOME", "APPDATA"], ".config")
}

fn config_root() -> Option<PathBuf> {
    config_home().map(|base| own_folder(&base))
}

pub fn data_root() -> Option<PathBuf> {
    data_home().map(|base| own_folder(&base))
}

pub fn osu_cache_dir() -> Option<PathBuf> {
    cache_root().map(|dir| dir.join("osu"))
}

pub fn maps_file() -> Option<PathBuf> {
    data_root().map(|dir| dir.join("maps.json"))
}

pub fn data_home() -> Option<PathBuf> {
    base_dir(&["XDG_DATA_HOME", "APPDATA"], ".local/share")
}

fn base_dir(vars: &[&str], home_fallback: &str) -> Option<PathBuf> {
    vars.iter()
        .find_map(|var| env::var_os(var).filter(|value| !value.is_empty()))
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(home_fallback)))
}

const FOLDER: &str = "osu-scans";
const EARLIER_FOLDER: &str = "lost-scores";

fn own_folder(base: &Path) -> PathBuf {
    let folder = base.join(FOLDER);
    let earlier = base.join(EARLIER_FOLDER);
    if !folder.exists() && earlier.is_dir() {
        earlier
    } else {
        folder
    }
}

fn move_earlier(base: &Path) {
    let earlier = base.join(EARLIER_FOLDER);
    if own_folder(base) == earlier {
        let _ = std::fs::rename(&earlier, base.join(FOLDER));
    }
}

pub fn move_earlier_folders() {
    for base in [config_home(), data_home(), cache_home()]
        .into_iter()
        .flatten()
    {
        move_earlier(&base);
    }
}

pub fn resolve_osu_dir(arg: Option<&Path>) -> Result<PathBuf> {
    let config = config_file();
    let mut settings = config.as_deref().map(load_settings).unwrap_or_default();
    let chosen = match arg {
        Some(dir) => {
            ensure!(
                detect::is_osu_dir(dir),
                "{} is not an osu! folder: there is no Data/r inside",
                dir.display()
            );
            dir.to_path_buf()
        }
        None => {
            if let Some(saved) = settings
                .osu_dir
                .clone()
                .filter(|dir| detect::is_osu_dir(dir))
            {
                return Ok(saved);
            }
            match detect::find_osu_dirs(&detect::candidates(&detect::Places::current())).as_slice()
            {
                [one] => one.clone(),
                [] => bail!(
                    "osu! folder not found, pass --osu-dir <path> (or --lazer-dir <path> for osu!lazer) once and it will be remembered"
                ),
                many => bail!(
                    "several osu! folders found, pick one with --osu-dir: {}",
                    many.iter()
                        .map(|dir| dir.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }
        }
    };
    if let Some(config) = &config
        && settings.osu_dir.as_deref() != Some(chosen.as_path())
    {
        settings.osu_dir = Some(chosen.clone());
        save_settings(config, &settings)?;
    }
    Ok(chosen)
}

pub fn resolve_lazer_dir(arg: Option<&Path>) -> Result<Option<PathBuf>> {
    let config = config_file();
    let mut settings = config.as_deref().map(load_settings).unwrap_or_default();
    let chosen = match arg {
        Some(dir) => detect::lazer_dir_of(dir).with_context(|| {
            format!(
                "{} is not an osu!lazer folder: there is no files folder and client.realm inside",
                dir.display()
            )
        })?,
        None => {
            if let Some(saved) = settings.lazer_dir.as_deref().and_then(detect::lazer_dir_of) {
                return Ok(Some(saved));
            }
            match detect::newest_lazer_dir(&detect::find_lazer_dirs(&detect::lazer_candidates(
                &detect::Places::current(),
            ))) {
                Some(dir) => dir,
                None => return Ok(None),
            }
        }
    };
    if let Some(config) = &config
        && settings.lazer_dir.as_deref() != Some(chosen.as_path())
    {
        settings.lazer_dir = Some(chosen.clone());
        save_settings(config, &settings)?;
    }
    Ok(Some(chosen))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{
        Settings, TERMS_VERSION, UserConfig, load_settings, move_earlier, own_folder,
        parse_scores_to_show, player, read_user_config, save_settings, scores_to_show_typed,
        songs_dir,
    };

    #[test]
    fn the_folder_of_the_earlier_name_moves_to_the_new_one_with_everything_in_it() {
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join("lost-scores");
        fs::create_dir_all(old.join("scans").join("one")).unwrap();
        fs::write(old.join("scans").join("one").join("scan.json"), "{}").unwrap();
        move_earlier(base.path());
        let folder = own_folder(base.path());
        assert_eq!(folder, base.path().join("osu-scans"));
        assert_eq!(
            fs::read_to_string(folder.join("scans").join("one").join("scan.json")).unwrap(),
            "{}"
        );
        assert!(!old.exists());
        move_earlier(base.path());
        assert_eq!(own_folder(base.path()), folder);
    }

    #[test]
    fn asking_where_the_folder_is_moves_and_makes_nothing() {
        let base = tempfile::tempdir().unwrap();
        assert_eq!(own_folder(base.path()), base.path().join("osu-scans"));
        assert!(fs::read_dir(base.path()).unwrap().next().is_none());
        let old = base.path().join("lost-scores");
        fs::create_dir(&old).unwrap();
        fs::write(old.join("config.json"), "kept").unwrap();
        assert_eq!(own_folder(base.path()), old);
        assert_eq!(fs::read_to_string(old.join("config.json")).unwrap(), "kept");
        assert!(!base.path().join("osu-scans").exists());
    }

    #[test]
    fn a_folder_of_the_new_name_is_never_replaced_by_the_earlier_one() {
        let base = tempfile::tempdir().unwrap();
        for (name, text) in [("lost-scores", "earlier"), ("osu-scans", "new")] {
            fs::create_dir(base.path().join(name)).unwrap();
            fs::write(base.path().join(name).join("config.json"), text).unwrap();
        }
        move_earlier(base.path());
        let folder = own_folder(base.path());
        assert_eq!(folder, base.path().join("osu-scans"));
        assert_eq!(
            fs::read_to_string(folder.join("config.json")).unwrap(),
            "new"
        );
        assert!(base.path().join("lost-scores").join("config.json").exists());
        fs::remove_file(folder.join("config.json")).unwrap();
        move_earlier(base.path());
        assert_eq!(own_folder(base.path()), folder);
        assert!(!folder.join("config.json").exists());
        assert!(base.path().join("lost-scores").join("config.json").exists());
    }

    #[test]
    fn without_an_earlier_folder_nothing_is_made() {
        let base = tempfile::tempdir().unwrap();
        fs::write(base.path().join("lost-scores"), "a program, not a folder").unwrap();
        move_earlier(base.path());
        assert_eq!(own_folder(base.path()), base.path().join("osu-scans"));
        assert!(!base.path().join("osu-scans").exists());
        assert!(base.path().join("lost-scores").is_file());
        let missing = base.path().join("missing");
        move_earlier(&missing);
        assert_eq!(own_folder(&missing), missing.join("osu-scans"));
        assert!(!missing.exists());
    }

    #[cfg(unix)]
    #[test]
    fn an_earlier_folder_that_cannot_be_moved_stays_in_use() {
        use std::os::unix::fs::PermissionsExt;
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join("lost-scores");
        fs::create_dir(&old).unwrap();
        fs::set_permissions(base.path(), fs::Permissions::from_mode(0o555)).unwrap();
        move_earlier(base.path());
        let folder = own_folder(base.path());
        fs::set_permissions(base.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(folder, old);
        assert!(old.is_dir());
        move_earlier(base.path());
        assert_eq!(own_folder(base.path()), base.path().join("osu-scans"));
    }

    #[test]
    fn many_starts_at_once_agree_on_the_folder() {
        const STARTS: usize = 16;
        for _ in 0..200 {
            let base = tempfile::tempdir().unwrap();
            let old = base.path().join("lost-scores");
            fs::create_dir(&old).unwrap();
            fs::write(old.join("config.json"), "kept").unwrap();
            let together = std::sync::Barrier::new(STARTS);
            let folders: Vec<_> = std::thread::scope(|scope| {
                let starts: Vec<_> = (0..STARTS)
                    .map(|_| {
                        scope.spawn(|| {
                            together.wait();
                            move_earlier(base.path());
                            own_folder(base.path())
                        })
                    })
                    .collect();
                starts
                    .into_iter()
                    .map(|start| start.join().unwrap())
                    .collect()
            });
            for folder in folders {
                assert_eq!(folder, base.path().join("osu-scans"));
            }
            assert_eq!(
                fs::read_to_string(base.path().join("osu-scans").join("config.json")).unwrap(),
                "kept"
            );
        }
    }

    #[test]
    fn out_of_range_scores_to_show_are_clamped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        for (stored, expected) in [
            (0, 1),
            (101, 100),
            (5000, 100),
            (65535, 100),
            (100, 100),
            (42, 42),
        ] {
            fs::write(&path, format!(r#"{{"scores_to_show":{stored}}}"#)).unwrap();
            assert_eq!(load_settings(&path).scores_to_show, expected);
        }
    }

    #[test]
    fn the_terms_answer_is_off_until_stored_and_old_answers_are_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(
            &path,
            r#"{"scores_to_show":5,"catbox_confirmed":true,"pictures_confirmed":true}"#,
        )
        .unwrap();
        let mut settings = load_settings(&path);
        assert_eq!(settings.scores_to_show, 5);
        assert_eq!(settings.terms_agreed, None);
        settings.terms_agreed = Some(TERMS_VERSION.to_owned());
        save_settings(&path, &settings).unwrap();
        let stored = fs::read_to_string(&path).unwrap();
        assert!(!stored.contains("confirmed"), "{stored}");
        assert_eq!(
            load_settings(&path).terms_agreed.as_deref(),
            Some(TERMS_VERSION)
        );
    }

    #[test]
    fn user_config_gives_player_and_songs_folder() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("osu!.cfg"), "Username = NotThisOne\r\n").unwrap();
        fs::write(
            dir.path().join("osu!.Bob.cfg"),
            "Username = Lemon\r\nPassword = hidden\r\nBeatmapDirectory = Maps\r\n",
        )
        .unwrap();
        let config = read_user_config(dir.path());
        assert_eq!(
            config,
            UserConfig {
                usernames: vec!["Lemon".into()],
                beatmap_directory: Some("Maps".into()),
            }
        );
        assert_eq!(player(&config).unwrap(), "Lemon");
        assert_eq!(
            songs_dir(dir.path(), &config).unwrap(),
            dir.path().join("Maps")
        );
    }

    #[test]
    fn songs_default_to_the_songs_folder() {
        let dir = tempfile::tempdir().unwrap();
        let config = read_user_config(dir.path());
        assert_eq!(
            songs_dir(dir.path(), &config).unwrap(),
            dir.path().join("Songs")
        );
    }

    #[test]
    fn missing_or_ambiguous_username_is_an_error() {
        assert!(player(&UserConfig::default()).is_err());
        let two = UserConfig {
            usernames: vec!["A".into(), "B".into()],
            beatmap_directory: None,
        };
        assert!(player(&two).is_err());
    }

    #[test]
    fn absolute_songs_folder_that_does_not_exist_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let config = UserConfig {
            usernames: vec![],
            beatmap_directory: Some(dir.path().join("gone").display().to_string()),
        };
        assert!(songs_dir(dir.path(), &config).is_err());
    }

    #[test]
    fn settings_survive_a_round_trip_and_default_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("config.json");
        assert_eq!(load_settings(&path), Settings::default());
        let settings = Settings {
            osu_dir: Some(dir.path().join("osu!")),
            player: Some("Lemon".into()),
            include_all: true,
            scores_to_show: 25,
            window_size: Some((1_480, 900)),
            unranked_top: crate::combined::Sources {
                practice: true,
                lost: true,
                ..crate::combined::Sources::default()
            },
            ..Settings::default()
        };
        save_settings(&path, &settings).unwrap();
        assert_eq!(load_settings(&path), settings);
    }

    #[test]
    fn old_config_files_load_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, r#"{"osu_dir":"/x"}"#).unwrap();
        let settings = load_settings(&path);
        assert_eq!(settings.osu_dir, Some("/x".into()));
        assert_eq!(settings.scores_to_show, 10);
        assert!(
            !settings.include_all && !settings.check_missing && !settings.show_lost_in_top_image
        );
        assert_eq!(
            settings.unranked_top,
            crate::combined::Sources {
                loved: true,
                ..crate::combined::Sources::default()
            }
        );
    }

    #[test]
    fn typed_scores_to_show_snap_to_the_nearest_limit() {
        for (text, expected) in [
            ("101", Some(100)),
            ("250", Some(100)),
            ("99999999999", Some(100)),
            ("0", Some(1)),
            ("-3", Some(1)),
            (" 25 ", Some(25)),
            ("abc", None),
            ("", None),
        ] {
            assert_eq!(scores_to_show_typed(text), expected, "{text:?}");
        }
    }

    #[test]
    fn plays_in_pictures_accept_1_to_100_only() {
        for text in ["0", "101", "250", "abc", ""] {
            assert_eq!(parse_scores_to_show(text), None, "{text:?}");
        }
        assert_eq!(parse_scores_to_show(" 25 "), Some(25));
        assert_eq!(parse_scores_to_show("100"), Some(100));
        assert_eq!(parse_scores_to_show("1"), Some(1));
    }
}
