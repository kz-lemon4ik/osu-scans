use anyhow::Result;
use osu_scans_core::pp::FORMULA;
use serde::Serialize;

use crate::history::SavedScan;

#[derive(Serialize)]
struct Body<'a> {
    app: &'a str,
    formula: &'a str,
    scan: &'a SavedScan,
}

pub const MAX_BODY: usize = osu_api::MAX_SUBMISSION;

pub fn body(scan: &SavedScan) -> Result<Vec<u8>> {
    Ok(sized(scan, MAX_BODY)?.0)
}

pub fn fitted(scan: &SavedScan) -> Result<(Vec<u8>, usize)> {
    sized(scan, MAX_BODY)
}

fn sized(scan: &SavedScan, limit: usize) -> Result<(Vec<u8>, usize)> {
    let mut sent = scan.clone();
    sent.profile = None;
    if let Some(top) = sent.potential.as_mut() {
        top.extras_counted = false;
    }
    sent.missing = None;
    let all = sent.potential.as_ref().map_or(0, |top| top.extras.len());
    let whole = encoded(&sent)?;
    if whole.len() <= limit || all == 0 {
        return Ok((whole, 0));
    }
    let extras = sent
        .potential
        .as_ref()
        .map(|top| top.extras.clone())
        .unwrap_or_default();
    let mut fits = 0;
    let mut over = all;
    while over - fits > 1 {
        let middle = (fits + over) / 2;
        if let Some(top) = sent.potential.as_mut() {
            top.extras = extras[..middle].to_vec();
        }
        if encoded(&sent)?.len() <= limit {
            fits = middle;
        } else {
            over = middle;
        }
    }
    if let Some(top) = sent.potential.as_mut() {
        top.extras = extras[..fits].to_vec();
    }
    Ok((encoded(&sent)?, all - fits))
}

fn encoded(scan: &SavedScan) -> Result<Vec<u8>> {
    Ok(serde_json::to_vec(&Body {
        app: env!("CARGO_PKG_VERSION"),
        formula: FORMULA,
        scan,
    })?)
}

#[cfg(test)]
mod tests {
    use osu_scans_core::pp::FORMULA;

    use osu_scans_core::missing::{MissingMaps, MissingSet};
    use osu_scans_core::unranked_pp::Extra;

    use super::{MAX_BODY, body, fitted, sized};
    use crate::history::{SavedScan, VERSION};
    use crate::pipeline::PotentialResult;
    use crate::timeline::SavedTimeline;

    fn extra(beatmap_id: u32, pp: f64) -> crate::rows::PotentialRow {
        crate::rows::PotentialRow {
            kept: None,
            place: beatmap_id as usize,
            pp,
            weight: 0.0,
            weighted: 0.0,
            lost: false,
            beatmap_id,
            beatmapset_id: None,
            artist: "A".into(),
            title: format!("Song {beatmap_id}"),
            version: "Insane".into(),
            creator: "m".into(),
            mods: String::new(),
            accuracy: 98.0,
            unix_time: 1_700_000_000,
            played: String::new(),
            hits: crate::rows::Hits {
                n300: 100,
                n100: 0,
                n50: 0,
                misses: 0,
            },
            score: 1,
            grade: osu_scans_core::grade::Grade::S,
            status: osu_scans_core::maps::MapStatus::Loved,
            kept_pp: None,
            extra: Some(Extra::Loved),
            lazer: false,
        }
    }

    fn with_extras(count: u32) -> SavedScan {
        let mut kept = scan();
        kept.potential = Some(PotentialResult {
            current_pp: 8_000.0,
            potential_pp: 8_100.0,
            current_accuracy: 98.0,
            potential_accuracy: 98.0,
            global_rank: None,
            lost_in_top: 0,
            extras_counted: false,
            rows: Vec::new(),
            online: Vec::new(),
            extras: (1..=count)
                .map(|id| extra(id, 1_000.0 - f64::from(id)))
                .collect(),
        });
        kept
    }

    #[test]
    fn a_scan_over_the_limit_leaves_out_its_weakest_uncounted_plays() {
        let full = with_extras(40);
        let whole = sized(&full, usize::MAX).unwrap().0.len();
        let limit = whole - 2_000;
        let (bytes, left_out) = sized(&full, limit).unwrap();
        assert!(bytes.len() <= limit, "{} > {limit}", bytes.len());
        assert!(left_out > 0);
        let sent: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let kept = sent["scan"]["potential"]["extras"].as_array().unwrap();
        assert_eq!(kept.len() + left_out, 40);
        assert_eq!(kept[0]["beatmap_id"], 1);
        assert_eq!(kept.last().unwrap()["beatmap_id"], kept.len());
        assert_eq!(sized(&full, whole).unwrap().1, 0);
    }

