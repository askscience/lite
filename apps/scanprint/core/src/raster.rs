//! Pages as printers without a PDF reader take them: PWG raster (PWG 5102.4,
//! every IPP Everywhere printer) and Apple's URF (AirPrint). Both are a header
//! and lines packed the same way.

/// A page of pixels, `RGB` or grey, from the top left.
pub struct Page {
    pub width: u32,
    pub height: u32,
    pub color: bool,
    /// `width * height * (3 or 1)` bytes.
    pub data: Vec<u8>,
}

/// What every page of the document shares.
#[derive(Debug, Clone, Default)]
pub struct Sheet {
    pub dpi: u32,
    /// Paper in points.
    pub size: (f32, f32),
    pub duplex: bool,
    /// The printer's `pwg-raster-document-sheet-back`.
    pub back: String,
    pub media: String,
    pub pages: u32,
}

/// Lines packed: equal lines counted, then runs and literals of pixels.
fn pack(p: &Page, out: &mut Vec<u8>) {
    let px = if p.color { 3 } else { 1 };
    let row = p.width as usize * px;
    let mut y = 0;
    let lines: Vec<&[u8]> = p.data.chunks_exact(row.max(1)).take(p.height as usize).collect();
    while y < lines.len() {
        let l = lines[y];
        let same = lines[y + 1..].iter().take(255).take_while(|m| **m == l).count();
        out.push(same as u8);
        y += same + 1;
        let n = p.width as usize;
        let at = |i: usize| &l[i * px..(i + 1) * px];
        let mut i = 0;
        while i < n {
            let run = (1..128.min(n - i)).take_while(|k| at(i + k) == at(i)).count() + 1;
            if run > 1 || i + 1 == n {
                out.push(run as u8 - 1);
                out.extend_from_slice(at(i));
                i += run;
                continue;
            }
            // Different pixels, up to where two equal ones start.
            let mut k = 1;
            while k < 128 && i + k < n && !(i + k + 1 < n && at(i + k) == at(i + k + 1)) {
                k += 1;
            }
            if k == 1 {
                out.push(0);
            } else {
                out.push((257 - k) as u8);
            }
            out.extend_from_slice(&l[i * px..(i + k) * px]);
            i += k;
        }
    }
}

/// A page turned for the back of a sheet, as the printer wants it.
fn turned(p: Page, sheet: &Sheet, index: u32) -> (Page, i32, i32) {
    // Sheets are bound on the long edge here (LiteAura's one choice).
    let (cross, feed) = match sheet.back.as_str() {
        _ if !sheet.duplex || index % 2 == 0 => (1, 1),
        "flipped" => (1, -1),
        "rotated" => (-1, -1),
        _ => (1, 1),
    };
    if (cross, feed) == (1, 1) {
        return (p, 1, 1);
    }
    let px = if p.color { 3 } else { 1 };
    let row = p.width as usize * px;
    let mut data = Vec::with_capacity(p.data.len());
    for l in p.data.chunks_exact(row).rev() {
        if cross == -1 {
            l.chunks_exact(px).rev().for_each(|c| data.extend_from_slice(c));
        } else {
            data.extend_from_slice(l);
        }
    }
    (Page { data, ..p }, cross, feed)
}

/// Starts a PWG raster document.
pub fn pwg_start() -> Vec<u8> {
    b"RaS2".to_vec()
}

