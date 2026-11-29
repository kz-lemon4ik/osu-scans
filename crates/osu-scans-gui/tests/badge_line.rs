use osu_scans_gui::ShareBadge;
use osu_scans_gui::share::render::use_offscreen_platform;

#[test]
fn the_player_summary_fits_with_the_longest_values() {
    use_offscreen_platform().unwrap();
    let badge = ShareBadge::new().unwrap();
    badge.set_nick("Player".into());
    badge.set_date("17 Sep 2026".into());
    badge.set_lost("12,345.6".into());
    badge.set_reworks("\u{2248}\u{2212}1,234".into());
    badge.set_earned("\u{2248}12,345".into());
    badge.set_unranked("12,345".into());
    assert!(badge.get_summary_fits());
}
