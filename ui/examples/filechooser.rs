//! The file chooser in a window of its own, to try it and take screenshots:
//! `cargo run -p lite-ui --example filechooser -- [open|multi|save|folder] [START_DIR]`
//! inside a sway session. Prints the chosen paths and quits.

use std::path::PathBuf;

use lite_ui::app::{self, App, Cx, Id, Pointer, WindowSpec};
use lite_ui::filechooser::{Event, FileChooser, Filter, Options};
use lite_ui::{theme, Canvas, Key, Text, Weight};

struct Demo {
    id: Id,
    text: Text,
    fc: FileChooser,
    size: (f32, f32),
    /// LITE_FC_TIMING: print the open and paint times.
    timing: bool,
    started: Option<std::time::Instant>,
}

impl Demo {
    fn handle(&mut self, cx: &mut Cx<Self>, ev: Event) {
        match ev {
            Event::None => {}
            Event::Repaint(Some(r)) => cx.mark_area(self.id, r),
            Event::Repaint(None) => cx.mark(self.id),
            Event::Chosen(paths) => {
                for p in paths {
                    println!("{}", p.display());
                }
                cx.quit();
            }
            Event::Cancel => {
                println!("cancelled");
                cx.quit();
            }
        }
    }
}

impl App for Demo {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let th = theme::current();
        cv.fill(th.color("palette.panel"));
        self.text.draw(cv, "Demo", 20.0, 32.0, 16.0, Weight::Medium, th.color("palette.text"));
        let t0 = std::time::Instant::now();
        self.fc.paint(cv, &mut self.text);
        if self.timing {
            let c = cv.clip();
            eprintln!("paint {:.2} ms ({}x{})", t0.elapsed().as_secs_f64() * 1e3, c.2, c.3);
            if let Some(start) = self.started.take() {
                eprintln!("first frame {:.1} ms after start", start.elapsed().as_secs_f64() * 1e3);
            }
        }
    }

    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {
        self.size = (w as f32, h as f32);
        self.fc.layout(&self.text, w as f32, h as f32);
        cx.mark(id);
    }

    fn close_requested(&mut self, cx: &mut Cx<Self>, _id: Id) {
        cx.quit();
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, _id: Id, ev: Pointer) {
        let mods = cx.modifiers();
        let e = self.fc.pointer(&self.text, ev, mods);
        self.handle(cx, e);
    }

    fn key(&mut self, cx: &mut Cx<Self>, k: Key) {
        let e = self.fc.key(k);
        self.handle(cx, e);
    }

    /// `key <name>` (down, up, enter, esc, backspace or a letter) for scripted shots.
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        use lite_ui::keys::code;
        let Some(name) = msg.strip_prefix("key ") else { return };
        let mut k = Key { code: 0, ch: None, letter: None, ctrl: false, shift: false, alt: false };
        match name {
            "down" => k.code = code::DOWN,
            "up" => k.code = code::UP,
            "enter" => k.code = code::ENTER,
            "esc" => k.code = code::ESC,
            "backspace" => k.code = code::BACKSPACE,
            s => {
                let c = s.chars().next().unwrap_or(' ');
                k.ch = Some(c);
                k.letter = Some(c);
            }
        }
        let e = self.fc.key(k);
        self.handle(cx, e);
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        let e = self.fc.tick();
        self.handle(cx, e);
    }

    fn animating(&self, _id: Id) -> bool {
        self.fc.animating()
    }
}

fn main() {
    let started = std::time::Instant::now();
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_else(|| "open".into());
    let start = args.next().map(PathBuf::from);
    let mut opts = match mode.as_str() {
        "multi" => Options::open(true),
        "save" => Options::save("Contacts.vcf").filter(Filter::new("vCard", &["vcf", "vcard"])),
        "folder" => Options::folder(),
        _ => Options::open(false).filter(Filter::new("Images", &["png", "jpg", "jpeg", "webp"])).filter(Filter::new("Documents", &["pdf", "md", "txt"])),
    };
    opts = opts.dates(|s| {
        let d = lite_ui::datepicker::Date::from_days(s.div_euclid(86_400));
        format!("{:04}-{:02}-{:02}", d.year, d.month, d.day)
    });
    if let Some(s) = start {
        opts = opts.start(s);
    }
    app::run("lite-filechooser-demo", move |cx: &mut Cx<Demo>| {
        let id = cx.open_window(WindowSpec { app_id: "lite-filechooser-demo", title: "File chooser".into(), size: (900, 600), min_size: (320, 400) });
        let timing = std::env::var_os("LITE_FC_TIMING").is_some();
        let t0 = std::time::Instant::now();
        let fc = FileChooser::open(opts);
        if timing {
            eprintln!("open {:.2} ms, {} entries", t0.elapsed().as_secs_f64() * 1e3, fc.entries().len());
        }
        Demo { id, text: Text::new(), fc, size: (0.0, 0.0), timing, started: Some(started) }
    });
}
