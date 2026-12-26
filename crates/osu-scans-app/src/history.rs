use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use osu_api::Submission;
use osu_scans_core::files::write_atomic;
use osu_scans_core::missing::MissingMaps;
use serde::{Deserialize, Serialize};

use crate::timeline::{Coverage, MonthPlays, SavedTimeline};

use crate::pipeline::PotentialResult;
use crate::rows::{LostRow, OnlineRow};
use crate::session;
use crate::setup;

pub const VERSION: u32 = 1;
const FILE: &str = "scan.json";
const SUBMISSION: &str = "submission.json";
const FOLDER_FORMAT: &str = "%Y-%m-%d_%H-%M-%SZ";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedScan {
    pub version: u32,
    pub made_at: i64,
    pub player_id: u32,
    pub player_name: String,
    pub include_all: bool,
    pub check_missing: bool,
    pub lost: Vec<LostRow>,
    pub lost_total: usize,
    pub lost_ranked: usize,
    pub potential: Option<PotentialResult>,
    #[serde(default)]
    pub before_cutoff: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeline: Option<SavedTimeline>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored_timeline: Option<SavedTimeline>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Coverage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<SavedProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<MissingMaps>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RankAt {
    pub rank: u32,
    pub time: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedProfile {
    pub playcounts: Vec<MonthPlays>,
    #[serde(default)]
    pub rank_highest: Option<RankAt>,
    #[serde(default)]
    pub rank_before: Option<u32>,
}

impl SavedProfile {
    pub fn of(player: &crate::online::Player) -> Option<Self> {
        let found = Self {
            playcounts: player.playcounts.clone(),
            rank_highest: player.rank_highest,
            rank_before: player.rank_before,
        };
        let empty = found.playcounts.is_empty()
            && found.rank_highest.is_none()
            && found.rank_before.is_none();
        (!empty).then_some(found)
    }
}

impl SavedScan {
    fn without_borrowed_history(mut self) -> Self {
        let borrowed = self.coverage.is_none()
            && self.timeline.as_ref().is_some_and(|timeline| {
                !timeline.firsts_then.is_empty()
                    && timeline.firsts_then.iter().all(|first| first.from_profile)
            });
        if borrowed {
            self.timeline = None;
            self.coverage = Some(Coverage::NONE);
        }
        self
    }

    pub fn online(&self) -> &[OnlineRow] {
        self.potential
            .as_ref()
            .map_or(&[], |top| top.online.as_slice())
    }

    pub fn zero_reason(&self) -> Option<String> {
        zero_reason(
            self.lost_total,
            self.lost_ranked,
            self.include_all,
            self.before_cutoff,
            self.potential.as_ref().map(|top| top.lost_in_top),
        )
    }
}

pub fn zero_reason(
    lost_total: usize,
    lost_ranked: usize,
    include_all: bool,
    before_cutoff: Option<usize>,
    lost_in_top: Option<usize>,
) -> Option<String> {
    let shown = if include_all { lost_total } else { lost_ranked };
    if lost_total == 0 {
        return Some(match before_cutoff? {
            0 => "No osu!stable replays from before 9 October 2024, when osu! stopped deleting beaten scores. osu!lazer never deleted any"
                .to_owned(),
            1 => "No lost plays among your 1 osu!stable replay from before 9 October 2024".to_owned(),
            count => format!("No lost plays among your {count} osu!stable replays from before 9 October 2024"),
        });
    }
    if shown == 0 {
        return Some(if lost_total == 1 {
            "1 lost play, on a map that gives no pp".to_owned()
        } else {
            format!("{lost_total} lost plays, all on maps that give no pp")
        });
    }
    match lost_in_top {
        Some(0) => Some(if shown == 1 {
            "1 lost play, but it would not enter your top 200".to_owned()
        } else {
            format!("{shown} lost plays, but none would enter your top 200")
        }),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sent {
    pub id: String,
    pub visibility: String,
    pub status: String,
    pub server: String,
    #[serde(default)]
    pub replays: BTreeMap<usize, String>,
    #[serde(default)]
    pub queued: BTreeSet<usize>,
    #[serde(default)]
    pub retry_at: Option<i64>,
}

impl Sent {
    pub fn new(answer: &Submission, server: &str) -> Self {
        Self {
            id: answer.id.clone(),
            visibility: answer.visibility.clone(),
            status: answer.status.clone(),
            server: server.trim_end_matches('/').to_owned(),
            replays: BTreeMap::new(),
            queued: BTreeSet::new(),
            retry_at: None,
        }
    }

    pub fn answered(&self, answer: &Submission) -> Self {
        Self {
            visibility: answer.visibility.clone(),
            status: answer.status.clone(),
            ..self.clone()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanEntry {
    pub folder: PathBuf,
    pub made_at: i64,
}

pub fn scans_dir() -> Option<PathBuf> {
    setup::data_root().map(|root| root.join("scans"))
}

pub fn save(dir: &Path, scan: &SavedScan) -> Result<PathBuf> {
    let made_at = Timestamp::from_second(scan.made_at)?.to_zoned(TimeZone::UTC);
    let name = made_at.strftime(FOLDER_FORMAT).to_string();
    fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let mut folder = dir.join(&name);
    let mut copy = 2;
    loop {
        match fs::create_dir(&folder) {
            Ok(()) => break,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                folder = dir.join(format!("{name}-{copy}"));
                copy += 1;
            }
            Err(error) => {
                return Err(error).with_context(|| format!("cannot create {}", folder.display()));
            }
        }
    }
    replace(&folder, scan)?;
    Ok(folder)
}

pub fn replace(folder: &Path, scan: &SavedScan) -> Result<()> {
    let file = folder.join(FILE);
    write_atomic(&file, &serde_json::to_vec(scan)?)
        .with_context(|| format!("cannot write {}", file.display()))
}

pub fn list(dir: &Path) -> Vec<ScanEntry> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut scans: Vec<ScanEntry> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let folder = entry.path();
            let name = folder.file_name()?.to_str()?;
            let stamp = name.get(..20)?;
            let made_at = DateTime::strptime(FOLDER_FORMAT, stamp)
                .ok()?
                .to_zoned(TimeZone::UTC)
                .ok()?
                .timestamp()
                .as_second();
            folder
                .join(FILE)
                .is_file()
                .then_some(ScanEntry { folder, made_at })
        })
        .collect();
    scans.sort_by_key(|scan| std::cmp::Reverse(scan.made_at));
    scans
}

pub fn size(folder: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(folder) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let meta = fs::symlink_metadata(entry.path()).ok()?;
            Some(if meta.is_dir() {
                size(&entry.path())
            } else {
                meta.len()
            })
        })
        .sum()
}

pub fn remove(
    dir: &Path,
    folders: &[PathBuf],
    delete: impl FnOnce(&[PathBuf]) -> Result<()>,
) -> Result<()> {
    for folder in folders {
        let inside = folder.parent() == Some(dir)
            && folder
                .file_name()
                .is_some_and(|name| name != ".." && name != ".");
        if !inside || !folder.join(FILE).is_file() {
            return Err(anyhow!(
                "{} is not a saved scan in the history",
                folder.display()
            ));
        }
    }
    delete(folders)
}

pub fn load(folder: &Path) -> Result<SavedScan> {
    let file = folder.join(FILE);
    let data = fs::read(&file).with_context(|| format!("cannot read {}", file.display()))?;
    let scan: SavedScan = serde_json::from_slice(&data)
        .with_context(|| format!("cannot parse {}", file.display()))?;
    Ok(scan.without_borrowed_history())
}

pub fn submission(folder: &Path, server: &str) -> Option<Sent> {
    let mut sent: Sent = serde_json::from_slice(&fs::read(folder.join(SUBMISSION)).ok()?).ok()?;
    sent.server = session::server_now(&sent.server).to_owned();
    (sent.server == server.trim_end_matches('/')).then_some(sent)
}

pub fn remember(folder: &Path, sent: &Sent) -> Result<()> {
    let file = folder.join(SUBMISSION);
    write_atomic(&file, &serde_json::to_vec(sent)?)
        .with_context(|| format!("cannot write {}", file.display()))
}

pub fn forget(folder: &Path) -> Result<()> {
    let file = folder.join(SUBMISSION);
    match fs::remove_file(&file) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            Err(error).with_context(|| format!("cannot remove {}", file.display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use osu_scans_core::grade::Grade;
    use osu_scans_core::maps::MapStatus;

    use std::cell::Cell;
    use std::path::PathBuf;

    use osu_api::Submission;

    use super::{
        SavedScan, Sent, VERSION, forget, list, load, remember, remove, replace, save, size,
        submission,
    };
    use crate::pipeline::PotentialResult;
    use crate::rows::{Hits, LostRow, OnlineRow, PotentialRow};

    fn row() -> LostRow {
        LostRow {
            pp: 321.5,
            kept_pp: 300.25,
            counted_pp: None,
            score: 1_234_567,
            kept_score: 1_200_000,
            mods: "HDDT".into(),
            unix_time: 1_700_000_000,
            played: "2023-11-14 22:13".into(),
            status: MapStatus::Ranked,
            beatmap_md5: "0b577cbe9bc774600d20cfa17c0aa94c".into(),
            beatmap_id: Some(11),
            beatmapset_id: None,
            artist: "A".into(),
            title: "B".into(),
            version: "x".into(),
            file: "a.osr".into(),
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
        }
    }

    fn weighted_rows() -> (Vec<PotentialRow>, Vec<OnlineRow>) {
        let hits = Hits {
            n300: 812,
            n100: 31,
            n50: 2,
            misses: 1,
        };
        let potential = (0..5)
            .map(|i| {
                let weight = 0.95_f64.powi(i);
                let pp = 412.3456789 - 17.123456789 * f64::from(i);
                PotentialRow {
                    kept: None,
                    place: i as usize + 1,
                    pp,
                    weight,
                    weighted: pp * weight,
                    lost: i % 2 == 1,
                    beatmap_id: 100 + i as u32,
                    beatmapset_id: None,
                    artist: "A".into(),
                    title: "B".into(),
                    version: "x".into(),
                    creator: "m".into(),
                    mods: "HDDT".into(),
                    accuracy: 98.7654321012345,
                    unix_time: 1_700_000_000 + i64::from(i),
                    played: "2023-11-14".into(),
                    hits,
                    score: 12_345_678_901,
                    grade: Grade::S,
                    status: MapStatus::Loved,
                    kept_pp: (i % 2 == 1).then_some(0.1 + 0.2),
                    extra: None,
                    lazer: false,
                }
            })
            .collect();
        let online = (0..5)
            .map(|i| {
                let weight = 0.95_f64.powi(i);
                let pp = 399.99999999999994 - 13.37 * f64::from(i);
                OnlineRow {
                    place: i as usize + 1,
                    pp,
                    weight,
                    weighted: pp * weight,
                    beatmap_id: 200 + i as u32,
                    beatmapset_id: None,
                    artist: "C".into(),
                    title: "D".into(),
                    version: "y".into(),
                    creator: "n".into(),
                    mods: "HR".into(),
                    accuracy: 99.12345678901234,
                    grade: Grade::XH,
                    hits,
                    score: 987_654_321,
                    max_combo: 1_200,
                    beatmap_md5: Some(format!("{i:032x}")),
                    score_page: None,
                    unix_time: 1_690_000_000 + i64::from(i),
                    played: "2023-07-22".into(),
                    lazer: false,
                }
            })
            .collect();
        (potential, online)
    }

    fn scan(made_at: i64) -> SavedScan {
        SavedScan {
            version: VERSION,
            made_at,
            player_id: 7,
            player_name: "Lemon".into(),
            include_all: true,
            check_missing: false,
            lost: vec![row()],
            lost_total: 12,
            lost_ranked: 9,
            before_cutoff: None,
            timeline: None,
            restored_timeline: None,
            coverage: None,
            profile: None,
            potential: None,
            missing: None,
        }
    }

    fn empty(before_cutoff: Option<usize>, lost: usize, lost_in_top: Option<usize>) -> SavedScan {
        let mut scan = scan(1_700_000_000);
        scan.include_all = false;
        scan.lost = Vec::new();
        scan.lost_total = lost;
        scan.lost_ranked = lost;
        scan.before_cutoff = before_cutoff;
        scan.potential = lost_in_top.map(|lost_in_top| PotentialResult {
            current_pp: 5000.0,
            potential_pp: 5000.0,
            current_accuracy: 98.0,
            potential_accuracy: 98.0,
            global_rank: None,
            lost_in_top,
            extras_counted: false,
            rows: Vec::new(),
            online: Vec::new(),
            extras: Vec::new(),
        });
        scan
    }

    #[test]
    fn the_online_top_of_a_scan_is_its_profile_rows() {
        assert!(scan(1_700_000_000).online().is_empty());
        let mut with_top = empty(None, 0, Some(0));
        let (_, online) = weighted_rows();
        with_top.potential.as_mut().unwrap().online = online.clone();
        assert_eq!(with_top.online(), online.as_slice());
    }

    #[test]
    fn a_scan_without_old_replays_says_so() {
        assert_eq!(
            empty(Some(0), 0, Some(0)).zero_reason().as_deref(),
            Some(
                "No osu!stable replays from before 9 October 2024, when osu! stopped deleting beaten scores. osu!lazer never deleted any"
            )
        );
    }

    #[test]
    fn a_scan_with_old_replays_but_no_losses_counts_them() {
        assert_eq!(
            empty(Some(1), 0, Some(0)).zero_reason().as_deref(),
            Some("No lost plays among your 1 osu!stable replay from before 9 October 2024")
        );
        assert_eq!(
            empty(Some(812), 0, Some(0)).zero_reason().as_deref(),
            Some("No lost plays among your 812 osu!stable replays from before 9 October 2024")
        );
    }

    #[test]
    fn lost_plays_outside_the_top_are_named() {
        assert_eq!(
            empty(Some(812), 3, Some(0)).zero_reason().as_deref(),
            Some("3 lost plays, but none would enter your top 200")
        );
        assert_eq!(
            empty(Some(812), 1, Some(0)).zero_reason().as_deref(),
            Some("1 lost play, but it would not enter your top 200")
        );
    }

    #[test]
    fn lost_plays_only_on_maps_without_pp_are_named() {
        let mut scan = empty(Some(812), 0, Some(0));
        scan.lost_total = 3;
        assert_eq!(
            scan.zero_reason().as_deref(),
            Some("3 lost plays, all on maps that give no pp")
        );
        scan.lost_total = 1;
        assert_eq!(
            scan.zero_reason().as_deref(),
            Some("1 lost play, on a map that gives no pp")
        );
    }

    #[test]
    fn a_scan_with_lost_plays_in_the_top_needs_no_reason() {
        assert_eq!(empty(Some(812), 3, Some(2)).zero_reason(), None);
        assert_eq!(empty(Some(812), 3, None).zero_reason(), None);
    }

    #[test]
    fn a_scan_saved_before_the_count_gives_no_reason_for_zero() {
        assert_eq!(empty(None, 0, Some(0)).zero_reason(), None);
    }

    #[test]
    fn a_submission_saved_before_replays_still_loads() {
        let dir = tempfile::tempdir().unwrap();
        let folder = save(dir.path(), &scan(1_700_000_000)).unwrap();
        std::fs::write(
            folder.join("submission.json"),
            r#"{"id":"abc","visibility":"private","status":"unverified","server":"https://api.test"}"#,
        )
        .unwrap();
        let sent = submission(&folder, "https://api.test").unwrap();
        assert!(sent.replays.is_empty() && sent.queued.is_empty());
    }

    #[test]
    fn a_new_answer_keeps_the_sent_and_queued_replays() {
        let answer = |visibility: &str| Submission {
            id: "abc".into(),
            visibility: visibility.into(),
            status: "unverified".into(),
        };
        let mut sent = Sent::new(&answer("private"), "https://api.test");
        sent.replays.insert(0, "ab".into());
        sent.queued.insert(1);
        let published = sent.answered(&answer("public"));
        assert_eq!(published.visibility, "public");
        assert_eq!(
            (published.replays, published.queued),
            (sent.replays, sent.queued)
        );
    }

    #[test]
    fn a_scans_submission_is_kept_next_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let folder = save(dir.path(), &scan(1_700_000_000)).unwrap();
        assert_eq!(submission(&folder, "https://api.test"), None);
        let answer = Submission {
            id: "abc".into(),
            visibility: "private".into(),
            status: "unverified".into(),
        };
        let sent = Sent::new(&answer, "https://api.test/");
        assert_eq!(sent.server, "https://api.test");
        remember(&folder, &sent).unwrap();
        assert_eq!(submission(&folder, "https://api.test/"), Some(sent));
        assert_eq!(submission(&folder, "http://127.0.0.1:8787"), None);
        assert_eq!(list(dir.path()).len(), 1);
        forget(&folder).unwrap();
        assert_eq!(submission(&folder, "https://api.test"), None);
        forget(&folder).unwrap();
        assert!(folder.join("scan.json").is_file());
    }

    #[test]
    fn a_scan_sent_to_the_earlier_address_of_the_server_is_still_sent() {
        let dir = tempfile::tempdir().unwrap();
        let folder = save(dir.path(), &scan(1_700_000_000)).unwrap();
        let answer = Submission {
            id: "abc".into(),
            visibility: "public".into(),
            status: "verified".into(),
        };
        remember(&folder, &Sent::new(&answer, "https://lost.lemon4ik.kz")).unwrap();
        let sent = submission(&folder, osu_api::SERVER_URL).unwrap();
        assert_eq!(sent.id, "abc");
        assert_eq!(sent.server, osu_api::SERVER_URL);
        assert_eq!(submission(&folder, "https://api.test"), None);
    }

    #[test]
    fn a_saved_scan_loads_back() {
        let dir = tempfile::tempdir().unwrap();
        let saved = scan(1_700_000_000);
        let folder = save(dir.path(), &saved).unwrap();
        assert!(folder.starts_with(dir.path()) && folder.join("scan.json").is_file());
        assert_eq!(load(&folder).unwrap(), saved);
    }

    #[test]
    fn a_saved_scan_with_a_potential_top_loads_back_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let (rows, online) = weighted_rows();
        let mut saved = scan(1_700_000_000);
        saved.potential = Some(PotentialResult {
            current_pp: 8123.456789012345,
            potential_pp: 8234.567890123456,
            current_accuracy: 98.76543210987654,
            potential_accuracy: 98.87654321098765,
            global_rank: Some(12_345),
            lost_in_top: 2,
            extras_counted: false,
            rows,
            online,
            extras: Vec::new(),
        });
        let folder = save(dir.path(), &saved).unwrap();
        assert_eq!(load(&folder).unwrap(), saved);
    }

    #[test]
    fn scans_saved_before_set_ids_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let (rows, online) = weighted_rows();
        let mut saved = scan(1_700_000_000);
        saved.lost[0].beatmapset_id = Some(5);
        saved.potential = Some(PotentialResult {
            current_pp: 1.0,
            potential_pp: 2.0,
            current_accuracy: 98.0,
            potential_accuracy: 99.0,
            global_rank: None,
            lost_in_top: 0,
            extras_counted: false,
            rows,
            online,
            extras: Vec::new(),
        });
        let mut json = serde_json::to_value(&saved).unwrap();
        let mut stripped = 0;
        strip_set_ids(&mut json, &mut stripped);
        assert!(stripped > 10);
        let folder = dir.path().join("2023-11-14_22-13-20Z");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("scan.json"), serde_json::to_vec(&json).unwrap()).unwrap();
        let loaded = load(&folder).unwrap();
        assert_eq!(loaded.lost[0].beatmapset_id, None);
        let potential = loaded.potential.unwrap();
        assert!(potential.rows.iter().all(|row| row.beatmapset_id.is_none()));
        assert!(
            potential
                .online
                .iter()
                .all(|row| row.beatmapset_id.is_none())
        );
    }

    fn strip_set_ids(value: &mut serde_json::Value, stripped: &mut usize) {
        match value {
            serde_json::Value::Object(map) => {
                if map.remove("beatmapset_id").is_some() {
                    *stripped += 1;
                }
                map.values_mut().for_each(|v| strip_set_ids(v, stripped));
            }
            serde_json::Value::Array(items) => {
                items.iter_mut().for_each(|v| strip_set_ids(v, stripped));
            }
            _ => {}
        }
    }

    #[test]
    fn a_replaced_scan_keeps_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let folder = save(dir.path(), &scan(1_700_000_000)).unwrap();
        let mut changed = scan(1_700_000_000);
        changed.lost_total = 99;
        replace(&folder, &changed).unwrap();
        assert_eq!(load(&folder).unwrap().lost_total, 99);
        assert_eq!(list(dir.path()).len(), 1);
    }

    #[test]
    fn an_older_scan_whose_history_is_all_from_the_profile_opens_without_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut saved = scan(1_700_000_000);
        let mut timeline = crate::timeline::tests::sample();
        timeline.firsts_then[0].from_profile = true;
        saved.timeline = Some(timeline.clone());
        let folder = save(dir.path(), &saved).unwrap();
        let opened = load(&folder).unwrap();
        assert_eq!(opened.timeline, None);
        assert_eq!(opened.coverage, Some(crate::timeline::Coverage::NONE));
        let mut local = timeline.firsts_then[0].clone();
        local.from_profile = false;
        timeline.firsts_then.push(local);
        saved.timeline = Some(timeline);
        saved.made_at += 1;
        let folder = save(dir.path(), &saved).unwrap();
        assert_eq!(load(&folder).unwrap(), saved);
    }

    #[test]
    fn folder_names_are_utc() {
        let dir = tempfile::tempdir().unwrap();
        let folder = save(dir.path(), &scan(1_700_000_000)).unwrap();
        assert_eq!(
            folder.file_name().unwrap().to_str().unwrap(),
            "2023-11-14_22-13-20Z"
        );
        assert_eq!(list(dir.path())[0].made_at, 1_700_000_000);
    }

    #[test]
    fn two_scans_in_the_same_second_get_two_folders() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = scan(1_700_000_000);
        first.lost_total = 1;
        let mut second = scan(1_700_000_000);
        second.lost_total = 2;
        let mut third = scan(1_700_000_000);
        third.lost_total = 3;
        let folders: Vec<_> = [&first, &second, &third]
            .iter()
            .map(|scan| save(dir.path(), scan).unwrap())
            .collect();
        let names: Vec<_> = folders
            .iter()
            .map(|f| f.file_name().unwrap().to_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            names,
            [
                "2023-11-14_22-13-20Z",
                "2023-11-14_22-13-20Z-2",
                "2023-11-14_22-13-20Z-3"
            ]
        );
        assert_eq!(load(&folders[0]).unwrap(), first);
        assert_eq!(load(&folders[1]).unwrap(), second);
        assert_eq!(list(dir.path()).len(), 3);
    }

    #[test]
    fn scans_are_listed_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let times = [1_600_000_000, 1_700_000_000, 1_650_000_000];
        for made_at in times {
            save(dir.path(), &scan(made_at)).unwrap();
        }
        std::fs::create_dir(dir.path().join("not-a-scan")).unwrap();
        let listed: Vec<i64> = list(dir.path()).iter().map(|e| e.made_at).collect();
        assert_eq!(listed, [1_700_000_000, 1_650_000_000, 1_600_000_000]);
        assert!(list(&dir.path().join("gone")).is_empty());
    }

    fn two_scans(dir: &std::path::Path) -> Vec<PathBuf> {
        vec![
            save(dir, &scan(1_700_000_000)).unwrap(),
            save(dir, &scan(1_700_086_400)).unwrap(),
        ]
    }

    #[test]
    fn remove_refuses_folders_outside_the_history() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("scans");
        let inside = two_scans(&dir);
        let outside = root.path().join("elsewhere");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("scan.json"), b"{}").unwrap();
        let empty = dir.join("2023-11-16_00-00-00Z");
        std::fs::create_dir(&empty).unwrap();
        let nested = inside[0].join("deeper");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(nested.join("scan.json"), b"{}").unwrap();
        let called = Cell::new(false);
        for bad in [outside, empty, nested, dir.join("..")] {
            let folders = vec![inside[0].clone(), bad];
            let result = remove(&dir, &folders, |_| {
                called.set(true);
                Ok(())
            });
            assert!(result.is_err());
        }
        assert!(!called.get());
        assert!(inside.iter().all(|folder| folder.is_dir()));
    }

    #[test]
    fn remove_hands_all_folders_over_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let folders = two_scans(dir.path());
        let calls = Cell::new(0);
        let seen = std::cell::RefCell::new(Vec::new());
        remove(dir.path(), &folders, |handed| {
            calls.set(calls.get() + 1);
            seen.borrow_mut().extend_from_slice(handed);
            Ok(())
        })
        .unwrap();
        assert_eq!(calls.get(), 1);
        assert_eq!(*seen.borrow(), folders);
    }

    #[test]
    fn a_failed_removal_keeps_the_scans() {
        let dir = tempfile::tempdir().unwrap();
        let folders = two_scans(dir.path());
        let error = remove(dir.path(), &folders, |_| {
            Err(anyhow::anyhow!("the folder is in use"))
        })
        .unwrap_err();
        assert_eq!(error.to_string(), "the folder is in use");
        assert!(
            folders
                .iter()
                .all(|folder| folder.join("scan.json").is_file())
        );
        assert_eq!(list(dir.path()).len(), 2);
    }

    #[test]
    fn a_scan_folder_counts_every_file_inside() {
        let dir = tempfile::tempdir().unwrap();
        let folder = save(dir.path(), &scan(1_700_000_000)).unwrap();
        let base = size(&folder);
        assert_eq!(
            base,
            std::fs::metadata(folder.join("scan.json")).unwrap().len()
        );
        std::fs::write(folder.join("lost_scores.png"), vec![0; 1000]).unwrap();
        let nested = folder.join("more");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(nested.join("x"), vec![0; 24]).unwrap();
        assert_eq!(size(&folder), base + 1024);
        assert_eq!(size(&dir.path().join("missing")), 0);
    }
}