/// Adds page `index` (from 0) to it.
pub fn pwg_page(out: &mut Vec<u8>, p: Page, sheet: &Sheet, index: u32) {
    let (p, cross, feed) = turned(p, sheet, index);
    let mut h = [0u8; 1796];
    let mut text = |at: usize, s: &str| h[at..at + s.len().min(63)].copy_from_slice(&s.as_bytes()[..s.len().min(63)]);
    text(0, "PwgRaster");
    text(1732, &sheet.media);
    let px = if p.color { 3 } else { 1 };
    for (at, v) in [
        (272, sheet.duplex as u32),
        (276, sheet.dpi),
        (280, sheet.dpi),
        (340, 1),
        (352, sheet.size.0.round() as u32),
        (356, sheet.size.1.round() as u32),
        (372, p.width),
        (376, p.height),
        (384, 8),
        (388, 8 * px),
        (392, p.width * px),
        // sRGB and sGrey.
        (400, if p.color { 19 } else { 18 }),
        (420, px),
        (452, sheet.pages),
        (456, cross as u32),
        (460, feed as u32),
        (472, p.width),
        (476, p.height),
        (480, 0x00ff_ffff),
    ] {
        h[at..at + 4].copy_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(&h);
    pack(&p, out);
}

/// Starts a URF document of `pages` pages.
pub fn urf_start(pages: u32) -> Vec<u8> {
    let mut out = b"UNIRAST\0".to_vec();
    out.extend_from_slice(&pages.to_be_bytes());
    out
}

pub fn urf_page(out: &mut Vec<u8>, p: Page, sheet: &Sheet, index: u32) {
    let (p, ..) = turned(p, sheet, index);
    // Bits, colour space (sRGB 1, sGrey 0), sides (long edge 3), quality.
    out.extend_from_slice(&[if p.color { 24 } else { 8 }, p.color as u8, if sheet.duplex { 3 } else { 1 }, 4, 0, 0, 0, 0, 0, 0, 0, 0]);
    for v in [p.width, p.height, sheet.dpi, 0, 0] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    pack(&p, out);
}

/// The pages of a PWG raster document, for the tests and the simulator.
#[cfg(any(test, feature = "sim"))]
pub fn pwg_read(b: &[u8]) -> Result<Vec<Page>, String> {
    let mut rest = b.strip_prefix(b"RaS2").ok_or("no sync word")?;
    let mut out = Vec::new();
    while !rest.is_empty() {
        let h = rest.get(..1796).ok_or("short header")?;
        let n = |at: usize| u32::from_be_bytes([h[at], h[at + 1], h[at + 2], h[at + 3]]);
        if !h.starts_with(b"PwgRaster\0") {
            return Err("not a page header".into());
        }
        let (w, height, px) = (n(372) as usize, n(376) as usize, n(388) as usize / 8);
        rest = &rest[1796..];
        let mut data = Vec::with_capacity(w * height * px);
        while data.len() < w * height * px {
            let same = *rest.first().ok_or("short data")? as usize + 1;
            rest = &rest[1..];
            let start = data.len();
            while data.len() - start < w * px {
                let c = *rest.first().ok_or("short data")? as usize;
                rest = &rest[1..];
                if c < 128 {
                    let p = rest.get(..px).ok_or("short data")?;
                    (0..=c).for_each(|_| data.extend_from_slice(p));
                    rest = &rest[px..];
                } else {
                    let k = (257 - c) * px;
                    data.extend_from_slice(rest.get(..k).ok_or("short data")?);
                    rest = &rest[k..];
                }
            }
            if data.len() - start != w * px {
                return Err("a line of the wrong length".into());
            }
            let line = data[start..].to_vec();
            (1..same).for_each(|_| data.extend_from_slice(&line));
        }
        out.push(Page { width: w as u32, height: height as u32, color: px == 3, data });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(duplex: bool, back: &str) -> Sheet {
        Sheet { dpi: 300, size: (595.0, 842.0), duplex, back: back.into(), media: "iso_a4_210x297mm".into(), pages: 2 }
    }

    fn page(w: u32, h: u32, color: bool, f: impl Fn(u32, u32) -> u8) -> Page {
        let mut data = Vec::new();
        for y in 0..h {
            for x in 0..w {
                (0..if color { 3 } else { 1 }).for_each(|c| data.push(f(x, y).wrapping_add(c)));
            }
        }
        Page { width: w, height: h, color, data }
    }

    #[test]
    fn what_is_packed_comes_back() {
        type F = fn(u32, u32) -> u8;
        let all: [F; 5] = [|_, _| 255, |x, _| x as u8, |x, y| (x / 3 + y / 7) as u8, |x, y| (x * 7 % 5 * y) as u8, |x, _| u8::from(x == 0)];
        for (w, h) in [(1, 1), (2, 3), (127, 2), (128, 2), (129, 300), (400, 5)] {
            for color in [false, true] {
                for f in all {
                    let mut out = pwg_start();
                    pwg_page(&mut out, page(w, h, color, f), &sheet(false, "normal"), 0);
                    pwg_page(&mut out, page(w, h, color, f), &sheet(false, "normal"), 1);
                    let back = pwg_read(&out).unwrap();
                    assert_eq!(back.len(), 2);
                    assert!(back[1].data == page(w, h, color, f).data, "{w}x{h} colour {color}");
                }
            }
        }
    }

    #[test]
    fn a_white_page_is_small() {
        let mut out = pwg_start();
        pwg_page(&mut out, page(2480, 3508, true, |_, _| 252), &sheet(false, ""), 0);
        assert!(out.len() < 4000, "{}", out.len());
    }

    #[test]
    fn backs_are_turned_as_the_printer_says() {
        let p = || Page { width: 2, height: 2, color: false, data: vec![1, 2, 3, 4] };
        let get = |back: &str, i: u32| {
            let mut out = pwg_start();
            pwg_page(&mut out, p(), &sheet(true, back), i);
            pwg_read(&out).unwrap().remove(0).data
        };
        assert_eq!(get("rotated", 0), [1, 2, 3, 4], "a front never turns");
        assert_eq!(get("rotated", 1), [4, 3, 2, 1]);
        assert_eq!(get("flipped", 1), [3, 4, 1, 2]);
        assert_eq!(get("normal", 1), [1, 2, 3, 4]);
    }

    #[test]
    fn urf_has_its_page_header() {
        let mut out = urf_start(1);
        urf_page(&mut out, page(4, 1, false, |_, _| 9), &sheet(true, "normal"), 0);
        assert_eq!(&out[..12], b"UNIRAST\0\0\0\0\x01");
        assert_eq!(&out[12..16], &[8, 0, 3, 4]);
        assert_eq!(out.len(), 12 + 32 + 4 - 1);
    }
}
