//! lite-background: the desktop background, one of the wallpaper presets.
//!
//! The picture is painted once per preset and output size, then only copied.
//! `lite-background png FILE [WIDTH HEIGHT [PRESET]]` writes it as a PNG instead
//! (the login screen uses it). Message: `reload` (the settings changed).
//! A right click on the empty desktop opens the widget editor (`lite-widgets edit`).

use lite_core::{bus, wallpaper, Settings};
use lite_ui::app::{self, App, Cx, Id, LayerSpec, Pointer, BTN_RIGHT};
use lite_ui::tiny_skia::{Pixmap, PixmapPaint, Transform};
use lite_ui::Canvas;

struct Background {
    preset: usize,
    /// The picture for (preset, size).
    picture: Option<(usize, Pixmap)>,
}

impl App for Background {
    /// The wallpaper does not use the theme: a theme edit costs nothing here.
    fn uses_theme(&self) -> bool {
        false
    }

    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let (w, h) = (cv.width(), cv.height());
        let which = self.preset;
        if !self.picture.as_ref().is_some_and(|(k, p)| *k == which && p.width() == w && p.height() == h) {
            self.picture = Pixmap::new(w, h).map(|mut p| {
                wallpaper::paint(&mut p, which, true);
                (which, p)
            });
        }
        if let Some((_, p)) = &self.picture {
            cv.draw_pixmap(0, 0, p.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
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
                cx.mark(0);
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
        // Run by the session before the shell starts: see Ipc::disable_phantom_outputs.
        if let Some(mut ipc) = lite_core::sway::Ipc::connect_to("[]") {
            for name in ipc.disable_phantom_outputs() {
                eprintln!("lite-background: disabled output {name} (no mode)");
            }
        }
        return;
    }
    if args.get(1).map(String::as_str) == Some("png") {
        export_png(&args);
    }
    if app::command_line(bus::BACKGROUND, &["reload"]) {
        app::run(bus::BACKGROUND, |cx: &mut Cx<Background>| {
            cx.create(LayerSpec::background("lite-background"));
            Background { preset: Settings::load().wallpaper, picture: None }
        });
    }
}
