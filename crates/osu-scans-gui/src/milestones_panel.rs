use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

use jiff::tz::TimeZone;
use osu_scans_app::timeline::{SavedFirst, SavedTimeline};

use slint::{Image, ModelRc, SharedString, VecModel};

use crate::profile_view::{Count, ProfileView};
use crate::share::account::{self, account_card};
use crate::share::art::{MODS, buffer};
use crate::share::milestones::{
    Chart, Lane, Mark, MilestonePlay, Scale, chart_in, lanes_of, moments, size_for,
};
use crate::share::rasters::{self, CoverKey};
use crate::share::render::{lane_items, share_marks};
use crate::share::stars::{StarChoice, has_loved, has_strict, has_unranked, stars_card};
use crate::timeline_view::{Bar, TimelineView};
use crate::{AccountItem, BarItem, BestItem, ChartMedal, ChartTick, CountItem, KpiItem, State};

const PLOT_RATIO: f64 = 160.0 / 888.0;

const KEPT_COVERS: usize = 600;

thread_local! {
    static ICONS: RefCell<Option<HashMap<&'static str, Image>>> = const { RefCell::new(None) };
    static SHOWN: RefCell<HashMap<(bool, u32), Image>> = RefCell::new(HashMap::new());
}

fn kept(tile: bool, set_id: u32, load: impl FnOnce() -> Option<Image>) -> Option<Image> {
    if let Some(image) = SHOWN.with(|shown| shown.borrow().get(&(tile, set_id)).cloned()) {
        return Some(image);
    }
    let image = load()?;
    SHOWN.with(|shown| {
        let mut shown = shown.borrow_mut();
        if shown.len() >= KEPT_COVERS {
            shown.clear();
        }
        shown.insert((tile, set_id), image.clone());
    });
    Some(image)
}

fn icon(acronym: &str) -> Option<Image> {
    ICONS.with(|slot| {
        slot.borrow_mut()
            .get_or_insert_with(|| {
                MODS.iter()
                    .map(|(name, png)| (*name, Image::from_rgba8(buffer(png))))
                    .collect()
            })
            .get(acronym)
            .cloned()
    })
}

fn tile(
    covers: Option<&Path>,
    key: &CoverKey,
    made: &RefCell<HashMap<CoverKey, Option<Image>>>,
) -> Option<Image> {
    made.borrow_mut()
        .entry(key.clone())
        .or_insert_with(|| {
            let CoverKey::Set(set_id) = key else {
                return None;
            };
            kept(true, *set_id, || {
                crate::map_cards::read(covers?, *set_id, |path| {
                    rasters::cover_tile(&std::fs::read(path).ok()?)
                        .ok()
                        .map(Image::from_rgba8)
                })
            })
        })
        .clone()
}

pub fn profile(state: &State, view: Option<&ProfileView>) {
    let empty = ProfileView::default();
    let shown = view.unwrap_or(&empty);
    let counts = |items: &[Count]| {
        ModelRc::new(VecModel::from(
            items
                .iter()
                .map(|item| CountItem {
                    label: item.label.as_str().into(),
                    count: item.count.to_string().into(),
                    share: item.share,
                })
                .collect::<Vec<_>>(),
        ))
    };
    state.set_profile_ready(view.is_some());
    state.set_profile_stats(ModelRc::new(VecModel::from(
        shown
            .stats
            .iter()
            .map(|(value, label)| KpiItem {
                value: value.as_str().into(),
                label: label.as_str().into(),
                note: SharedString::new(),
                tone: 0,
            })
            .collect::<Vec<_>>(),
    )));
    state.set_profile_plays(ModelRc::new(VecModel::from(shown.plays.clone())));
    state.set_profile_plays_note(shown.plays_note.as_str().into());
    state.set_profile_years(ModelRc::new(VecModel::from(
        shown
            .years
            .iter()
            .map(|(at, text)| ChartTick {
                at: *at,
                text: text.as_str().into(),
            })
            .collect::<Vec<_>>(),
    )));
    state.set_profile_by_pp(counts(&shown.by_pp));
    state.set_profile_by_year(counts(&shown.by_year));
    state.set_profile_top_note(shown.top_note.as_str().into());
}

