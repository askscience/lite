//! lite-background: the desktop background, one of the wallpaper presets.
//!
//! One surface on every output, also on a screen plugged in later. The picture is
//! painted once per preset and output size, then only copied.
//! `lite-background input` gives sway the touchpad, mouse and keyboard settings of
//! Settings > Mouse, touchpad, keyboard ([`lite_core::input`]).
//! `lite-background png FILE [WIDTH HEIGHT [PRESET]]` writes it as a PNG instead
//! (the login screen uses it). Message: `reload` (the settings changed).
//! `lite-background picture FILE` makes a picture of the user's the wallpaper
//! ([`picture`]); one that moves (a GIF) plays over its still ([`moving`]). A right click on the empty desktop opens its menu ([`desk_menu`]).
//!
//! It also looks after the screens, being the one part that is always there: when a
//! screen is plugged in or out it brings them to the settings saved in Settings >
//! Display ([`lite_core::displays`]), and never leaves the user without one.
//! `lite-background fix-outputs` does the same once, at the start of a session.

mod desk_menu;
mod film;
mod moving;
mod picture;

use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

use lite_core::sway::Ipc;
use lite_core::{bus, displays, wallpaper, Settings};
use lite_ui::app::{self, App, Cx, Id, LayerSpec, Pointer, BTN_RIGHT};
use lite_ui::keys;
use lite_ui::tiny_skia::{Pixmap, PixmapPaint, Transform};
use lite_ui::{Canvas, Key};

use desk_menu::DeskMenu;
use moving::Moving;

/// How long the shell takes to settle on a screen that came or went.
const SETTLE: Duration = Duration::from_millis(500);

struct Background {
    preset: usize,
    /// The pictures by preset, one for each size of the outputs.
    pictures: Vec<(usize, Pixmap)>,
    /// The film over them, when the wallpaper has one and may move.
    moving: Option<Moving>,
    moves: bool,
    /// sway's output events, and the screens (name, on) when last asked.
    ipc: Option<Ipc>,
    screens: Vec<(String, bool)>,
    /// When to bring stray windows back on screen: once the bar has its place again.
    fit_at: Option<Instant>,
    menu: Option<DeskMenu>,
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

impl Background {
    /// Starts, stops or changes the film as the settings say.
    fn follow_film(&mut self, cx: &mut Cx<Self>) {
        let which = self.preset;
        if !self.moves || !wallpaper::is_picture(which) {
            self.moving = None;
        } else if self.moving.as_ref().is_none_or(|m| m.which != which) {
            // The old one goes first: two films never share the memory.
            self.moving = None;
            self.moving = Moving::open(cx, which);
        }
    }

    fn close_menu(&mut self, cx: &mut Cx<Self>) {
        if let Some(m) = self.menu.take() {
            cx.destroy(m.id);
        }
    }
}

impl App for Background {
    /// The wallpaper does not use the theme: a theme edit costs nothing here.
    fn uses_theme(&self) -> bool {
        false
    }

    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        if let Some(m) = self.menu.as_mut().filter(|m| m.id == id) {
            return m.paint(cv);
        }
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
    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        if let Some(m) = self.menu.as_mut().filter(|m| m.id == id) {
            m.configured(w, h);
            return cx.mark(id);
        }
        let sizes: Vec<_> = cx.covers().filter_map(|i| cx.size(i)).collect();
        self.pictures.retain(|(_, p)| sizes.contains(&(p.width(), p.height())));
        if let Some(m) = &mut self.moving {
            m.outputs(cx);
        }
    }

    fn fds(&self) -> Vec<BorrowedFd<'_>> {
        self.ipc.iter().map(|i| i.events.as_fd()).chain(self.moving.as_ref().and_then(Moving::fd)).collect()
    }

    fn fd_ready(&mut self, _cx: &mut Cx<Self>, index: usize) {
        if index == self.ipc.is_some() as usize {
            if let Some(m) = &mut self.moving {
                m.fd_ready();
            }
            return;
        }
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
        if let Some(Err(e)) = self.moving.as_mut().map(Moving::tick) {
            // The still is there under it.
            eprintln!("lite-background: the moving wallpaper: {e}");
            self.moving = None;
        }
        if self.fit_at.is_some_and(|t| Instant::now() >= t) {
            self.fit_at = None;
            // Windows of a screen that went away come to one that is there.
            lite_core::sway::fit_floating();
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        let fit = self.fit_at.map(|t| t.saturating_duration_since(Instant::now()) + Duration::from_millis(1));
        [fit, self.moving.as_ref().and_then(Moving::wake_in)].into_iter().flatten().min()
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        if let Some(m) = self.menu.as_mut().filter(|m| m.id == id) {
            if m.pointer(cx, ev) {
                self.close_menu(cx);
            }
        } else if let Pointer::Press { button: BTN_RIGHT, x, y } = ev {
            self.close_menu(cx);
            self.menu = Some(DeskMenu::open(cx, x, y));
        }
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if k.code == keys::code::ESC {
            self.close_menu(cx);
        }
    }

    fn closed(&mut self, _cx: &mut Cx<Self>, id: Id) {
        self.menu = self.menu.take().filter(|m| m.id != id);
        if let Some(m) = &mut self.moving {
            m.closed(id);
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        if msg == "reload" {
            let s = Settings::load();
            self.moves = s.wallpaper_moves;
            if s.wallpaper != self.preset {
                self.preset = s.wallpaper;
                cx.mark_all();
            }
            self.follow_film(cx);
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
    if args.get(1).map(String::as_str) == Some("input") {
        // Run by the session at its start and after every reload of sway.
        return lite_core::input::Input::load().apply(&Default::default());
    }
    if args.get(1).map(String::as_str) == Some("picture") {
        let Some(file) = args.get(2) else {
            eprintln!("usage: lite-background picture FILE");
            std::process::exit(2);
        };
        if let Err(e) = picture::choose(file.as_ref()) {
            eprintln!("lite-background: {file}: {e}");
            std::process::exit(1);
        }
        return;
    }
    if args.get(1).map(String::as_str) == Some("png") {
        export_png(&args);
    }
    if app::command_line(bus::BACKGROUND, &["reload"]) {
        app::run(bus::BACKGROUND, |cx: &mut Cx<Background>| {
            cx.cover_outputs(LayerSpec::background("lite-background"));
            let ipc = Ipc::connect_to(r#"["output"]"#);
            let screens = displays::connected(&displays::screens_now());
            let s = Settings::load();
            let mut b = Background { preset: s.wallpaper, pictures: Vec::new(), moving: None, moves: s.wallpaper_moves, ipc, screens, fit_at: None, menu: None };
            b.follow_film(cx);
            b
        });
    }
}
