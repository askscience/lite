//! Every setting of Lite is on the list of what syncs or on the list of what stays: a new
//! one makes this fail until somebody has thought about it.

use lite_core::settings::Settings;
use lite_sync_core::items::{Key, LOCAL, SETTINGS};

#[test]
fn every_setting_syncs_or_stays_on_purpose() {
    let dir = tempfile::tempdir().unwrap();
    // The only test of this program that reads or changes the environment.
    std::env::set_var("XDG_CONFIG_HOME", dir.path());
    Settings { gap: Some(4), ..Settings::default() }.save();
    let conf = std::fs::read_to_string(dir.path().join("lite/settings.conf")).unwrap();
    let all = |t: &str| t.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>();
    let synced = |file: &str, key: &str| -> Option<&Key> { SETTINGS.iter().find(|k| (k.file, k.key) == (file, key)) };
    for (k, v) in all(&conf) {
        let s = synced("settings.conf", &k);
        assert!(s.is_some() != LOCAL.contains(&("settings.conf", &k)), "settings.conf {k}: in SETTINGS or in LOCAL (apps/sync/core/src/items.rs)");
        // A value as it comes is told from a chosen one by the same defaults.
        if let Some(d) = s.and_then(|s| s.default) {
            assert_eq!(d, v, "the default of {k}");
        }
    }
    let on = Some(true);
    let input = lite_core::input::Input { tap: on, touchpad_natural: on, typing: on, touchpad_speed: Some(0.5), mouse_speed: Some(0.5), mouse_natural: on, left_handed: on, layout: "it".into(), second: "us".into(), delay: Some(300), rate: Some(30) };
    for (k, _) in all(&input.text()) {
        assert!(synced("input.conf", &k).is_some() != LOCAL.contains(&("input.conf", &k)), "input.conf {k}: in SETTINGS or in LOCAL");
    }
}

/// The Sync page says which settings another computer replaced: by their names, not
/// their keys.
#[test]
fn every_setting_that_syncs_has_a_name_in_the_page() {
    let page = include_str!("../../settings/src/sync.rs");
    let names = &page[page.find("fn key_name").unwrap()..page.find("fn past_title").unwrap()];
    for k in SETTINGS {
        let name = match k.file {
            "settings.conf" => k.key.to_string(),
            "input.conf" => format!("input.{}", k.key),
            f => f.to_string(),
        };
        assert!(names.contains(&format!("\"{name}\"")), "{name}: in key_name of apps/settings/src/sync.rs");
    }
}