pub fn year_plays(state: &State, lane: Option<&Lane>, covers: Option<&Path>) {
    let Some(lane) = lane else {
        state.set_profile_year(SharedString::new());
        state.set_profile_year_lanes(ModelRc::default());
        return;
    };
    let made = RefCell::new(HashMap::new());
    let cover = |key: &CoverKey| tile(covers, key, &made);
    state.set_profile_year(lane.milestone.to_string().into());
    state.set_profile_year_lanes(lane_items(
        std::slice::from_ref(lane),
        &cover,
        &icon,
        &|year| year.to_string(),
        &|_| 0,
    ));
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub first: SavedFirst,
    pub scale: Scale,
    pub note: String,
    pub fair: bool,
    pub mark: i32,
}

pub fn milestones(
    state: &State,
    timeline: Option<&SavedTimeline>,
    covers: Option<&Path>,
    zone: &TimeZone,
) -> Vec<Sheet> {
    let made = RefCell::new(HashMap::new());
    let sheets = RefCell::new(Vec::new());
    let sheet = |play: &MilestonePlay, scale: Scale| sheet_of(&sheets, play, scale);
    let cover = |key: &CoverKey| tile(covers, key, &made);
    let Some(timeline) = timeline else {
        state.set_history_lanes(ModelRc::default());
        state.set_history_account(ModelRc::default());
        state.set_history_account_years(ModelRc::default());
        state.set_history_star_kinds(ModelRc::default());
        state.set_history_star_lanes(ModelRc::default());
        state.set_history_star_best(ModelRc::default());
        state.set_has_strict_stars(false);
        state.set_has_loved_stars(false);
        state.set_has_unranked_stars(false);
        return Vec::new();
    };
    let lanes = lanes_of(
        &timeline.firsts_then,
        &timeline.regains,
        &timeline.firsts_now,
        (Scale::Pp, &timeline.systems, timeline.first_lazer.is_some()),
        zone,
    );
    state.set_history_lanes(lane_items(
        &lanes,
        &cover,
        &icon,
        &|milestone| milestone.to_string(),
        &|play| sheet(play, Scale::Pp),
    ));
    let track = account::TRACK as f32;
    let card = account_card(timeline, zone);
    state.set_history_account(ModelRc::new(VecModel::from(
        card.iter()
            .flat_map(|card| &card.rows)
            .map(|row| AccountItem {
                label: row.label.as_str().into(),
                then_at: row.then_x / track,
                now_at: row.now_x.unwrap_or(row.then_x) / track,
                has_now: row.now_x.is_some(),
                then_text: row.then_text.as_str().into(),
                now_text: row.now_text.as_str().into(),
                gap: row.gap.as_str().into(),
            })
            .collect::<Vec<_>>(),
    )));
    state.set_history_account_years(ModelRc::new(VecModel::from(
        card.iter()
            .flat_map(|card| &card.years)
            .map(|year| ChartTick {
                at: year.x / track,
                text: year.label.as_str().into(),
            })
            .collect::<Vec<_>>(),
    )));
    state.set_has_strict_stars(has_strict(timeline));
    state.set_has_loved_stars(has_loved(timeline));
    state.set_has_unranked_stars(has_unranked(timeline));
    let stars = stars_card(
        timeline,
        zone,
        StarChoice {
            strict: state.get_stars_strict(),
            loved: state.get_stars_loved(),
            unranked: state.get_stars_unranked(),
        },
    );
    let sections = stars
        .as_ref()
        .map(|card| card.sections.as_slice())
        .unwrap_or_default();
    let kind = usize::try_from(state.get_history_star_kind())
        .unwrap_or_default()
        .min(sections.len().saturating_sub(1));
    state.set_history_star_kind(i32::try_from(kind).unwrap_or_default());
    state.set_history_star_kinds(ModelRc::new(VecModel::from(
        sections
            .iter()
            .map(|section| SharedString::from(section.title))
            .collect::<Vec<_>>(),
    )));
    state.set_history_star_lanes(sections.get(kind).map_or_else(ModelRc::default, |section| {
        lane_items(
            &section.lanes,
            &cover,
            &icon,
            &|level| format!("{level}\u{2605}"),
            &|play| sheet(play, Scale::Stars),
        )
    }));
    let best_sheet = |title: &str| {
        sections
            .iter()
            .filter(|section| section.title == title)
            .flat_map(|section| &section.lanes)
            .flat_map(|lane| &lane.plays)
            .filter_map(|play| play.first.as_deref().map(|first| (play, first.then)))
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(0, |(play, _)| sheet(play, Scale::Stars))
    };
    state.set_history_star_best(ModelRc::new(VecModel::from(
        stars
            .iter()
            .flat_map(|card| {
                [
                    ("best pass", "Pass", card.best_pass.clone()),
                    (
                        "best full combo",
                        "Full combo",
                        card.best_full_combo.clone(),
                    ),
                    ("best perfect", "Perfect", card.best_perfect.clone()),
                ]
            })
            .filter(|(_, _, value)| !value.is_empty())
            .map(|(label, kind, value)| BestItem {
                label: label.into(),
                value: value.into(),
                sheet: best_sheet(kind),
            })
            .collect::<Vec<_>>(),
    )));
    sheets.into_inner()
}

