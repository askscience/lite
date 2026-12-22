//! Keeps the window typed into above the keyboard. sway makes room by itself
//! for tiled windows (the keyboard has an exclusive zone); floating ones, as
//! Lite's own are, it leaves where they were: they are moved up, made shorter
//! when that is not enough, and put back when the keyboard goes.

use lite_core::sway::{Ipc, Win};

/// Space kept between a lifted window and the bar above, the keyboard below.
const GAP: i32 = 6;

/// x, y, width, height on the whole layout.
type Rect = (i32, i32, i32, i32);

struct Lifted {
    id: i64,
    from: Rect,
    to: Rect,
}

#[derive(Default)]
pub struct Lift {
    done: Vec<Lifted>,
}

/// Where a window at `r` goes on output `out`, whose bar ends `top` px down and
/// whose keyboard is `keyboard` px high. `None`: it is not covered.
fn above(r: Rect, out: Rect, top: i32, keyboard: i32) -> Option<Rect> {
    let floor = out.1 + out.3 - keyboard - GAP;
    if r.1 + r.3 <= floor {
        return None;
    }
    let y = (floor - r.3).max(out.1 + top + GAP).min(r.1);
    Some((r.0, y, r.2, (floor - y).clamp(1, r.3)))
}

fn on(out: &Rect, r: &Rect) -> bool {
    let (cx, cy) = (r.0 + r.2 / 2, r.1 + r.3 / 2);
    cx >= out.0 && cx < out.0 + out.2 && cy >= out.1 && cy < out.1 + out.3
}

/// The `floating` criterion leaves tiled windows alone.
fn place(ipc: &mut Ipc, id: i64, from: Rect, to: Rect) {
    if from.3 != to.3 {
        ipc.command(&format!("[con_id={id} floating] resize set height {} px", to.3));
    }
    ipc.command(&format!("[con_id={id} floating] move absolute position {} {}", to.0, to.1));
}

impl Lift {
    /// Moves the focused window out of the keyboard's way, once.
    pub fn raise(&mut self, ipc: &mut Ipc, top: i32, keyboard: i32) {
        let windows = ipc.windows();
        let Some(w) = windows.iter().find(|w| w.focused && w.visible && !w.fullscreen) else { return };
        if self.done.iter().any(|l| l.id == w.id) {
            return;
        }
        let Some(out) = ipc.outputs().into_iter().map(|o| o.1).find(|o| on(o, &w.rect)) else { return };
        if let Some(to) = above(w.rect, out, top, keyboard) {
            place(ipc, w.id, w.rect, to);
            self.done.push(Lifted { id: w.id, from: w.rect, to });
        }
    }

    /// Puts the windows back, except those moved since.
    pub fn restore(&mut self, ipc: &mut Ipc) {
        if self.done.is_empty() {
            return;
        }
        let windows: Vec<Win> = ipc.windows();
        for l in self.done.drain(..) {
            let still = |w: &&Win| w.id == l.id && (w.rect.0 - l.to.0).abs() <= 2 && (w.rect.1 - l.to.1).abs() <= 2;
            if let Some(w) = windows.iter().find(still) {
                place(ipc, l.id, w.rect, l.from);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUT: Rect = (0, 0, 1024, 600);

    #[test]
    fn a_window_above_the_keyboard_stays() {
        assert_eq!(above((100, 40, 400, 200), OUT, 30, 270), None);
    }

    #[test]
    fn a_covered_window_moves_up_then_shrinks() {
        assert_eq!(above((100, 200, 400, 200), OUT, 30, 270), Some((100, 124, 400, 200)));
        assert_eq!(above((100, 60, 400, 500), OUT, 30, 270), Some((100, 36, 400, 288)));
        // On an output below another one.
        assert_eq!(above((100, 800, 400, 200), (0, 600, 1024, 600), 30, 270), Some((100, 724, 400, 200)));
    }

    #[test]
    fn it_never_moves_down() {
        assert_eq!(above((0, 10, 400, 560), OUT, 30, 270), Some((0, 10, 400, 314)));
    }
}
