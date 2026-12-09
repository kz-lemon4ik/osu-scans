use std::io;
use std::path::Path;

use rosu_mods::{GameModIntermode, GameModsIntermode};
use rosu_pp::model::hit_object::{HitObject, HitObjectKind};
use rosu_pp_older::{
    osu_2014_july, osu_2014_may, osu_2015_april, osu_2015_february, osu_2018, osu_2019,
    osu_2021_january, osu_2021_july, osu_2021_november, osu_2022, osu_2024, osu_2025,
};

pub const UNRANKED_MODS: u32 = (1 << 7) | (1 << 11) | (1 << 13);
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub const BONUS_CHANGE: i64 = 1_710_806_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum System {
    Launch2014,
    July2014,
    February2015,
    April2015,
    December2017,
    May2018,
    February2019,
    January2021,
    July2021,
    November2021,
    September2022,
    October2024,
    March2025,
    October2025,
    July2026,
}

impl System {
    pub const ALL: [System; 15] = [
        System::Launch2014,
        System::July2014,
        System::February2015,
        System::April2015,
        System::December2017,
        System::May2018,
        System::February2019,
        System::January2021,
        System::July2021,
        System::November2021,
        System::September2022,
        System::October2024,
        System::March2025,
        System::October2025,
        System::July2026,
    ];

    pub const fn start(self) -> i64 {
        match self {
            System::Launch2014 => 1_390_780_800,
            System::July2014 => 1_404_172_800,
            System::February2015 => 1_422_748_800,
            System::April2015 => 1_427_846_400,
            System::December2017 => 1_512_518_400,
            System::May2018 => 1_526_428_800,
            System::February2019 => 1_549_324_800,
            System::January2021 => 1_610_582_400,
            System::July2021 => 1_627_344_000,
            System::November2021 => 1_636_416_000,
            System::September2022 => 1_664_496_000,
            System::October2024 => 1_730_073_600,
            System::March2025 => 1_741_219_200,
            System::October2025 => 1_761_696_000,
            System::July2026 => 1_783_036_800,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            System::Launch2014 => "ppv2 launch",
            System::July2014 => "Length bonus",
            System::February2015 => "Small circle bonus",
            System::April2015 => "CS hotfix",
            System::December2017 => "Touch device nerf",
            System::May2018 => "Hidden rework",
            System::February2019 => "Angles and streams",
            System::January2021 => "AR11 and miss penalty",
            System::July2021 => "Difficulty spike nerf",
            System::November2021 => "Aim and rhythm rework",
            System::September2022 => "Speed accuracy scaling",
            System::October2024 => "Combo scaling removal",
            System::March2025 => "Acute angle rework",
            System::October2025 => "Slider break estimation",
            System::July2026 => "Reading skill",
        }
    }

    pub const fn approximate(self) -> bool {
        matches!(
            self,
            System::Launch2014 | System::July2014 | System::February2015 | System::April2015
        )
    }

    pub const fn live() -> System {
        System::July2026
    }