fn sheet_of(sheets: &RefCell<Vec<Sheet>>, play: &MilestonePlay, scale: Scale) -> i32 {
    let Some(first) = play
        .first
        .as_deref()
        .filter(|first| first.details.is_some())
    else {
        return 0;
    };
    let mut sheets = sheets.borrow_mut();
    sheets.push(Sheet {
        first: first.clone(),
        scale,
        note: play.note.clone(),
        fair: play.fair,
        mark: play.lazer,
    });
    i32::try_from(sheets.len()).unwrap_or_default()
}

pub(crate) fn cover(covers: Option<&Path>, set_id: u32) -> (Image, bool) {
    kept(false, set_id, || {
        crate::map_cards::read(covers?, set_id, |path| {
            if !path.is_file() {
                return None;
            }
            Image::load_from_path(path).ok()
        })
    })
    .map_or_else(|| (Image::default(), false), |image| (image, true))
}

fn bars(items: &[Bar]) -> ModelRc<BarItem> {
    ModelRc::new(VecModel::from(
        items
            .iter()
            .map(|bar| BarItem {
                label: bar.label.as_str().into(),
                value: bar.value,
                up: bar.up,
                text: bar.text.as_str().into(),
                tone: bar.tone,
                tip: bar.tip.as_str().into(),
                pp: bar.pp.as_str().into(),
                best: bar.best,
                divider: bar.divider.into(),
            })
            .collect::<Vec<_>>(),
    ))
}

pub fn show(state: &State, view: Option<&TimelineView>) {
    let Some(view) = view else {
        state.set_history_ready(false);
        state.set_tile_spark("".into());
        state.set_tile_spark_caption("".into());
        return;
    };
    state.set_history_ready(true);
    state.set_tile_spark(view.spark.as_str().into());
    state.set_tile_spark_caption(view.since.as_str().into());
    state.set_history_kpis(ModelRc::new(VecModel::from(
        view.kpis
            .iter()
            .map(|kpi| KpiItem {
                label: kpi.label.as_str().into(),
                value: kpi.value.as_str().into(),
                note: kpi.note.as_str().into(),
                tone: kpi.tone,
            })
            .collect::<Vec<_>>(),
    )));
    state.set_rework_title(view.rework_title.as_str().into());
    state.set_rework_note(view.rework_note.as_str().into());
    state.set_rework_bars(bars(&view.rework_bars));
}

