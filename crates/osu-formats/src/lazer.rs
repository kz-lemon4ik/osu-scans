use serde_json::{Map, Value};

const ALWAYS_RANKED: [&str; 9] = ["MU", "AL", "AC", "PF", "NS", "SD", "BL", "TC", "SG"];
const RANKED_AS_DEFAULT: [&str; 9] = ["NC", "DC", "EZ", "NF", "FL", "HR", "SO", "HD", "TD"];
const RANKED_AT_DEFAULT_SPEED: [&str; 2] = ["DT", "HT"];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LazerScore {
    pub online_id: i64,
    pub user_id: Option<u32>,
    pub rank: String,
    pub mods: Vec<LazerMod>,
    pub slider_tail_hits: u32,
    pub large_tick_hits: u32,
    pub small_tick_hits: u32,
    pub most: Most,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Most {
    pub objects: u32,
    pub slider_tails: u32,
    pub large_ticks: u32,
    pub small_ticks: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LazerMod {
    pub acronym: String,
    pub settings: Vec<String>,
}

impl LazerScore {
    pub fn from_json(text: &[u8]) -> Option<Self> {
        let Value::Object(info) = serde_json::from_slice(text).ok()? else {
            return None;
        };
        let field = |group: &str, name: &str| {
            info.get(group)
                .and_then(Value::as_object)
                .and_then(|counts| counts.get(name))
                .and_then(Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .unwrap_or(0)
        };
        let count = |name| field("statistics", name);
        let most = |name| field("maximum_statistics", name);
        let mods = match info.get("mods") {
            None => Vec::new(),
            Some(Value::Array(mods)) => mods
                .iter()
                .map(LazerMod::from_json)
                .collect::<Option<_>>()?,
            Some(_) => return None,
        };
        Some(Self {
            online_id: info.get("online_id").and_then(Value::as_i64).unwrap_or(-1),
            user_id: info
                .get("user_id")
                .and_then(Value::as_u64)
                .and_then(|id| u32::try_from(id).ok()),
            rank: info
                .get("rank")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            mods,
            slider_tail_hits: count("slider_tail_hit"),
            large_tick_hits: count("large_tick_hit"),
            small_tick_hits: count("small_tick_hit"),
            most: Most {
                objects: most("great"),
                slider_tails: most("slider_tail_hit"),
                large_ticks: most("large_tick_hit"),
                small_ticks: most("small_tick_hit"),
            },
        })
    }

    pub fn accuracy(&self, n300: u32, n100: u32, n50: u32) -> Option<f64> {
        let most = self.most;
        let full = 300 * u64::from(most.objects)
            + 150 * u64::from(most.slider_tails)
            + 30 * u64::from(most.large_ticks)
            + 10 * u64::from(most.small_ticks);
        if most.objects == 0 || full == 0 {
            return None;
        }
        let got = 300 * u64::from(n300)
            + 100 * u64::from(n100)
            + 50 * u64::from(n50)
            + 150 * u64::from(self.slider_tail_hits.min(most.slider_tails))
            + 30 * u64::from(self.large_tick_hits.min(most.large_ticks))
            + 10 * u64::from(self.small_tick_hits.min(most.small_ticks));
        Some((got as f64 / full as f64 * 100.0).min(100.0))
    }

    pub fn is_ranked(&self) -> bool {
        self.mods.iter().all(LazerMod::is_ranked)
    }

    pub fn failed(&self) -> bool {
        self.rank == "F"
    }

    pub fn has(&self, acronym: &str) -> bool {
        self.mods.iter().any(|one| one.acronym == acronym)
    }

    pub fn acronyms(&self) -> String {
        self.mods.iter().map(|one| one.acronym.as_str()).collect()
    }
}

impl LazerMod {
    fn from_json(value: &Value) -> Option<Self> {
        let acronym = value.get("acronym")?.as_str()?;
        if acronym.is_empty()
            || acronym.len() > 4
            || !acronym.bytes().all(|byte| byte.is_ascii_alphanumeric())
        {
            return None;
        }
        let acronym = acronym.to_ascii_uppercase();
        let settings = match value.get("settings") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Object(settings)) => changed_settings(&acronym, settings),
            Some(_) => return None,
        };
        Some(Self { acronym, settings })
    }

    fn is_ranked(&self) -> bool {
        let acronym = self.acronym.as_str();
        ALWAYS_RANKED.contains(&acronym)
            || (RANKED_AS_DEFAULT.contains(&acronym) && self.settings.is_empty())
            || (RANKED_AT_DEFAULT_SPEED.contains(&acronym)
                && self.settings.iter().all(|name| name == "adjust_pitch"))
    }
}

fn default_setting(acronym: &str, key: &str, value: &Value) -> bool {
    match (acronym, key) {
        ("DT" | "NC", "speed_change") => value.as_f64() == Some(1.5),
        ("HT" | "DC", "speed_change") => value.as_f64() == Some(0.75),
        ("DT" | "HT", "adjust_pitch") | ("HD", "only_fade_approach_circles") => {
            value.as_bool() == Some(false)
        }
        ("EZ", "retries") => value.as_u64() == Some(2),
        ("FL", "follow_delay") => value.as_f64() == Some(120.0),
        ("FL", "size_multiplier") => value.as_f64() == Some(1.0),
        ("FL", "combo_based_size") => value.as_bool() == Some(true),
        _ => false,
    }
}

fn changed_settings(acronym: &str, settings: &Map<String, Value>) -> Vec<String> {
    let mut names: Vec<String> = settings
        .iter()
        .filter(|(name, value)| !default_setting(acronym, name, value))
        .map(|(name, _)| name.clone())
        .collect();
    names.sort();
    names
}

#[cfg(test)]
mod tests {
    use super::LazerScore;

    fn score(mods: &str) -> LazerScore {
        LazerScore::from_json(format!(r#"{{"mods":{mods}}}"#).as_bytes()).unwrap()
    }

    #[test]
    fn statistics_ids_and_rank_are_read() {
        let info = LazerScore::from_json(
            br#"{"online_id":4100000002,"user_id":1234568,"rank":"S","mods":[{"acronym":"HD"}],
                "statistics":{"great":10,"slider_tail_hit":7,"large_tick_hit":3,"small_tick_hit":2,"miss":1}}"#,
        )
        .unwrap();
        assert_eq!(info.online_id, 4_100_000_002);
        assert_eq!(info.user_id, Some(1_234_568));
        assert_eq!(info.rank, "S");
        assert_eq!(info.acronyms(), "HD");
        assert_eq!(
            (
                info.slider_tail_hits,
                info.large_tick_hits,
                info.small_tick_hits
            ),
            (7, 3, 2)
        );
    }

    #[test]
    fn missing_fields_take_their_empty_values() {
        let info = LazerScore::from_json(b"{}").unwrap();
        assert_eq!(info.online_id, -1);
        assert_eq!(info.user_id, None);
        assert!(info.mods.is_empty());
        assert!(info.is_ranked());
        assert!(!info.failed());
    }

    #[test]
    fn mods_at_their_default_settings_are_ranked() {
        for mods in [
            r#"[{"acronym":"HD"},{"acronym":"HR"},{"acronym":"NC"}]"#,
            r#"[{"acronym":"DT","settings":{"adjust_pitch":true}}]"#,
            r#"[{"acronym":"TC"},{"acronym":"AC","settings":{"minimum_accuracy":0.95}}]"#,
            r#"[{"acronym":"EZ"},{"acronym":"HT"},{"acronym":"NF"},{"acronym":"SO"},{"acronym":"TD"}]"#,
            r#"[{"acronym":"SD"},{"acronym":"PF"},{"acronym":"FL"},{"acronym":"MU"},{"acronym":"SG"}]"#,
        ] {
            assert!(score(mods).is_ranked(), "{mods}");
        }
    }

    #[test]
    fn explicit_standard_defaults_match_omitted_settings() {
        for mods in [
            r#"[{"acronym":"DT","settings":{"speed_change":1.5,"adjust_pitch":true}}]"#,
            r#"[{"acronym":"NC","settings":{"speed_change":1.5}}]"#,
            r#"[{"acronym":"HT","settings":{"speed_change":0.75,"adjust_pitch":false}}]"#,
            r#"[{"acronym":"DC","settings":{"speed_change":0.75}}]"#,
            r#"[{"acronym":"HD","settings":{"only_fade_approach_circles":false}}]"#,
            r#"[{"acronym":"EZ","settings":{"retries":2}}]"#,
            r#"[{"acronym":"FL","settings":{"follow_delay":120,"size_multiplier":1.0,"combo_based_size":true}}]"#,
        ] {
            assert!(score(mods).is_ranked(), "{mods}");
        }
    }

    #[test]
    fn changed_settings_and_lazer_only_mods_are_unranked() {
        for mods in [
            r#"[{"acronym":"DT","settings":{"speed_change":1.3}}]"#,
            r#"[{"acronym":"HT","settings":{"speed_change":0.6}}]"#,
            r#"[{"acronym":"HD","settings":{"only_fade_approach_circles":true}}]"#,
            r#"[{"acronym":"NC","settings":{"speed_change":1.2}}]"#,
            r#"[{"acronym":"DT","settings":{"speed_change":"1.5"}}]"#,
            r#"[{"acronym":"DC","settings":{"speed_change":0.95}}]"#,
            r#"[{"acronym":"EZ","settings":{"retries":1}}]"#,
            r#"[{"acronym":"FL","settings":{"combo_based_size":false}}]"#,
            r#"[{"acronym":"FL","settings":{"follow_delay":240}}]"#,
            r#"[{"acronym":"FL","settings":{"size_multiplier":0.8}}]"#,
            r#"[{"acronym":"HD","settings":{"unknown":false}}]"#,
            r#"[{"acronym":"XX"}]"#,
            r#"[{"acronym":"CL"}]"#,
            r#"[{"acronym":"RX"}]"#,
            r#"[{"acronym":"DA","settings":{"approach_rate":10}}]"#,
            r#"[{"acronym":"HD"},{"acronym":"WU"}]"#,
        ] {
            assert!(!score(mods).is_ranked(), "{mods}");
        }
    }

    #[test]
    fn a_failed_play_has_the_rank_f() {
        assert!(LazerScore::from_json(br#"{"rank":"F"}"#).unwrap().failed());
    }

    #[test]
    fn malformed_info_is_refused() {
        for text in [
            &b"[]"[..],
            b"not json",
            br#"{"mods":{"acronym":"HD"}}"#,
            br#"{"mods":[{"settings":{}}]}"#,
            br#"{"mods":[{"acronym":"HD","settings":[1]}]}"#,
            br#"{"mods":[{"acronym":"<script>"}]}"#,
        ] {
            assert_eq!(
                LazerScore::from_json(text),
                None,
                "{}",
                String::from_utf8_lossy(text)
            );
        }
    }

    #[test]
    fn lazer_accuracy_counts_slider_tails_and_ticks_against_the_maxima_of_the_map() {
        let info = LazerScore::from_json(
            br#"{"rank":"A","statistics":{"great":1618,"ok":198,"meh":3,"miss":5,"large_tick_hit":453,"slider_tail_hit":301},"maximum_statistics":{"great":1824,"large_tick_hit":453,"slider_tail_hit":315}}"#,
        )
        .unwrap();
        let accuracy = info.accuracy(1618, 198, 3).unwrap();
        assert!((accuracy - 92.772).abs() < 0.001, "{accuracy}");
        assert_eq!(info.rank, "A");
        let without = LazerScore::from_json(br#"{"rank":"A","statistics":{"great":10}}"#).unwrap();
        assert_eq!(without.accuracy(10, 0, 0), None);
    }
}
