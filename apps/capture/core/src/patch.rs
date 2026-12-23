//! What the webcam bubble covers in the NV12 frame, kept so it can be put back.
//!
//! The engine keeps a clean frame (only damaged areas are converted again), so
//! drawing the bubble into it would leave trails. The pixels under it are saved
//! first, the bubble is blended, the frame is sent, and the patch is put back
//! before the next update: a small copy instead of a whole frame.

use crate::nv12::Nv12;

/// Saved frame pixels under a drawing (an even-aligned rectangle).
#[derive(Default)]
pub struct Patch {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    luma: Vec<u8>,
    chroma: Vec<u8>,
}

impl Patch {
    pub fn save(&mut self, f: &Nv12, x: usize, y: usize, w: usize, h: usize) {
        (self.x, self.y, self.w, self.h) = (x, y, w, h);
        self.luma.clear();
        self.chroma.clear();
        let (yp, uvp) = f.planes();
        for r in y..y + h {
            self.luma.extend_from_slice(&yp[r * f.w + x..][..w]);
        }
        for r in (y / 2)..(y + h) / 2 {
            self.chroma.extend_from_slice(&uvp[r * f.w + x..][..w]);
        }
    }

    /// Put the saved pixels back. Idempotent.
    pub fn restore(&mut self, f: &mut Nv12) {
        if self.w == 0 {
            return;
        }
        let fw = f.w;
        let (yp, uvp) = f.planes_mut();
        for (i, r) in (self.y..self.y + self.h).enumerate() {
            yp[r * fw + self.x..][..self.w].copy_from_slice(&self.luma[i * self.w..][..self.w]);
        }
        for (i, r) in (self.y / 2..(self.y + self.h) / 2).enumerate() {
            uvp[r * fw + self.x..][..self.w].copy_from_slice(&self.chroma[i * self.w..][..self.w]);
        }
        self.w = 0;
    }
}