pub fn chart_size(width: f32) -> (f64, f64) {
    let (width, height) = size_for(f64::from(width).max(360.0), PLOT_RATIO);
    (width, height.clamp(150.0, 300.0))
}

pub fn chart(
    state: &State,
    timeline: Option<&SavedTimeline>,
    view: Option<&TimelineView>,
    covers: Option<&Path>,
    sheets: &[Sheet],
    width: f32,
) -> Option<Chart> {
    let size = chart_size(width);
    let shown = timeline
        .filter(|_| state.get_history_view() == 0)
        .and_then(|timeline| {
            chart_in(
                timeline,
                &moments(&timeline.firsts_then),
                &|milestone| milestone.to_string(),
                &moments(&timeline.regains),
                size,
            )
        });
    state.set_chart_hover_x(-1.0);
    state.set_medal_card_show(false);
    let empty = || share_marks(&[]);
    let Some(shown) = shown else {
        state.set_chart_path("".into());
        state.set_chart_plays("".into());
        state.set_chart_ticks(empty());
        state.set_chart_firsts(empty());
        state.set_chart_again(empty());
        state.set_chart_years(empty());
        state.set_chart_lazer(empty());
        state.set_chart_medals(ModelRc::new(VecModel::from(Vec::<ChartMedal>::new())));
        return None;
    };
    state.set_chart_path(shown.path.as_str().into());
    state.set_chart_plays(shown.plays_path.as_str().into());
    state.set_chart_ticks(share_marks(&shown.ticks));
    state.set_chart_firsts(share_marks(&shown.firsts));
    state.set_chart_again(share_marks(&shown.again));
    state.set_chart_years(share_marks(&shown.years));
    state.set_chart_lazer(share_marks(&shown.lazer));
    state.set_chart_lazer_early(shown.lazer_early);
    state.set_chart_plot_height(shown.height as f32);
    let medals: Vec<ChartMedal> = match (timeline, view) {
        (Some(timeline), Some(view)) => shown
            .firsts
            .iter()
            .filter_map(|mark| medal(mark, timeline, view, covers, sheets))
            .collect(),
        _ => Vec::new(),
    };
    state.set_chart_medals(ModelRc::new(VecModel::from(medals)));
    Some(shown)
}

fn medal(
    mark: &Mark,
    timeline: &SavedTimeline,
    view: &TimelineView,
    covers: Option<&Path>,
    sheets: &[Sheet],
) -> Option<ChartMedal> {
    let firsts = &timeline.firsts_then;
    let index = (0..firsts.len())
        .filter(|index| firsts[*index].time == mark.at)
        .max_by_key(|index| firsts[*index].milestone)?;
    let row = view.firsts_then.get(index)?;
    let (image, has_cover) = cover(covers, row.beatmapset_id);
    Some(ChartMedal {
        x: mark.x,
        y: mark.y,
        text: firsts[index].milestone.to_string().into(),
        map: row.map.as_str().into(),
        when: row.date.as_str().into(),
        values: row.values.as_str().into(),
        cover: image,
        has_cover,
        beatmap_id: row.beatmap_id as i32,
        sheet: sheets
            .iter()
            .position(|sheet| sheet.scale == Scale::Pp && sheet.first == firsts[index])
            .and_then(|position| i32::try_from(position + 1).ok())
            .unwrap_or_default(),
    })
}

pub fn hover(state: &State, view: &TimelineView, chart: &Chart, x: f32) {
    let time = chart.time_at(f64::from(x));
    let Some(point) = view
        .hover
        .iter()
        .min_by_key(|point| (point.time - time).abs())
    else {
        return;
    };
    let (at, on) = chart.on_line(point.time);
    state.set_chart_hover_x(at as f32);
    state.set_chart_hover_y(on as f32);
    state.set_chart_hover_when(point.when.as_str().into());
    state.set_chart_hover_pp(point.pp.as_str().into());
}

