use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use osu_scans_app::combined::{Sources, combined};
use osu_scans_app::history::SavedScan;
use osu_scans_app::pipeline::PotentialResult;
use osu_scans_app::rows::{Hits, LostRow, PotentialRow, mark_lost, thousands};
use osu_scans_core::grade::Grade;
use osu_scans_core::maps::MapStatus;
use osu_scans_core::unranked_pp::Extra;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Lost,
    Top,
    UnrankedTop,
    UnrankedPlays,
}

impl Tab {
    pub const ALL: [Tab; 4] = [Tab::Lost, Tab::Top, Tab::UnrankedTop, Tab::UnrankedPlays];

    pub fn index(self) -> usize {
        match self {
            Tab::Lost => 0,
            Tab::Top => 1,
            Tab::UnrankedTop => 2,
            Tab::UnrankedPlays => 3,
        }
    }

    pub fn from_index(index: i32) -> Tab {
        match index {
            1 => Tab::Top,
            2 => Tab::UnrankedTop,
            3 => Tab::UnrankedPlays,
            _ => Tab::Lost,
        }
    }

    pub fn unranked(self) -> bool {
        matches!(self, Tab::UnrankedTop | Tab::UnrankedPlays)
    }

    fn counts_a_top(self) -> bool {
        self == Tab::UnrankedTop
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Loved,
    Unranked,
    Practice,
    Lost,
}

impl Source {
    pub const ALL: [Source; 4] = [
        Source::Loved,
        Source::Unranked,
        Source::Practice,
        Source::Lost,
    ];

    pub fn index(self) -> i32 {
        match self {
            Source::Lost => 1,
            Source::Loved => 2,
            Source::Unranked => 3,
            Source::Practice => 4,
        }
    }

    pub fn from_index(index: i32) -> Option<Source> {
        Source::ALL
            .into_iter()
            .find(|source| source.index() == index)
    }

    pub fn label(self) -> &'static str {
        match self {
            Source::Lost => "Lost",
            Source::Loved => "Loved",
            Source::Unranked => "Unranked",
            Source::Practice => "Practice",
        }
    }

    pub fn about(self) -> (&'static str, &'static str) {
        match self {
            Source::Practice => (
                "What are practice plays?",
                "Plays on maps that are not on osu!, like a part of a map saved as a difficulty of its own.",
            ),
            Source::Lost => (
                "What does Lost change?",
                "Count your lost plays instead of the plays osu! kept on their maps. In the Potential Top, your lost plays on ranked maps count too.",
            ),
            _ => ("", ""),
        }
    }

    fn extra(self) -> Option<Extra> {
        match self {
            Source::Loved => Some(Extra::Loved),
            Source::Unranked => Some(Extra::Unranked),
            Source::Practice => Some(Extra::Practice),
            Source::Lost => None,
        }
    }

    fn flag(self, sources: &mut Sources) -> &mut bool {
        match self {
            Source::Lost => &mut sources.lost,
            Source::Loved => &mut sources.loved,
            Source::Unranked => &mut sources.unranked,
            Source::Practice => &mut sources.practice,
        }
    }

    pub fn on(self, mut sources: Sources) -> bool {
        *self.flag(&mut sources)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Beatmap,
    Mods,
    Hits,
    Score,
    Accuracy,
    Pp,
    Loss,
}

impl Column {
    pub fn from_index(index: i32) -> Column {
        match index {
            0 => Column::Beatmap,
            1 => Column::Mods,
            2 => Column::Hits,
            3 => Column::Score,
            4 => Column::Accuracy,
            6 => Column::Loss,
            _ => Column::Pp,
        }
    }

    pub fn index(self) -> i32 {
        match self {
            Column::Beatmap => 0,
            Column::Mods => 1,
            Column::Hits => 2,
            Column::Score => 3,
            Column::Accuracy => 4,
            Column::Pp => 5,
            Column::Loss => 6,
        }
    }

