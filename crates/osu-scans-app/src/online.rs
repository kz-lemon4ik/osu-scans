use std::collections::HashMap;

use crate::pipeline::Api;
use osu_api::{
    ApiError, Beatmap, Client, Credentials, Http, MonthlyPlaycount, Score, User, UserKey,
};
use osu_scans_core::maps::{FetchedMap, MapInfo, MapSource, MapStatus};
use osu_scans_core::missing::OsuFiles;

use crate::history::RankAt;
use crate::timeline::MonthPlays;

pub const USER_AGENT: &str = concat!("osu-scans/", env!("CARGO_PKG_VERSION"));

pub struct Online {
    client: Client<Http>,
    names: SetNames,
}

#[derive(Debug)]
pub struct Player {
    pub id: u32,
    pub names: Vec<String>,
    pub pp: Option<f64>,
    pub accuracy: Option<f64>,
    pub global_rank: Option<u32>,
    pub playcounts: Vec<MonthPlays>,
    pub played_maps: Option<u32>,
    pub rank_highest: Option<RankAt>,
    pub rank_before: Option<u32>,
}

impl Online {
    pub fn new(credentials: Credentials) -> Self {
        Self {
            client: Client::new(Http::new(USER_AGENT), credentials),
            names: SetNames::default(),
        }
    }

    pub fn account(&mut self, key: UserKey, value: &str) -> Result<Player, ApiError> {
        let user = self.client.user_by(key, value)?;
        let name = user.username.clone();
        Ok(player_from(&name, user))
    }

    pub fn check(&mut self) -> Result<(), ApiError> {
        self.client.check()
    }
}

impl Api for Online {
    fn player(&mut self, name: &str) -> Result<Player, ApiError> {
        let user = self.client.user(name)?;
        Ok(player_from(name, user))
    }

    fn top(&mut self, user_id: u32) -> Result<Vec<Score>, ApiError> {
        self.client.top_plays(user_id)
    }
}

impl MapSource for Online {
    type Error = ApiError;

    fn batch(&mut self, ids: &[u32]) -> Result<Vec<FetchedMap>, ApiError> {
        let found = self.client.beatmaps(ids)?;
        self.names.learn(&found);
        Ok(found.into_iter().map(fetched).collect())
    }

    fn lookup(&mut self, md5: &str) -> Result<Option<FetchedMap>, ApiError> {
        let found = self.client.lookup(md5)?;
        self.names.learn(found.as_slice());
        Ok(found.map(fetched))
    }

    fn set_name(&self, set_id: u32) -> Option<String> {
        self.names.of(set_id)
    }
}

impl OsuFiles for Online {
    type Error = ApiError;

    fn download(&mut self, beatmap_id: u32) -> Result<Vec<u8>, ApiError> {
        self.client.osu_file(beatmap_id)
    }
}

pub(crate) fn player_from(name: &str, user: User) -> Player {
    let statistics = user.statistics;
    Player {
        id: user.id,
        names: all_names(name, user.username, user.previous_usernames),
        pp: statistics.as_ref().map(|s| s.pp),
        accuracy: statistics.as_ref().map(|s| s.hit_accuracy),
        global_rank: statistics.and_then(|s| s.global_rank),
        playcounts: months(&user.monthly_playcounts),
        played_maps: user.beatmap_playcounts_count,
        rank_highest: user.rank_highest.as_ref().and_then(|best| {
            let at: jiff::Timestamp = best.updated_at.parse().ok()?;
            Some(RankAt {
                rank: best.rank,
                time: at.as_second(),
            })
        }),
        rank_before: user
            .rank_history
            .and_then(|history| history.data.into_iter().find(|rank| *rank > 0)),
    }
}

fn months(counts: &[MonthlyPlaycount]) -> Vec<MonthPlays> {
    let mut months: Vec<MonthPlays> = counts
        .iter()
        .filter_map(|month| {
            let date: jiff::civil::Date = month.start_date.parse().ok()?;
            let time = date.to_zoned(jiff::tz::TimeZone::UTC).ok()?.timestamp();
            Some(MonthPlays {
                time: time.as_second(),
                count: month.count,
            })
        })
        .collect();
    months.sort_by_key(|month| month.time);
    months
}

fn all_names(player: &str, current: String, previous: Vec<String>) -> Vec<String> {
    let mut names = vec![player.to_owned()];
    for name in std::iter::once(current).chain(previous) {
        if !names
            .iter()
            .any(|known| known.to_lowercase() == name.to_lowercase())
        {
            names.push(name);
        }
    }
    names
}

#[derive(Default)]
pub(crate) struct SetNames(HashMap<u32, String>);

impl SetNames {
    pub(crate) fn learn(&mut self, maps: &[Beatmap]) {
        for map in maps {
            if let (Some(set_id), Some(name)) = (
                map.beatmapset_id,
                map.beatmapset.as_ref().and_then(|set| set.name()),
            ) {
                self.0.insert(set_id, name);
            }
        }
    }

    pub(crate) fn of(&self, set_id: u32) -> Option<String> {
        self.0.get(&set_id).cloned()
    }
}

