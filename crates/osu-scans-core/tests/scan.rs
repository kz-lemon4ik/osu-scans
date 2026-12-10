mod common;

use std::fs;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use common::{Replay, TICKS, write};
use osu_scans_core::{Folders, Scan, Stage, scan, scan_folders, scan_with};
use tempfile::TempDir;

const RELAX: u32 = 128;
const BEATMAP_X: &[u8] = b"osu file format v14\r\n\r\n[Metadata]\r\nTitle:B\r\nArtist:A\r\nCreator:m\r\nVersion:x\r\nBeatmapID:11\r\nBeatmapSetID:1\r\n";
const BEATMAP_X_MD5: &str = "de7522578ee5be024c63a06eba14e2f6";
const BEATMAP_X_PATH: &str = "Songs/1 A - B/A - B (m) [x].osu";
const BEATMAP_Y: &[u8] = b"osu file format v14\r\n\r\n[Metadata]\r\nTitle:D\r\nArtist:C\r\nCreator:m\r\nVersion:y\r\nBeatmapID:22\r\nBeatmapSetID:2\r\n";
const MISSING_MD5: &str = "ffffffffffffffffffffffffffffffff";

fn replay(mode: u8, player: &str, beatmap_md5: &str, mods: u32, ticks: i64) -> Vec<u8> {
    Replay {
        mode,
        player,
        beatmap_md5,
        counts: [300, 20, 1, 2],
        max_combo: 500,
        mods,
        ticks,
    }
    .bytes()
}

fn osu_folder() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, BEATMAP_X_PATH, BEATMAP_X);
    write(root, "Songs/2 C - D/C - D (m) [y].osu", BEATMAP_Y);
    write(root, "Songs/2 C - D/audio.mp3", b"ID3");
    write(
        root,
        "Data/r/a.osr",
        &replay(0, "Lemon", BEATMAP_X_MD5, 0, TICKS + 2),
    );
    write(
        root,
        "Data/r/b.osr",
        &replay(0, " lemon ", MISSING_MD5, 0, TICKS + 1),
    );
    write(
        root,
        "Data/r/c.osr",
        &replay(0, "Someone", BEATMAP_X_MD5, 0, TICKS),
    );
    write(
        root,
        "Data/r/d.osr",
        &replay(1, "Lemon", BEATMAP_X_MD5, 0, TICKS),
    );
    write(
        root,
        "Data/r/e.osr",
        &replay(0, "Lemon", BEATMAP_X_MD5, RELAX, TICKS),
    );
    write(root, "Data/r/f.osr", b"not a replay");
    write(root, "Data/r/notes.txt", b"");
    dir
}

fn beatmap_paths(report: &Scan) -> Vec<Option<&Path>> {
    report
        .replays
        .iter()
        .map(|replay| replay.beatmap.as_ref().map(|b| b.path.as_path()))
        .collect()
}

#[test]
fn selects_the_players_standard_replays_in_time_order() {
    let dir = osu_folder();
    let report = scan(dir.path(), &dir.path().join("Songs"), &["LEMON".into()]).unwrap();
    let files: Vec<_> = report
        .replays
        .iter()
        .map(|r| r.file_name.as_str())
        .collect();
    assert_eq!(files, ["b.osr", "a.osr"]);
    assert_eq!(
        beatmap_paths(&report),
        [None, Some(Path::new(BEATMAP_X_PATH))]
    );
}

#[test]
fn counts_every_skipped_replay() {
    let dir = osu_folder();
    let report = scan(dir.path(), &dir.path().join("Songs"), &["Lemon".into()]).unwrap();
    let unreadable: Vec<_> = report
        .unreadable_replays
        .iter()
        .map(|r| r.file_name.as_str())
        .collect();
    assert_eq!(unreadable, ["f.osr"]);
    assert_eq!(
        (
            report.replay_files,
            report.other_mode,
            report.other_player,
            report.unranked_mods
        ),
        (6, 1, 1, 1)
    );
    assert_eq!((report.beatmap_files, report.unreadable_beatmaps), (2, 0));
}