    fn first_click_descending(self) -> bool {
        matches!(
            self,
            Column::Score | Column::Accuracy | Column::Pp | Column::Loss
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Detail {
    Lost {
        kept_pp: f64,
        counted_pp: f64,
    },
    Weighted {
        place: usize,
        weight: f64,
        weighted: f64,
        lost: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub grade: Grade,
    pub title: String,
    pub artist: String,
    pub version: String,
    pub creator: String,
    pub mods: String,
    pub hits: Hits,
    pub score: u64,
    pub accuracy: f64,
    pub pp: f64,
    pub unix_time: i64,
    pub date: String,
    pub date_short: String,
    pub status: Option<MapStatus>,
    pub extra: Option<Extra>,
    pub beatmap_id: Option<u32>,
    pub beatmapset_id: Option<u32>,
    pub detail: Detail,
    pub fresh: bool,
    pub replay: i32,
    pub combo: Option<u32>,
    pub kept_score: Option<u32>,
    pub kept_pp: Option<f64>,
    pub lazer: i32,
    artist_key: String,
    title_key: String,
    version_key: String,
    mod_key: (usize, Vec<(u8, String)>),
    haystack: String,
}

const MOD_ORDER: [&str; 12] = [
    "NF", "EZ", "TD", "HD", "HR", "SD", "DT", "HT", "NC", "FL", "SO", "PF",
];

pub fn mod_acronyms(mods: &str) -> Vec<&str> {
    let mut list = Vec::new();
    let mut rest = mods;
    while !rest.is_empty() {
        if let Some(tail) = rest.strip_prefix("SV2").or_else(|| rest.strip_prefix("V2")) {
            list.push("SV2");
            rest = tail;
            continue;
        }
        let end = rest
            .char_indices()
            .nth(2)
            .map_or(rest.len(), |(index, _)| index);
        list.push(&rest[..end]);
        rest = &rest[end..];
    }
    list
}

fn mod_key(mods: &str) -> (usize, Vec<(u8, String)>) {
    let mut keys: Vec<(u8, String)> = mod_acronyms(mods)
        .into_iter()
        .map(|acronym| {
            let rank = MOD_ORDER
                .iter()
                .position(|known| *known == acronym)
                .map_or(u8::MAX, |position| position as u8);
            (rank, acronym.to_owned())
        })
        .collect();
    keys.sort();
    (keys.len(), keys)
}

impl Item {
    #[allow(clippy::too_many_arguments)]
    fn new(
        grade: Grade,
        title: &str,
        artist: &str,
        version: &str,
        creator: &str,
        mods: &str,
        hits: Hits,
        score: u64,
        accuracy: f64,
        pp: f64,
        unix_time: i64,
        status: Option<MapStatus>,
        beatmap_id: Option<u32>,
        detail: Detail,
        zone: &TimeZone,
    ) -> Self {
        let date = when(unix_time, zone);
        let date_short = when_short(unix_time, zone);
        let haystack = [title, artist, version, creator, mods, &date]
            .join("\n")
            .to_lowercase();
        Self {
            grade,
            title: title.to_owned(),
            artist: artist.to_owned(),
            version: version.to_owned(),
            creator: creator.to_owned(),
            mods: mods.to_owned(),
            hits,
            score,
            accuracy,
            pp,
            unix_time,
            date,
            date_short,
            status,
            extra: None,
            beatmap_id,
            beatmapset_id: None,
            detail,
            fresh: false,
            replay: 0,
            combo: None,
            kept_score: None,
            kept_pp: None,
            lazer: 0,
            artist_key: artist.to_lowercase(),
            title_key: title.to_lowercase(),
            version_key: version.to_lowercase(),
            mod_key: mod_key(mods),
            haystack,
        }
    }

    fn loss(&self) -> f64 {
        match self.detail {
            Detail::Lost { counted_pp, .. } => self.pp - counted_pp,
            Detail::Weighted { .. } => 0.0,
        }
    }

    fn compare(&self, other: &Item, column: Column, descending: bool) -> Ordering {
        let order = match column {
            Column::Beatmap => self
                .title_key
                .cmp(&other.title_key)
                .then_with(|| self.artist_key.cmp(&other.artist_key))
                .then_with(|| self.version_key.cmp(&other.version_key)),
            Column::Mods => {
                let groups = self.mod_key.cmp(&other.mod_key);
                let groups = if descending { groups.reverse() } else { groups };
                return groups.then_with(|| other.pp.total_cmp(&self.pp));
            }
            Column::Hits => self
                .hits
                .misses
                .cmp(&other.hits.misses)
                .then_with(|| self.hits.n50.cmp(&other.hits.n50))
                .then_with(|| self.hits.n100.cmp(&other.hits.n100)),
            Column::Score => self.score.cmp(&other.score),
            Column::Accuracy => self.accuracy.total_cmp(&other.accuracy),
            Column::Pp => self.pp.total_cmp(&other.pp),
            Column::Loss => self.loss().total_cmp(&other.loss()),
        };
        if descending { order.reverse() } else { order }
    }
}

#[derive(Clone, Debug, Default)]
struct TabRows {
    items: Vec<Item>,
    footer: Vec<(String, String)>,
    tones: Vec<i32>,
    sort: Option<(Column, bool)>,
}

#[derive(Clone, Debug, Default)]
pub struct Table {
    tabs: [TabRows; 4],
    lost_pool: Vec<Item>,
    statuses: Statuses,
    counted: Option<Counted>,
    sources: [Sources; 4],
}

#[derive(Clone, Debug)]
struct Counted {
    potential: PotentialResult,
    lost: Vec<LostRow>,
    zone: TimeZone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Statuses {
    pub ranked: bool,
    pub loved: bool,
    pub unranked: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Ranked,
    Loved,
    Unranked,
}

fn group_of(status: Option<MapStatus>) -> Group {
    match status {
        Some(status) if status.gives_pp() => Group::Ranked,
        Some(MapStatus::Loved) => Group::Loved,
        _ => Group::Unranked,
    }
}

impl Statuses {
    fn shows(self, status: Option<MapStatus>) -> bool {
        match group_of(status) {
            Group::Ranked => self.ranked,
            Group::Loved => self.loved,
            Group::Unranked => self.unranked,
        }
    }
}

impl Default for Statuses {
    fn default() -> Self {
        Self {
            ranked: true,
            loved: true,
            unranked: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StatusCounts {
    pub ranked: usize,
    pub loved: usize,
    pub unranked: usize,
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

pub fn when(unix: i64, zone: &TimeZone) -> String {
    let Ok(time) = Timestamp::from_second(unix) else {
        return String::new();
    };
    let local = time.to_zoned(zone.clone());
    format!(
        "{} {} {} · {:02}:{:02}",
        local.day(),
        MONTHS[local.month() as usize - 1],
        local.year(),
        local.hour(),
        local.minute()
    )
}

pub fn when_day(unix: i64, zone: &TimeZone) -> String {
    let Ok(time) = Timestamp::from_second(unix) else {
        return String::new();
    };
    let local = time.to_zoned(zone.clone());
    format!(
        "{} {} {}",
        local.day(),
        MONTHS[local.month() as usize - 1],
        local.year()
    )
}

pub fn month_year(unix: i64, zone: &TimeZone) -> String {
    let Ok(time) = Timestamp::from_second(unix) else {
        return String::new();
    };
    let local = time.to_zoned(zone.clone());
    format!(
        "{} {}",
        &MONTHS[local.month() as usize - 1][..3],
        local.year()
    )
}

pub fn when_short(unix: i64, zone: &TimeZone) -> String {
    let Ok(time) = Timestamp::from_second(unix) else {
        return String::new();
    };
    let local = time.to_zoned(zone.clone());
    format!(
        "{} {} {}",
        local.day(),
        &MONTHS[local.month() as usize - 1][..3],
        local.year()
    )
}

type RowKey<'a> = (i64, Option<u32>, u64, &'a str);

fn row_key(item: &Item) -> RowKey<'_> {
    (item.unix_time, item.beatmap_id, item.score, &item.title)
}

pub fn anchor_index(before: &[Item], after: &[Item], first_visible: usize) -> Option<usize> {
    let positions: HashMap<RowKey, usize> = after
        .iter()
        .enumerate()
        .map(|(index, item)| (row_key(item), index))
        .collect();
    let start = first_visible.min(before.len());
    before[start..]
        .iter()
        .chain(before[..start].iter().rev())
        .find_map(|item| positions.get(&row_key(item)).copied())
}

pub fn tone(now: f64, potential: f64, decimals: i32) -> i32 {
    let scale = 10f64.powi(decimals);
    let now = (now * scale).round();
    let potential = (potential * scale).round();
    match potential.total_cmp(&now) {
        Ordering::Greater => 1,
        Ordering::Less => -1,
        Ordering::Equal => 0,
    }
}

impl Table {
    pub fn from_scan(scan: &SavedScan) -> Self {
        Self::in_zone(scan, &TimeZone::system())
    }

    pub fn in_zone(scan: &SavedScan, zone: &TimeZone) -> Self {
        let mut table = Table {
            lost_pool: lost_items(scan, zone),
            ..Table::default()
        };
        table.rebuild_lost();
        if let Some(potential) = &scan.potential {
            table.tabs[Tab::Top.index()] = potential_tab(zone, potential);
            let mut potential = potential.clone();
            mark_lost(&mut potential.extras, &scan.lost);
            table.counted = Some(Counted {
                potential,
                lost: scan.lost.clone(),
                zone: zone.clone(),
            });
            table.sources[Tab::UnrankedTop.index()] = Sources {
                loved: true,
                ..Sources::default()
            };
            table.sources[Tab::UnrankedPlays.index()] = Sources {
                loved: true,
                unranked: true,
                practice: true,
                ..Sources::default()
            };
            for tab in [Tab::UnrankedTop, Tab::UnrankedPlays] {
                table.recount(tab);
            }
        }
        for tab in Tab::ALL {
            table.apply(tab, Column::Pp, true);
        }
        table
    }

    pub fn has_top(&self) -> bool {
        self.counted.is_some()
    }

    pub fn has_extras(&self) -> bool {
        self.counted
            .as_ref()
            .is_some_and(|counted| !counted.potential.extras.is_empty())
    }

    pub fn extras_counted(&self) -> bool {
        self.counted
            .as_ref()
            .is_some_and(|counted| counted.potential.extras_counted)
    }

    pub fn extras_of(&self, source: Option<Source>) -> usize {
        self.counted.as_ref().map_or(0, |counted| {
            counted
                .potential
                .extras
                .iter()
                .filter(|row| source.is_none_or(|source| row.extra == source.extra()))
                .count()
        })
    }

    pub fn in_list(&self, tab: Tab, source: Source) -> usize {
        self.rows(tab)
            .iter()
            .filter(|item| match source {
                Source::Lost => item.pink(),
                _ => item.extra == source.extra(),
            })
            .count()
    }

    pub fn lost_extras(&self, tab: Tab) -> usize {
        let sources = self.sources(tab);
        self.counted.as_ref().map_or(0, |counted| {
            counted
                .potential
                .extras
                .iter()
                .filter(|row| row.lost && row.extra.is_some_and(|extra| sources.has(extra)))
                .count()
        })
    }

    pub fn sources(&self, tab: Tab) -> Sources {
        self.sources[tab.index()]
    }

    pub fn offers(&self, tab: Tab, source: Source) -> bool {
        let Some(counted) = &self.counted else {
            return false;
        };
        match source {
            Source::Lost => {
                tab.unranked()
                    && (counted.potential.extras.iter().any(|row| row.lost)
                        || tab.counts_a_top()
                            && counted.lost.iter().any(|row| row.status.gives_pp()))
            }
            _ => {
                tab.unranked()
                    && counted
                        .potential
                        .extras
                        .iter()
                        .any(|row| row.extra == source.extra())
            }
        }
    }

    pub fn toggle(&mut self, tab: Tab, source: Source) {
        if !self.offers(tab, source) {
            return;
        }
        let flag = source.flag(&mut self.sources[tab.index()]);
        *flag = !*flag;
        self.recount(tab);
    }

    pub fn all_sources(&self) -> [Sources; 4] {
        self.sources
    }

    pub fn use_sources(&mut self, sources: [Sources; 4]) {
        if self.counted.is_none() {
            return;
        }
        for tab in [Tab::UnrankedTop, Tab::UnrankedPlays] {
            self.sources[tab.index()] = sources[tab.index()];
            self.recount(tab);
        }
    }

    fn recount(&mut self, tab: Tab) {
        let rows = {
            let Some(counted) = &self.counted else {
                return;
            };
            let sources = self.sources[tab.index()];
            match tab {
                Tab::UnrankedTop => counted_tab(counted, sources),
                Tab::UnrankedPlays => plays_tab(counted, sources),
                Tab::Lost | Tab::Top => return,
            }
        };
        let sort = self.tabs[tab.index()].sort;
        self.tabs[tab.index()] = rows;
        if let Some((column, descending)) = sort {
            self.apply(tab, column, descending);
        }
    }

    pub fn pick(&mut self, statuses: Statuses) {
        if self.statuses != statuses {
            self.statuses = statuses;
            self.rebuild_lost();
        }
    }

    pub fn statuses(&self) -> Statuses {
        self.statuses
    }

    pub fn status_counts(&self) -> StatusCounts {
        let mut counts = StatusCounts::default();
        for item in &self.lost_pool {
            match group_of(item.status) {
                Group::Ranked => counts.ranked += 1,
                Group::Loved => counts.loved += 1,
                Group::Unranked => counts.unranked += 1,
            }
        }
        counts
    }

    pub fn lost_total(&self) -> usize {
        self.lost_pool.len()
    }

    pub fn set_replays(&mut self, states: &[(usize, i32)]) {
        for item in &mut self.lost_pool {
            item.replay = 0;
        }
        for &(row, state) in states {
            if let Some(item) = self.lost_pool.get_mut(row) {
                item.replay = state;
            }
        }
        self.rebuild_lost();
    }

    fn rebuild_lost(&mut self) {
        let mut items: Vec<Item> = self
            .lost_pool
            .iter()
            .filter(|item| self.statuses.shows(item.status))
            .cloned()
            .collect();
        let previous = &self.tabs[Tab::Lost.index()].items;
        if !previous.is_empty() {
            let known: HashSet<RowKey> = previous.iter().map(row_key).collect();
            for item in &mut items {
                item.fresh = !known.contains(&row_key(item));
            }
        }
        let footer = lost_footer(&items);
        let sort = self.tabs[Tab::Lost.index()].sort;
        self.tabs[Tab::Lost.index()] = TabRows {
            items,
            footer,
            tones: Vec::new(),
            sort: None,
        };
        let (column, descending) = sort.unwrap_or((Column::Pp, true));
        self.apply(Tab::Lost, column, descending);
    }

    pub fn rows(&self, tab: Tab) -> &[Item] {
        &self.tabs[tab.index()].items
    }

    pub fn sorting(&self, tab: Tab) -> (Column, bool) {
        self.tabs[tab.index()].sort.unwrap_or((Column::Pp, true))
    }

    pub fn clear_fresh(&mut self) {
        for item in &mut self.tabs[Tab::Lost.index()].items {
            item.fresh = false;
        }
        for item in &mut self.lost_pool {
            item.fresh = false;
        }
    }

    pub fn sort(&mut self, tab: Tab, column: Column) {
        self.clear_fresh();
        let descending = match self.tabs[tab.index()].sort {
            Some((current, descending)) if current == column => !descending,
            _ => column.first_click_descending(),
        };
        self.apply(tab, column, descending);
    }

    pub fn order_lost(&mut self, by_loss: bool) {
        self.clear_fresh();
        let column = if by_loss { Column::Loss } else { Column::Pp };
        self.apply(Tab::Lost, column, true);
    }

    fn apply(&mut self, tab: Tab, column: Column, descending: bool) {
        let rows = &mut self.tabs[tab.index()];
        rows.items.sort_by(|a, b| a.compare(b, column, descending));
        rows.sort = Some((column, descending));
    }

    pub fn search(&self, tab: Tab, text: &str) -> Vec<usize> {
        let needle = text.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        self.rows(tab)
            .iter()
            .enumerate()
            .filter(|(_, item)| item.haystack.contains(&needle))
            .map(|(index, _)| index)
            .collect()
    }

    pub fn copy_text(&self, tab: Tab, index: usize) -> String {
        let Some(item) = self.rows(tab).get(index) else {
            return String::new();
        };
        copied_line(&CopiedPlay {
            artist: &item.artist,
            title: &item.title,
            version: &item.version,
            mods: &item.mods,
            accuracy: item.accuracy,
            value: &format!("{:.2}pp", item.pp),
            date: &item.date,
        })
    }

    pub fn footer(&self, tab: Tab) -> Vec<(String, String)> {
        self.tabs[tab.index()].footer.clone()
    }

    pub fn footer_tones(&self, tab: Tab) -> Vec<i32> {
        let rows = &self.tabs[tab.index()];
        let mut tones = rows.tones.clone();
        tones.resize(rows.footer.len(), 0);
        tones
    }
}

pub struct CopiedPlay<'a> {
    pub artist: &'a str,
    pub title: &'a str,
    pub version: &'a str,
    pub mods: &'a str,
    pub accuracy: f64,
    pub value: &'a str,
    pub date: &'a str,
}

pub fn copied_line(play: &CopiedPlay<'_>) -> String {
    let mods = if play.mods.is_empty() {
        "NM"
    } else {
        play.mods
    };
    format!(
        "{} - {} [{}] +{} | {:.2}% | {} | {}",
        play.artist,
        play.title,
        play.version,
        mods,
        play.accuracy,
        play.value,
        play.date.replace(" · ", " ")
    )
}

pub fn tenths(value: f64) -> String {
    let tenths = (value.abs() * 10.0).round();
    let whole = thousands((tenths / 10.0).trunc());
    format!("{whole}.{}", (tenths % 10.0) as u32)
}

pub fn signed_pp(value: f64) -> String {
    let negative = value < 0.0 && (value.abs() * 10.0).round() > 0.0;
    let sign = if negative { "\u{2212}" } else { "+" };
    format!("{sign}{} pp", tenths(value))
}

fn pair(label: &str, value: String) -> (String, String) {
    (label.to_owned(), value)
}

fn lost_items(scan: &SavedScan, zone: &TimeZone) -> Vec<Item> {
    scan.lost
        .iter()
        .map(|row| {
            let mut item = Item::new(
                row.grade,
                &row.title,
                &row.artist,
                &row.version,
                &row.creator,
                &row.mods,
                row.hits,
                u64::from(row.score),
                row.accuracy,
                row.pp,
                row.unix_time,
                Some(row.status),
                row.beatmap_id,
                Detail::Lost {
                    kept_pp: row.kept_pp,
                    counted_pp: row.counted(),
                },
                zone,
            );
            item.combo = Some(row.max_combo);
            item.kept_score = Some(row.kept_score);
            item.beatmapset_id = row.beatmapset_id;
            item
        })
        .collect()
}

fn lost_footer(items: &[Item]) -> Vec<(String, String)> {
    let ranked = items
        .iter()
        .filter(|item| item.status.is_some_and(MapStatus::gives_pp))
        .count();
    let lost_pp: f64 = items.iter().map(Item::loss).sum();
    let average = if items.is_empty() {
        0.0
    } else {
        lost_pp / items.len() as f64
    };
    vec![
        pair("Lost plays", thousands(items.len() as f64)),
        pair("On ranked maps", thousands(ranked as f64)),
        pair("Average loss", format!("{average:.1} pp")),
    ]
}

fn weighted_items(zone: &TimeZone, rows: &[PotentialRow]) -> Vec<Item> {
    let mixed = rows.iter().any(|row| row.lazer);
    rows.iter()
        .map(|row| {
            let mut item = Item::new(
                row.grade,
                &row.title,
                &row.artist,
                &row.version,
                &row.creator,
                &row.mods,
                row.hits,
                row.score,
                row.accuracy,
                row.pp,
                row.unix_time,
                Some(row.status),
                (row.beatmap_id != 0).then_some(row.beatmap_id),
                Detail::Weighted {
                    place: row.place,
                    weight: row.weight,
                    weighted: row.weighted,
                    lost: row.lost,
                },
                zone,
            );
            item.kept_pp = row.kept_pp;
            item.beatmapset_id = row.beatmapset_id;
            item.extra = row.extra;
            item.lazer = crate::share::milestones::lazer_mark(row.lazer, row.unix_time, mixed);
            item
        })
        .collect()
}

fn potential_tab(zone: &TimeZone, potential: &PotentialResult) -> TabRows {
    let gain = potential.potential_pp - potential.current_pp;
    TabRows {
        items: weighted_items(zone, &potential.rows),
        footer: vec![
            pair("Now", format!("{} pp", thousands(potential.current_pp))),
            pair(
                "With lost plays",
                format!("{} pp", thousands(potential.potential_pp)),
            ),
            pair("Gain", signed_pp(gain)),
            pair(
                "Accuracy",
                format!(
                    "{:.2}% → {:.2}%",
                    potential.current_accuracy, potential.potential_accuracy
                ),
            ),
            pair("Lost plays in your top", potential.lost_in_top.to_string()),
        ],
        tones: vec![
            0,
            0,
            tone(0.0, gain, 1),
            tone(potential.current_accuracy, potential.potential_accuracy, 2),
            -1,
        ],
        sort: None,
    }
}

fn counted_tab(counted: &Counted, sources: Sources) -> TabRows {
    let potential = &counted.potential;
    let top = combined(potential, &counted.lost, sources);
    let gain = top.pp - potential.current_pp;
    let accuracy = if top.rows.is_empty() {
        potential.current_accuracy
    } else {
        top.accuracy
    };
    TabRows {
        items: weighted_items(&counted.zone, &top.rows),
        footer: vec![
            pair("Now", format!("{} pp", thousands(potential.current_pp))),
            pair("With these plays", format!("{} pp", thousands(top.pp))),
            pair("Gain", signed_pp(gain)),
            pair(
                "Accuracy",
                format!("{:.2}% → {accuracy:.2}%", potential.current_accuracy),
            ),
            pair("New in your top", top.added.to_string()),
        ],
        tones: vec![
            0,
            0,
            tone(0.0, gain, 1),
            tone(potential.current_accuracy, accuracy, 2),
            0,
        ],
        sort: None,
    }
}

fn plays_tab(counted: &Counted, sources: Sources) -> TabRows {
    let mut shown: Vec<&PotentialRow> = counted
        .potential
        .extras
        .iter()
        .filter(|row| row.extra.is_some_and(|extra| sources.has(extra)))
        .filter_map(|row| sources.shown(row))
        .collect();
    shown.sort_by(|a, b| b.pp.total_cmp(&a.pp));
    let rows: Vec<PotentialRow> = shown
        .into_iter()
        .enumerate()
        .map(|(index, row)| PotentialRow {
            place: index + 1,
            weight: 0.0,
            weighted: 0.0,
            ..row.clone()
        })
        .collect();
    TabRows {
        footer: vec![pair("Plays", thousands(rows.len() as f64))],
        tones: Vec::new(),
        items: weighted_items(&counted.zone, &rows),
        sort: None,
    }
}

impl Item {
    fn pink(&self) -> bool {
        matches!(self.detail, Detail::Weighted { lost: true, .. })
    }
}

#[cfg(test)]
impl Item {
    pub fn weighted_for_tests(place: usize, pp: f64, weight: f64, weighted: f64) -> Self {
        Self::new(
            Grade::S,
            "Title",
            "Artist",
            "Insane",
            "Mapper",
            "HD",
            Hits {
                n300: 1,
                n100: 0,
                n50: 0,
                misses: 0,
            },
            1,
            100.0,
            pp,
            0,
            Some(MapStatus::Ranked),
            Some(1),
            Detail::Weighted {
                place,
                weight,
                weighted,
                lost: false,
            },
            &TimeZone::UTC,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use jiff::tz::TimeZone;
    use osu_scans_app::history::{SavedScan, VERSION};
    use osu_scans_app::pipeline::PotentialResult;
    use osu_scans_app::rows::{Hits, LostRow, OnlineRow, PotentialRow};
    use osu_scans_core::grade::Grade;
    use osu_scans_core::maps::MapStatus;
    use osu_scans_core::unranked_pp::Extra;

    use super::{
        Column, Detail, Source, Statuses, Tab, Table, anchor_index, lost_items, signed_pp, tone,
        when, when_day, when_short,
    };

    const SEPTEMBER_2024: i64 = 1_725_406_740;

    fn hits() -> Hits {
        Hits {
            n300: 400,
            n100: 10,
            n50: 1,
            misses: 0,
        }
    }

    fn lost(pp: f64, kept: f64, artist: &str, title: &str, mods: &str) -> LostRow {
        LostRow {
            pp,
            kept_pp: kept,
            counted_pp: None,
            score: 1_000_000,
            kept_score: 900_000,
            mods: mods.into(),
            unix_time: SEPTEMBER_2024,
            played: "2024-09-03".into(),
            status: MapStatus::Ranked,
            beatmap_md5: "0b577cbe9bc774600d20cfa17c0aa94c".into(),
            beatmap_id: Some(42),
            beatmapset_id: None,
            artist: artist.into(),
            title: title.into(),
            version: "Insane".into(),
            file: "a.osr".into(),
            creator: "Mapper".into(),
            hits: hits(),
            accuracy: 98.54,
            grade: Grade::S,
            max_combo: 500,
        }
    }

    fn scan(rows: Vec<LostRow>, potential: Option<PotentialResult>) -> SavedScan {
        SavedScan {
            version: VERSION,
            made_at: SEPTEMBER_2024,
            player_id: 1,
            player_name: "Player".into(),
            include_all: false,
            check_missing: false,
            lost_total: rows.len(),
            lost_ranked: rows.len() - 1,
            before_cutoff: None,
            timeline: None,
            restored_timeline: None,
            coverage: None,
            profile: None,
            lost: rows,
            potential,
            missing: None,
        }
    }

    fn table(rows: Vec<LostRow>) -> Table {
        Table::in_zone(&scan(rows, None), &TimeZone::UTC)
    }

    fn pps(table: &Table) -> Vec<f64> {
        table.rows(Tab::Lost).iter().map(|item| item.pp).collect()
    }

    #[test]
    fn practice_is_explained_as_maps_that_are_not_on_osu() {
        let (name, text) = Source::Practice.about();
        assert_eq!(name, "What are practice plays?");
        assert_eq!(
            text,
            "Plays on maps that are not on osu!, like a part of a map saved as a difficulty of its own."
        );
    }

    #[test]
    fn scan_dates_read_day_month_year_and_time() {
        assert_eq!(
            when(SEPTEMBER_2024, &TimeZone::UTC),
            "3 September 2024 · 23:39"
        );
        assert_eq!(
            when(1_767_258_300, &TimeZone::UTC),
            "1 January 2026 · 09:05"
        );
    }

    #[test]
    fn pp_is_sorted_highest_first_by_default() {
        let table = table(vec![
            lost(100.0, 90.0, "A", "x", ""),
            lost(300.0, 90.0, "B", "y", ""),
            lost(200.0, 90.0, "C", "z", ""),
        ]);
        assert_eq!(pps(&table), [300.0, 200.0, 100.0]);
        assert_eq!(table.sorting(Tab::Lost), (Column::Pp, true));
    }

    fn order(table: &Table) -> Vec<String> {
        table
            .rows(Tab::Lost)
            .iter()
            .map(|item| format!("{}/{}/{}", item.title, item.artist, item.version))
            .collect()
    }

    #[test]
    fn a_second_click_reverses() {
        let mut table = table(vec![
            lost(100.0, 90.0, "A", "x", ""),
            lost(300.0, 90.0, "B", "y", ""),
            lost(200.0, 90.0, "C", "z", ""),
        ]);
        table.sort(Tab::Lost, Column::Pp);
        assert_eq!(pps(&table), [100.0, 200.0, 300.0]);
        table.sort(Tab::Lost, Column::Pp);
        assert_eq!(pps(&table), [300.0, 200.0, 100.0]);
        table.sort(Tab::Lost, Column::Beatmap);
        assert_eq!(table.sorting(Tab::Lost), (Column::Beatmap, false));
        assert_eq!(order(&table), ["x/A/Insane", "y/B/Insane", "z/C/Insane"]);
        table.sort(Tab::Lost, Column::Beatmap);
        assert_eq!(order(&table), ["z/C/Insane", "y/B/Insane", "x/A/Insane"]);
        table.sort(Tab::Lost, Column::Hits);
        assert_eq!(table.sorting(Tab::Lost), (Column::Hits, false));
        table.sort(Tab::Lost, Column::Mods);
        assert_eq!(table.sorting(Tab::Lost), (Column::Mods, false));
        table.sort(Tab::Lost, Column::Score);
        assert_eq!(table.sorting(Tab::Lost), (Column::Score, true));
        table.sort(Tab::Lost, Column::Accuracy);
        assert_eq!(table.sorting(Tab::Lost), (Column::Accuracy, true));
    }

    #[test]
    fn ties_keep_the_previous_order() {
        let mut table = table(vec![
            lost(100.0, 90.0, "Same", "first", ""),
            lost(300.0, 90.0, "Same", "second", ""),
            lost(200.0, 90.0, "Other", "third", ""),
        ]);
        table.sort(Tab::Lost, Column::Beatmap);
        assert_eq!(
            order(&table),
            [
                "first/Same/Insane",
                "second/Same/Insane",
                "third/Other/Insane"
            ]
        );
        table.sort(Tab::Lost, Column::Accuracy);
        assert_eq!(
            order(&table),
            [
                "first/Same/Insane",
                "second/Same/Insane",
                "third/Other/Insane"
            ]
        );
    }

    #[test]
    fn beatmap_sorts_by_title() {
        let mut hard = lost(1.0, 0.0, "A", "alpha", "");
        hard.version = "Hard".into();
        let mut easy = lost(2.0, 0.0, "A", "alpha", "");
        easy.version = "Easy".into();
        let mut table = table(vec![
            lost(3.0, 0.0, "Z", "beta", ""),
            lost(4.0, 0.0, "Y", "Alpha", ""),
            hard,
            lost(5.0, 0.0, "B", "alpha", ""),
            easy,
        ]);
        table.sort(Tab::Lost, Column::Beatmap);
        assert_eq!(
            order(&table),
            [
                "alpha/A/Easy",
                "alpha/A/Hard",
                "alpha/B/Insane",
                "Alpha/Y/Insane",
                "beta/Z/Insane"
            ]
        );
    }

    #[test]
    fn mods_group_identical_combinations_nm_first() {
        let mut table = table(vec![
            lost(100.0, 0.0, "A", "a", "HDDT"),
            lost(10.0, 0.0, "A", "b", "HD"),
            lost(300.0, 0.0, "A", "c", "DTHD"),
            lost(50.0, 0.0, "A", "d", ""),
            lost(200.0, 0.0, "A", "e", "DT"),
            lost(20.0, 0.0, "A", "f", "HR"),
            lost(70.0, 0.0, "A", "g", ""),
            lost(5.0, 0.0, "A", "h", "NFEZ"),
        ]);
        table.sort(Tab::Lost, Column::Mods);
        assert_eq!(table.sorting(Tab::Lost), (Column::Mods, false));
        assert_eq!(
            pps(&table),
            [70.0, 50.0, 10.0, 20.0, 200.0, 5.0, 300.0, 100.0]
        );
        table.sort(Tab::Lost, Column::Mods);
        assert_eq!(
            pps(&table),
            [300.0, 100.0, 5.0, 200.0, 20.0, 10.0, 70.0, 50.0]
        );
    }

    #[test]
    fn hits_sort_by_misses_then_50s_then_100s() {
        let mut rows = Vec::new();
        for (name, misses, n50, n100) in [
            ("m1", 1, 0, 0),
            ("clean", 0, 0, 0),
            ("f2", 0, 2, 0),
            ("f1h9", 0, 1, 9),
            ("f1h3", 0, 1, 3),
            ("m3", 3, 0, 0),
        ] {
            let mut row = lost(1.0, 0.0, "A", name, "");
            row.hits.misses = misses;
            row.hits.n50 = n50;
            row.hits.n100 = n100;
            rows.push(row);
        }
        let mut table = table(rows);
        table.sort(Tab::Lost, Column::Hits);
        let titles: Vec<&str> = table
            .rows(Tab::Lost)
            .iter()
            .map(|item| item.title.as_str())
            .collect();
        assert_eq!(titles, ["clean", "f1h3", "f1h9", "f2", "m1", "m3"]);
    }

    #[test]
    fn search_ignores_case() {
        let table = table(vec![
            lost(100.0, 90.0, "Camellia", "Alpha", ""),
            lost(300.0, 90.0, "Other", "Beta", "HDDT"),
            lost(200.0, 90.0, "camellia", "Gamma", ""),
        ]);
        assert_eq!(table.search(Tab::Lost, "CAMELLIA"), [1, 2]);
        assert_eq!(table.search(Tab::Lost, "hddt"), [0]);
        assert_eq!(table.search(Tab::Lost, "3 september 2024"), [0, 1, 2]);
        assert!(table.search(Tab::Lost, "nothing").is_empty());
        assert!(table.search(Tab::Lost, "  ").is_empty());
    }

    #[test]
    fn the_day_date_has_the_month_in_words_and_no_time() {
        assert_eq!(when_day(SEPTEMBER_2024, &TimeZone::UTC), "3 September 2024");
        assert_eq!(when_day(1_794_649_471, &TimeZone::UTC), "14 November 2026");
    }

    #[test]
    fn the_short_date_has_a_three_letter_month_and_no_time() {
        assert_eq!(when_short(SEPTEMBER_2024, &TimeZone::UTC), "3 Sep 2024");
    }

    #[test]
    fn copy_text_has_title_mods_accuracy_pp_and_date() {
        let table = table(vec![lost(411.87, 400.0, "Artist", "Title", "HDDT")]);
        assert_eq!(
            table.copy_text(Tab::Lost, 0),
            "Artist - Title [Insane] +HDDT | 98.54% | 411.87pp | 3 September 2024 23:39"
        );
        assert_eq!(table.copy_text(Tab::Lost, 5), "");
    }

    fn online(place: usize, pp: f64) -> OnlineRow {
        OnlineRow {
            place,
            pp,
            weight: 0.95_f64.powi(place as i32 - 1),
            weighted: pp * 0.95_f64.powi(place as i32 - 1),
            beatmap_id: 7,
            beatmapset_id: None,
            artist: "A".into(),
            title: "T".into(),
            version: "V".into(),
            creator: "C".into(),
            mods: "HD".into(),
            accuracy: 99.0,
            grade: Grade::S,
            hits: hits(),
            score: 2_000_000,
            max_combo: 0,
            beatmap_md5: None,
            score_page: None,
            unix_time: SEPTEMBER_2024,
            played: "2024-09-03".into(),
            lazer: false,
        }
    }

    fn weighted(place: usize, pp: f64, lost: bool) -> PotentialRow {
        PotentialRow {
            kept: None,
            place,
            pp,
            weight: 0.95_f64.powi(place as i32 - 1),
            weighted: pp * 0.95_f64.powi(place as i32 - 1),
            lost,
            beatmap_id: 7,
            beatmapset_id: None,
            artist: "A".into(),
            title: "T".into(),
            version: "V".into(),
            creator: "C".into(),
            mods: "".into(),
            accuracy: 99.0,
            unix_time: SEPTEMBER_2024,
            played: "2024-09-03".into(),
            hits: hits(),
            score: 2_000_000,
            grade: Grade::A,
            status: MapStatus::Loved,
            kept_pp: lost.then_some(10.0),
            extra: None,
            lazer: false,
        }
    }

    const RANKED: Statuses = Statuses {
        ranked: true,
        loved: false,
        unranked: false,
    };

    #[test]
    fn a_map_without_a_status_counts_as_unranked() {
        let only_unranked = Statuses {
            ranked: false,
            loved: false,
            unranked: true,
        };
        assert!(only_unranked.shows(None));
        assert!(!RANKED.shows(None));
    }

    #[test]
    fn every_status_is_counted_and_picked_apart_from_the_others() {
        let mut table = mixed_table();
        let mut unknown = lost(90.0, 80.0, "E", "unknown", "");
        unknown.status = MapStatus::Unknown;
        table
            .lost_pool
            .push(lost_items(&scan(vec![unknown], None), &TimeZone::UTC).remove(0));
        table.rebuild_lost();
        let counts = table.status_counts();
        assert_eq!((counts.ranked, counts.loved, counts.unranked), (2, 1, 2));
        let picked = |ranked, loved, unranked| Statuses {
            ranked,
            loved,
            unranked,
        };
        table.pick(picked(false, true, false));
        assert_eq!(titles(&table), ["loved"]);
        table.pick(picked(false, false, true));
        assert_eq!(titles(&table), ["grave", "unknown"]);
        table.pick(picked(false, false, false));
        assert!(titles(&table).is_empty());
        assert_eq!(table.status_counts(), counts);
        assert_eq!(table.lost_total(), 5);
        table.pick(Statuses::default());
        assert_eq!(titles(&table).len(), 5);
    }

    fn mixed_table() -> Table {
        let mut loved = lost(200.0, 190.0, "B", "loved", "");
        loved.status = MapStatus::Loved;
        let mut approved = lost(150.0, 140.0, "C", "approved", "");
        approved.status = MapStatus::Approved;
        let mut graveyard = lost(100.0, 100.0, "D", "grave", "");
        graveyard.status = MapStatus::Graveyard;
        table(vec![
            lost(300.0, 280.0, "A", "ranked", ""),
            loved,
            approved,
            graveyard,
        ])
    }

    fn titles(table: &Table) -> Vec<&str> {
        table
            .rows(Tab::Lost)
            .iter()
            .map(|item| item.title.as_str())
            .collect()
    }

    #[test]
    fn the_lost_tab_shows_the_plays_of_the_ticked_statuses() {
        let mut table = mixed_table();
        assert_eq!(table.rows(Tab::Lost).len(), 4);
        table.pick(RANKED);
        assert_eq!(titles(&table), ["ranked", "approved"]);
        table.sort(Tab::Lost, Column::Beatmap);
        table.pick(Statuses::default());
        assert_eq!(titles(&table), ["approved", "grave", "loved", "ranked"]);
        assert_eq!(table.sorting(Tab::Lost), (Column::Beatmap, false));
        table.pick(RANKED);
        assert_eq!(titles(&table), ["approved", "ranked"]);
    }

    #[test]
    fn the_footer_counts_the_shown_rows() {
        let mut table = mixed_table();
        table.pick(RANKED);
        assert_eq!(
            table.footer(Tab::Lost),
            [
                ("Lost plays".to_owned(), "2".to_owned()),
                ("On ranked maps".to_owned(), "2".to_owned()),
                ("Average loss".to_owned(), "15.0 pp".to_owned()),
            ]
        );
        table.pick(Statuses::default());
        assert_eq!(
            table.footer(Tab::Lost),
            [
                ("Lost plays".to_owned(), "4".to_owned()),
                ("On ranked maps".to_owned(), "2".to_owned()),
                ("Average loss".to_owned(), "10.0 pp".to_owned()),
            ]
        );
    }

    fn stable_alone() -> PotentialRow {
        PotentialRow {
            mods: "HD".to_owned(),
            ..extra(2, 12, 200.0, Extra::Loved)
        }
    }

    fn extra(place: usize, beatmap_id: u32, pp: f64, kind: Extra) -> PotentialRow {
        PotentialRow {
            beatmap_id,
            weight: 0.0,
            weighted: 0.0,
            extra: Some(kind),
            status: if kind == Extra::Loved {
                MapStatus::Loved
            } else {
                MapStatus::Graveyard
            },
            ..weighted(place, pp, false)
        }
    }

    #[test]
    fn a_stable_play_next_to_lazer_ones_shows_classic_and_early_lazer_pp_is_dimmed() {
        let mut lazer = extra(1, 11, 300.0, Extra::Loved);
        lazer.lazer = true;
        lazer.mods = "HD".to_owned();
        lazer.unix_time = osu_scans_core::timeline::LAZER_PP_SINCE;
        let mut early = lazer.clone();
        early.unix_time = osu_scans_core::timeline::LAZER_PP_SINCE - 1;
        let mut stable = extra(2, 12, 200.0, Extra::Loved);
        stable.mods = "HD".to_owned();
        let items = super::weighted_items(&TimeZone::UTC, &[lazer, early, stable]);
        let marks: Vec<i32> = items.iter().map(|item| item.lazer).collect();
        assert_eq!(marks, [1, 2, 3]);
        let rows: Vec<crate::ScoreRow> = items.iter().map(crate::view::row).collect();
        let mods = |row: &crate::ScoreRow| -> Vec<String> {
            use slint::Model;
            row.mods.iter().map(|pill| pill.text.to_string()).collect()
        };
        assert_eq!(mods(&rows[0]), ["HD"]);
        assert_eq!(mods(&rows[2]), ["HD", "CL"]);
        assert!(
            rows[1]
                .pp_tip
                .starts_with("Played on osu!lazer before 30 January 2024")
        );
        assert!(!rows[0].pp_tip.starts_with("Played on osu!lazer"));
        let alone = super::weighted_items(&TimeZone::UTC, &[stable_alone()]);
        assert_eq!(alone[0].lazer, 0);
        assert_eq!(mods(&crate::view::row(&alone[0])), ["HD"]);
    }

    fn counted_table() -> Table {
        let potential = PotentialResult {
            current_pp: 8557.4,
            potential_pp: 8842.4,
            current_accuracy: 98.38,
            potential_accuracy: 98.78,
            global_rank: Some(14_856),
            lost_in_top: 1,
            extras_counted: false,
            rows: vec![weighted(1, 400.0, true), weighted(2, 380.0, false)],
            online: vec![online(1, 380.0)],
            extras: vec![
                extra(1, 10, 500.0, Extra::Practice),
                extra(2, 9, 390.0, Extra::Loved),
            ],
        };
        let mut loved = lost(100.0, 99.0, "C", "z", "");
        loved.status = MapStatus::Loved;
        Table::in_zone(
            &scan(
                vec![
                    lost(300.0, 280.0, "A", "x", ""),
                    lost(200.0, 190.0, "B", "y", ""),
                    loved,
                ],
                Some(potential),
            ),
            &TimeZone::UTC,
        )
    }

    fn footer(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(label, value)| ((*label).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn the_tops_count_their_starting_plays() {
        let table = counted_table();
        assert_eq!(
            table.footer(Tab::Lost),
            [
                ("Lost plays".to_owned(), "3".to_owned()),
                ("On ranked maps".to_owned(), "2".to_owned()),
                ("Average loss".to_owned(), "10.3 pp".to_owned()),
            ]
        );
        assert_eq!(
            table.footer(Tab::Top),
            [
                ("Now".to_owned(), "8,557 pp".to_owned()),
                ("With lost plays".to_owned(), "8,842 pp".to_owned()),
                ("Gain".to_owned(), "+285.0 pp".to_owned()),
                ("Accuracy".to_owned(), "98.38% → 98.78%".to_owned()),
                ("Lost plays in your top".to_owned(), "1".to_owned()),
            ]
        );
        assert_eq!(table.footer_tones(Tab::Top), [0, 0, 1, 1, -1]);
        assert_eq!(
            table.footer(Tab::UnrankedTop),
            [
                ("Now".to_owned(), "8,557 pp".to_owned()),
                ("With these plays".to_owned(), "8,928 pp".to_owned()),
                ("Gain".to_owned(), "+371.0 pp".to_owned()),
                ("Accuracy".to_owned(), "98.38% → 99.00%".to_owned()),
                ("New in your top".to_owned(), "1".to_owned()),
            ]
        );
        assert_eq!(table.rows(Tab::Top).len(), 2);
    }

    #[test]
    fn toggling_a_source_counts_the_top_again_and_keeps_the_sorting() {
        let mut table = counted_table();
        table.apply(Tab::UnrankedTop, Column::Pp, false);
        table.toggle(Tab::UnrankedTop, Source::Loved);
        assert!(!Source::Loved.on(table.sources(Tab::UnrankedTop)));
        assert_eq!(table.footer(Tab::UnrankedTop)[2].1, "+0.0 pp");
        assert_eq!(table.rows(Tab::UnrankedTop).len(), 1);
        table.toggle(Tab::UnrankedTop, Source::Practice);
        assert_eq!(
            table
                .rows(Tab::UnrankedTop)
                .iter()
                .map(|item| (item.pp, item.extra))
                .collect::<Vec<_>>(),
            [(380.0, None), (500.0, Some(Extra::Practice))]
        );
        assert_eq!(table.sorting(Tab::UnrankedTop), (Column::Pp, false));
    }

    #[test]
    fn a_source_with_nothing_in_it_is_not_offered() {
        let table = counted_table();
        for source in Source::ALL {
            assert!(!table.offers(Tab::Top, source), "{source:?}");
        }
        assert!(table.offers(Tab::UnrankedTop, Source::Lost));
        assert!(table.offers(Tab::UnrankedTop, Source::Loved));
        assert!(!table.offers(Tab::UnrankedTop, Source::Unranked));
        assert!(!table.offers(Tab::UnrankedPlays, Source::Lost));
        assert!(!table.offers(Tab::Lost, Source::Loved));
        let mut table = table;
        table.toggle(Tab::UnrankedTop, Source::Unranked);
        assert!(!Source::Unranked.on(table.sources(Tab::UnrankedTop)));
    }

    #[test]
    fn the_plays_tab_lists_the_chosen_kinds_best_first() {
        let mut table = counted_table();
        assert!(table.has_extras());
        assert_eq!(
            table
                .rows(Tab::UnrankedPlays)
                .iter()
                .map(|item| (item.pp, item.extra))
                .collect::<Vec<_>>(),
            [(500.0, Some(Extra::Practice)), (390.0, Some(Extra::Loved))]
        );
        assert_eq!(table.footer(Tab::UnrankedPlays), footer(&[("Plays", "2")]));
        table.toggle(Tab::UnrankedPlays, Source::Practice);
        assert_eq!(table.rows(Tab::UnrankedPlays).len(), 1);
        assert_eq!(table.footer(Tab::UnrankedPlays)[0].1, "1");
    }

    #[test]
    fn a_play_of_all_plays_that_osu_lost_is_marked_with_its_loss() {
        let mut gone = lost(390.0, 350.0, "A", "x", "");
        gone.status = MapStatus::Loved;
        gone.score = 2_000_000;
        gone.unix_time = SEPTEMBER_2024;
        let mut shown = scan(vec![gone], None);
        let mut play = extra(1, 9, 390.0, Extra::Loved);
        play.score = 2_000_000;
        play.unix_time = SEPTEMBER_2024;
        let mut other = extra(2, 10, 380.0, Extra::Loved);
        other.score = 2_000_001;
        other.unix_time = SEPTEMBER_2024;
        shown.potential = Some(PotentialResult {
            current_pp: 8_000.0,
            potential_pp: 8_000.0,
            current_accuracy: 98.0,
            potential_accuracy: 98.0,
            global_rank: None,
            lost_in_top: 0,
            extras_counted: false,
            rows: Vec::new(),
            online: vec![online(1, 380.0)],
            extras: vec![play, other],
        });
        let mut table = Table::in_zone(&shown, &TimeZone::UTC);
        for tab in [Tab::UnrankedPlays, Tab::UnrankedTop] {
            table.toggle(tab, Source::Lost);
        }
        let losses = |tab: Tab| -> Vec<(bool, Option<f64>)> {
            table
                .rows(tab)
                .iter()
                .filter(|item| item.extra.is_some())
                .map(|item| {
                    let lost = matches!(item.detail, Detail::Weighted { lost: true, .. });
                    (lost, item.kept_pp)
                })
                .collect()
        };
        let expected = [(true, Some(350.0)), (false, None)];
        assert_eq!(losses(Tab::UnrankedPlays), expected);
        assert_eq!(losses(Tab::UnrankedTop), expected);
    }

    #[test]
    fn an_uncounted_map_without_an_id_has_no_link() {
        let potential = PotentialResult {
            current_pp: 8_000.0,
            potential_pp: 8_000.0,
            current_accuracy: 98.0,
            potential_accuracy: 98.0,
            global_rank: None,
            lost_in_top: 0,
            extras_counted: false,
            rows: Vec::new(),
            online: Vec::new(),
            extras: vec![extra(1, 0, 300.0, Extra::Unranked)],
        };
        let table = Table::in_zone(
            &scan(vec![lost(300.0, 280.0, "A", "x", "")], Some(potential)),
            &TimeZone::UTC,
        );
        assert_eq!(table.rows(Tab::UnrankedPlays)[0].beatmap_id, None);
    }

    #[test]
    fn a_scan_without_uncounted_plays_has_no_unranked_pp() {
        let table = table(vec![lost(300.0, 280.0, "A", "x", "")]);
        assert!(!table.has_extras());
        assert!(!table.has_top());
        assert!(table.rows(Tab::UnrankedPlays).is_empty());
        assert!(table.rows(Tab::Top).is_empty());
    }

    #[test]
    fn include_keeps_the_first_visible_row_in_place() {
        let mut rows = Vec::new();
        for (pp, title, status) in [
            (500.0, "A", MapStatus::Ranked),
            (400.0, "B", MapStatus::Loved),
            (300.0, "C", MapStatus::Ranked),
            (200.0, "D", MapStatus::Loved),
            (100.0, "E", MapStatus::Ranked),
        ] {
            let mut row = lost(pp, 0.0, "X", title, "");
            row.status = status;
            row.unix_time += pp as i64;
            rows.push(row);
        }
        let mut table = table(rows);
        let all = table.rows(Tab::Lost).to_vec();
        table.pick(RANKED);
        let ranked = table.rows(Tab::Lost).to_vec();
        assert_eq!(ranked.len(), 3);
        assert_eq!(anchor_index(&all, &ranked, 0), Some(0));
        assert_eq!(anchor_index(&all, &ranked, 1), Some(1));
        assert_eq!(anchor_index(&all, &ranked, 2), Some(1));
        assert_eq!(anchor_index(&all, &ranked, 3), Some(2));
        assert_eq!(anchor_index(&ranked, &all, 1), Some(2));
        assert_eq!(anchor_index(&ranked, &all, 2), Some(4));
        let tail = vec![all[1].clone(), all[3].clone()];
        assert_eq!(anchor_index(&tail, &ranked, 0), None);
        assert_eq!(anchor_index(&all, &ranked, 9), Some(2));
        assert_eq!(anchor_index(&[], &ranked, 0), None);
        table.pick(Statuses::default());
        assert!(
            table
                .rows(Tab::Lost)
                .iter()
                .filter(|item| item.fresh)
                .count()
                == 2
        );
    }

    #[test]
    fn potential_tone_follows_the_change() {
        assert_eq!(tone(8557.0, 8668.0, 0), 1);
        assert_eq!(tone(98.38, 97.95, 2), -1);
        assert_eq!(tone(98.38, 98.38, 2), 0);
        assert_eq!(tone(8557.2, 8557.4, 0), 0);
        assert_eq!(tone(98.381, 98.384, 2), 0);
        assert_eq!(tone(98.38, 98.39, 2), 1);
    }

    #[test]
    fn lost_plays_sort_by_the_pp_they_lost() {
        let mut table = Table::in_zone(
            &scan(
                vec![
                    lost(400.0, 390.0, "A", "small loss", ""),
                    lost(300.0, 200.0, "A", "big loss", ""),
                    lost(350.0, 320.0, "A", "middle loss", ""),
                ],
                None,
            ),
            &TimeZone::UTC,
        );
        let titles = |table: &Table| -> Vec<String> {
            table
                .rows(Tab::Lost)
                .iter()
                .map(|item| item.title.clone())
                .collect()
        };
        table.order_lost(true);
        assert_eq!(titles(&table), ["big loss", "middle loss", "small loss"]);
        assert_eq!(table.sorting(Tab::Lost), (Column::Loss, true));
        table.order_lost(false);
        assert_eq!(titles(&table), ["small loss", "middle loss", "big loss"]);
        assert_eq!(table.sorting(Tab::Lost), (Column::Pp, true));
    }

    #[test]
    fn sums_of_pp_have_one_decimal_and_a_sign() {
        assert_eq!(signed_pp(1126.04), "+1,126.0 pp");
        assert_eq!(signed_pp(0.0), "+0.0 pp");
        assert_eq!(signed_pp(-0.04), "+0.0 pp");
        assert_eq!(signed_pp(-12.35), "\u{2212}12.4 pp");
        assert_eq!(signed_pp(0.96), "+1.0 pp");
    }

    #[test]
    #[ignore = "timing check, run with --release -- --ignored"]
    fn sorting_and_search_on_20000_rows_take_under_50_ms() {
        let rows: Vec<LostRow> = (0..20_000)
            .map(|i| {
                lost(
                    f64::from((i * 7919) % 1000),
                    0.0,
                    &format!("Artist {}", i % 977),
                    &format!("Title {i}"),
                    if i % 3 == 0 { "HDDT" } else { "" },
                )
            })
            .collect();
        let mut table = Table::in_zone(&scan(rows, None), &TimeZone::UTC);
        for column in [
            Column::Beatmap,
            Column::Mods,
            Column::Hits,
            Column::Score,
            Column::Accuracy,
            Column::Pp,
            Column::Loss,
        ] {
            let one = Instant::now();
            table.sort(Tab::Lost, column);
            assert!(one.elapsed().as_millis() < 50, "{column:?}");
        }
        let one = Instant::now();
        let found = table.search(Tab::Lost, "title 19");
        assert!(one.elapsed().as_millis() < 50);
        assert!(!found.is_empty());
    }
}
