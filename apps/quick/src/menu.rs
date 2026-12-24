//! What every menu of the panel host does, and the background work the
//! network and Bluetooth menus share.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use lite_core::bus;
use lite_ui::hudmenu::{Figure, Part};
use lite_ui::keys::Key;
use lite_ui::{Canvas, Text, R};

/// What a press or a key asks of the host.
pub enum Out {
    None,
    /// The menu changed: repaint it.
    Repaint,
    /// Close the panel (an app opens instead).
    Close,
    /// A short message under the menu; `true` for an error.
    Toast(String, bool),
}

/// What the host lends a dialog while painting.
pub struct Paint<'a> {
    pub text: &'a mut Text,
    /// The surface size.
    pub win: (f32, f32),
}

pub trait Menu {
    /// What it shows now, from the top. The host lays it out, paints what changed and
    /// tells which id was pressed.
    fn parts(&mut self) -> Vec<Part>;

    /// Paints a [`Part::Own`] in `r`.
    fn own(&self, _cv: &mut Canvas, _text: &mut Text, _id: u32, _r: R, _hover: &dyn Fn(u32) -> f32) {}

    /// A dialog over everything (a passphrase, a confirmation), painted last.
    fn paint_dialog(&mut self, _cv: &mut Canvas, _p: &mut Paint) {}

    /// Whether a dialog is up (it takes the keyboard and every press).
    fn has_dialog(&self) -> bool {
        false
    }

    /// `id` was pressed; `at`: where along it, 0 to 1, when it is a slider.
    fn press(&mut self, id: u32, at: Option<f32>) -> Out;

    /// A press while a dialog is up.
    fn press_dialog(&mut self, _text: &Text, _x: f32, _y: f32) -> Out {
        Out::None
    }

    /// The pointer moved while pressed (a slider).
    fn drag(&mut self, _at: f32) -> Out {
        Out::None
    }

    fn release(&mut self, _at: f32) -> Out {
        Out::None
    }

    /// A key; `None` when the menu does not use it (Escape then closes).
    fn key(&mut self, _k: Key) -> Option<Out> {
        None
    }

    /// The menu is shown: read its state, start watching.
    fn open(&mut self);

    /// The menu is hidden: stop watching.
    fn close(&mut self);

    /// Background work finished (a `refresh <menu>` message): true to repaint.
    fn refresh(&mut self) -> bool {
        true
    }

    /// Something turns (a spinner) or ticks (seconds): needs frames.
    fn animating(&self) -> bool {
        false
    }

    /// The next wake-up while open, for a clock.
    fn wake_in(&self) -> Option<std::time::Duration> {
        None
    }

    /// A descriptor to poll while open (a mixer watch).
    fn fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        None
    }

    fn fd_ready(&mut self) -> bool {
        false
    }

    /// Toasts that background work left.
    fn toasts(&mut self) -> Vec<(String, bool)> {
        Vec::new()
    }
}

/// The figure of a menu with nothing beside it: words, a line under them, `off` when
/// there is nothing in use.
pub fn figure(value: &str, unit: &str, sub: String, off: bool) -> Part {
    Part::Figure(Figure { value: value.into(), unit: unit.into(), sub, off, ..Figure::default() })
}

/// Wakes the panel host from a worker thread: `refresh <menu>`.
pub fn ping(menu: &str) {
    bus::send(bus::QUICK, &format!("refresh {menu}"));
}

/// The state a worker thread publishes and the menu reads.
pub struct Shared<S> {
    pub snap: Arc<Mutex<Option<S>>>,
    pub stop: Arc<AtomicBool>,
    /// Results of actions: (message, error).
    pub results: Arc<Mutex<Vec<(String, bool)>>>,
    /// Actions in flight (a connect, a scan).
    pub busy: Arc<Mutex<Vec<String>>>,
}

impl<S> Default for Shared<S> {
    fn default() -> Self {
        Shared { snap: Arc::new(Mutex::new(None)), stop: Arc::new(AtomicBool::new(true)), results: Arc::default(), busy: Arc::default() }
    }
}

impl<S: Clone + Send + 'static> Shared<S> {
    pub fn get(&self) -> Option<S> {
        self.snap.lock().ok().and_then(|g| g.clone())
    }

    /// Starts watching: a new stop flag, so an old thread still waiting ends.
    pub fn start(&mut self) -> Arc<AtomicBool> {
        self.stop.store(true, Ordering::Relaxed);
        self.stop = Arc::new(AtomicBool::new(false));
        self.stop.clone()
    }

    pub fn halt(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn is_busy(&self, key: &str) -> bool {
        self.busy.lock().is_ok_and(|b| b.iter().any(|k| k == key))
    }

    pub fn any_busy(&self) -> bool {
        self.busy.lock().is_ok_and(|b| !b.is_empty())
    }

    /// Runs `f` on a thread with `busy` set to `key`; its result becomes a toast
    /// (`ok` on success), and the menu is woken.
    pub fn action(&self, menu: &'static str, key: String, ok: String, f: impl FnOnce() -> Result<Option<S>, String> + Send + 'static) {
        let (snap, results, busy) = (self.snap.clone(), self.results.clone(), self.busy.clone());
        if let Ok(mut b) = busy.lock() {
            b.push(key.clone());
        }
        ping(menu);
        std::thread::spawn(move || {
            let r = f();
            if let Ok(mut b) = busy.lock() {
                b.retain(|k| *k != key);
            }
            let msg = match r {
                Ok(s) => {
                    if let (Some(s), Ok(mut g)) = (s, snap.lock()) {
                        *g = Some(s);
                    }
                    (ok, false)
                }
                Err(e) => (e, true),
            };
            if !msg.0.is_empty() {
                if let Ok(mut v) = results.lock() {
                    v.push(msg);
                }
            }
            ping(menu);
        });
    }

    pub fn take_results(&self) -> Vec<(String, bool)> {
        self.results.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default()
    }
}