    #[test]
    fn the_upload_limit_is_the_servers_4_mib() {
        assert_eq!(MAX_BODY, 4 * 1024 * 1024);
        let mut counted = with_extras(3);
        counted.potential.as_mut().unwrap().extras_counted = true;
        let (bytes, _) = fitted(&counted).unwrap();
        assert!(!String::from_utf8(bytes).unwrap().contains("extras_counted"));
        assert_eq!(fitted(&with_extras(3)).unwrap().1, 0);
    }

    fn scan() -> SavedScan {
        SavedScan {
            version: VERSION,
            made_at: 1_800_000_000,
            player_id: 7,
            player_name: "Lemon".into(),
            include_all: false,
            check_missing: true,
            lost: Vec::new(),
            lost_total: 3,
            lost_ranked: 2,
            before_cutoff: None,
            timeline: None,
            restored_timeline: None,
            coverage: None,
            profile: None,
            potential: None,
            missing: None,
        }
    }

    #[test]
    fn the_body_carries_the_scan_and_both_versions() {
        let scan = scan();
        let sent: serde_json::Value = serde_json::from_slice(&body(&scan).unwrap()).unwrap();
        assert_eq!(FORMULA, "2026.1026.0");
        assert_eq!(sent["app"], env!("CARGO_PKG_VERSION"));
        assert_eq!(sent["formula"], FORMULA);
        assert_eq!(sent["scan"], serde_json::to_value(&scan).unwrap());
        assert_eq!(sent.as_object().unwrap().len(), 3);
    }

    #[test]
    fn what_only_the_window_shows_of_the_profile_stays_here() {
        let mut kept = scan();
        kept.profile = Some(crate::history::SavedProfile {
            playcounts: Vec::new(),
            rank_highest: None,
            rank_before: Some(9),
        });
        let sent: serde_json::Value = serde_json::from_slice(&body(&kept).unwrap()).unwrap();
        assert!(sent["scan"].get("profile").is_none());
        assert!(kept.profile.is_some());
    }

    #[test]
    fn the_history_and_every_uncounted_play_go_and_the_missing_maps_stay() {
        let mut kept = scan();
        kept.timeline = Some(SavedTimeline {
            made_at: 1_800_000_000,
            first_play: Some(1_500_000_000),
            systems: Vec::new(),
            points: Vec::new(),
            reworks: Vec::new(),
            firsts_then: Vec::new(),
            firsts_now: Vec::new(),
            regains: Vec::new(),
            totals_then: Vec::new(),
            totals_now: Vec::new(),
            stars: Default::default(),
            formulas: vec![8_000.0],
            playcounts: Vec::new(),
            partial: false,
            first_lazer: None,
            lazer_since: None,
        });
        kept.potential = Some(PotentialResult {
            current_pp: 8_000.0,
            potential_pp: 8_100.0,
            current_accuracy: 98.0,
            potential_accuracy: 98.0,
            global_rank: None,
            lost_in_top: 1,
            extras_counted: false,
            rows: Vec::new(),
            online: Vec::new(),
            extras: vec![extra(1, 300.0), extra(2, 200.0)],
        });
        kept.missing = Some(MissingMaps {
            sets: vec![MissingSet {
                set_id: 7,
                beatmap_ids: Vec::new(),
                md5s: vec!["a".repeat(32)],
                plays: 2,
            }],
            unknown: 1,
            unlisted: Vec::new(),
            titles: [(7, "Camellia - Ghost".to_owned())].into(),
            download_disabled: [7].into(),
        });
        let sent: serde_json::Value = serde_json::from_slice(&body(&kept).unwrap()).unwrap();
        let mut expected = kept.clone();
        expected.missing = None;
        assert_eq!(sent["scan"], serde_json::to_value(&expected).unwrap());
        assert_eq!(
            sent["scan"]["timeline"]["formulas"],
            serde_json::json!([8_000.0])
        );
        assert_eq!(sent["scan"]["potential"]["extras"][1]["extra"], "loved");
        assert_eq!(sent["scan"]["potential"]["extras"][1]["pp"], 200.0);
        assert!(sent["scan"].get("missing").is_none());
    }
}