#[test]
fn a_play_whose_life_ran_out_and_that_never_reached_osu_is_left_out_as_failed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, BEATMAP_X_PATH, BEATMAP_X);
    let life = "0|1,2000|0.55,4000|0,6000|0.6,";
    let play = |mods: u32, ticks: i64| Replay {
        mode: 0,
        player: "Lemon",
        beatmap_md5: BEATMAP_X_MD5,
        counts: [300, 20, 1, 60],
        max_combo: 120,
        mods,
        ticks,
    };
    write(
        root,
        "Data/r/failed.osr",
        &play(0, TICKS).bytes_with(life, Some(0)),
    );
    write(
        root,
        "Data/r/no-fail.osr",
        &play(1, TICKS + 1).bytes_with(life, Some(0)),
    );
    write(
        root,
        "Data/r/sent.osr",
        &play(0, TICKS + 2).bytes_with(life, Some(4_700_000_242)),
    );
    write(
        root,
        "Data/r/close.osr",
        &play(0, TICKS + 3).bytes_with("0|1,2000|0.01,", Some(0)),
    );
    let report = scan(root, &root.join("Songs"), &["Lemon".into()]).unwrap();
    let kept: Vec<_> = report
        .replays
        .iter()
        .map(|replay| replay.file_name.as_str())
        .collect();
    assert_eq!(kept, ["no-fail.osr", "sent.osr", "close.osr"]);
    assert_eq!(report.failed, 1);
}

#[test]
fn a_play_numbered_by_another_server_is_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, BEATMAP_X_PATH, BEATMAP_X);
    for (file, ticks, id) in [
        ("elsewhere.osr", TICKS + 20, Some(85_412_347)),
        ("osu.osr", TICKS + 21, Some(4_700_000_242)),
        ("local.osr", TICKS + 22, Some(0)),
        ("unsaid.osr", TICKS + 23, None),
    ] {
        write(
            root,
            &format!("Data/r/{file}"),
            &Replay {
                mode: 0,
                player: "Lemon",
                beatmap_md5: BEATMAP_X_MD5,
                counts: [300, 20, 1, 60],
                max_combo: 120,
                mods: 0,
                ticks,
            }
            .bytes_with("", id),
        );
    }
    let report = scan(root, &root.join("Songs"), &["Lemon".into()]).unwrap();
    let kept: Vec<_> = report
        .replays
        .iter()
        .map(|replay| replay.file_name.as_str())
        .collect();
    assert_eq!(kept, ["osu.osr", "local.osr", "unsaid.osr"]);
    assert_eq!(report.other_server, 1);
}

#[test]
fn a_replay_that_reached_osu_knows_the_page_of_its_score() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, BEATMAP_X_PATH, BEATMAP_X);
    for (file, ticks, id) in [
        ("sent.osr", TICKS + 10, Some(4_973_600_436)),
        ("passing.osr", TICKS + 14, Some(24_931_882_784)),
        ("local.osr", TICKS + 11, Some(0)),
        ("exported.osr", TICKS + 12, Some(-1)),
        ("short.osr", TICKS + 13, None),
    ] {
        write(
            root,
            &format!("Data/r/{file}"),
            &Replay {
                mode: 0,
                player: "Player",
                beatmap_md5: BEATMAP_X_MD5,
                counts: [100, 0, 0, 0],
                max_combo: 100,
                mods: 0,
                ticks,
            }
            .bytes_with("", id),
        );
    }
    let report = scan(root, &root.join("Songs"), &["Player".into()]).unwrap();
    let page = |file: &str| {
        report
            .replays
            .iter()
            .find(|replay| replay.file_name == file)
            .unwrap()
            .score_page
            .clone()
    };
    assert_eq!(page("sent.osr").as_deref(), Some("osu/4973600436"));
    assert_eq!(page("passing.osr"), None);
    assert_eq!(page("local.osr"), None);
    assert_eq!(page("exported.osr"), None);
    assert_eq!(page("short.osr"), None);
}