#[cfg(test)]
pub(crate) mod tests {
    #[test]
    fn a_cover_once_shown_stays_after_its_file_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let mut jpeg = Vec::new();
        image::RgbImage::from_pixel(64, 32, image::Rgb([200, 120, 40]))
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let file = dir.path().join("770001.jpg");
        std::fs::write(&file, &jpeg).unwrap();
        let made = std::cell::RefCell::new(std::collections::HashMap::new());
        assert!(super::cover(Some(dir.path()), 770_001).1);
        assert!(super::tile(Some(dir.path()), &CoverKey::Set(770_001), &made).is_some());
        std::fs::remove_file(&file).unwrap();
        let made = std::cell::RefCell::new(std::collections::HashMap::new());
        assert!(super::cover(Some(dir.path()), 770_001).1);
        assert!(super::tile(Some(dir.path()), &CoverKey::Set(770_001), &made).is_some());
        assert!(!super::cover(Some(dir.path()), 770_002).1);
    }

    use osu_scans_app::rows::Hits;
    use osu_scans_app::timeline::{FirstDetails, SavedFirst, SavedTimeline};
    use osu_scans_core::grade::Grade;

    use crate::share::milestones::cover_keys;
    use crate::share::rasters::CoverKey;

    pub(crate) fn detailed(first: &SavedFirst) -> SavedFirst {
        SavedFirst {
            details: Some(Box::new(FirstDetails {
                artist: "Artist".to_owned(),
                creator: "Mapper".to_owned(),
                accuracy: 98.65,
                hits: Hits {
                    n300: 500,
                    n100: 5,
                    n50: 2,
                    misses: 1,
                },
                max_combo: 1700,
                score: 4_100_000,
                grade: Grade::S,
                score_page: Some("osu/77".to_owned()),
                loved: false,
                unranked: false,
                without: None,
            })),
            ..first.clone()
        }
    }

    pub(crate) fn first(beatmapset_id: u32) -> SavedFirst {
        SavedFirst {
            milestone: 100,
            time: 1_500_000_000,
            then: 110.0,
            now: 90.0,
            deleted: false,
            overweighted: false,
            title: "Song".to_owned(),
            version: "Insane".to_owned(),
            beatmap_id: beatmapset_id * 10,
            beatmapset_id,
            earlier: None,
            from_profile: false,
            mods: String::new(),
            details: None,
            lazer: false,
        }
    }

    #[test]
    fn covers_are_fetched_for_the_firsts_returns_and_star_milestones() {
        let timeline = SavedTimeline {
            made_at: 1_600_000_000,
            first_play: Some(1_500_000_000),
            systems: Vec::new(),
            points: Vec::new(),
            reworks: Vec::new(),
            firsts_then: vec![first(1), first(3)],
            firsts_now: vec![first(2), first(4), first(1)],
            regains: vec![first(5), first(6), first(5)],
            totals_then: Vec::new(),
            totals_now: Vec::new(),
            stars: osu_scans_app::timeline::StarMilestones {
                then: osu_scans_app::timeline::SavedStars {
                    pass: vec![first(7)],
                    full_combo: vec![first(8)],
                    perfect: Vec::new(),
                },
                now: osu_scans_app::timeline::SavedStars {
                    pass: vec![first(7)],
                    full_combo: Vec::new(),
                    perfect: vec![first(9)],
                },
                then_loved: osu_scans_app::timeline::SavedStars {
                    pass: vec![first(10)],
                    ..Default::default()
                },
                now_loved_strict: osu_scans_app::timeline::SavedStars {
                    perfect: vec![first(11)],
                    ..Default::default()
                },
                ..Default::default()
            },
            formulas: Vec::new(),
            playcounts: Vec::new(),
            partial: false,
            first_lazer: None,
            lazer_since: None,
        };
        assert_eq!(
            cover_keys(&timeline),
            [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]
                .map(CoverKey::Set)
                .to_vec()
        );
    }
}
