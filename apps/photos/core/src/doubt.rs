//! Photos one may not want to keep: almost the same as the one taken just before, out of
//! focus, or nearly black. It is told from the small picture the library already made, so
//! it costs next to nothing and nothing leaves the computer. Whoever looks decides: a photo
//! that was kept is never asked about again.

use std::collections::HashSet;

use image::RgbaImage;

use crate::store::Row;
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::as_int;

/// Two photos further apart than this (seconds) are never the same moment.
const MOMENT: i64 = 90;
/// Bits of the two pictures' shapes that may differ.
const ALIKE: u32 = 6;
/// The hardest edge of a picture in focus takes at least this part of its light.
const CRISP: f32 = 0.15;
/// The brightest parts of a photo that shows something.
const LIT: f32 = 0.13;

/// What a small picture says about its photo.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sign {
    /// Its shapes, a bit for each step from dark to light.
    pub shape: u64,
    pub crisp: f32,
    /// How light its bright parts are.
    pub light: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doubt {
    Same,
    Blurred,
    Dark,
}

/// Reads the signs of a small picture (a few hundred pixels wide).
pub fn sign(img: &RgbaImage) -> Sign {
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w < 16 || h < 16 {
        return Sign { crisp: 1.0, light: 1.0, shape: 0 };
    }
    let grey: Vec<f32> = img.pixels().map(|p| (p[0] as f32 * 54.0 + p[1] as f32 * 183.0 + p[2] as f32 * 19.0) / 65280.0).collect();
    // The mean of each part of a 9 by 8 grid.
    let part = |cx: usize, cy: usize| {
        let (x0, x1, y0, y1) = (cx * w / 9, ((cx + 1) * w / 9).max(cx * w / 9 + 1), cy * h / 8, ((cy + 1) * h / 8).max(cy * h / 8 + 1));
        (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| grey[y * w + x]).sum::<f32>() / ((x1 - x0) * (y1 - y0)) as f32
    };
    let mut shape = 0u64;
    for y in 0..8 {
        for x in 0..8 {
            shape = shape << 1 | u64::from(part(x, y) < part(x + 1, y));
        }
    }
    let at = |v: &mut Vec<f32>, part: f32| {
        let i = ((v.len() - 1) as f32 * part) as usize;
        *v.select_nth_unstable_by(i, f32::total_cmp).1
    };
    let mut all = grey.clone();
    let (low, light) = (at(&mut all, 0.02), at(&mut all, 0.98));
    // Steps between neighbours, against all the light there is: soft everywhere is blurred.
    let mut steps: Vec<f32> = (0..h - 1).flat_map(|y| (0..w - 1).map(move |x| y * w + x)).map(|i| (grey[i] - grey[i + 1]).abs().max((grey[i] - grey[i + w]).abs())).collect();
    let crisp = at(&mut steps, 0.998) / (light - low).max(0.05);
    Sign { shape, crisp, light }
}

/// What there is to ask about photo `s`; `before`: the one taken before it.
pub fn doubt(s: &Sign, taken: i64, before: Option<(&Sign, i64)>) -> Option<Doubt> {
    if s.light < LIT {
        return Some(Doubt::Dark);
    }
    if s.crisp < CRISP {
        return Some(Doubt::Blurred);
    }
    before.filter(|(b, at)| (taken - at).abs() <= MOMENT && (b.shape ^ s.shape).count_ones() <= ALIKE).map(|_| Doubt::Same)
}

/// The photo `rows[i]` was taken after, whichever way the list goes.
pub fn before(rows: &[Row], i: usize) -> Option<&Row> {
    let own = rows.get(i)?;
    [i.checked_sub(1), Some(i + 1)].into_iter().flatten().filter_map(|j| rows.get(j)).filter(|r| !r.video && (r.taken_ts, r.id) < (own.taken_ts, own.id)).max_by_key(|r| (r.taken_ts, r.id))
}

/// The photos that were asked about and kept.
pub fn kept(db: &Db, uid: &str) -> HashSet<i64> {
    db.query("SELECT item_id FROM photos_kept WHERE user_id = ?1", &[Value::text(uid)]).unwrap_or_default().iter().map(|r| as_int(&r[0])).collect()
}

pub fn keep(db: &Db, uid: &str, id: i64, on: bool) -> Result<(), AppError> {
    let what = if on { "INSERT OR IGNORE INTO photos_kept (user_id, item_id) VALUES (?1, ?2)" } else { "DELETE FROM photos_kept WHERE user_id = ?1 AND item_id = ?2" };
    db.execute(what, &[Value::text(uid), Value::Int(id)]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tiles with hard edges, moved by `by`.
    fn tiles(by: u32) -> RgbaImage {
        RgbaImage::from_fn(180, 120, |x, y| {
            let v = (((x + by) / 23 * 73 + y / 31 * 151) % 200 + 30) as u8;
            image::Rgba([v, v, v, 255])
        })
    }

    #[test]
    fn only_what_is_soft_everywhere_is_blurred() {
        let sharp = tiles(0);
        assert_eq!(doubt(&sign(&sharp), 0, None), None);
        assert_eq!(doubt(&sign(&image::imageops::blur(&sharp, 6.0)), 0, None), Some(Doubt::Blurred));
        let dark = RgbaImage::from_fn(180, 120, |x, _| image::Rgba([(x % 20) as u8, 8, 8, 255]));
        assert_eq!(doubt(&sign(&dark), 0, None), Some(Doubt::Dark));
    }

    #[test]
    fn the_same_picture_twice_is_asked_about_only_in_the_same_moment() {
        let (a, b) = (sign(&tiles(0)), sign(&tiles(1)));
        assert_eq!(doubt(&b, 1000, Some((&a, 990))), Some(Doubt::Same));
        assert_eq!(doubt(&b, 9000, Some((&a, 990))), None);
        assert_eq!(doubt(&sign(&tiles(14)), 1000, Some((&a, 990))), None);
    }

    #[test]
    fn the_one_before_is_found_whichever_way_the_list_goes() {
        let row = |id, taken_ts, video| Row { id, taken_ts, video, favorite: false, seconds: 0 };
        let mut v = vec![row(3, 30, false), row(2, 20, false), row(1, 10, true)];
        assert_eq!(before(&v, 0).map(|r| r.id), Some(2));
        assert_eq!(before(&v, 1).map(|r| r.id), None, "a film is no photo");
        v.reverse();
        assert_eq!(before(&v, 2).map(|r| r.id), Some(2));
    }

    #[test]
    fn what_was_kept_stays_kept() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::library::test_db::open(dir.path());
        keep(&db, "u", 7, true).unwrap();
        keep(&db, "u", 7, true).unwrap();
        assert!(kept(&db, "u").contains(&7));
        keep(&db, "u", 7, false).unwrap();
        assert!(kept(&db, "u").is_empty());
    }
}
