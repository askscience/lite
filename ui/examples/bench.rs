//! Times the basic drawing operations on this machine:
//! `cargo run --release -p lite-ui --example bench`.

use std::time::Instant;

use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{icon, rgba, theme, widgets, Canvas, Text, Weight};

/// A typical toolbar: the glyphs of Notes' header and a toolbar.
const TOOLBAR: [&str; 10] = [
    "ui/search", "ui/plus", "ui/pin", "ui/archive", "ui/trash", "ui/download", "ui/undo", "ui/more", "ui/chevron-left", "ui/close",
];
/// The dock's and the launcher's app glyphs, coloured in FrostedGlass.
const APPS: [&str; 10] = [
    "apps/notes", "apps/calendar", "apps/clock", "apps/contacts", "apps/monitor", "apps/tasks", "apps/calculator", "ui/folder", "ui/doc", "ui/trash",
];

fn draw_row(cv: &mut Canvas, names: &[&str], size: f32) {
    let ink = theme::current().color("palette.text");
    for (i, name) in names.iter().enumerate() {
        icon::draw(cv, name, 20.0 + i as f32 * 40.0, 20.0, size, ink);
    }
}

/// What an app pays for its toolbar's icons at start: SVG parsing and rendering
/// with an empty disk cache, reading the PNGs the disk cache kept, and drawing
/// from memory.
fn toolbar_cold_start() {
    let dir = std::env::var_os("XDG_CACHE_HOME").map(std::path::PathBuf::from).unwrap().join("lite/icons");
    let mut pm = Pixmap::new(440, 40).unwrap();
    let mut run = |name: &str, n: u32, wipe_disk: bool, wipe_memory: bool, names: &[&str], size: f32| {
        let mut total = 0.0;
        for _ in 0..n {
            if wipe_disk {
                let _ = std::fs::remove_dir_all(&dir);
            }
            if wipe_memory {
                icon::clear();
            }
            let t = Instant::now();
            draw_row(&mut Canvas::new(pm.as_mut(), 0, 0, 440, 40), names, size);
            total += t.elapsed().as_secs_f64();
        }
        println!("{name:<34} {:>8.3} ms", total * 1e3 / n as f64);
    };
    run("toolbar 10 icons, SVG (cold)", 20, true, true, &TOOLBAR, 20.0);
    run("toolbar 10 icons, disk cache", 50, false, true, &TOOLBAR, 20.0);
    run("toolbar 10 icons, memory", 200, false, false, &TOOLBAR, 20.0);
    // The same with coloured artwork: FrostedGlass app tiles at dock size.
    let config = dir.parent().unwrap().parent().unwrap().join("config");
    let _ = std::fs::create_dir_all(config.join("lite"));
    let _ = std::fs::write(config.join("lite/theme.json"), r#"{"icons": {"set": "frostedglass"}}"#);
    std::env::set_var("XDG_CONFIG_HOME", &config);
    theme::reload();
    run("apps 10 glass 36px, SVG (cold)", 10, true, true, &APPS, 36.0);
    run("apps 10 glass 36px, disk cache", 30, false, true, &APPS, 36.0);
    run("apps 10 glass 36px, memory", 200, false, false, &APPS, 36.0);
    // lite-settings' set picker: four glyphs of each of the three sets.
    let ink = theme::current().color("palette.text");
    let previews = |wipe: bool, n: u32| {
        let mut total = 0.0;
        for _ in 0..n {
            if wipe {
                let _ = std::fs::remove_dir_all(&dir);
            }
            let t = Instant::now();
            for set in icon::SETS {
                for name in ["apps/notes", "ui/folder", "apps/calendar", "ui/settings"] {
                    std::hint::black_box(icon::preview(set, name, 22, ink));
                }
            }
            total += t.elapsed().as_secs_f64();
        }
        total * 1e3 / n as f64
    };
    println!("{:<34} {:>8.3} ms", "set previews 3x4, SVG (cold)", previews(true, 10));
    println!("{:<34} {:>8.3} ms", "set previews 3x4, disk cache", previews(false, 30));
}

fn time(name: &str, n: u32, mut f: impl FnMut(&mut Canvas)) {
    let (w, h) = (1024, 600);
    let mut pm = Pixmap::new(w, h).unwrap();
    // Warm up caches (glyphs) once.
    f(&mut Canvas::new(pm.as_mut(), 0, 0, w, h));
    let t = Instant::now();
    for _ in 0..n {
        f(&mut Canvas::new(pm.as_mut(), 0, 0, w, h));
    }
    println!("{name:<34} {:>8.3} ms", t.elapsed().as_secs_f64() * 1e3 / n as f64);
}

fn main() {
    // A disk cache of the bench's own.
    let tmp = std::env::temp_dir().join(format!("lite-bench-{}", std::process::id()));
    let cache = tmp.join("cache");
    std::env::set_var("XDG_CACHE_HOME", &cache);
    // The default theme, whatever the user's says.
    std::env::set_var("XDG_CONFIG_HOME", tmp.join("none"));
    let mut text = Text::new();
    time("clear 1024x600", 50, |cv| cv.fill(rgba(0, 0, 0, 0.0)));
    time("fill_rect full, translucent", 30, |cv| fill_rect(cv, 0.0, 0.0, 1024.0, 600.0, rgba(0, 0, 0, 0.18)));
    time("fill_rect full, opaque", 30, |cv| fill_rect(cv, 0.0, 0.0, 1024.0, 600.0, rgba(20, 23, 32, 1.0)));
    time("fill_rrect 320x330 opaque", 30, |cv| fill_rrect(cv, 100.0, 100.0, 320.0, 330.0, 16.0, theme::current().color("palette.panel")));
    time("fill_rrect 320x330 translucent", 30, |cv| fill_rrect(cv, 100.0, 100.0, 320.0, 330.0, 16.0, rgba(255, 255, 255, 0.1)));
    time("card 320x330", 30, |cv| widgets::card(cv, (100.0, 100.0, 320.0, 330.0), 16.0, theme::current().color("palette.panel")));
    time("card 600x520", 30, |cv| widgets::card(cv, (200.0, 46.0, 600.0, 520.0), 16.0, theme::current().color("palette.panel")));
    time("soft_shadow 600x70 (the dock)", 30, |cv| lite_ui::canvas::soft_shadow(cv, (200.0, 100.0, 600.0, 70.0, 20.0), 7.0, 3.0, rgba(0, 0, 0, 0.28)));
    time("4 rings 600x520 (the old shadow)", 30, |cv| {
        for i in 1..=4 {
            let d = i as f32 * 2.0;
            lite_ui::canvas::fill_ring(cv, (200.0 - d, 46.0 - d + 3.0, 600.0 + 2.0 * d, 520.0 + 2.0 * d, 16.0 + d), (200.0, 46.0, 600.0, 520.0, 16.0), rgba(0, 0, 0, 0.07));
        }
    });
    time("shadow 600x520 (stacked-ring size)", 30, |cv| lite_ui::canvas::shadow(cv, 200.0, 46.0, 600.0, 520.0, 16.0, 4, 0.07, 3.0));
    {
        // A fractional scale has no cached frame: the shadow is computed.
        let mut pm = Pixmap::new(1536, 900).unwrap();
        let panel = theme::current().color("palette.panel");
        let t = Instant::now();
        for _ in 0..20 {
            widgets::card(&mut Canvas::scaled(pm.as_mut(), 0, 0, 1024, 600, 1.5), (200.0, 46.0, 600.0, 520.0), 16.0, panel);
        }
        println!("{:<34} {:>8.3} ms", "card 600x520 at scale 1.5", t.elapsed().as_secs_f64() * 1e3 / 20.0);
    }
    time("highlight 300x40", 100, |cv| widgets::highlight(cv, (100.0, 100.0, 300.0, 40.0), 10.0, 0.08, 1.0));
    time("switch", 200, |cv| widgets::switch(cv, 100.0, 100.0, 1.0));
    time("slider", 200, |cv| widgets::slider(cv, 100.0, 380.0, 100.0, 0.6, true));
    time("text 30 chars 14px", 200, |cv| {
        text.draw(cv, "Hide when a window covers it", 100.0, 100.0, 14.0, Weight::Regular, theme::current().color("palette.text"));
    });
    time("text 30 chars with an ellipsis", 200, |cv| {
        text.draw(cv, "Hide when a window covers i…", 100.0, 100.0, 14.0, Weight::Regular, theme::current().color("palette.text"));
    });
    time("text 30 chars with 3 emoji", 200, |cv| {
        text.draw(cv, "Hide 😀 when a 👍🏽 window ❤️ it", 100.0, 100.0, 14.0, Weight::Regular, theme::current().color("palette.text"));
    });
    time("icons settings+wifi+volume", 200, |cv| {
        let ink = theme::current().color("palette.text");
        icon::draw(cv, "ui/settings", 100.0, 100.0, 20.0, ink);
        icon::draw(cv, "hud/wifi-3", 140.0, 100.0, 18.0, ink);
        icon::draw(cv, "hud/volume-2", 180.0, 100.0, 18.0, ink);
    });
    toolbar_cold_start();
    let icon = Pixmap::new(48, 48).map(|mut p| {
        p.fill(rgba(200, 100, 50, 1.0));
        p
    });
    time("icon tile 48 (same size)", 200, |cv| widgets::icon_tile(cv, &mut text, icon.as_ref(), "Foot", 100.0, 100.0, 48.0, 1.0));
    time("icon tile 48 -> 40 (scaled)", 200, |cv| widgets::icon_tile(cv, &mut text, icon.as_ref(), "Foot", 100.0, 100.0, 40.0, 1.0));
    time("icon tile fallback 48", 200, |cv| widgets::icon_tile(cv, &mut text, None, "Foot", 100.0, 100.0, 48.0, 1.0));
    let mut src = vec![7u8; 1024 * 600 * 4];
    let mut dst = vec![0u8; 1024 * 600 * 4];
    let t = Instant::now();
    for i in 0..20 {
        src[i] = i as u8;
        lite_ui::surface::swizzle(&src, &mut dst);
        std::hint::black_box(&dst);
    }
    println!("{:<34} {:>8.3} ms", "swizzle 1024x600", t.elapsed().as_secs_f64() * 1e3 / 20.0);
    let t = Instant::now();
    for _ in 0..20 {
        dst.copy_from_slice(&src);
        src[0] = src[0].wrapping_add(1);
        std::hint::black_box(&dst);
    }
    println!("{:<34} {:>8.3} ms", "memcpy 1024x600", t.elapsed().as_secs_f64() * 1e3 / 20.0);
    let _ = std::fs::remove_dir_all(&tmp);
}
