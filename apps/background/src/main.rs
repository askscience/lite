//! lite-background: the desktop background, one of the wallpaper presets.
//!
//! One surface on every output, also on a screen plugged in later. The picture is
//! painted once per preset and output size, then only copied.
//! `lite-background png FILE [WIDTH HEIGHT [PRESET]]` writes it as a PNG instead
//! (the login screen uses it). Message: `reload` (the settings changed).
//! A right click on the empty desktop opens the widget editor (`lite-widgets edit`).

//!
//! It also looks after the screens, being the one part that is always there: when a
//! screen is plugged in or out it brings them to the settings saved in Settings >
//! Display ([`lite_core::displays`]), and never leaves the user without one.
//! `lite-background fix-outputs` does the same once, at the start of a session.

use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

use lite_core::sway::Ipc;
use lite_core::{bus, displays, wallpaper, Settings};
use lite_ui::app::{self, App, Cx, Id, LayerSpec, Pointer, BTN_RIGHT};
use lite_ui::tiny_skia::{Pixmap, PixmapPaint, Transform};
use lite_ui::Canvas;

/// How long the shell takes to settle on a screen that came or went.
const SETTLE: Duration = Duration::from_millis(500);

struct Background {
    preset: usize,
    /// The pictures by preset, one for each size of the outputs.
    pictures: Vec<(usize, Pixmap)>,
    /// sway's output events, and the screens (name, on) when last asked.
    ipc: Option<Ipc>,
    screens: Vec<(String, bool)>,
    /// When to bring stray windows back on screen: once the bar has its place again.
    fit_at: Option<Instant>,
}

/// Turns off outputs without a mode (`Ipc::disable_phantom_outputs`), then brings
/// the screens to their saved settings.
fn fix_outputs() {
    if let Some(mut ipc) = Ipc::connect_to("[]") {
        for name in ipc.disable_phantom_outputs() {
            eprintln!("lite-background: disabled output {name} (no mode)");
        }
    }
    for s in displays::reconcile() {
        eprintln!("lite-background: {}", s.command());
    }
}

impl App for Background {
    /// The wallpaper does not use the theme: a theme edit costs nothing here.
    fn uses_theme(&self) -> bool {
        false
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let (w, h) = (cv.width(), cv.height());
        let which = self.preset;
        self.pictures.retain(|(k, _)| *k == which);
        if !self.pictures.iter().any(|(_, p)| p.width() == w && p.height() == h) {
            if let Some(mut p) = Pixmap::new(w, h) {
                wallpaper::paint(&mut p, which, true);
                self.pictures.push((which, p));
            }
        }
        if let Some((_, p)) = self.pictures.iter().find(|(_, p)| p.width() == w && p.height() == h) {
            cv.draw_pixmap(0, 0, p.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
    }

    /// An output came, went or got another size: pictures of old sizes go.
    fn configured(&mut self, cx: &mut Cx<Self>, _id: Id, _w: u32, _h: u32) {
        let sizes: Vec<_> = cx.covers().filter_map(|i| cx.size(i)).collect();
        self.pictures.retain(|(_, p)| sizes.contains(&(p.width(), p.height())));
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        self.ipc.iter().map(|i| i.events.as_fd()).collect()
    }

    fn fd_ready(&mut self, _cx: &mut Cx<Self>, _index: usize) {
        let Some(ipc) = self.ipc.as_mut() else { return };
        let mut any = false;
        if !ipc.drain_each(|_, _| any = true) {
            self.ipc = None;
            return;
        }
        if any {
            let now = displays::connected(&displays::screens_now());
            if now != self.screens {
                // Only for a screen that came or went: what the user changes stays.
                let names = |v: &[(String, bool)]| v.iter().map(|s| s.0.clone()).collect::<Vec<_>>();
                if names(&now) != names(&self.screens) {
                    fix_outputs();
                }
                self.screens = displays::connected(&displays::screens_now());
                self.fit_at = Some(Instant::now() + SETTLE);
            }
        }
    }

    fn tick(&mut self, _cx: &mut Cx<Self>) {
        if self.fit_at.is_some_and(|t| Instant::now() >= t) {
            self.fit_at = None;
            // Windows of a screen that went away come to one that is there.
            lite_core::sway::fit_floating();
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        self.fit_at.map(|t| t.saturating_duration_since(Instant::now()) + Duration::from_millis(1))
    }

    fn pointer(&mut self, _cx: &mut Cx<Self>, _id: Id, ev: Pointer) {
        if let Pointer::Press { button: BTN_RIGHT, .. } = ev {
            bus::send_or_start(bus::WIDGETS, "edit");
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if msg == "reload" {
            let preset = Settings::load().wallpaper;
            if preset != self.preset {
                self.preset = preset;
                cx.mark_all();
            }
        }
    }
}

fn export_png(args: &[String]) -> ! {
    let num = |i: usize, d: u32| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let Some(out) = args.get(2) else {
        eprintln!("usage: lite-background png FILE [WIDTH HEIGHT [PRESET]]");
        std::process::exit(2);
    };
    let mut pm = Pixmap::new(num(3, 1024).max(1), num(4, 600).max(1)).expect("pixmap");
    wallpaper::paint(&mut pm, num(5, 0) as usize, true);
    if let Err(e) = pm.save_png(out) {
        eprintln!("lite-background: {e}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn main() {
    // The shell theme keys and built-in themes, before anything draws.
    lite_core::theme::init();
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("fix-outputs") {
        // Run by the session before the shell starts.
        return fix_outputs();
    }
    if args.get(1).map(String::as_str) == Some("png") {
        export_png(&args);
    }
    if app::command_line(bus::BACKGROUND, &["reload"]) {
        app::run(bus::BACKGROUND, |cx: &mut Cx<Background>| {
            cx.cover_outputs(LayerSpec::background("lite-background"));
            let ipc = Ipc::connect_to(r#"["output"]"#);
            let screens = displays::connected(&displays::screens_now());
            Background { preset: Settings::load().wallpaper, pictures: Vec::new(), ipc, screens, fit_at: None }
        });
    }
}
