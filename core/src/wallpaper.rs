//! Background presets: three gradient stops and two soft lights each. Or a picture of
//! the user's: `lite-background picture FILE` keeps a copy no larger than the screens
//! ([`picture_file`]), and the setting holds its number, which is no preset's.
//!
//! lite-background paints them full screen, lite-settings as thumbnails, and the
//! login screen uses a PNG export (`lite-background png`).

use lite_ui::canvas::paint as solid;
use lite_ui::rgba;
use lite_ui::tiny_skia::{Color, FilterQuality, GradientStop, LinearGradient, Pixmap, PixmapPaint, Point, RadialGradient, Rect, SpreadMode, Transform};

type Rgb = (u8, u8, u8);

/// Gradient stops, then two lights (color, alpha).
pub const PRESETS: [([Rgb; 3], (Rgb, f32), (Rgb, f32)); 3] = [
    ([(15, 26, 42), (24, 33, 62), (44, 28, 64)], ((56, 170, 190), 0.22), ((150, 90, 220), 0.18)),
    ([(40, 22, 46), (110, 48, 70), (206, 112, 84)], ((255, 190, 120), 0.22), ((110, 60, 160), 0.20)),
    ([(10, 30, 28), (18, 50, 46), (38, 70, 56)], ((120, 200, 150), 0.20), ((30, 120, 140), 0.18)),
];

/// The translation keys of the preset names, in [`PRESETS`] order.
pub const NAMES: [&str; 3] = ["wp0", "wp1", "wp2"];

/// The first number that is a picture's (they are times, in seconds).
const PICTURE: usize = 1000;

/// Whether wallpaper `which` is a picture of the user's.
pub fn is_picture(which: usize) -> bool {
    which >= PICTURE
}

/// Where picture `which` is kept.
pub fn picture_file(which: usize) -> std::path::PathBuf {
    lite_ui::theme::config_dir().join(format!("wallpaper-{which}.png"))
}

/// Where its film is, when it moves (a GIF): `lite-background` plays it over the still.
pub fn film_file(which: usize) -> std::path::PathBuf {
    picture_file(which).with_extension("film")
}

/// The picture kept last, to choose it again after a preset.
pub fn kept() -> Option<usize> {
    let list = std::fs::read_dir(lite_ui::theme::config_dir()).ok()?;
    list.flatten().filter_map(|e| e.file_name().to_str()?.strip_prefix("wallpaper-")?.strip_suffix(".png")?.parse().ok()).filter(|w| is_picture(*w)).max()
}

/// Whether `file` can be the wallpaper, by its name: the kinds `lite-background` reads.
pub fn can_be(file: &std::path::Path) -> bool {
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    ["jpg", "jpeg", "png", "gif", "webp", "bmp"].contains(&ext.as_str())
}

/// Makes the picture `file` the wallpaper: `lite-background` reads it, then tells
/// everybody to look at the settings again. It goes on in the background, giving way to
/// everything else (a long GIF takes a while).
pub fn choose(file: &std::path::Path) {
    let cmd = r#"nice -n 10 lite-background picture "$0" >/dev/null 2>&1 &"#;
    let _ = std::process::Command::new("sh").arg("-c").arg(cmd).arg(file).status();
}

/// The part of a `pic`-sized picture that covers a `w` x `h` screen, as the scale and
/// the place of its corner.
fn cover(pic: (f32, f32), (w, h): (f32, f32)) -> (f32, f32, f32) {
    let k = (w / pic.0).max(h / pic.1);
    (k, (w - pic.0 * k) / 2.0, (h - pic.1 * k) / 2.0)
}

fn paint_picture(pm: &mut Pixmap, which: usize) -> bool {
    let Ok(pic) = Pixmap::load_png(picture_file(which)) else { return false };
    let (k, x, y) = cover((pic.width() as f32, pic.height() as f32), (pm.width() as f32, pm.height() as f32));
    let how = PixmapPaint { quality: if k == 1.0 { FilterQuality::Nearest } else { FilterQuality::Bilinear }, ..Default::default() };
    pm.draw_pixmap(0, 0, pic.as_ref(), &how, Transform::from_row(k, 0.0, 0.0, k, x, y), None);
    true
}

/// Breaks the gradient's 8-bit bands with a fixed ±1 ordered noise.
pub fn dither(pm: &mut Pixmap) {
    const BAYER: [[i16; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
    let w = pm.width() as usize;
    for (i, px) in pm.data_mut().chunks_exact_mut(4).enumerate() {
        let (x, y) = (i % w, i / w);
        let d = BAYER[y & 3][x & 3] / 8 - 1;
        for c in &mut px[..3] {
            *c = (*c as i16 + d).clamp(0, 255) as u8;
        }
    }
}

/// Paints wallpaper `which` over all of `pm`; `dither` for full-size pictures. A picture
/// that cannot be read gives the first preset.
pub fn paint(pm: &mut Pixmap, which: usize, dither_it: bool) {
    let which = match is_picture(which) {
        true if paint_picture(pm, which) => return,
        true => 0,
        false => which,
    };
    let (w, h) = (pm.width() as f32, pm.height() as f32);
    let full = Rect::from_xywh(0.0, 0.0, w, h).unwrap();
    let (stops, l1, l2) = PRESETS[which.min(PRESETS.len() - 1)];
    let c = |(r, g, b): Rgb, a: f32| rgba(r, g, b, a);
    let base = LinearGradient::new(
        Point::from_xy(0.0, 0.0),
        Point::from_xy(w, h),
        vec![
            GradientStop::new(0.0, c(stops[0], 1.0)),
            GradientStop::new(0.55, c(stops[1], 1.0)),
            GradientStop::new(1.0, c(stops[2], 1.0)),
        ],
        SpreadMode::Pad,
        Transform::identity(),
    );
    if let Some(shader) = base {
        let mut p = solid(Color::BLACK);
        p.shader = shader;
        pm.fill_rect(full, &p, Transform::identity(), None);
    }
    for (cx, cy, r, (col, a)) in [(w * 0.18, h * 0.12, w * 0.55, l1), (w * 0.85, h * 0.95, w * 0.5, l2)] {
        let g = RadialGradient::new(
            Point::from_xy(cx, cy),
            Point::from_xy(cx, cy),
            r,
            vec![GradientStop::new(0.0, c(col, a)), GradientStop::new(1.0, rgba(0, 0, 0, 0.0))],
            SpreadMode::Pad,
            Transform::identity(),
        );
        if let Some(shader) = g {
            let mut p = solid(Color::BLACK);
            p.shader = shader;
            pm.fill_rect(full, &p, Transform::identity(), None);
        }
    }
    if dither_it {
        dither(pm);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_covers_the_screen() {
        assert_eq!(cover((200.0, 100.0), (100.0, 100.0)), (1.0, -50.0, 0.0));
        assert_eq!(cover((100.0, 100.0), (200.0, 100.0)), (2.0, 0.0, -50.0));
        assert!(!is_picture(PRESETS.len()) && is_picture(1_700_000_000));
        assert!(can_be("a/b.GIF".as_ref()) && !can_be("a/b.heic".as_ref()) && !can_be("gif".as_ref()));
        // One that is not there: the first preset, never an empty desktop.
        let mut pm = Pixmap::new(8, 8).unwrap();
        paint(&mut pm, 1001, false);
        assert_eq!(pm.pixel(4, 4).unwrap().alpha(), 255);
    }
}
