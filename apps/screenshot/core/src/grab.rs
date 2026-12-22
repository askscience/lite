//! One still frame of the screen, through `wlr-screencopy`
//! (`shiny-wlcapture`, pure Rust, no grim): every output is copied once into
//! one picture of the layout, in buffer pixels.
//!
//! Window and area rectangles come from sway in layout (logical) pixels;
//! [`Frame::scale`] turns them into buffer pixels (2 on the Mac's Retina
//! panel, 1 on the netbook). Outputs of different scales side by side are
//! not handled: the first output's scale is used for the whole layout.

use image::RgbaImage;

use crate::Rect;

/// The message shown when there is no screen to read.
pub const UNSUPPORTED: &str = "there is no Wayland screen to read (wlr-screencopy)";

/// Is there a compositor to read? (Cheap: no connection.)
pub fn available() -> bool {
    shiny_wlcapture::available()
}

/// The whole layout, kept as BGRX so a region can be cut without a copy of
/// the whole picture.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Buffer pixels per layout pixel.
    pub scale: f32,
    bgrx: Vec<u8>,
}

/// Grabs every output once. `logical_w` is the layout's width in logical
/// pixels (from sway), used for the scale; `None` means 1.
pub fn grab(cursor: bool, logical_w: Option<u32>) -> Result<Frame, String> {
    let mut c = shiny_wlcapture::Capture::open(cursor)?;
    c.snapshot()?;
    let scale = match logical_w {
        Some(lw) if lw > 0 => (c.width as f32 / lw as f32).max(1.0),
        _ => 1.0,
    };
    Ok(Frame { width: c.width, height: c.height, scale, bgrx: c.pixels().to_vec() })
}

impl Frame {
    /// A frame from pixels already in memory (tests).
    pub fn from_bgrx(width: u32, height: u32, scale: f32, bgrx: Vec<u8>) -> Frame {
        Frame { width, height, scale, bgrx }
    }

    /// The packed BGRX pixels, `width * 4` bytes a row.
    pub fn bgrx(&self) -> &[u8] {
        &self.bgrx
    }

    /// A rectangle in layout pixels as buffer pixels, inside the frame.
    pub fn to_buffer(&self, r: Rect) -> Rect {
        let s = self.scale;
        let x0 = (r.x as f32 * s).round() as i32;
        let y0 = (r.y as f32 * s).round() as i32;
        let x1 = ((r.x as f32 + r.w as f32) * s).round() as i32;
        let y1 = ((r.y as f32 + r.h as f32) * s).round() as i32;
        Rect::new(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32).intersect(&Rect::new(0, 0, self.width, self.height))
    }

    /// `want` (buffer pixels; everything when `None`) as opaque RGBA.
    pub fn rgba(&self, want: Option<Rect>) -> Result<RgbaImage, String> {
        let bounds = Rect::new(0, 0, self.width, self.height);
        let r = want.map(|w| w.intersect(&bounds)).unwrap_or(bounds);
        if r.is_empty() {
            return Err("the area is outside the screen".into());
        }
        let mut out = vec![0u8; r.w as usize * r.h as usize * 4];
        let row = r.w as usize * 4;
        for y in 0..r.h as usize {
            let s = ((r.y as usize + y) * self.width as usize + r.x as usize) * 4;
            bgrx_to_rgba(&self.bgrx[s..s + row], &mut out[y * row..(y + 1) * row]);
        }
        RgbaImage::from_raw(r.w, r.h, out).ok_or_else(|| "the compositor sent a short image".to_string())
    }
}

/// Packed BGRX to opaque RGBA, same length.
pub fn bgrx_to_rgba(src: &[u8], dst: &mut [u8]) {
    for (o, i) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        o[0] = i[2];
        o[1] = i[1];
        o[2] = i[0];
        o[3] = 255;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_scale_and_convert() {
        // 4x2 buffer of a 2x1 layout: scale 2.
        let mut px = vec![0u8; 4 * 2 * 4];
        px[4..8].copy_from_slice(&[10, 20, 30, 0]);
        let f = Frame::from_bgrx(4, 2, 2.0, px);
        assert_eq!(f.to_buffer(Rect::new(0, 0, 1, 1)), Rect::new(0, 0, 2, 2));
        assert_eq!(f.to_buffer(Rect::new(1, 0, 5, 5)), Rect::new(2, 0, 2, 2));
        let img = f.rgba(Some(Rect::new(1, 0, 1, 1))).unwrap();
        assert_eq!(img.as_raw(), &vec![30, 20, 10, 255]);
        assert!(f.rgba(Some(Rect::new(9, 9, 1, 1))).is_err());
    }

    /// Against a real compositor, never the live one: a headless sway
    /// (its `XDG_RUNTIME_DIR` and `WAYLAND_DISPLAY`), then
    /// `cargo test -p lite-screenshot-core -- --ignored`.
    #[test]
    #[ignore]
    fn grabs_a_real_screen() {
        let f = grab(false, None).unwrap();
        let full = f.rgba(None).unwrap();
        assert_eq!((full.width(), full.height()), (f.width, f.height));
        let part = f.rgba(Some(Rect::new(-10, 5, 50, 40))).unwrap();
        assert_eq!((part.width(), part.height()), (40, 40));
    }
}
