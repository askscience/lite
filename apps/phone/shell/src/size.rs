//! From the phone's pixels to a window's points.

/// The size in points of a screen of `w` by `h` pixels with about `scale` pixels for each,
/// and the scale in 120ths near it with which lite-ui's picture has exactly those pixels:
/// one row less, and the edge would show what is behind.
pub fn fit(w: u32, h: u32, scale: f32) -> (u32, u32, u32) {
    let want = (scale.clamp(0.5, 8.0) * 120.0).round() as i64;
    let points = |px: u32, n: i64| ((px as f64 * 120.0 / n as f64).round() as u32).max(1);
    let exact = |px: u32, n: i64| (points(px, n) as f32 * (n as f32 / 120.0)).round() as u32 == px;
    let near = (0..=want / 8).flat_map(|d| [want + d, want - d]).find(|&n| n > 0 && exact(w, n) && exact(h, n)).unwrap_or(want);
    (points(w, near), points(h, near), near as u32)
}

#[cfg(test)]
mod tests {
    use super::fit;

    #[test]
    fn the_picture_has_the_pixels_of_the_screen() {
        for (w, h, s) in [(1080, 2400, 2.625), (1080, 2340, 2.75), (1440, 3120, 3.5), (720, 1600, 2.0), (1600, 2560, 2.0), (1080, 1337, 2.625), (2560, 1600, 1.75)] {
            let (pw, ph, n) = fit(w, h, s);
            let k = n as f32 / 120.0;
            assert_eq!(((pw as f32 * k).round() as u32, (ph as f32 * k).round() as u32), (w, h));
            assert!((k - s).abs() < s / 8.0, "{k} for {s}");
        }
    }
}