    pub fn at(unix_time: i64) -> Option<System> {
        System::ALL
            .iter()
            .rev()
            .find(|system| unix_time >= system.start())
            .copied()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Score {
    pub mods: u32,
    pub max_combo: u32,
    pub n300: u32,
    pub n100: u32,
    pub n50: u32,
    pub misses: u32,
    pub legacy_total_score: Option<u32>,
    pub lazer: Option<Lazer>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lazer {
    pub large_tick_hits: u32,
    pub slider_end_hits: u32,
    pub traceable: bool,
    pub blinds: bool,
}

impl Score {
    fn lazer_mods(&self) -> Option<GameModsIntermode> {
        let lazer = self.lazer?;
        let mut mods = GameModsIntermode::from_bits(self.mods);
        if lazer.traceable {
            mods.insert(GameModIntermode::Traceable);
        }
        if lazer.blinds {
            mods.insert(GameModIntermode::Blinds);
        }
        Some(mods)
    }
}

pub struct Map {
    older: rosu_pp::Beatmap,
    live: rosu_pp_live::Beatmap,
    broken_timing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rated {
    pub pp: f64,
    pub stars: f64,
    pub max_combo: Option<u32>,
}

impl Map {
    pub fn from_bytes(bytes: &[u8]) -> io::Result<Self> {
        Ok(Self {
            older: rosu_pp::Beatmap::from_bytes(bytes)?,
            live: rosu_pp_live::Beatmap::from_bytes(bytes)?,
            broken_timing: breaks_timing(&String::from_utf8_lossy(bytes)),
        })
    }

    pub fn from_path(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::from_bytes(&std::fs::read(path)?)
    }

    pub const fn broken_timing(&self) -> bool {
        self.broken_timing
    }

    pub fn two_b(&self) -> bool {
        let objects = &self.older.hit_objects;
        let mut started = f64::NEG_INFINITY;
        let mut busy = f64::NEG_INFINITY;
        let mut overlaps = 0;
        for object in objects {
            let start = object.start_time;
            if start < busy - SAME_MOMENT || start - started < SAME_MOMENT {
                overlaps += 1;
            }
            started = start;
            busy = busy.max(end_of(&self.older, object));
        }
        overlaps * TWO_B_SHARE >= objects.len().max(1)
    }
}

const SHORTEST_BEAT: f64 = 6.0;
const LONGEST_BEAT: f64 = 60_000.0;

fn breaks_timing(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .skip_while(|line| *line != "[TimingPoints]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .any(|line| {
            let fields: Vec<&str> = line.split(',').map(str::trim).collect();
            let sets_the_beat = fields.get(6).is_none_or(|flag| *flag == "1");
            fields
                .get(1)
                .filter(|_| sets_the_beat && !line.starts_with("//"))
                .and_then(|beat| beat.parse::<f64>().ok())
                .is_some_and(|beat| beat != 0.0 && !(SHORTEST_BEAT..=LONGEST_BEAT).contains(&beat))
        })
}

const SAME_MOMENT: f64 = 2.0;
const TWO_B_SHARE: usize = 20;

fn end_of(map: &rosu_pp::Beatmap, object: &HitObject) -> f64 {
    let start = object.start_time;
    match &object.kind {
        HitObjectKind::Circle => start,
        HitObjectKind::Spinner(spinner) => start + spinner.duration,
        HitObjectKind::Hold(hold) => start + hold.duration,
        HitObjectKind::Slider(slider) => {
            let timing = map.timing_points.partition_point(|at| at.time <= start);
            let beat = map
                .timing_points
                .get(timing.saturating_sub(1))
                .map_or(0.0, |at| at.beat_len);
            let speeds = map.difficulty_points.partition_point(|at| at.time <= start);
            let speed = speeds
                .checked_sub(1)
                .map_or(1.0, |at| map.difficulty_points[at].slider_velocity);
            let length = slider.expected_dist.unwrap_or(0.0) * slider.span_count() as f64;
            let end = start + length * beat / (100.0 * map.slider_multiplier * speed);
            if end.is_finite() { end } else { start }
        }
    }
}

macro_rules! older {
    ($module:ident, $map:expr, $score:expr) => {
        $module::OsuPP::new($map)
            .mods($score.mods)
            .combo($score.max_combo)
            .n300($score.n300)
            .n100($score.n100)
            .n50($score.n50)
            .misses($score.misses)
    };
}

pub fn performance(system: System, map: &Map, score: &Score) -> f64 {
    rated(system, map, score).pp
}

pub fn rated(system: System, map: &Map, score: &Score) -> Rated {
    let (pp, stars, max_combo) = rate(system, map, score);
    Rated {
        max_combo,
        pp: if score.mods & UNRANKED_MODS != 0 || !pp.is_finite() {
            0.0
        } else {
            pp
        },
        stars: if stars.is_finite() { stars } else { 0.0 },
    }
}

macro_rules! both {
    ($attributes:expr) => {{
        let attributes = $attributes;
        (attributes.pp, attributes.difficulty.stars, None)
    }};
}

fn rate(system: System, map: &Map, score: &Score) -> (f64, f64, Option<u32>) {
    let older = &map.older;
    match system {
        System::Launch2014 => both!(older!(osu_2014_may, older, score).calculate()),
        System::July2014 => both!(older!(osu_2014_july, older, score).calculate()),
        System::February2015 => both!(older!(osu_2015_february, older, score).calculate()),
        System::April2015 => both!(older!(osu_2015_april, older, score).calculate()),
        System::December2017 => both!(
            older!(osu_2015_april, older, score)
                .touch_device_penalty(true)
                .calculate()
        ),
        System::May2018 => both!(older!(osu_2018, older, score).calculate()),
        System::February2019 => both!(older!(osu_2019, older, score).calculate()),
        System::January2021 => both!(older!(osu_2021_january, older, score).calculate()),
        System::July2021 => both!(older!(osu_2021_july, older, score).calculate()),
        System::November2021 => both!(older!(osu_2021_november, older, score).calculate()),
        System::September2022 => both!(older!(osu_2022, older, score).calculate()),
        System::October2024 => {
            let mut calculator = older!(osu_2024, older, score).lazer(score.lazer.is_some());
            if let Some(lazer) = score.lazer {
                calculator = calculator
                    .large_tick_hits(lazer.large_tick_hits)
                    .small_tick_hits(lazer.slider_end_hits);
            }
            both!(calculator.calculate())
        }
        System::March2025 => {
            let mut calculator = older!(osu_2025, older, score).lazer(score.lazer.is_some());
            if let Some(mods) = score.lazer_mods() {
                calculator = calculator.mods(mods);
            }
            if let Some(lazer) = score.lazer {
                calculator = calculator
                    .large_tick_hits(lazer.large_tick_hits)
                    .slider_end_hits(lazer.slider_end_hits);
            }
            calculator.calculate().map_or_else(
                |_| (0.0, stars(system, map, score.mods), None),
                |attributes| (attributes.pp, attributes.difficulty.stars, None),
            )
        }
        System::October2025 => {
            let mut calculator = rosu_pp::Performance::new(older)
                .mods(score.mods)
                .lazer(score.lazer.is_some())
                .combo(score.max_combo)
                .n300(score.n300)
                .n100(score.n100)
                .n50(score.n50)
                .misses(score.misses);
            if let Some(mods) = score.lazer_mods() {
                calculator = calculator.mods(mods);
            }
            match (score.lazer, score.legacy_total_score) {
                (Some(lazer), _) => {
                    calculator = calculator
                        .large_tick_hits(lazer.large_tick_hits)
                        .slider_end_hits(lazer.slider_end_hits);
                }
                (None, Some(total)) => calculator = calculator.legacy_total_score(total),
                (None, None) => {}
            }
            let attributes = calculator.calculate();
            (
                attributes.pp(),
                attributes.stars(),
                Some(attributes.max_combo()),
            )
        }
        System::July2026 => {
            let mut calculator = rosu_pp_live::Performance::new(&map.live)
                .mods(score.mods)
                .lazer(score.lazer.is_some())
                .combo(score.max_combo)
                .n300(score.n300)
                .n100(score.n100)
                .n50(score.n50)
                .misses(score.misses);
            if let Some(mods) = score.lazer_mods() {
                calculator = calculator.mods(mods);
            }
            match (score.lazer, score.legacy_total_score) {
                (Some(lazer), _) => {
                    calculator = calculator
                        .large_tick_hits(lazer.large_tick_hits)
                        .slider_end_hits(lazer.slider_end_hits);
                }
                (None, Some(total)) => calculator = calculator.legacy_total_score(total),
                (None, None) => {}
            }
            let attributes = calculator.calculate();
            (
                attributes.pp(),
                attributes.stars(),
                Some(attributes.max_combo()),
            )
        }
    }
}

pub fn stars(system: System, map: &Map, mods: u32) -> f64 {
    let older = &map.older;
    match system {
        System::Launch2014 => {
            osu_2014_may::OsuPP::new(older)
                .mods(mods)
                .calculate()
                .difficulty
                .stars
        }
        System::July2014 => {
            osu_2014_july::OsuPP::new(older)
                .mods(mods)
                .calculate()
                .difficulty
                .stars
        }
        System::February2015 => {
            osu_2015_february::OsuPP::new(older)
                .mods(mods)
                .calculate()
                .difficulty
                .stars
        }
        System::April2015 | System::December2017 => {
            osu_2015_april::OsuPP::new(older)
                .mods(mods)
                .calculate()
                .difficulty
                .stars
        }
        System::May2018 => {
            osu_2018::OsuPP::new(older)
                .mods(mods)
                .calculate()
                .difficulty
                .stars
        }
        System::February2019 => {
            osu_2019::OsuPP::new(older)
                .mods(mods)
                .calculate()
                .difficulty
                .stars
        }
        System::January2021 => {
            osu_2021_january::OsuPP::new(older)
                .mods(mods)
                .calculate()
                .difficulty
                .stars
        }
        System::July2021 => osu_2021_july::stars(older, mods).stars,
        System::November2021 => osu_2021_november::stars(older, mods).stars,
        System::September2022 => osu_2022::OsuStars::new().mods(mods).calculate(older).stars,
        System::October2024 => osu_2024::OsuStars::new().mods(mods).calculate(older).stars,
        System::March2025 => osu_2025::OsuStars::new().mods(mods).calculate(older).stars,
        System::October2025 => rosu_pp::Difficulty::new()
            .mods(mods)
            .calculate(older)
            .stars(),
        System::July2026 => rosu_pp_live::Difficulty::new()
            .mods(mods)
            .calculate(&map.live)
            .stars(),
    }
}

pub fn bonus_pp(scores: usize, unix_time: i64) -> f64 {
    if unix_time < BONUS_CHANGE {
        416.6667 * (1.0 - 0.9994_f64.powi(scores as i32))
    } else {
        (417.0 - 1.0 / 3.0) * (1.0 - 0.995_f64.powi(scores.min(1000) as i32))
    }
}

pub fn total_pp(best_per_map: &[f64], unix_time: i64) -> f64 {
    let mut values = best_per_map.to_vec();
    values.sort_by(|a, b| b.total_cmp(a));
    let weighted: f64 = values
        .iter()
        .enumerate()
        .map(|(index, value)| value * 0.95_f64.powi(index as i32))
        .sum();
    weighted + bonus_pp(values.len(), unix_time)
}
