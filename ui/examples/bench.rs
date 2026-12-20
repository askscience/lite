//! Times the basic drawing operations on this machine:
//! `cargo run --release -p lite-ui --example bench`.

use std::time::Instant;

use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::tiny_skia::Pixmap;
use lite_ui::{rgba, theme, widgets, Canvas, Text, Weight};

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
    let mut text = Text::new();
    time("clear 1024x600", 50, |cv| cv.fill(rgba(0, 0, 0, 0.0)));
    time("fill_rect full, translucent", 30, |cv| fill_rect(cv, 0.0, 0.0, 1024.0, 600.0, rgba(0, 0, 0, 0.18)));
    time("fill_rect full, opaque", 30, |cv| fill_rect(cv, 0.0, 0.0, 1024.0, 600.0, rgba(20, 23, 32, 1.0)));
    time("fill_rrect 320x330 opaque", 30, |cv| fill_rrect(cv, 100.0, 100.0, 320.0, 330.0, 16.0, theme::current().color("palette.panel")));
    time("fill_rrect 320x330 translucent", 30, |cv| fill_rrect(cv, 100.0, 100.0, 320.0, 330.0, 16.0, rgba(255, 255, 255, 0.1)));
    time("card 320x330", 30, |cv| widgets::card(cv, (100.0, 100.0, 320.0, 330.0), 16.0, theme::current().color("palette.panel")));
    time("card 600x520", 30, |cv| widgets::card(cv, (200.0, 46.0, 600.0, 520.0), 16.0, theme::current().color("palette.panel")));
    time("highlight 300x40", 100, |cv| widgets::highlight(cv, (100.0, 100.0, 300.0, 40.0), 10.0, 0.08, 1.0));
    time("switch", 200, |cv| widgets::switch(cv, 100.0, 100.0, 1.0));
    time("slider", 200, |cv| widgets::slider(cv, 100.0, 380.0, 100.0, 0.6, true));
    time("text 30 chars 14px", 200, |cv| {
        text.draw(cv, "Hide when a window covers it", 100.0, 100.0, 14.0, Weight::Regular, theme::current().color("palette.text"));
    });
    time("icons gear+wifi+speaker", 200, |cv| {
        lite_ui::icons::gear(cv, 100.0, 100.0, 20.0, theme::current().color("palette.text"), theme::current().color("palette.panel"));
        lite_ui::icons::wifi(cv, 140.0, 100.0, 17.0, 2, theme::current().color("palette.text"), theme::current().color("palette.muted"));
        lite_ui::icons::speaker(cv, 180.0, 100.0, 17.0, false, 0.5, theme::current().color("palette.text"));
    });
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
}