#[test]
fn found_beatmap_carries_its_metadata() {
    let dir = osu_folder();
    let report = scan(dir.path(), &dir.path().join("Songs"), &["Lemon".into()]).unwrap();
    let beatmap = report
        .replays
        .iter()
        .find_map(|r| r.beatmap.as_ref())
        .unwrap();
    assert_eq!(
        (beatmap.metadata.title.as_str(), beatmap.metadata.beatmap_id),
        ("B", Some(11))
    );
}

#[test]
fn the_scan_keeps_every_beatmap_of_songs_by_md5() {
    let dir = osu_folder();
    let report = scan(dir.path(), &dir.path().join("Songs"), &["Lemon".into()]).unwrap();
    assert_eq!(report.beatmaps.len(), 2);
    let unplayed = report
        .beatmaps
        .values()
        .find(|beatmap| beatmap.metadata.title == "D")
        .expect("the map nobody played is indexed too");
    assert!(unplayed.path.ends_with("C - D (m) [y].osu"));
}

#[test]
fn duplicate_beatmaps_resolve_to_the_smallest_path() {
    for (copy, expected) in [
        ("Songs/0 copy/x.osu", "Songs/0 copy/x.osu"),
        ("Songs/9 copy/x.osu", BEATMAP_X_PATH),
    ] {
        let dir = osu_folder();
        write(dir.path(), copy, BEATMAP_X);
        let report = scan(dir.path(), &dir.path().join("Songs"), &["Lemon".into()]).unwrap();
        assert_eq!(
            beatmap_paths(&report),
            [None, Some(Path::new(expected))],
            "{copy}"
        );
        assert_eq!(report.beatmap_files, 3);
    }
}

#[test]
fn missing_game_folders_are_errors() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "Data/r/a.osr",
        &replay(0, "Lemon", MISSING_MD5, 0, TICKS),
    );
    assert_eq!(
        scan(dir.path(), &dir.path().join("Songs"), &["Lemon".into()])
            .unwrap_err()
            .path,
        dir.path().join("Songs")
    );
    write(dir.path(), BEATMAP_X_PATH, BEATMAP_X);
    fs::remove_dir_all(dir.path().join("Data")).unwrap();
    assert_eq!(
        scan(dir.path(), &dir.path().join("Songs"), &["Lemon".into()])
            .unwrap_err()
            .path,
        dir.path().join("Data").join("r")
    );
}

#[test]
fn replays_under_a_previous_name_are_selected_too() {
    let dir = osu_folder();
    write(
        dir.path(),
        "Data/r/old.osr",
        &replay(0, "Old Name", BEATMAP_X_MD5, 0, TICKS + 3),
    );
    let report = scan(
        dir.path(),
        &dir.path().join("Songs"),
        &["Lemon".into(), "old name".into()],
    )
    .unwrap();
    let files: Vec<_> = report
        .replays
        .iter()
        .map(|r| r.file_name.as_str())
        .collect();
    assert_eq!(files, ["b.osr", "a.osr", "old.osr"]);
}

#[test]
fn reports_how_long_the_songs_index_and_the_replays_took() {
    let dir = osu_folder();
    let report = scan(dir.path(), &dir.path().join("Songs"), &["Lemon".into()]).unwrap();
    assert!(report.timings.songs > Duration::ZERO);
    assert!(report.timings.replays > Duration::ZERO);
}

#[test]
fn scan_reports_progress_for_songs_and_replays() {
    let dir = osu_folder();
    let reports = Mutex::new(Vec::new());
    scan_with(
        dir.path(),
        &dir.path().join("Songs"),
        &["Lemon".into()],
        &|stage, done, total| reports.lock().unwrap().push((stage, done, total)),
    )
    .unwrap();
    let reports = reports.into_inner().unwrap();
    for (stage, expected_total) in [(Stage::Songs, 2), (Stage::Replays, 6)] {
        let of_stage: Vec<_> = reports.iter().filter(|r| r.0 == stage).collect();
        assert!(
            of_stage.iter().all(|r| r.2 == expected_total),
            "{of_stage:?}"
        );
        assert!(
            of_stage.windows(2).all(|w| w[0].1 <= w[1].1),
            "{of_stage:?}"
        );
        let last = of_stage.last().unwrap();
        assert_eq!(last.1, last.2, "{stage:?}");
    }
}

