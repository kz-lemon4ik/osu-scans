use std::cell::{Cell, RefCell};
use std::rc::Rc;

use jiff::tz::TimeZone;
use osu_scans_app::rows::{thousands, weight_percent};
use osu_scans_core::grade::Grade;
use osu_scans_core::maps::MapStatus;
use osu_scans_core::unranked_pp::Extra;
use slint::{Color, Model, ModelNotify, ModelRc, ModelTracker, SharedString, VecModel};

use crate::milestones_panel::Sheet;
use crate::share::milestones::Scale;
use crate::table::{CopiedPlay, Detail, Item, Source, Tab, Table, copied_line, mod_acronyms, when};
use crate::{FootItem, ModPill, ScoreInfo, ScoreRow, SourceChip};

const MOD_FALLBACK: u32 = 0x9aa0aa;

pub fn grade_mark(grade: Grade) -> (i32, &'static str) {
    match grade {
        Grade::XH => (0, "Grade SS with Hidden"),
        Grade::X => (1, "Grade SS"),
        Grade::SH => (2, "Grade S with Hidden"),
        Grade::S => (3, "Grade S"),
        Grade::A => (4, "Grade A"),
        Grade::B => (5, "Grade B"),
        Grade::C => (6, "Grade C"),
        Grade::D => (7, "Grade D"),
    }
}

pub fn mod_color(acronym: &str) -> u32 {
    match acronym {
        "EZ" | "NF" | "HT" | "DC" => 0xb3ff66,
        "HR" | "SD" | "PF" | "DT" | "NC" | "HD" | "TC" | "FL" | "BL" | "ST" | "AC" => 0xff6666,
        "TP" | "DA" | "CL" | "RD" | "MR" | "AL" | "SG" => 0x8c66ff,
        "TR" | "WG" | "SI" | "GR" | "DF" | "WU" | "WD" | "BR" | "AD" | "MU" | "NS" | "MG"
        | "RP" | "AS" | "FR" | "BU" | "SY" | "DP" | "BM" => 0xff66aa,
        "AT" | "CN" | "RX" | "AP" | "SO" => 0x66ccff,
        "TD" | "SV2" => 0xffcc22,
        _ => MOD_FALLBACK,
    }
}

pub fn mod_name(acronym: &str) -> &str {
    match acronym {
        "EZ" => "Easy",
        "NF" => "No Fail",
        "HT" => "Half Time",
        "DC" => "Daycore",
        "HR" => "Hard Rock",
        "SD" => "Sudden Death",
        "PF" => "Perfect",
        "DT" => "Double Time",
        "NC" => "Nightcore",
        "HD" => "Hidden",
        "TC" => "Traceable",
        "FL" => "Flashlight",
        "BL" => "Blinds",
        "ST" => "Strict Tracking",
        "AC" => "Accuracy Challenge",
        "TP" => "Target Practice",
        "DA" => "Difficulty Adjust",
        "CL" => "Classic",
        "RD" => "Random",
        "MR" => "Mirror",
        "AL" => "Alternate",
        "SG" => "Single Tap",
        "AT" => "Autoplay",
        "CN" => "Cinema",
        "RX" => "Relax",
        "AP" => "Autopilot",
        "SO" => "Spun Out",
        "TR" => "Transform",
        "WG" => "Wiggle",
        "SI" => "Spin In",
        "GR" => "Grow",
        "DF" => "Deflate",
        "WU" => "Wind Up",
        "WD" => "Wind Down",
        "BR" => "Barrel Roll",
        "AD" => "Approach Different",
        "MU" => "Muted",
        "NS" => "No Scope",
        "MG" => "Magnetised",
        "RP" => "Repel",
        "AS" => "Adaptive Speed",
        "FR" => "Freeze Frame",
        "BU" => "Bubbles",
        "SY" => "Synesthesia",
        "DP" => "Depth",
        "BM" => "Bloom",
        "TD" => "Touch Device",
        "SV2" => "Score V2",
        other => other,
    }
}

pub fn beatmap_link(id: Option<u32>) -> String {
    id.map_or_else(String::new, |id| format!("b/{id}"))
}

pub fn lost_text(pp: f64, kept: f64) -> String {
    format!("\u{2212}{:.1} pp", (pp - kept).max(0.0))
}

fn counts_today(kept: f64, counted: f64) -> String {
    if counted - kept >= 0.05 {
        format!(" \u{b7} counts {counted:.1} pp today")
    } else {
        String::new()
    }
}

fn kept_tip(kept: f64, counted: f64) -> String {
    format!("osu! kept {kept:.1} pp{}", counts_today(kept, counted))
}

fn weight_tip(weight: f64, weighted: f64) -> String {
    if weight <= 0.0 {
        return String::new();
    }
    format!(
        "weighted {} \u{2192} {weighted:.1} pp",
        weight_percent(weight)
    )
}

const LOVED_LOSS: &str = "osu! gives no pp on Loved maps, so the loss counts as if it did";

const EARLY_LAZER: &str = "Played on osu!lazer before 30 January 2024: no pp on osu!";

pub const MOD_PILL_WIDTH: f32 = 30.0;
pub const MOD_PILL_GAP: f32 = 2.0;

thread_local! {
    static MOD_ICONS: std::collections::HashMap<&'static str, slint::Image> = crate::share::art::MODS
        .iter()
        .map(|(name, png)| (*name, slint::Image::from_rgba8(crate::share::art::buffer(png))))
        .collect();
}

pub fn play_mark(status: Option<MapStatus>, extra: Option<Extra>) -> (i32, &'static str) {
    if extra == Some(Extra::Practice) {
        (4, "Practice map: not on osu!")
    } else {
        status_mark(status)
    }
}

