use osu_scans_app::ago::ago;
use osu_scans_app::combined::{Sources, combined};
use osu_scans_app::history::SavedScan;
use osu_scans_app::pipeline::PotentialResult;
use osu_scans_app::rows::{PotentialRow, mod_acronyms, thousands};
use osu_scans_core::grade::Grade;

use crate::share::milestones::{lazer_mark, with_classic};
use crate::share::rasters::CoverKey;
use crate::share::stars::StarChoice;
use crate::table::tenths;
use crate::view::{lost_text, play_mark, status_mark};

pub const MAX_IMAGE_ROWS: usize = 250;
pub const MOD_ICON_WIDTH: f32 = 30.0;
pub const MOD_ICON_GAP: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareOptions {
    pub count: usize,
    pub include_all: bool,
    pub show_lost_in_top: bool,
    pub stars: StarChoice,
    pub unranked: Sources,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShareRow {
    pub place: String,
    pub cover: Option<CoverKey>,
    pub grade: Grade,
    pub title: String,
    pub artist: String,
    pub version: String,
    pub creator: String,
    pub ago: String,
    pub mods: Vec<String>,
    pub accuracy: String,
    pub pp: String,
    pub sub_red: String,
    pub lost: bool,
    pub mark: i32,
    pub lazer: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stats {
    pub pp_from: String,
    pub pp_to: String,
    pub pp_delta: String,
    pub accuracy_from: String,
    pub accuracy_to: String,
    pub accuracy_delta: String,
    pub accuracy_rises: bool,
    pub lost_in_top: String,
}

fn since(scan: &SavedScan, unix_time: i64) -> String {
    ago((scan.made_at - unix_time) as f64)
}

fn ranked_or_all(scan: &SavedScan, options: &ShareOptions) -> Vec<usize> {
    let mut picked: Vec<usize> = (0..scan.lost.len())
        .filter(|&index| options.include_all || scan.lost[index].status.gives_pp())
        .collect();
    picked.sort_by(|&a, &b| scan.lost[b].pp.total_cmp(&scan.lost[a].pp));
    picked
}

pub fn cover_keys(scan: &SavedScan, options: &ShareOptions) -> Vec<CoverKey> {
    let mut keys: Vec<CoverKey> = lost_rows(scan, options)
        .into_iter()
        .chain(potential_rows(scan, options))
        .chain(
            unranked_picture(scan, options)
                .map(|picture| picture.rows)
                .unwrap_or_default(),
        )
        .filter_map(|row| row.cover)
        .collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

pub fn lost_count(scan: &SavedScan, options: &ShareOptions) -> usize {
    ranked_or_all(scan, options).len()
}

pub fn lost_rows(scan: &SavedScan, options: &ShareOptions) -> Vec<ShareRow> {
    ranked_or_all(scan, options)
        .into_iter()
        .take(options.count.min(MAX_IMAGE_ROWS))
        .enumerate()
        .map(|(position, index)| {
            let row = &scan.lost[index];
            ShareRow {
                place: (position + 1).to_string(),
                cover: CoverKey::of(row.beatmapset_id, &row.beatmap_md5),
                grade: row.grade,
                title: row.title.clone(),
                artist: row.artist.clone(),
                version: row.version.clone(),
                creator: row.creator.clone(),
                ago: since(scan, row.unix_time),
                mods: mod_acronyms(&row.mods),
                accuracy: format!("{:.2}%", row.accuracy),
                pp: format!("{:.0}", row.pp),
                sub_red: lost_text(row.pp, row.counted()),
                lost: false,
                mark: status_mark(Some(row.status)).0,
                lazer: 0,
            }
        })
        .collect()
}

pub fn potential_rows(scan: &SavedScan, options: &ShareOptions) -> Vec<ShareRow> {
    let Some(potential) = &scan.potential else {
        return Vec::new();
    };
    let first_lost = potential.rows.iter().position(|row| row.lost);
    let shown = match first_lost {
        Some(index) if options.show_lost_in_top => options.count.max(index + 1),
        _ => options.count,
    }
    .min(MAX_IMAGE_ROWS);
    let listed = &potential.rows[..shown.min(potential.rows.len())];
    let mixed = listed.iter().any(|row| row.lazer);
    let mark = |row: &PotentialRow| lazer_mark(row.lazer, row.unix_time, mixed);
    listed
        .iter()
        .map(|row| ShareRow {
            place: row.place.to_string(),
            cover: row.beatmapset_id.map(CoverKey::Set),
            grade: row.grade,
            title: row.title.clone(),
            artist: row.artist.clone(),
            version: row.version.clone(),
            creator: row.creator.clone(),
            ago: since(scan, row.unix_time),
            mods: with_classic(mod_acronyms(&row.mods), mark(row)),
            accuracy: format!("{:.2}%", row.accuracy),
            pp: format!("{:.0}", row.pp),
            sub_red: row
                .kept_pp
                .filter(|_| row.lost)
                .map_or_else(String::new, |kept| lost_text(row.pp, kept)),
            lost: row.lost,
            mark: status_mark(Some(row.status)).0,
            lazer: mark(row),
        })
        .collect()
}

pub fn mods_width(rows: &[ShareRow]) -> f32 {
    let longest = rows.iter().map(|row| row.mods.len()).max().unwrap_or(0);
    if longest == 0 {
        return 0.0;
    }
    longest as f32 * MOD_ICON_WIDTH + (longest - 1) as f32 * MOD_ICON_GAP
}

fn signed(value: f64, places: usize) -> String {
    format!("{value:+.places$}").replace('-', "\u{2212}")
}

pub fn stats(potential: &PotentialResult) -> Stats {
    card(
        (potential.current_pp, potential.potential_pp),
        (potential.current_accuracy, potential.potential_accuracy),
        potential.lost_in_top,
    )
}

fn card(pp: (f64, f64), accuracy: (f64, f64), count: usize) -> Stats {
    Stats {
        pp_from: thousands(pp.0),
        pp_to: format!("{} pp", thousands(pp.1)),
        pp_delta: format!("({})", signed(pp.1 - pp.0, 1)),
        accuracy_from: format!("{:.2}%", accuracy.0),
        accuracy_to: format!("{:.2}%", accuracy.1),
        accuracy_delta: format!("({}%)", signed(accuracy.1 - accuracy.0, 2)),
        accuracy_rises: accuracy.1 >= accuracy.0,
        lost_in_top: count.to_string(),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct UnrankedPicture {
    pub stats: Stats,
    pub subtitle: String,
    pub rows: Vec<ShareRow>,
}

fn listed(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

pub fn unranked_picture(scan: &SavedScan, options: &ShareOptions) -> Option<UnrankedPicture> {
    let top = scan
        .potential
        .as_ref()
        .filter(|top| !top.extras.is_empty())?;
    let sources = options.unranked;
    let kinds: Vec<&str> = [
        (sources.loved, "Loved"),
        (sources.unranked, "Unranked"),
        (sources.practice, "practice"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect();
    if kinds.is_empty() {
        return None;
    }
    let counted = combined(top, &scan.lost, sources);
    let picked: Vec<&PotentialRow> = counted
        .rows
        .iter()
        .filter(|row| row.lost || row.extra.is_some())
        .take(options.count.min(MAX_IMAGE_ROWS))
        .collect();
    let mixed = picked.iter().any(|row| row.lazer);
    let mark = |row: &PotentialRow| lazer_mark(row.lazer, row.unix_time, mixed);
    let rows = picked
        .into_iter()
        .map(|row| ShareRow {
            place: row.place.to_string(),
            cover: row.beatmapset_id.map(CoverKey::Set),
            grade: row.grade,
            title: row.title.clone(),
            artist: row.artist.clone(),
            version: row.version.clone(),
            creator: row.creator.clone(),
            ago: since(scan, row.unix_time),
            mods: with_classic(mod_acronyms(&row.mods), mark(row)),
            accuracy: format!("{:.2}%", row.accuracy),
            pp: format!("{:.0}", row.pp),
            sub_red: row
                .kept_pp
                .filter(|_| row.lost)
                .map_or_else(String::new, |kept| lost_text(row.pp, kept)),
            lost: row.lost,
            mark: play_mark(Some(row.status), row.extra).0,
            lazer: mark(row),
        })
        .collect();
    let accuracy = if counted.rows.is_empty() {
        top.current_accuracy
    } else {
        counted.accuracy
    };
    Some(UnrankedPicture {
        stats: card(
            (top.current_pp, counted.pp),
            (top.current_accuracy, accuracy),
            counted.added,
        ),
        subtitle: format!(
            "if my {} plays counted{}",
            listed(&kinds),
            if sources.lost { ", lost ones too" } else { "" }
        ),
        rows,
    })
}

pub fn subtitle(scan: &SavedScan, options: &ShareOptions) -> String {
    format!(
        "peppy scammed me for {} of them!",
        lost_count(scan, options)
    )
}

pub fn subtitle_with(subtitle: &str, note: &str) -> String {
    if note.is_empty() {
        subtitle.to_owned()
    } else {
        format!("{subtitle} \u{b7} {note}")
    }
}

const NO_LOST: &str = "No lost plays found";

pub fn lost_empty_text(scan: &SavedScan) -> String {
    scan.zero_reason().unwrap_or_else(|| NO_LOST.to_owned())
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlayerSummary {
    pub rank: String,
    pub pp: String,
    pub lost: String,
    pub reworks: String,
    pub reworks_tone: crate::share::milestones::Tone,
    pub earned: String,
    pub unranked: String,
}

fn loved_gain_pp(scan: &SavedScan) -> Option<f64> {
    let top = scan
        .potential
        .as_ref()
        .filter(|top| !top.extras.is_empty())?;
    let sources = Sources {
        loved: true,
        ..Sources::default()
    };
    Some(combined(top, &scan.lost, sources).pp - top.current_pp)
}

pub fn loved_gain(scan: &SavedScan) -> String {
    loved_gain_pp(scan).map_or_else(String::new, |gain| {
        let sign = if gain < 0.0 { "\u{2212}" } else { "+" };
        format!("{sign}{}", thousands(gain.abs()))
    })
}

fn lost_pp(gain: f64) -> String {
    if gain < 0.05 {
        "0".to_owned()
    } else {
        tenths(gain)
    }
}

pub fn player_summary(scan: &SavedScan) -> PlayerSummary {
    let top = scan.potential.as_ref();
    let stats = scan
        .timeline
        .as_ref()
        .and_then(crate::share::milestones::stats);
    PlayerSummary {
        rank: top
            .and_then(|top| top.global_rank)
            .map_or_else(String::new, |rank| {
                format!("#{}", thousands(f64::from(rank)))
            }),
        pp: top.map_or_else(String::new, |top| thousands(top.current_pp)),
        lost: top.map_or_else(String::new, |top| {
            lost_pp(top.potential_pp - top.current_pp)
        }),
        reworks: stats
            .as_ref()
            .map_or_else(String::new, |stats| stats.reworks.clone()),
        reworks_tone: stats
            .as_ref()
            .map_or(crate::share::milestones::Tone::Plain, |stats| {
                stats.reworks_tone
            }),
        earned: stats.map_or_else(String::new, |stats| stats.earned),
        unranked: loved_gain_pp(scan).map_or_else(String::new, |gain| {
            let sign = if gain < 0.0 { "\u{2212}" } else { "+" };
            format!("{sign}{}", tenths(gain))
        }),
    }
}

#[cfg(test)]
mod tests {
    use osu_scans_app::history::{SavedScan, VERSION};
    use osu_scans_app::pipeline::PotentialResult;
    use osu_scans_app::rows::{Hits, LostRow, PotentialRow};
    use osu_scans_core::grade::Grade;
    use osu_scans_core::maps::MapStatus;

    use super::{
        MAX_IMAGE_ROWS, ShareOptions, StarChoice, lost_count, lost_empty_text, lost_rows,
        mods_width, potential_rows, stats, subtitle, subtitle_with, unranked_picture,
    };

    const MADE_AT: i64 = 1_794_649_471;

    fn hits() -> Hits {
        Hits {
            n300: 500,
            n100: 5,
            n50: 0,
            misses: 1,
        }
    }

    fn lost(pp: f64, status: MapStatus, mods: &str) -> LostRow {
        LostRow {
            pp,
            kept_pp: pp - 10.0,
            counted_pp: None,
            score: 1_000_000,
            kept_score: 900_000,
            mods: mods.into(),
            unix_time: MADE_AT - 3 * 86_400,
            played: "2026-11-11".into(),
            status,
            beatmap_md5: "ab".into(),
            beatmap_id: Some(1),
            beatmapset_id: Some(7),
            artist: "Artist".into(),
            title: format!("Title {pp}"),
            version: "Insane".into(),
            file: "a.osr".into(),
            creator: "Mapper".into(),
            hits: hits(),
            accuracy: 98.5,
            grade: Grade::S,
            max_combo: 300,
        }
    }

    fn weighted(place: usize, lost: bool, mods: &str) -> PotentialRow {
        PotentialRow {
            kept: None,
            place,
            pp: 500.0 - place as f64,
            weight: 0.95_f64.powi(place as i32 - 1),
            weighted: 400.0,
            lost,
            beatmap_id: place as u32,
            beatmapset_id: Some(place as u32),
            artist: "Artist".into(),
            title: format!("Top {place}"),
            version: "Expert".into(),
            creator: "Mapper".into(),
            mods: mods.into(),
            accuracy: 99.0,
            unix_time: MADE_AT - 86_400,
            played: "2026-11-13".into(),
            hits: hits(),
            score: 1_000_000,
            grade: Grade::A,
            status: MapStatus::Ranked,
            kept_pp: None,
            extra: None,
            lazer: false,
        }
    }

    fn potential(rows: Vec<PotentialRow>, rank: Option<u32>) -> PotentialResult {
        PotentialResult {
            current_pp: 5_000.4,
            potential_pp: 5_012.9,
            current_accuracy: 98.1,
            potential_accuracy: 98.07,
            global_rank: rank,
            lost_in_top: 3,
            extras_counted: false,
            rows,
            online: Vec::new(),
            extras: Vec::new(),
        }
    }

    fn scan(lost: Vec<LostRow>, potential: Option<PotentialResult>) -> SavedScan {
        SavedScan {
            version: VERSION,
            made_at: MADE_AT,
            player_id: 1,
            player_name: "Tester".into(),
            include_all: false,
            check_missing: false,
            lost_total: lost.len(),
            lost_ranked: lost.iter().filter(|row| row.status.gives_pp()).count(),
            before_cutoff: None,
            timeline: None,
            restored_timeline: None,
            coverage: None,
            profile: None,
            lost,
            potential,
            missing: None,
        }
    }

    fn options(count: usize, include_all: bool, show_lost_in_top: bool) -> ShareOptions {
        ShareOptions {
            count,
            include_all,
            show_lost_in_top,
            stars: StarChoice::default(),
            unranked: osu_scans_app::combined::Sources::default(),
        }
    }

    #[test]
    fn the_unranked_picture_counts_the_plays_the_window_ticks() {
        use osu_scans_app::combined::Sources;
        use osu_scans_core::unranked_pp::Extra;
        let extra = |pp: f64, id: u32, kind: Extra, status: MapStatus| PotentialRow {
            pp,
            beatmap_id: id,
            beatmapset_id: Some(id),
            title: format!("Extra {id}"),
            extra: Some(kind),
            status,
            weight: 0.0,
            weighted: 0.0,
            ..weighted(1, false, "")
        };
        let mut pink = extra(400.0, 11, Extra::Loved, MapStatus::Loved);
        pink.lost = true;
        pink.kept_pp = Some(300.0);
        pink.kept = Some(Box::new(PotentialRow {
            title: "Kept 11".into(),
            ..extra(300.0, 11, Extra::Loved, MapStatus::Loved)
        }));
        let mut top = potential(Vec::new(), Some(1));
        top.online = vec![osu_scans_app::rows::OnlineRow {
            place: 1,
            pp: 500.0,
            weight: 1.0,
            weighted: 500.0,
            beatmap_id: 1,
            beatmapset_id: Some(1),
            artist: "Artist".into(),
            title: "Ranked 1".into(),
            version: "Insane".into(),
            creator: "Mapper".into(),
            mods: String::new(),
            accuracy: 99.0,
            grade: Grade::S,
            hits: hits(),
            score: 1,
            max_combo: 1,
            beatmap_md5: None,
            score_page: None,
            unix_time: MADE_AT - 86_400,
            played: String::new(),
            lazer: false,
        }];
        top.current_pp = 500.0;
        top.extras = vec![
            pink,
            extra(350.0, 12, Extra::Practice, MapStatus::Unknown),
            extra(200.0, 13, Extra::Unranked, MapStatus::Graveyard),
        ];
        let shown = scan(Vec::new(), Some(top));
        let picture = |unranked: Sources| {
            unranked_picture(
                &shown,
                &ShareOptions {
                    unranked,
                    ..options(10, false, false)
                },
            )
        };
        let marks = |rows: &[super::ShareRow]| {
            rows.iter()
                .map(|row| (row.place.clone(), row.title.clone(), row.mark, row.lost))
                .collect::<Vec<_>>()
        };
        let loved = picture(Sources {
            loved: true,
            ..Sources::default()
        })
        .unwrap();
        assert_eq!(loved.subtitle, "if my Loved plays counted");
        assert_eq!(
            marks(&loved.rows),
            [("2".to_owned(), "Kept 11".to_owned(), 2, false)],
            "the picture lists the plays it adds, at their places"
        );
        assert_eq!(
            (
                loved.stats.pp_from.as_str(),
                loved.stats.pp_to.as_str(),
                loved.stats.pp_delta.as_str(),
                loved.stats.lost_in_top.as_str()
            ),
            ("500", "785 pp", "(+285.0)", "1")
        );
        let all = picture(Sources {
            loved: true,
            unranked: true,
            practice: true,
            lost: true,
        })
        .unwrap();
        assert_eq!(
            all.subtitle,
            "if my Loved, Unranked and practice plays counted, lost ones too"
        );
        assert_eq!(
            marks(&all.rows),
            [
                ("2".to_owned(), "Extra 11".to_owned(), 2, true),
                ("3".to_owned(), "Extra 12".to_owned(), 4, false),
                ("4".to_owned(), "Extra 13".to_owned(), 0, false)
            ]
        );
        let first = unranked_picture(
            &shown,
            &ShareOptions {
                unranked: Sources {
                    unranked: true,
                    practice: true,
                    ..Sources::default()
                },
                ..options(1, false, false)
            },
        )
        .unwrap();
        assert_eq!(
            marks(&first.rows),
            [("2".to_owned(), "Extra 12".to_owned(), 4, false)]
        );
        assert!(!all.rows[0].sub_red.is_empty() && all.rows[1].sub_red.is_empty());
        assert_eq!(all.stats.lost_in_top, "3");
        let with_ranked = scan(
            vec![LostRow {
                beatmap_id: Some(5),
                ..lost(450.0, MapStatus::Ranked, "")
            }],
            shown.potential.clone(),
        );
        let ranked_too = |lost: bool| {
            let picture = unranked_picture(
                &with_ranked,
                &ShareOptions {
                    unranked: Sources {
                        loved: true,
                        lost,
                        ..Sources::default()
                    },
                    ..options(10, false, false)
                },
            )
            .unwrap();
            marks(&picture.rows)
        };
        assert_eq!(
            ranked_too(true)[0],
            ("2".to_owned(), "Title 450".to_owned(), 1, true),
            "with Lost on, a lost ranked play is one of the added plays"
        );
        assert!(ranked_too(false).iter().all(|row| row.1 != "Title 450"));
        let two = picture(Sources {
            unranked: true,
            practice: true,
            ..Sources::default()
        })
        .unwrap();
        assert_eq!(two.subtitle, "if my Unranked and practice plays counted");
        assert!(picture(Sources::default()).is_none());
        assert!(
            unranked_picture(
                &scan(Vec::new(), Some(potential(Vec::new(), Some(1)))),
                &ShareOptions {
                    unranked: Sources {
                        loved: true,
                        ..Sources::default()
                    },
                    ..options(10, false, false)
                }
            )
            .is_none()
        );
    }

    #[test]
    fn the_lost_image_measures_the_loss_against_what_osu_counts_now() {
        let mut row = lost(356.0, MapStatus::Ranked, "HD");
        row.kept_pp = 240.0;
        row.counted_pp = Some(320.0);
        let rows = lost_rows(&scan(vec![row], None), &options(10, false, false));
        assert_eq!(rows[0].sub_red, "\u{2212}36.0 pp");
    }

    #[test]
    fn lost_image_takes_ranked_plays_unless_include() {
        let scan = scan(
            vec![
                lost(100.0, MapStatus::Ranked, ""),
                lost(300.0, MapStatus::Loved, "HD"),
                lost(200.0, MapStatus::Ranked, "DT"),
                lost(250.0, MapStatus::Graveyard, ""),
            ],
            None,
        );
        let ranked = lost_rows(&scan, &options(10, false, false));
        let titles: Vec<&str> = ranked.iter().map(|row| row.title.as_str()).collect();
        assert_eq!(titles, ["Title 200", "Title 100"]);
        let places: Vec<&str> = ranked.iter().map(|row| row.place.as_str()).collect();
        assert_eq!(places, ["1", "2"]);
        assert!(ranked.iter().all(|row| !row.lost));
        assert_eq!(
            subtitle(&scan, &options(10, false, false)),
            "peppy scammed me for 2 of them!"
        );

        let all = lost_rows(&scan, &options(10, true, false));
        let titles: Vec<&str> = all.iter().map(|row| row.title.as_str()).collect();
        assert_eq!(titles, ["Title 300", "Title 250", "Title 200", "Title 100"]);
        assert_eq!(all[0].mark, 2);
        assert_eq!(
            subtitle(&scan, &options(10, true, false)),
            "peppy scammed me for 4 of them!"
        );
    }

    #[test]
    fn the_image_never_draws_more_than_the_row_cap() {
        let rows = (0..400)
            .map(|n| lost(1000.0 - f64::from(n), MapStatus::Ranked, ""))
            .collect();
        let many = scan(rows, None);
        let shown = lost_rows(&many, &options(999, false, false));
        assert_eq!(shown.len(), MAX_IMAGE_ROWS);
        assert_eq!(shown.len(), 250);
        assert_eq!(shown[249].place, "250");

        let tall = (1..=300)
            .map(|place| weighted(place, place == 280, ""))
            .collect();
        let top = scan(Vec::new(), Some(potential(tall, Some(1))));
        assert_eq!(
            potential_rows(&top, &options(999, false, true)).len(),
            MAX_IMAGE_ROWS
        );
    }

    #[test]
    fn the_lost_image_keeps_the_top_n_and_counts_them_all() {
        let rows = (0..8)
            .map(|n| lost(100.0 + f64::from(n), MapStatus::Ranked, ""))
            .collect();
        let scan = scan(rows, None);
        let shown = lost_rows(&scan, &options(3, false, false));
        assert_eq!(shown.len(), 3);
        assert_eq!(shown[0].pp, "107");
        assert_eq!(lost_count(&scan, &options(3, false, false)), 8);
        assert_eq!(shown[0].sub_red, "\u{2212}10.0 pp");
        assert_eq!(shown[0].ago, "3 days ago");
    }

    #[test]
    fn potential_image_extends_to_the_first_lost_play() {
        let rows = |first_lost: Option<usize>| {
            (1..=30)
                .map(|place| weighted(place, Some(place) == first_lost, ""))
                .collect::<Vec<_>>()
        };
        let far = scan(Vec::new(), Some(potential(rows(Some(14)), Some(1))));
        assert_eq!(potential_rows(&far, &options(10, false, true)).len(), 14);
        assert_eq!(potential_rows(&far, &options(10, false, false)).len(), 10);
        let shown = potential_rows(&far, &options(10, false, true));
        assert!(shown[13].lost && !shown[12].lost);
        assert_eq!(shown[13].place, "14");

        let near = scan(Vec::new(), Some(potential(rows(Some(4)), Some(1))));
        assert_eq!(potential_rows(&near, &options(10, false, true)).len(), 10);

        let none = scan(Vec::new(), Some(potential(rows(None), Some(1))));
        assert_eq!(potential_rows(&none, &options(10, false, true)).len(), 10);

        let short = scan(Vec::new(), Some(potential(rows(None)[..4].to_vec(), None)));
        assert_eq!(potential_rows(&short, &options(10, false, true)).len(), 4);

        let missing = scan(Vec::new(), None);
        assert!(potential_rows(&missing, &options(10, false, true)).is_empty());
    }

    #[test]
    fn rows_of_a_picture_carry_the_marks_of_the_window() {
        let shown = scan(
            vec![
                lost(300.0, MapStatus::Ranked, ""),
                lost(200.0, MapStatus::Loved, ""),
                lost(100.0, MapStatus::Graveyard, ""),
            ],
            Some(potential(
                vec![
                    PotentialRow {
                        kept_pp: Some(300.0),
                        ..weighted(1, true, "")
                    },
                    weighted(2, false, ""),
                ],
                Some(1),
            )),
        );
        let marks =
            |rows: Vec<super::ShareRow>| rows.iter().map(|row| row.mark).collect::<Vec<_>>();
        assert_eq!(
            marks(lost_rows(&shown, &options(10, true, false))),
            [1, 2, 0]
        );
        assert_eq!(
            marks(potential_rows(&shown, &options(10, true, false))),
            [1, 1]
        );
        let losses = |rows: Vec<super::ShareRow>| {
            rows.iter()
                .map(|row| row.sub_red.clone())
                .collect::<Vec<_>>()
        };
        let top = losses(potential_rows(&shown, &options(10, true, false)));
        assert!(top[0].starts_with('\u{2212}'), "{top:?}");
        assert_eq!(top[1], "");
    }

    #[test]
    fn the_mod_column_is_as_wide_as_the_longest_list() {
        let scan = scan(
            vec![
                lost(300.0, MapStatus::Ranked, "HD"),
                lost(200.0, MapStatus::Ranked, "HDDTHR"),
                lost(100.0, MapStatus::Ranked, ""),
            ],
            None,
        );
        let rows = lost_rows(&scan, &options(10, false, false));
        assert_eq!(mods_width(&rows), 3.0 * 30.0 + 2.0 * 2.0);
        assert_eq!(mods_width(&rows[..1]), 30.0);
        assert_eq!(mods_width(&[]), 0.0);
    }

    #[test]
    fn an_empty_picture_says_why_nothing_was_lost() {
        let mut scan = scan(Vec::new(), None);
        assert_eq!(lost_empty_text(&scan), "No lost plays found");
        scan.before_cutoff = Some(0);
        assert_eq!(
            lost_empty_text(&scan),
            "No osu!stable replays from before 9 October 2024, when osu! stopped deleting beaten scores. osu!lazer never deleted any"
        );
        scan.before_cutoff = Some(812);
        assert_eq!(
            lost_empty_text(&scan),
            "No lost plays among your 812 osu!stable replays from before 9 October 2024"
        );
    }

    #[test]
    fn no_lost_plays_still_renders() {
        let scan = scan(Vec::new(), None);
        assert!(lost_rows(&scan, &options(10, true, false)).is_empty());
        assert_eq!(lost_count(&scan, &options(10, false, false)), 0);
        assert_eq!(
            subtitle(&scan, &options(10, false, false)),
            "peppy scammed me for 0 of them!"
        );
        assert_eq!(mods_width(&[]), 0.0);
    }

    #[test]
    fn nm_has_no_icon() {
        let scan = scan(
            vec![
                lost(300.0, MapStatus::Ranked, "NM"),
                lost(200.0, MapStatus::Ranked, ""),
            ],
            None,
        );
        let rows = lost_rows(&scan, &options(10, false, false));
        assert!(rows.iter().all(|row| row.mods.is_empty()));
        assert_eq!(mods_width(&rows), 0.0);
    }

    #[test]
    fn the_accuracy_colour_follows_the_direction() {
        let mut result = potential(Vec::new(), None);
        result.current_accuracy = 98.1;
        result.potential_accuracy = 98.07;
        assert!(!stats(&result).accuracy_rises);
        result.potential_accuracy = 98.3;
        assert!(stats(&result).accuracy_rises);
        assert_eq!(stats(&result).accuracy_delta, "(+0.20%)");
    }

    #[test]
    fn the_stats_card_reads_from_to_with_the_change() {
        let result = potential(Vec::new(), None);
        let card = stats(&result);
        assert_eq!(card.pp_from, "5,000");
        assert_eq!(card.pp_to, "5,013 pp");
        assert_eq!(card.pp_delta, "(+12.5)");
        assert_eq!(card.accuracy_from, "98.10%");
        assert_eq!(card.accuracy_to, "98.07%");
        assert_eq!(card.accuracy_delta, "(\u{2212}0.03%)");
        assert_eq!(card.lost_in_top, "3");
    }

    #[test]
    fn a_picture_of_a_part_of_the_replays_says_so_under_its_title() {
        assert_eq!(subtitle_with("pp plays", ""), "pp plays");
        assert_eq!(
            subtitle_with("pp plays", "Replays here start in Jul 2021"),
            "pp plays \u{b7} Replays here start in Jul 2021"
        );
    }

    #[test]
    fn the_player_summary_adds_what_loved_plays_would_give() {
        let mut loved = weighted(1, false, "");
        loved.pp = 230.4;
        loved.beatmap_id = 5;
        loved.extra = Some(osu_scans_core::unranked_pp::Extra::Loved);
        let mut practice = loved.clone();
        practice.pp = 900.0;
        practice.beatmap_id = 6;
        practice.extra = Some(osu_scans_core::unranked_pp::Extra::Practice);
        let mut top = potential(Vec::new(), Some(1));
        top.extras = vec![loved, practice];
        let shown = super::player_summary(&scan(Vec::new(), Some(top)));
        assert_eq!(shown.unranked, "+230.4");
        let plain = super::player_summary(&scan(Vec::new(), Some(potential(Vec::new(), Some(1)))));
        assert_eq!(plain.unranked, "");
    }

    #[test]
    fn the_player_summary_tells_what_was_earned_the_reworks_and_what_could_be() {
        use osu_scans_app::timeline::{SavedSystem, SavedTimeline};
        use osu_scans_core::timeline::{ReworkChange, TimelinePoint};

        let mut shown = scan(Vec::new(), Some(potential(Vec::new(), Some(14_856))));
        let empty = super::player_summary(&shown);
        assert_eq!(
            (empty.rank.as_str(), empty.pp.as_str(), empty.lost.as_str()),
            ("#14,856", "5,000", "12.5")
        );
        assert_eq!((empty.reworks.as_str(), empty.earned.as_str()), ("", ""));
        let point = |time: i64, kept: f64| TimelinePoint {
            time,
            kept,
            all: kept,
            today: kept,
        };
        shown.timeline = Some(SavedTimeline {
            made_at: MADE_AT,
            first_play: Some(1_500_000_000),
            systems: vec![
                SavedSystem {
                    start: 0,
                    name: "Old".into(),
                    approximate: true,
                },
                SavedSystem {
                    start: 1_600_000_000,
                    name: "New".into(),
                    approximate: false,
                },
            ],
            points: vec![point(1_500_000_000, 5_200.0), point(MADE_AT, 5_000.0)],
            reworks: vec![ReworkChange {
                system: 1,
                time: 1_600_000_000,
                before: 5_400.0,
                after: 5_000.0,
                moved: Vec::new(),
            }],
            firsts_then: Vec::new(),
            firsts_now: Vec::new(),
            regains: Vec::new(),
            totals_then: Vec::new(),
            totals_now: Vec::new(),
            stars: Default::default(),
            formulas: Vec::new(),
            playcounts: Vec::new(),
            partial: false,
            first_lazer: None,
            lazer_since: None,
        });
        let full = super::player_summary(&shown);
        assert_eq!(
            (full.reworks.as_str(), full.earned.as_str()),
            ("\u{2248}\u{2212}400", "\u{2248}5,400")
        );
        assert_eq!(full.reworks_tone, crate::share::milestones::Tone::Down);
        let unranked = super::player_summary(&scan(Vec::new(), None));
        assert_eq!((unranked.rank.as_str(), unranked.lost.as_str()), ("", ""));
        for (potential_pp, expected) in [(5_000.44, "0"), (4_990.0, "0"), (5_000.5, "0.1")] {
            shown.potential.as_mut().unwrap().potential_pp = potential_pp;
            assert_eq!(
                super::player_summary(&shown).lost,
                expected,
                "{potential_pp}"
            );
        }
    }
}