pub(crate) fn fetched(beatmap: Beatmap) -> FetchedMap {
    let ranked_at = beatmap
        .beatmapset
        .as_ref()
        .and_then(|set| set.ranked_date.as_deref())
        .and_then(osu_api::unix_time);
    FetchedMap {
        checksum: beatmap.checksum,
        info: MapInfo {
            beatmap_id: Some(beatmap.id),
            beatmapset_id: beatmap.beatmapset_id,
            status: MapStatus::from_name(&beatmap.status),
            ranked_at,
            outdated: false,
            checked_at: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use osu_api::{Beatmap, Beatmapset};
    use osu_scans_core::maps::{FetchedMap, MapInfo, MapStatus};

    use osu_api::{MonthlyPlaycount, User, UserStatistics};

    use crate::timeline::MonthPlays;

    use super::{all_names, fetched, player_from};
    use crate::history::{RankAt, SavedProfile};

    #[test]
    fn a_player_without_statistics_has_no_pp_or_accuracy() {
        let user = |statistics| User {
            id: 1,
            username: "Name".into(),
            previous_usernames: Vec::new(),
            statistics,
            beatmap_playcounts_count: None,
            monthly_playcounts: Vec::new(),
            rank_highest: None,
            rank_history: None,
        };
        let bare = player_from("Name", user(None));
        assert_eq!(
            (bare.pp, bare.accuracy, bare.global_rank),
            (None, None, None)
        );
        let ranked = player_from(
            "Name",
            user(Some(UserStatistics {
                pp: 0.0,
                hit_accuracy: 0.0,
                global_rank: Some(3),
            })),
        );
        assert_eq!((ranked.pp, ranked.accuracy), (Some(0.0), Some(0.0)));
    }

    #[test]
    fn a_player_keeps_the_best_rank_and_the_rank_of_90_days_ago() {
        let user = |highest: Option<(u32, &str)>, data: Option<Vec<u32>>| User {
            id: 1,
            username: "Name".into(),
            previous_usernames: Vec::new(),
            statistics: None,
            beatmap_playcounts_count: None,
            monthly_playcounts: Vec::new(),
            rank_highest: highest.map(|(rank, at)| osu_api::RankHighest {
                rank,
                updated_at: at.into(),
            }),
            rank_history: data.map(|data| osu_api::RankHistory { data }),
        };
        let player = player_from(
            "Name",
            user(Some((1, "2022-03-03T10:00:00Z")), Some(vec![0, 7, 5, 4])),
        );
        assert_eq!(
            player.rank_highest,
            Some(RankAt {
                rank: 1,
                time: 1_646_301_600,
            })
        );
        assert_eq!(player.rank_before, Some(7));
        let broken = player_from("Name", user(Some((1, "soon")), Some(vec![0, 0])));
        assert_eq!((broken.rank_highest, broken.rank_before), (None, None));
        let bare = player_from("Name", user(None, None));
        assert_eq!((bare.rank_highest, bare.rank_before), (None, None));
    }

    #[test]
    fn a_scan_keeps_what_the_profile_tells() {
        let mut player = player_from(
            "Name",
            User {
                id: 1,
                username: "Name".into(),
                previous_usernames: Vec::new(),
                statistics: None,
                beatmap_playcounts_count: None,
                monthly_playcounts: Vec::new(),
                rank_highest: None,
                rank_history: None,
            },
        );
        assert_eq!(SavedProfile::of(&player), None);
        player.playcounts = vec![MonthPlays {
            time: 1_467_331_200,
            count: 12,
        }];
        player.rank_before = Some(9);
        assert_eq!(
            SavedProfile::of(&player),
            Some(SavedProfile {
                playcounts: player.playcounts.clone(),
                rank_highest: None,
                rank_before: Some(9),
            })
        );
    }

    #[test]
    fn a_players_plays_a_month_start_at_the_month_in_utc_and_unreadable_months_stay_out() {
        let month = |start_date: &str, count| MonthlyPlaycount {
            start_date: start_date.into(),
            count,
        };
        let player = player_from(
            "Name",
            User {
                id: 1,
                username: "Name".into(),
                previous_usernames: Vec::new(),
                statistics: None,
                beatmap_playcounts_count: None,
                monthly_playcounts: vec![
                    month("2016-08-01", 340),
                    month("not a date", 5),
                    month("2016-07-01", 12),
                ],
                rank_highest: None,
                rank_history: None,
            },
        );
        assert_eq!(
            player.playcounts,
            [
                MonthPlays {
                    time: 1_467_331_200,
                    count: 12,
                },
                MonthPlays {
                    time: 1_470_009_600,
                    count: 340,
                },
            ]
        );
    }

    #[test]
    fn api_beatmap_becomes_a_catalog_entry() {
        let beatmap = Beatmap {
            id: 402752,
            beatmapset_id: Some(158023),
            checksum: Some("dd00049a".into()),
            status: "loved".into(),
            beatmapset: Some(Beatmapset {
                artist: None,
                title: None,
                status: "loved".into(),
                ranked_date: Some("2014-08-05T13:02:24Z".into()),
            }),
        };
        assert_eq!(
            fetched(beatmap),
            FetchedMap {
                checksum: Some("dd00049a".into()),
                info: MapInfo {
                    beatmap_id: Some(402752),
                    beatmapset_id: Some(158023),
                    status: MapStatus::Loved,
                    ranked_at: Some(1_407_243_744),
                    outdated: false,
                    checked_at: None,
                },
            }
        );
    }

    #[test]
    fn player_names_include_the_current_and_previous_ones_once() {
        assert_eq!(
            all_names("lemon", "Lemon".into(), vec!["Old".into(), "old".into()]),
            ["lemon", "Old"]
        );
    }
}