pub fn status_mark(status: Option<MapStatus>) -> (i32, &'static str) {
    match status {
        Some(MapStatus::Ranked) => (1, "Ranked"),
        Some(MapStatus::Approved) => (1, "Approved"),
        Some(MapStatus::Loved) => (2, "Loved"),
        Some(MapStatus::Qualified) => (1, "Qualified"),
        Some(MapStatus::Pending) => (0, "Pending"),
        Some(MapStatus::Wip) => (0, "Work in progress"),
        Some(MapStatus::Graveyard) => (0, "Graveyard"),
        Some(MapStatus::Unknown) | None => (0, "This version of the map is not on osu!"),
    }
}

pub fn mods_width(items: &[Item]) -> f32 {
    let longest = items
        .iter()
        .map(|item| mod_acronyms(&item.mods).len())
        .max()
        .unwrap_or(0);
    if longest == 0 {
        return 0.0;
    }
    longest as f32 * MOD_PILL_WIDTH + (longest - 1) as f32 * MOD_PILL_GAP
}

pub(crate) fn color(rgb: u32) -> Color {
    Color::from_rgb_u8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub fn chips(table: &Table, tab: Tab) -> ModelRc<SourceChip> {
    let sources = table.sources(tab);
    let chips: Vec<SourceChip> = Source::ALL
        .into_iter()
        .filter(|source| table.offers(tab, *source))
        .map(|source| {
            let (about, tip) = source.about();
            let count = match (tab, source) {
                (Tab::UnrankedPlays, Source::Lost) => Some(table.lost_extras(tab)),
                (Tab::UnrankedPlays, _) => Some(table.extras_of(Some(source))),
                _ if source.on(sources) => Some(table.in_list(tab, source)),
                _ => None,
            };
            let label = match count {
                Some(count) => format!("{} \u{b7} {}", source.label(), thousands(count as f64)),
                None => source.label().to_owned(),
            };
            SourceChip {
                index: source.index(),
                label: label.into(),
                on: source.on(sources),
                about: about.into(),
                tip: tip.into(),
                apart: source == Source::Lost,
            }
        })
        .collect();
    ModelRc::new(VecModel::from(chips))
}

pub(crate) fn mod_pills(mods: &str, mark: i32) -> ModelRc<ModPill> {
    let classic = (mark == crate::share::milestones::CLASSIC).then_some("CL");
    let pills: Vec<ModPill> = mod_acronyms(mods)
        .into_iter()
        .chain(classic)
        .map(|acronym| {
            let icon = MOD_ICONS.with(|icons| icons.get(acronym).cloned());
            ModPill {
                text: acronym.into(),
                name: mod_name(acronym).into(),
                color: color(mod_color(acronym)),
                has_icon: icon.is_some(),
                icon: icon.unwrap_or_default(),
            }
        })
        .collect();
    ModelRc::new(VecModel::from(pills))
}

pub fn row(item: &Item) -> ScoreRow {
    let (grade, rank) = grade_mark(item.grade);
    let (place, sub_red, pp_tip, lost) = match &item.detail {
        Detail::Lost {
            kept_pp,
            counted_pp,
        } => (
            String::new(),
            lost_text(item.pp, *counted_pp),
            match item.status {
                Some(MapStatus::Loved) => {
                    format!("{} \u{b7} {LOVED_LOSS}", kept_tip(*kept_pp, *counted_pp))
                }
                _ => kept_tip(*kept_pp, *counted_pp),
            },
            false,
        ),
        Detail::Weighted {
            place,
            weight,
            weighted,
            lost,
        } => (
            place.to_string(),
            item.kept_pp
                .filter(|_| *lost)
                .map_or_else(String::new, |kept| lost_text(item.pp, kept)),
            match item.kept_pp.filter(|_| *lost) {
                Some(kept) => format!(
                    "{} \u{b7} {}",
                    kept_tip(kept, kept),
                    weight_tip(*weight, *weighted)
                ),
                None => weight_tip(*weight, *weighted),
            },
            *lost,
        ),
    };
    let mark = play_mark(item.status, item.extra);
    ScoreRow {
        rank: rank.into(),
        grade,
        place: place.into(),
        title: item.title.as_str().into(),
        artist: item.artist.as_str().into(),
        version: item.version.as_str().into(),
        creator: item.creator.as_str().into(),
        date: item.date.as_str().into(),
        date_short: item.date_short.as_str().into(),
        link: beatmap_link(item.beatmap_id).into(),
        beatmap_id: item.beatmap_id.map_or(0, |id| id as i32),
        mods: mod_pills(&item.mods, item.lazer),
        acc: format!("{:.2}%", item.accuracy).into(),
        pp: format!("{:.0}", item.pp).into(),
        sub_red: sub_red.into(),
        pp_tip: if item.lazer == 2 {
            format!("{EARLY_LAZER} \u{b7} {pp_tip}")
        } else {
            pp_tip
        }
        .into(),
        lost,
        practice: item.extra == Some(Extra::Practice),
        fresh: item.fresh,
        replay: item.replay,
        status_icon: mark.0,
        status_tip: mark.1.into(),
        lazer: item.lazer,
    }
}

pub fn score_info(item: &Item) -> ScoreInfo {
    let (grade, rank) = grade_mark(item.grade);
    let (loss, weight, kept) = match &item.detail {
        Detail::Lost {
            kept_pp,
            counted_pp,
        } => (
            lost_text(item.pp, *counted_pp),
            String::new(),
            match item.kept_score {
                Some(score) => format!(
                    "osu! kept a play with a score of {} and {kept_pp:.1} pp{}",
                    thousands(f64::from(score)),
                    counts_today(*kept_pp, *counted_pp)
                ),
                None => kept_tip(*kept_pp, *counted_pp),
            },
        ),
        Detail::Weighted {
            weight,
            weighted,
            lost,
            ..
        } => (
            item.kept_pp
                .filter(|_| *lost)
                .map_or_else(String::new, |kept| lost_text(item.pp, kept)),
            weight_tip(*weight, *weighted),
            item.kept_pp
                .map_or_else(String::new, |kept| kept_tip(kept, kept)),
        ),
    };
    let mark = play_mark(item.status, item.extra);
    ScoreInfo {
        rank: rank.into(),
        grade,
        title: item.title.as_str().into(),
        byline: byline(&item.artist, &item.creator).into(),
        version: item.version.as_str().into(),
        mods: mod_pills(&item.mods, item.lazer),
        score: thousands(item.score as f64).into(),
        accuracy: format!("{:.2}%", item.accuracy).into(),
        combo: item
            .combo
            .map_or_else(String::new, |combo| {
                format!("{}x", thousands(f64::from(combo)))
            })
            .into(),
        n100: item.hits.n100.to_string().into(),
        n50: item.hits.n50.to_string().into(),
        misses: item.hits.misses.to_string().into(),
        pp: format!("{:.0}", item.pp).into(),
        unit: "pp".into(),
        page: SharedString::new(),
        loss: loss.into(),
        weight: weight.into(),
        kept: kept.into(),
        date: item.date.as_str().into(),
        status_icon: mark.0,
        status_tip: mark.1.into(),
        beatmap_id: item.beatmap_id.map_or(0, |id| id as i32),
    }
}

fn byline(artist: &str, creator: &str) -> String {
    let by = (!artist.is_empty()).then(|| format!("by {artist}"));
    let mapper = (!creator.is_empty()).then(|| format!("mapped by {creator}"));
    let parts: Vec<String> = [by, mapper].into_iter().flatten().collect();
    parts.join(" \u{b7} ")
}

fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

fn notes_of(sheet: &Sheet) -> String {
    [
        sheet.first.overweighted.then_some("overweighted map"),
        (!sheet.note.is_empty()).then_some(sheet.note.as_str()),
        sheet.fair.then_some("first without overweighted"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" \u{b7} ")
}

pub fn milestone_info(sheet: &Sheet, zone: &TimeZone) -> ScoreInfo {
    let first = &sheet.first;
    let Some(details) = first.details.as_deref() else {
        return ScoreInfo::default();
    };
    let (grade, rank) = grade_mark(details.grade);
    let (unit, now) = match sheet.scale {
        Scale::Pp => ("pp", format!("{} pp today", sheet.scale.show(first.now))),
        Scale::Stars => (
            "\u{2605}",
            format!("{}\u{2605} today", sheet.scale.show(first.now)),
        ),
    };
    let (status_icon, status_tip) = if details.loved {
        status_mark(Some(MapStatus::Loved))
    } else if details.unranked {
        (0, "Unranked")
    } else {
        (0, "")
    };
    ScoreInfo {
        rank: rank.into(),
        grade,
        title: first.title.as_str().into(),
        byline: byline(&details.artist, &details.creator).into(),
        version: first.version.as_str().into(),
        mods: mod_pills(&first.mods, sheet.mark),
        score: thousands(details.score as f64).into(),
        accuracy: format!("{:.2}%", details.accuracy).into(),
        combo: format!("{}x", thousands(f64::from(details.max_combo))).into(),
        n100: details.hits.n100.to_string().into(),
        n50: details.hits.n50.to_string().into(),
        misses: details.hits.misses.to_string().into(),
        pp: sheet.scale.show(first.then).into(),
        unit: unit.into(),
        loss: SharedString::new(),
        weight: now.into(),
        kept: sentence(&notes_of(sheet)).into(),
        date: when(first.time, zone).into(),
        status_icon,
        status_tip: status_tip.into(),
        beatmap_id: i32::try_from(first.beatmap_id).unwrap_or_default(),
        page: details.score_page.as_deref().unwrap_or_default().into(),
    }
}

pub fn milestone_text(sheet: &Sheet, zone: &TimeZone) -> String {
    let first = &sheet.first;
    let Some(details) = first.details.as_deref() else {
        return String::new();
    };
    let value = match sheet.scale {
        Scale::Pp => format!("{:.2}pp", first.then),
        Scale::Stars => format!("{}\u{2605}", sheet.scale.show(first.then)),
    };
    copied_line(&CopiedPlay {
        artist: &details.artist,
        title: &first.title,
        version: &first.version,
        mods: &first.mods,
        accuracy: details.accuracy,
        value: &value,
        date: &when(first.time, zone),
    })
}

pub fn foot(table: &Table, tab: Tab) -> ModelRc<FootItem> {
    let items: Vec<FootItem> = table
        .footer(tab)
        .into_iter()
        .zip(table.footer_tones(tab))
        .map(|((label, value), tone)| match value.split_once(" → ") {
            Some((now, potential)) => FootItem {
                tone,
                label: label.into(),
                value: format!("{now} →").into(),
                tail: potential.into(),
            },
            None => FootItem {
                tone,
                label: label.into(),
                value: value.into(),
                tail: "".into(),
            },
        })
        .collect();
    ModelRc::new(VecModel::from(items))
}

pub struct RowsModel {
    table: Rc<RefCell<Table>>,
    tab: Cell<Tab>,
    shown: RefCell<Option<Vec<usize>>>,
    notify: ModelNotify,
}

impl RowsModel {
    pub fn new(table: Rc<RefCell<Table>>) -> Self {
        Self {
            table,
            tab: Cell::new(Tab::Lost),
            shown: RefCell::new(None),
            notify: ModelNotify::default(),
        }
    }

    pub fn show(&self, tab: Tab) {
        self.tab.set(tab);
        *self.shown.borrow_mut() = None;
        self.notify.reset();
    }

    pub fn narrow(&self, rows: Option<Vec<usize>>) {
        *self.shown.borrow_mut() = rows;
        self.notify.reset();
    }

    pub fn source(&self, row: usize) -> Option<usize> {
        match &*self.shown.borrow() {
            Some(rows) => rows.get(row).copied(),
            None => Some(row),
        }
    }

    pub fn refresh(&self) {
        self.notify.reset();
    }
}

impl Model for RowsModel {
    type Data = ScoreRow;

    fn row_count(&self) -> usize {
        match &*self.shown.borrow() {
            Some(rows) => rows.len(),
            None => self.table.borrow().rows(self.tab.get()).len(),
        }
    }

    fn row_data(&self, row_index: usize) -> Option<ScoreRow> {
        let index = self.source(row_index)?;
        let tab = self.tab.get();
        let mut shown = self.table.borrow().rows(tab).get(index).map(row)?;
        if tab == Tab::Lost {
            shown.place = (index + 1).to_string().into();
        }
        Some(shown)
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

#[cfg(test)]
mod tests {
    use jiff::tz::TimeZone;
    use osu_scans_app::history::{SavedScan, VERSION};
    use osu_scans_app::pipeline::PotentialResult;
    use osu_scans_app::rows::{Hits, LostRow, PotentialRow};
    use osu_scans_core::grade::Grade;
    use osu_scans_core::maps::MapStatus;
    use slint::Model;

    use osu_scans_core::unranked_pp::Extra;

    use super::{
        beatmap_link, foot, grade_mark, lost_text, milestone_info, milestone_text, mod_acronyms,
        mod_color, mods_width, row, score_info, weight_tip,
    };
    use crate::milestones_panel::Sheet;
    use crate::milestones_panel::tests::{detailed, first};
    use crate::share::milestones::Scale;
    use crate::table::{Source, Tab, Table};

    fn sheet(scale: Scale, then: f64, now: f64) -> Sheet {
        let mut first = detailed(&first(4242));
        first.then = then;
        first.now = now;
        first.time = 1_500_000_000;
        first.mods = "HDDT".to_owned();
        Sheet {
            first,
            scale,
            note: String::new(),
            fair: false,
            mark: 0,
        }
    }

    #[test]
    fn the_sheet_of_a_milestone_shows_its_play() {
        let shown = milestone_info(&sheet(Scale::Pp, 1_527.4, 1_219.0), &TimeZone::UTC);
        assert_eq!(
            (shown.title.as_str(), shown.version.as_str()),
            ("Song", "Insane")
        );
        assert_eq!(shown.byline, "by Artist \u{b7} mapped by Mapper");
        assert_eq!((shown.grade, shown.rank.as_str()), (3, "Grade S"));
        assert_eq!(
            (shown.score.as_str(), shown.accuracy.as_str()),
            ("4,100,000", "98.65%")
        );
        assert_eq!(shown.combo, "1,700x");
        assert_eq!(
            [shown.n100, shown.n50, shown.misses],
            ["5", "2", "1"].map(slint::SharedString::from)
        );
        assert_eq!((shown.pp.as_str(), shown.unit.as_str()), ("1,527", "pp"));
        assert_eq!(shown.weight, "1,219 pp today");
        assert_eq!(shown.date, "14 July 2017 \u{b7} 02:40");
        assert_eq!(shown.page, "osu/77");
        assert_eq!(shown.beatmap_id, 42_420);
        assert_eq!(shown.mods.row_count(), 2);
        assert_eq!((shown.loss.as_str(), shown.kept.as_str()), ("", ""));
        assert_eq!(shown.status_tip, "");
    }

    #[test]
    fn the_sheet_of_a_star_milestone_counts_in_stars_and_marks_loved_maps() {
        let mut star = sheet(Scale::Stars, 8.256, 8.6);
        star.first.details.as_mut().unwrap().loved = true;
        let shown = milestone_info(&star, &TimeZone::UTC);
        assert_eq!(
            (shown.pp.as_str(), shown.unit.as_str()),
            ("8.25", "\u{2605}")
        );
        assert_eq!(shown.weight, "8.60\u{2605} today");
        assert_eq!((shown.status_icon, shown.status_tip.as_str()), (2, "Loved"));
        let mut grave = sheet(Scale::Stars, 8.256, 8.6);
        grave.first.details.as_mut().unwrap().unranked = true;
        let shown = milestone_info(&grave, &TimeZone::UTC);
        assert_eq!(
            (shown.status_icon, shown.status_tip.as_str()),
            (0, "Unranked")
        );
    }

    #[test]
    fn the_sheet_of_a_milestone_says_what_its_card_notes() {
        let mut noted = sheet(Scale::Pp, 527.0, 219.0);
        noted.note = "earlier: 5 Sep 2018".to_owned();
        noted.first.overweighted = true;
        noted.first.details.as_mut().unwrap().score_page = None;
        noted.first.beatmap_id = 0;
        let shown = milestone_info(&noted, &TimeZone::UTC);
        assert_eq!(shown.kept, "Overweighted map \u{b7} earlier: 5 Sep 2018");
        noted.fair = true;
        let shown = milestone_info(&noted, &TimeZone::UTC);
        assert_eq!(
            shown.kept,
            "Overweighted map \u{b7} earlier: 5 Sep 2018 \u{b7} first without overweighted"
        );
        noted.first.overweighted = false;
        let shown = milestone_info(&noted, &TimeZone::UTC);
        assert_eq!(
            shown.kept,
            "Earlier: 5 Sep 2018 \u{b7} first without overweighted"
        );
        noted.fair = false;
        noted.first.overweighted = true;
        noted.note = String::new();
        let shown = milestone_info(&noted, &TimeZone::UTC);
        assert_eq!(shown.kept, "Overweighted map");
        noted.first.overweighted = false;
        assert_eq!(milestone_info(&noted, &TimeZone::UTC).kept, "");
        let shown = milestone_info(&noted, &TimeZone::UTC);
        assert_eq!((shown.page.as_str(), shown.beatmap_id), ("", 0));
    }

    #[test]
    fn a_milestone_copies_the_line_of_a_row() {
        assert_eq!(
            milestone_text(&sheet(Scale::Pp, 1_527.4, 1_219.0), &TimeZone::UTC),
            "Artist - Song [Insane] +HDDT | 98.65% | 1527.40pp | 14 July 2017 02:40"
        );
        let mut plain = sheet(Scale::Stars, 8.256, 8.6);
        plain.first.mods = String::new();
        assert_eq!(
            milestone_text(&plain, &TimeZone::UTC),
            "Artist - Song [Insane] +NM | 98.65% | 8.25\u{2605} | 14 July 2017 02:40"
        );
    }

    fn potential_foot() -> Vec<crate::FootItem> {
        let mut scan = SavedScan {
            version: VERSION,
            made_at: 1_794_649_471,
            player_id: 1,
            player_name: "Player".into(),
            include_all: false,
            check_missing: false,
            lost: vec![LostRow {
                pp: 400.0,
                kept_pp: 380.0,
                counted_pp: None,
                score: 1_234_567,
                kept_score: 1_000_000,
                mods: String::new(),
                unix_time: 1_725_406_740,
                played: "2024-09-03".into(),
                status: MapStatus::Ranked,
                beatmap_md5: "0b577cbe9bc774600d20cfa17c0aa94c".into(),
                beatmap_id: Some(5),
                beatmapset_id: None,
                artist: "A".into(),
                title: "T".into(),
                version: "Insane".into(),
                file: "a.osr".into(),
                creator: "Mapper".into(),
                hits: Hits {
                    n300: 400,
                    n100: 10,
                    n50: 1,
                    misses: 0,
                },
                accuracy: 97.0,
                grade: Grade::S,
                max_combo: 500,
            }],
            lost_total: 1,
            lost_ranked: 1,
            before_cutoff: None,
            timeline: None,
            restored_timeline: None,
            coverage: None,
            profile: None,
            potential: None,
            missing: None,
        };
        scan.potential = Some(osu_scans_app::pipeline::PotentialResult {
            current_pp: 8479.0,
            potential_pp: 8668.0,
            current_accuracy: 98.38,
            potential_accuracy: 97.95,
            global_rank: Some(14_856),
            lost_in_top: 2,
            extras_counted: false,
            rows: Vec::new(),
            online: Vec::new(),
            extras: Vec::new(),
        });
        let mut table = Table::in_zone(&scan, &TimeZone::UTC);
        table.toggle(Tab::UnrankedTop, Source::Lost);
        let shown = row(&table.rows(Tab::UnrankedTop)[0]);
        assert_eq!(
            (shown.status_icon, shown.status_tip.as_str()),
            (1, "Ranked")
        );
        assert_eq!(shown.sub_red, "\u{2212}20.0 pp");
        assert!(shown.lost);
        foot(&table, Tab::UnrankedTop).iter().collect()
    }

    #[test]
    fn only_the_counted_accuracy_takes_the_tone_in_the_top_foot() {
        let items = potential_foot();
        let accuracy = &items[3];
        assert_eq!(accuracy.label, "Accuracy");
        assert_eq!(accuracy.value, "98.38% →");
        assert_eq!(accuracy.tail, "97.00%");
        assert_eq!(accuracy.tone, -1);
        assert_eq!(items[0].value, "8,479 pp");
        assert_eq!(items[0].tone, 0);
        assert_eq!(items[0].tail, "");
    }

    #[test]
    fn the_top_foot_counts_the_plays_it_added() {
        let items = potential_foot();
        assert_eq!(items[1].value, "8,879 pp");
        assert_eq!(items[4].label, "New in your top");
        assert_eq!(items[4].value, "1");
        assert_eq!(items[4].tone, 0);
    }

    #[test]
    fn every_grade_has_its_own_art_and_a_name() {
        let shown: Vec<(i32, &str)> = [
            Grade::XH,
            Grade::X,
            Grade::SH,
            Grade::S,
            Grade::A,
            Grade::B,
            Grade::C,
            Grade::D,
        ]
        .into_iter()
        .map(grade_mark)
        .collect();
        assert_eq!(
            shown,
            [
                (0, "Grade SS with Hidden"),
                (1, "Grade SS"),
                (2, "Grade S with Hidden"),
                (3, "Grade S"),
                (4, "Grade A"),
                (5, "Grade B"),
                (6, "Grade C"),
                (7, "Grade D"),
            ]
        );
    }

    #[test]
    fn mods_are_split_in_pairs_and_coloured_by_type() {
        assert_eq!(mod_acronyms("HDDT"), ["HD", "DT"]);
        assert_eq!(mod_acronyms("HDTCDA"), ["HD", "TC", "DA"]);
        assert_eq!(mod_acronyms("DTSV2DA"), ["DT", "SV2", "DA"]);
        assert!(mod_acronyms("").is_empty());
        assert_eq!(mod_color("HD"), 0xff6666);
        assert_eq!(mod_color("EZ"), 0xb3ff66);
        assert_eq!(mod_color("SO"), 0x66ccff);
        assert_eq!(mod_color("TD"), 0xffcc22);
    }

    #[test]
    fn sub_texts_follow_the_spec() {
        assert_eq!(
            weight_tip(0.95_f64.powi(104), 1.9),
            "weighted 0.48% \u{2192} 1.9 pp"
        );
        assert_eq!(
            weight_tip(0.95_f64.powi(199), 0.0),
            "weighted <0.01% \u{2192} 0.0 pp"
        );
        assert_eq!(weight_tip(0.0, 0.0), "");
        assert_eq!(lost_text(411.87, 400.0), "\u{2212}11.9 pp");
        assert_eq!(beatmap_link(Some(77)), "b/77");
        assert_eq!(beatmap_link(None), "");
    }

    #[test]
    fn a_row_keeps_cyrillic_and_japanese_titles_whole() {
        let lost = LostRow {
            pp: 111.87,
            kept_pp: 100.0,
            counted_pp: None,
            score: 1_234_567,
            kept_score: 1_000_000,
            mods: "HDDT".into(),
            unix_time: 1_725_406_740,
            played: "2024-09-03".into(),
            status: MapStatus::Loved,
            beatmap_md5: "0b577cbe9bc774600d20cfa17c0aa94c".into(),
            beatmap_id: Some(5),
            beatmapset_id: None,
            artist: "Кино".into(),
            title: "ようこそジャパリパークへ".into(),
            version: "Insane".into(),
            file: "a.osr".into(),
            creator: "Mapper".into(),
            hits: Hits {
                n300: 400,
                n100: 12,
                n50: 3,
                misses: 1,
            },
            accuracy: 98.5,
            grade: Grade::A,
            max_combo: 500,
        };
        let scan = SavedScan {
            version: VERSION,
            made_at: 1_725_406_740,
            player_id: 1,
            player_name: "Player".into(),
            include_all: false,
            check_missing: false,
            lost: vec![lost],
            lost_total: 1,
            lost_ranked: 0,
            before_cutoff: None,
            timeline: None,
            restored_timeline: None,
            coverage: None,
            profile: None,
            potential: None,
            missing: None,
        };
        let table = Table::in_zone(&scan, &TimeZone::UTC);
        let shown = row(&table.rows(Tab::Lost)[0]);
        assert_eq!(shown.artist, "Кино");
        assert_eq!(shown.title, "ようこそジャパリパークへ");
        assert_eq!(shown.sub_red, "\u{2212}11.9 pp");
        assert!(shown.pp_tip.starts_with("osu! kept 100.0 pp \u{b7} "));
        assert_eq!(shown.status_icon, 2);
        assert_eq!(shown.link, "b/5");
        assert_eq!(shown.mods.row_count(), 2);
    }

    fn saved(lost: Vec<LostRow>) -> SavedScan {
        SavedScan {
            version: VERSION,
            made_at: 1_725_406_740,
            player_id: 1,
            player_name: "Player".into(),
            include_all: true,
            check_missing: false,
            lost_total: lost.len(),
            lost_ranked: lost.len(),
            lost,
            before_cutoff: None,
            timeline: None,
            restored_timeline: None,
            coverage: None,
            profile: None,
            missing: None,
            potential: None,
        }
    }

    fn potential_row(place: usize, pp: f64, status: MapStatus) -> PotentialRow {
        PotentialRow {
            kept: None,
            place,
            pp,
            weight: 1.0,
            weighted: pp,
            lost: false,
            beatmap_id: 7,
            beatmapset_id: None,
            artist: "A".into(),
            title: "T".into(),
            version: "V".into(),
            creator: "C".into(),
            mods: String::new(),
            accuracy: 99.0,
            unix_time: 1_725_406_740,
            played: "2024-09-03".into(),
            hits: Hits {
                n300: 400,
                n100: 10,
                n50: 1,
                misses: 0,
            },
            score: 2_000_000,
            grade: Grade::A,
            status,
            kept_pp: None,
            extra: None,
            lazer: false,
        }
    }

    fn potential(rows: Vec<PotentialRow>) -> PotentialResult {
        PotentialResult {
            current_pp: 8479.0,
            potential_pp: 8668.0,
            current_accuracy: 98.38,
            potential_accuracy: 97.95,
            global_rank: Some(14_856),
            lost_in_top: 1,
            extras_counted: false,
            rows,
            online: Vec::new(),
            extras: Vec::new(),
        }
    }

    #[test]
    fn a_lost_row_of_the_top_is_marked_by_its_status_and_tells_its_loss() {
        let mut scan = saved(Vec::new());
        let weighted = |place, pp, lost, status, kept_pp| PotentialRow {
            lost,
            kept_pp,
            ..potential_row(place, pp, status)
        };
        scan.potential = Some(potential(vec![
            weighted(1, 415.0, true, MapStatus::Ranked, Some(331.8)),
            weighted(2, 400.0, false, MapStatus::Ranked, None),
        ]));
        let table = Table::in_zone(&scan, &TimeZone::UTC);
        let rows = table.rows(Tab::Top);
        let (lost, plain) = (row(&rows[0]), row(&rows[1]));
        assert_eq!((lost.status_icon, lost.status_tip.as_str()), (1, "Ranked"));
        assert_eq!(lost.sub_red, "\u{2212}83.2 pp");
        assert!(lost.lost);
        assert!(
            lost.pp_tip.contains("osu! kept 331.8 pp"),
            "{}",
            lost.pp_tip
        );
        assert!(lost.pp_tip.contains("weighted 100%"), "{}", lost.pp_tip);
        assert_eq!((plain.sub_red.as_str(), plain.status_icon), ("", 1));
        let sheet = score_info(&rows[0]);
        assert_eq!(sheet.loss, "\u{2212}83.2 pp");
        assert_eq!(sheet.weight, "weighted 100% \u{2192} 415.0 pp");
        assert_eq!(score_info(&rows[1]).loss, "");
    }

    #[test]
    fn a_loss_on_a_loved_map_says_that_osu_gives_no_pp_there() {
        let mut play = lost_row();
        play.status = MapStatus::Loved;
        let table = Table::in_zone(&saved(vec![play]), &TimeZone::UTC);
        let shown = row(&table.rows(Tab::Lost)[0]);
        assert_eq!((shown.status_icon, shown.status_tip.as_str()), (2, "Loved"));
        assert!(
            shown
                .pp_tip
                .ends_with("osu! gives no pp on Loved maps, so the loss counts as if it did"),
            "{}",
            shown.pp_tip
        );
    }

    #[test]
    fn rows_mark_their_status_with_the_icons_of_the_site() {
        use super::status_mark;

        assert_eq!(status_mark(Some(MapStatus::Ranked)), (1, "Ranked"));
        assert_eq!(status_mark(Some(MapStatus::Approved)), (1, "Approved"));
        assert_eq!(status_mark(Some(MapStatus::Loved)), (2, "Loved"));
        assert_eq!(status_mark(Some(MapStatus::Qualified)), (1, "Qualified"));
        assert_eq!(status_mark(Some(MapStatus::Graveyard)), (0, "Graveyard"));
        assert_eq!(status_mark(Some(MapStatus::Wip)), (0, "Work in progress"));
        assert_eq!(
            status_mark(None),
            (0, "This version of the map is not on osu!")
        );
        let lost_ranked = LostRow {
            status: MapStatus::Ranked,
            ..lost_row()
        };
        let lost_loved = LostRow {
            status: MapStatus::Loved,
            ..lost_row()
        };
        let scan = SavedScan {
            version: VERSION,
            made_at: 1_725_406_740,
            player_id: 1,
            player_name: "Player".into(),
            include_all: true,
            check_missing: false,
            lost: vec![lost_ranked, lost_loved],
            lost_total: 2,
            lost_ranked: 1,
            before_cutoff: None,
            timeline: None,
            restored_timeline: None,
            coverage: None,
            profile: None,
            potential: None,
            missing: None,
        };
        let table = Table::in_zone(&scan, &TimeZone::UTC);
        let marks: Vec<i32> = table
            .rows(Tab::Lost)
            .iter()
            .map(|item| row(item).status_icon)
            .collect();
        assert_eq!(marks, [1, 2]);
    }

    #[test]
    fn lost_plays_are_numbered_in_the_order_they_are_listed() {
        let lost: Vec<LostRow> = [300.0, 100.0, 200.0]
            .map(|pp| LostRow {
                pp,
                title: format!("T{pp}"),
                ..lost_row()
            })
            .to_vec();
        let scan = SavedScan {
            version: VERSION,
            made_at: 1_725_406_740,
            player_id: 1,
            player_name: "Player".into(),
            include_all: false,
            check_missing: false,
            lost,
            lost_total: 3,
            lost_ranked: 3,
            before_cutoff: None,
            timeline: None,
            restored_timeline: None,
            coverage: None,
            profile: None,
            potential: None,
            missing: None,
        };
        let table = std::rc::Rc::new(std::cell::RefCell::new(Table::in_zone(
            &scan,
            &TimeZone::UTC,
        )));
        let model = super::RowsModel::new(table);
        model.show(Tab::Lost);
        let places: Vec<String> = (0..3)
            .map(|index| model.row_data(index).unwrap().place.to_string())
            .collect();
        assert_eq!(places, ["1", "2", "3"]);
        model.narrow(Some(vec![2]));
        assert_eq!(model.row_data(0).unwrap().place, "3");
    }

    #[test]
    fn a_lost_row_is_measured_against_what_osu_counts_now() {
        let lost = LostRow {
            pp: 356.0,
            kept_pp: 240.0,
            counted_pp: Some(320.0),
            score: 9_000_000,
            kept_score: 9_500_000,
            mods: "HD".into(),
            unix_time: 1_700_000_000,
            played: "2023-11-14".into(),
            status: MapStatus::Ranked,
            beatmap_md5: "0b577cbe9bc774600d20cfa17c0aa94c".into(),
            beatmap_id: Some(6),
            beatmapset_id: None,
            artist: "A".into(),
            title: "T".into(),
            version: "V".into(),
            file: "b.osr".into(),
            creator: "M".into(),
            hits: Hits {
                n300: 400,
                n100: 2,
                n50: 0,
                misses: 0,
            },
            accuracy: 99.6,
            grade: Grade::S,
            max_combo: 600,
        };
        let scan = SavedScan {
            version: VERSION,
            made_at: 1_725_406_740,
            player_id: 1,
            player_name: "Player".into(),
            include_all: false,
            check_missing: false,
            lost: vec![lost],
            lost_total: 1,
            lost_ranked: 1,
            before_cutoff: None,
            timeline: None,
            restored_timeline: None,
            coverage: None,
            profile: None,
            potential: None,
            missing: None,
        };
        let table = Table::in_zone(&scan, &TimeZone::UTC);
        let shown = row(&table.rows(Tab::Lost)[0]);
        assert_eq!(shown.sub_red, "\u{2212}36.0 pp");
        assert_eq!(
            shown.pp_tip,
            "osu! kept 240.0 pp \u{b7} counts 320.0 pp today"
        );
        assert!(
            table
                .footer(Tab::Lost)
                .contains(&("Average loss".to_owned(), "36.0 pp".to_owned()))
        );
    }

    fn one_row_table(lost: LostRow) -> Table {
        let scan = SavedScan {
            version: VERSION,
            made_at: 1_725_406_740,
            player_id: 1,
            player_name: "Player".into(),
            include_all: true,
            check_missing: false,
            lost: vec![lost],
            lost_total: 1,
            lost_ranked: 1,
            before_cutoff: None,
            timeline: None,
            restored_timeline: None,
            coverage: None,
            profile: None,
            missing: None,
            potential: None,
        };
        Table::in_zone(&scan, &TimeZone::UTC)
    }

    #[test]
    fn the_score_of_a_lost_play_tells_everything_about_it() {
        let table = one_row_table(LostRow {
            pp: 415.04,
            kept_pp: 331.8,
            counted_pp: Some(340.0),
            score: 871_349,
            kept_score: 942_801,
            mods: "HDDT".into(),
            unix_time: 1_725_406_740,
            beatmap_id: Some(42),
            accuracy: 98.654,
            max_combo: 774,
            hits: Hits {
                n300: 500,
                n100: 12,
                n50: 3,
                misses: 1,
            },
            ..lost_row()
        });
        let shown = score_info(&table.rows(Tab::Lost)[0]);
        assert_eq!(shown.title, "T");
        assert_eq!(shown.byline, "by A \u{b7} mapped by C");
        assert_eq!(shown.version, "V");
        assert_eq!(shown.score, "871,349");
        assert_eq!(shown.accuracy, "98.65%");
        assert_eq!(shown.combo, "774x");
        assert_eq!(shown.n100, "12");
        assert_eq!(shown.n50, "3");
        assert_eq!(shown.misses, "1");
        assert_eq!(shown.pp, "415");
        assert_eq!(shown.loss, "\u{2212}75.0 pp");
        assert_eq!(
            shown.kept,
            "osu! kept a play with a score of 942,801 and 331.8 pp \u{b7} counts 340.0 pp today"
        );
        assert_eq!(shown.date, "3 September 2024 \u{b7} 23:39");
        assert_eq!(shown.beatmap_id, 42);
        assert_eq!(
            (shown.status_icon, shown.status_tip.as_str()),
            (1, "Ranked")
        );
        assert_eq!(shown.mods.row_count(), 2);
        assert!(shown.weight.is_empty());
    }

    #[test]
    fn the_score_of_a_top_play_tells_its_weight_and_hides_what_is_not_known() {
        let item = crate::table::Item::weighted_for_tests(1, 440.0, 0.95, 418.0);
        let shown = score_info(&item);
        assert_eq!(shown.weight, "weighted 95% \u{2192} 418.0 pp");
        assert_eq!(row(&item).pp_tip, "weighted 95% \u{2192} 418.0 pp");
        assert!(shown.combo.is_empty());
        assert!(shown.kept.is_empty());
        assert!(shown.loss.is_empty());
    }

    #[test]
    fn a_practice_play_has_its_own_mark_and_an_unranked_one_keeps_its_status() {
        let mut item = crate::table::Item::weighted_for_tests(3, 300.0, 0.0, 0.0);
        item.extra = Some(Extra::Practice);
        item.status = Some(MapStatus::Unknown);
        let shown = row(&item);
        assert!(shown.practice);
        assert_eq!(
            (shown.status_icon, shown.status_tip.as_str()),
            (4, "Practice map: not on osu!")
        );
        let sheet = score_info(&item);
        assert_eq!(
            (sheet.status_icon, sheet.status_tip.as_str()),
            (4, "Practice map: not on osu!")
        );
        assert!(shown.pp_tip.is_empty());
        item.extra = Some(Extra::Unranked);
        item.status = Some(MapStatus::Graveyard);
        let grave = row(&item);
        assert_eq!(
            (grave.status_icon, grave.status_tip.as_str()),
            (0, "Graveyard")
        );
        item.extra = Some(Extra::Loved);
        item.status = Some(MapStatus::Loved);
        let loved = row(&item);
        assert!(!loved.practice);
        assert_eq!(loved.status_icon, 2);
    }

    #[test]
    fn mods_are_named_in_full() {
        let table = one_row_table(LostRow {
            mods: "EZHDDTFL".into(),
            ..lost_row()
        });
        let shown = row(&table.rows(Tab::Lost)[0]);
        let names: Vec<_> = shown.mods.iter().map(|one| one.name.to_string()).collect();
        assert_eq!(names, ["Easy", "Hidden", "Double Time", "Flashlight"]);
        assert_eq!(super::mod_name("XX"), "XX");
    }

    #[test]
    fn mods_column_fits_the_longest_list() {
        let with = |mods: &str| {
            let mut row = lost_row();
            row.mods = mods.into();
            row
        };
        let scan = |rows| SavedScan {
            version: VERSION,
            made_at: 0,
            player_id: 1,
            player_name: "Player".into(),
            include_all: true,
            check_missing: false,
            lost: rows,
            lost_total: 0,
            lost_ranked: 0,
            before_cutoff: None,
            timeline: None,
            restored_timeline: None,
            coverage: None,
            profile: None,
            potential: None,
            missing: None,
        };
        let table = Table::in_zone(
            &scan(vec![with(""), with("HD"), with("HDHRDTFL")]),
            &TimeZone::UTC,
        );
        assert_eq!(mods_width(table.rows(Tab::Lost)), 4.0 * 30.0 + 3.0 * 2.0);
        let table = Table::in_zone(&scan(vec![with(""), with("DT")]), &TimeZone::UTC);
        assert_eq!(mods_width(table.rows(Tab::Lost)), 30.0);
        let table = Table::in_zone(&scan(vec![with("")]), &TimeZone::UTC);
        assert_eq!(mods_width(table.rows(Tab::Lost)), 0.0);
        assert_eq!(mods_width(&[]), 0.0);
    }

    fn lost_row() -> LostRow {
        LostRow {
            pp: 1.0,
            kept_pp: 0.0,
            counted_pp: None,
            score: 1,
            kept_score: 0,
            mods: String::new(),
            unix_time: 0,
            played: String::new(),
            status: MapStatus::Ranked,
            beatmap_md5: String::new(),
            beatmap_id: None,
            beatmapset_id: None,
            artist: "A".into(),
            title: "T".into(),
            version: "V".into(),
            file: "a.osr".into(),
            creator: "C".into(),
            hits: Hits {
                n300: 1,
                n100: 0,
                n50: 0,
                misses: 0,
            },
            accuracy: 100.0,
            grade: Grade::A,
            max_combo: 1,
        }
    }
}
