use std::collections::HashMap;
use std::path::PathBuf;

use losu_pp::{Map, Score, System, performance};

fn mods(text: &str) -> u32 {
    text.split('|')
        .map(str::trim)
        .map(|name| match name {
            "nf" => 1,
            "ez" => 2,
            "td" => 4,
            "hd" => 8,
            "hr" => 16,
            "dt" => 64,
            "ht" => 256,
            "nc" => 512,
            "fl" => 1024,
            "so" => 4096,
            _ => 0,
        })
        .fold(0, |all, bit| all | bit)
}

#[test]
#[ignore = "needs the 2018 oppai-ng test suite in OPPAI_SUITE_LIST and OPPAI_SUITE_MAPS"]
fn the_may_2018_system_matches_live_pp_from_may_2018() {
    let (Some(list), Some(maps)) = (
        std::env::var_os("OPPAI_SUITE_LIST"),
        std::env::var_os("OPPAI_SUITE_MAPS").map(PathBuf::from),
    ) else {
        return;
    };
    let text = std::fs::read_to_string(list).unwrap();
    let mut cache: HashMap<u32, Map> = HashMap::new();
    let mut close = 0;
    let mut total = 0;
    for line in text
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('{'))
    {
        let inner = line
            .trim_start_matches('{')
            .trim_end_matches(',')
            .trim_end_matches('}');
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() != 8 {
            continue;
        }
        let Ok(id) = parts[0].parse::<u32>() else {
            continue;
        };
        let map = cache
            .entry(id)
            .or_insert_with(|| Map::from_path(maps.join(format!("{id}.osu"))).unwrap());
        let score = Score {
            mods: mods(parts[6]),
            max_combo: parts[1].parse().unwrap(),
            n300: parts[2].parse().unwrap(),
            n100: parts[3].parse().unwrap(),
            n50: parts[4].parse().unwrap(),
            misses: parts[5].parse().unwrap(),
            legacy_total_score: None,
            lazer: None,
        };
        let live: f64 = parts[7].parse().unwrap();
        let pp = performance(System::May2018, map, &score);
        total += 1;
        if ((pp - live) / live).abs() <= 0.001 {
            close += 1;
        }
    }
    let share = close as f64 / total as f64;
    println!("{close} of {total} scores within 0.1%");
    assert!(share >= 0.99, "only {:.1}% within 0.1%", share * 100.0);
}