fn lazer(replay: &Replay<'_>, info: &str) -> Vec<u8> {
    let mut out = replay.bytes_with("", Some(-1));
    out[1..5].copy_from_slice(&30_000_019i32.to_le_bytes());
    let mut packed = Vec::new();
    lzma_rs::lzma_compress(&mut info.as_bytes(), &mut packed).unwrap();
    out.extend(i32::try_from(packed.len()).unwrap().to_le_bytes());
    out.extend(packed);
    out
}

fn stored(root: &Path, hash: &str, data: &[u8]) {
    write(
        root,
        &format!("files/{}/{}/{hash}", &hash[..1], &hash[..2]),
        data,
    );
}

const BEATMAP_Z: &[u8] = b"osu file format v14\r\n\r\n[Metadata]\r\nTitle:F\r\nArtist:E\r\nCreator:m\r\nVersion:z\r\nBeatmapID:33\r\nBeatmapSetID:3\r\n";

fn hash(lead: char) -> String {
    format!("{lead}{}", "0".repeat(63))
}

fn lazer_play(beatmap_md5: &str, ticks: i64) -> Replay<'_> {
    Replay {
        mode: 0,
        player: "Lemon",
        beatmap_md5,
        counts: [300, 20, 1, 2],
        max_combo: 500,
        mods: 8,
        ticks,
    }
}

fn lazer_folder(stable_copy: &[u8]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "client.realm", b"realm");
    let z_md5 = "acad6076151a301b516c32f674c7a0db";
    stored(
        root,
        &hash('1'),
        &lazer(
            &lazer_play(BEATMAP_X_MD5, TICKS + 10),
            r#"{"online_id":500,"mods":[{"acronym":"HD"}],"rank":"A","user_id":7,"statistics":{"slider_tail_hit":9,"large_tick_hit":4}}"#,
        ),
    );
    stored(
        root,
        &hash('2'),
        &lazer(
            &lazer_play(BEATMAP_X_MD5, TICKS + 11),
            r#"{"online_id":501,"mods":[{"acronym":"HD"},{"acronym":"RX"}],"rank":"A"}"#,
        ),
    );
    stored(
        root,
        &hash('3'),
        &lazer(
            &lazer_play(BEATMAP_X_MD5, TICKS + 12),
            r#"{"online_id":-1,"mods":[],"rank":"F"}"#,
        ),
    );
    stored(
        root,
        &hash('4'),
        &lazer(
            &lazer_play(BEATMAP_X_MD5, TICKS + 13),
            r#"{"online_id":-1,"mods":[{"acronym":"DT","settings":{"speed_change":1.3}}],"rank":"S"}"#,
        ),
    );
    stored(root, &hash('5'), stable_copy);
    stored(root, &hash('6'), BEATMAP_Z);
    stored(root, &hash('7'), b"ID3 audio of the map");
    stored(
        root,
        &hash('8'),
        &lazer(
            &lazer_play(z_md5, TICKS + 14),
            r#"{"online_id":-1,"mods":[],"rank":"B"}"#,
        ),
    );
    dir
}

#[test]
fn a_lazer_folder_adds_its_plays_and_maps_and_skips_what_stable_already_has() {
    let osu = osu_folder();
    let stable_copy = fs::read(osu.path().join("Data/r/a.osr")).unwrap();
    let lazer = lazer_folder(&stable_copy);
    let songs = osu.path().join("Songs");
    let folders = Folders {
        osu: Some((osu.path(), &songs)),
        lazer: Some(lazer.path()),
        player_id: None,
    };
    let report = scan_folders(folders, &["Lemon".into()], &|_, _, _| {}).unwrap();
    let files: Vec<_> = report
        .replays
        .iter()
        .map(|r| r.file_name.as_str())
        .collect();
    let first = format!("lazer/{}", hash('1'));
    let on_z = format!("lazer/{}", hash('8'));
    assert_eq!(files, ["b.osr", "a.osr", first.as_str(), on_z.as_str()]);
    assert_eq!(report.duplicates, 1);
    assert_eq!(report.unranked_mods, 3);
    assert_eq!(report.failed, 1);
    assert_eq!(report.replay_files, 6 + 6);
    assert_eq!(report.beatmap_files, 2 + 1);
    let lazer_play = &report.replays[2];
    assert_eq!(lazer_play.score_page.as_deref(), Some("500"));
    let info = lazer_play.header.lazer.as_ref().unwrap();
    assert_eq!((info.slider_tail_hits, info.large_tick_hits), (9, 4));
    assert_eq!(
        lazer_play.beatmap.as_ref().map(|b| b.path.as_path()),
        Some(Path::new(BEATMAP_X_PATH))
    );
    let on_lazer_map = report.replays[3].beatmap.as_ref().unwrap();
    assert!(on_lazer_map.path.is_absolute());
    assert!(on_lazer_map.path.starts_with(lazer.path()));
    assert_eq!(on_lazer_map.metadata.title, "F");
}

