use osu_scans_core::maps::MapStatus;
use osu_scans_core::potential::{Origin, Play, potential_with};
use osu_scans_core::unranked_pp::Extra;
use serde::{Deserialize, Serialize};

use crate::pipeline::PotentialResult;
use crate::rows::{LostRow, OnlineRow, PotentialRow};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sources {
    pub lost: bool,
    pub loved: bool,
    pub unranked: bool,
    pub practice: bool,
}

impl Sources {
    pub fn shown(self, row: &PotentialRow) -> Option<&PotentialRow> {
        if row.lost && !self.lost {
            row.kept.as_deref()
        } else {
            Some(row)
        }
    }

    pub fn has(self, extra: Extra) -> bool {
        match extra {
            Extra::Loved => self.loved,
            Extra::Unranked => self.unranked,
            Extra::Practice => self.practice,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Combined {
    pub pp: f64,
    pub accuracy: f64,
    pub added: usize,
    pub rows: Vec<PotentialRow>,
}

pub fn combined(potential: &PotentialResult, lost: &[LostRow], sources: Sources) -> Combined {
    let online: Vec<&OnlineRow> = potential.online.iter().collect();
    let lost: Vec<&LostRow> = if sources.lost {
        lost.iter().filter(|row| row.status.gives_pp()).collect()
    } else {
        Vec::new()
    };
    let extras: Vec<&PotentialRow> = potential
        .extras
        .iter()
        .filter(|row| row.extra.is_some_and(|extra| sources.has(extra)))
        .filter_map(|row| sources.shown(row))
        .collect();
    let plays = |rows: Vec<(u32, f64, f64)>| -> Vec<Play> {
        rows.into_iter()
            .map(|(beatmap_id, pp, accuracy)| Play {
                beatmap_id,
                pp,
                accuracy,
            })
            .collect()
    };
    let top = potential_with(
        &plays(
            online
                .iter()
                .map(|row| (row.beatmap_id, row.pp, row.accuracy))
                .collect(),
        ),
        &plays(
            lost.iter()
                .map(|row| (row.beatmap_id.unwrap_or(0), row.pp, row.accuracy))
                .collect(),
        ),
        &plays(
            extras
                .iter()
                .map(|row| (row.beatmap_id, row.pp, row.accuracy))
                .collect(),
        ),
        potential.current_pp,
    );
    let rows: Vec<PotentialRow> = top
        .top
        .iter()
        .enumerate()
        .map(|(index, ranked)| {
            let base = match ranked.origin {
                Origin::Online(i) => from_online(online[i]),
                Origin::Lost(i) => from_lost(lost[i]),
                Origin::Extra(i) => extras[i].clone(),
            };
            PotentialRow {
                place: index + 1,
                weight: ranked.weight,
                weighted: ranked.play.pp * ranked.weight,
                ..base
            }
        })
        .collect();
    Combined {
        pp: top.pp,
        accuracy: top.accuracy,
        added: rows
            .iter()
            .filter(|row| row.lost || row.extra.is_some())
            .count(),
        rows,
    }
}

fn from_online(row: &OnlineRow) -> PotentialRow {
    PotentialRow {
        kept: None,
        place: row.place,
        pp: row.pp,
        weight: row.weight,
        weighted: row.weighted,
        lost: false,
        beatmap_id: row.beatmap_id,
        beatmapset_id: row.beatmapset_id,
        artist: row.artist.clone(),
        title: row.title.clone(),
        version: row.version.clone(),
        creator: row.creator.clone(),
        mods: row.mods.clone(),
        accuracy: row.accuracy,
        unix_time: row.unix_time,
        played: row.played.clone(),
        hits: row.hits,
        score: row.score,
        grade: row.grade,
        status: MapStatus::Ranked,
        kept_pp: None,
        extra: None,
        lazer: false,
    }
}

fn from_lost(row: &LostRow) -> PotentialRow {
    PotentialRow {
        kept: None,
        place: 0,
        pp: row.pp,
        weight: 0.0,
        weighted: 0.0,
        lost: true,
        beatmap_id: row.beatmap_id.unwrap_or(0),
        beatmapset_id: row.beatmapset_id,
        artist: row.artist.clone(),
        title: row.title.clone(),
        version: row.version.clone(),
        creator: row.creator.clone(),
        mods: row.mods.clone(),
        accuracy: row.accuracy,
        unix_time: row.unix_time,
        played: row.played.clone(),
        hits: row.hits,
        score: u64::from(row.score),
        grade: row.grade,
        status: row.status,
        kept_pp: Some(row.kept_pp),
        extra: None,
        lazer: false,
    }
}

#[cfg(test)]
mod tests {
    use osu_scans_core::grade::Grade;
    use osu_scans_core::maps::MapStatus;
    use osu_scans_core::unranked_pp::Extra;

    use super::{Sources, combined};
    use crate::pipeline::PotentialResult;
    use crate::rows::{Hits, LostRow, OnlineRow, PotentialRow};

    fn hits() -> Hits {
        Hits {
            n300: 100,
            n100: 0,
            n50: 0,
            misses: 0,
        }
    }

    fn online(place: usize, beatmap_id: u32, pp: f64) -> OnlineRow {
        let weight = 0.95f64.powi(place as i32 - 1);
        OnlineRow {
            place,
            pp,
            weight,
            weighted: pp * weight,
            beatmap_id,
            beatmapset_id: None,
            artist: "A".into(),
            title: format!("Ranked {beatmap_id}"),
            version: "X".into(),
            creator: "m".into(),
            mods: String::new(),
            accuracy: 98.0,
            grade: Grade::S,
            hits: hits(),
            score: 1,
            max_combo: 1,
            beatmap_md5: None,
            score_page: None,
            unix_time: 1_600_000_000,
            played: String::new(),
            lazer: false,
        }
    }

    fn lost(beatmap_id: u32, pp: f64, status: MapStatus) -> LostRow {
        LostRow {
            pp,
            kept_pp: pp - 50.0,
            counted_pp: None,
            score: 2,
            kept_score: 1,
            mods: String::new(),
            unix_time: 1_600_000_000,
            played: String::new(),
            status,
            beatmap_md5: String::new(),
            beatmap_id: Some(beatmap_id),
            beatmapset_id: None,
            artist: "A".into(),
            title: format!("Lost {beatmap_id}"),
            version: "X".into(),
            file: String::new(),
            creator: "m".into(),
            hits: hits(),
            accuracy: 97.0,
            grade: Grade::A,
            max_combo: 1,
        }
    }

    fn extra(beatmap_id: u32, pp: f64, kind: Extra) -> PotentialRow {
        PotentialRow {
            kept: None,
            place: 1,
            pp,
            weight: 0.0,
            weighted: 0.0,
            lost: false,
            beatmap_id,
            beatmapset_id: None,
            artist: "A".into(),
            title: format!("Extra {beatmap_id}"),
            version: "X".into(),
            creator: "m".into(),
            mods: String::new(),
            accuracy: 99.0,
            unix_time: 1_600_000_000,
            played: String::new(),
            hits: hits(),
            score: 3,
            grade: Grade::X,
            status: MapStatus::Loved,
            kept_pp: None,
            extra: Some(kind),
            lazer: false,
        }
    }

    fn scan() -> (PotentialResult, Vec<LostRow>) {
        let potential = PotentialResult {
            current_pp: 590.0,
            potential_pp: 637.5,
            current_accuracy: 98.0,
            potential_accuracy: 97.5,
            global_rank: None,
            lost_in_top: 1,
            extras_counted: false,
            rows: Vec::new(),
            online: vec![online(1, 1, 300.0), online(2, 2, 200.0)],
            extras: vec![
                extra(5, 400.0, Extra::Practice),
                extra(4, 280.0, Extra::Loved),
            ],
        };
        let lost = vec![
            lost(2, 250.0, MapStatus::Ranked),
            lost(3, 500.0, MapStatus::Loved),
        ];
        (potential, lost)
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn ranked_plays_alone_give_the_current_pp() {
        let (potential, lost) = scan();
        let top = combined(
            &potential,
            &lost,
            Sources {
                ..Sources::default()
            },
        );
        assert!(close(top.pp, 590.0), "{}", top.pp);
        assert_eq!(top.added, 0);
        assert_eq!(
            top.rows
                .iter()
                .map(|row| row.title.as_str())
                .collect::<Vec<_>>(),
            ["Ranked 1", "Ranked 2"]
        );
    }

    #[test]
    fn a_lost_play_takes_the_place_of_the_kept_one_on_its_map() {
        let (potential, lost) = scan();
        let top = combined(
            &potential,
            &lost,
            Sources {
                lost: true,
                ..Sources::default()
            },
        );
        assert!(
            close(
                top.pp,
                590.0 - (300.0 + 200.0 * 0.95) + (300.0 + 250.0 * 0.95)
            ),
            "{}",
            top.pp
        );
        assert_eq!(top.added, 1);
        let rows: Vec<_> = top
            .rows
            .iter()
            .map(|row| (row.place, row.title.as_str(), row.lost, row.kept_pp))
            .collect();
        assert_eq!(
            rows,
            [
                (1, "Ranked 1", false, None),
                (2, "Lost 2", true, Some(200.0))
            ]
        );
        assert!(close(top.rows[1].weighted, 250.0 * 0.95));
    }

    #[test]
    fn lost_decides_between_the_best_play_and_the_one_osu_kept() {
        let (mut potential, lost) = scan();
        let mut pink = extra(6, 450.0, Extra::Loved);
        pink.lost = true;
        pink.kept_pp = Some(260.0);
        pink.kept = Some(Box::new(PotentialRow {
            title: "Kept 6".into(),
            ..extra(6, 260.0, Extra::Loved)
        }));
        let mut bare = extra(7, 420.0, Extra::Loved);
        bare.lost = true;
        bare.kept_pp = Some(100.0);
        potential.extras.extend([pink, bare]);
        let titles = |sources: Sources| {
            let top = combined(&potential, &lost, sources);
            let rows = top
                .rows
                .iter()
                .map(|row| (row.title.clone(), row.lost))
                .collect::<Vec<_>>();
            (rows, top.added)
        };
        let named = |rows: &[(&str, bool)]| {
            rows.iter()
                .map(|(title, lost)| ((*title).to_owned(), *lost))
                .collect::<Vec<_>>()
        };
        let loved = Sources {
            loved: true,
            ..Sources::default()
        };
        assert_eq!(
            titles(loved),
            (
                named(&[
                    ("Ranked 1", false),
                    ("Extra 4", false),
                    ("Kept 6", false),
                    ("Ranked 2", false),
                ]),
                2
            )
        );
        assert_eq!(
            titles(Sources {
                lost: true,
                ..loved
            }),
            (
                named(&[
                    ("Extra 6", true),
                    ("Extra 7", true),
                    ("Ranked 1", false),
                    ("Extra 4", false),
                    ("Lost 2", true),
                ]),
                4
            )
        );
    }

    #[test]
    fn no_choice_of_kinds_takes_pp_away() {
        let (potential, lost) = scan();
        for mask in 0..16u32 {
            let sources = Sources {
                lost: mask & 1 > 0,
                loved: mask & 2 > 0,
                unranked: mask & 4 > 0,
                practice: mask & 8 > 0,
            };
            let top = combined(&potential, &lost, sources);
            assert!(top.pp >= 590.0 - 1e-9, "{sources:?}: {}", top.pp);
            assert!(top.rows.len() >= 2, "{sources:?}");
        }
        assert!(close(
            combined(&potential, &lost, Sources::default()).pp,
            590.0
        ));
    }

    #[test]
    fn uncounted_plays_join_the_ranked_top_by_their_pp() {
        let (potential, lost) = scan();
        let top = combined(
            &potential,
            &lost,
            Sources {
                practice: true,
                ..Sources::default()
            },
        );
        assert!(
            close(
                top.pp,
                590.0 - (300.0 + 200.0 * 0.95) + (400.0 + 300.0 * 0.95 + 200.0 * 0.9025)
            ),
            "{}",
            top.pp
        );
        assert_eq!(
            top.rows
                .iter()
                .map(|row| row.title.as_str())
                .collect::<Vec<_>>(),
            ["Extra 5", "Ranked 1", "Ranked 2"]
        );
        assert_eq!(top.added, 1);
    }

    #[test]
    fn lost_plays_on_maps_without_pp_stay_out_of_the_lost_source() {
        let (potential, lost) = scan();
        let top = combined(
            &potential,
            &lost,
            Sources {
                lost: true,
                ..Sources::default()
            },
        );
        assert_eq!(
            top.rows
                .iter()
                .map(|row| row.title.as_str())
                .collect::<Vec<_>>(),
            ["Ranked 1", "Lost 2"]
        );
    }
}