#[test]
fn a_map_in_both_folders_is_read_from_songs() {
    let osu = osu_folder();
    let stable_copy = fs::read(osu.path().join("Data/r/a.osr")).unwrap();
    let lazer = lazer_folder(&stable_copy);
    stored(lazer.path(), &hash('9'), BEATMAP_X);
    let songs = osu.path().join("Songs");
    let folders = Folders {
        osu: Some((osu.path(), &songs)),
        lazer: Some(lazer.path()),
        player_id: None,
    };
    let report = scan_folders(folders, &["Lemon".into()], &|_, _, _| {}).unwrap();
    assert_eq!(report.beatmap_files, 2 + 2);
    let first = format!("lazer/{}", hash('1'));
    let lazer_play = report
        .replays
        .iter()
        .find(|r| r.file_name == first)
        .unwrap();
    assert_eq!(
        lazer_play.beatmap.as_ref().map(|b| b.path.as_path()),
        Some(Path::new(BEATMAP_X_PATH))
    );
}

#[test]
fn a_lazer_folder_alone_is_enough() {
    let lazer = lazer_folder(&replay(0, "Lemon", BEATMAP_X_MD5, 0, TICKS + 2));
    let folders = Folders {
        osu: None,
        lazer: Some(lazer.path()),
        player_id: None,
    };
    let report = scan_folders(folders, &["lemon".into()], &|_, _, _| {}).unwrap();
    assert_eq!(report.duplicates, 0);
    assert_eq!(report.replays.len(), 3);
    assert_eq!(report.beatmap_files, 1);
    assert!(
        report
            .replays
            .iter()
            .all(|r| r.file_name.starts_with("lazer/"))
    );
    assert!(report.replays[0].header.lazer.is_none());
    let by_account = Folders {
        player_id: Some(7),
        ..folders
    };
    let report = scan_folders(by_account, &["New Name".into()], &|_, _, _| {}).unwrap();
    let found: Vec<_> = report
        .replays
        .iter()
        .map(|r| r.file_name.as_str())
        .collect();
    assert_eq!(found, [format!("lazer/{}", hash('1')).as_str()]);
    let someone_else = Folders {
        player_id: Some(8),
        ..folders
    };
    let report = scan_folders(someone_else, &["lemon".into()], &|_, _, _| {}).unwrap();
    assert_eq!(report.replays.len(), 2);
    assert_eq!(report.other_player, 1);
    assert!(
        report
            .replays
            .iter()
            .all(|r| r.file_name != format!("lazer/{}", hash('1')))
    );
}

#[test]
fn two_copies_of_one_play_count_once_wherever_they_lie() {
    let dir = osu_folder();
    let copy = fs::read(dir.path().join("Data/r/a.osr")).unwrap();
    write(dir.path(), "Data/r/a copy.osr", &copy);
    let report = scan(dir.path(), &dir.path().join("Songs"), &["Lemon".into()]).unwrap();
    let files: Vec<_> = report
        .replays
        .iter()
        .map(|r| r.file_name.as_str())
        .collect();
    assert_eq!(files, ["b.osr", "a copy.osr"]);
    assert_eq!(report.duplicates, 1);
}
