//! `lite-touchbar shots FOLDER`: the bar's rows with made-up content, as pictures of the
//! panel's own size. For the documentation and for looking at a change without a Mac.

use std::rc::Rc;

use lite_ui::color::of_name;
use lite_ui::hosted::Hosted;
use lite_ui::tiny_skia::{IntSize, Pixmap};
use lite_ui::Text;

use crate::view::{paint, Battery, Control, Layout, Level, Mode, Slot, State, Track, COVER, H};

const PANEL: (f32, f32) = (2008.0, 60.0);

fn slot(id: &str, running: bool, focused: bool) -> Slot {
    Slot { name: id.into(), glyph: Some(format!("apps/{id}")), app: None, running, focused }
}

fn control(label: &str, icon: &str) -> Control {
    Control { label: label.into(), icon: (!icon.is_empty()).then(|| icon.into()), ..Control::default() }
}

fn home(focused: &str) -> State {
    let mut s = State { clock: "21:47".into(), sound: Some((0.62, false)), screen: Some(0.7), battery: Some(Battery { percent: 84, charging: false, icon: "hud/battery-3", low: false }), ..State::default() };
    s.apps = ["files", "browser", "mail", "music", "studio", "word", "photos", "terminal"].map(|a| slot(a, ["files", "music", "browser"].contains(&a) || a == focused, a == focused)).into();
    s.hue = Some(of_name(focused, 0.78));
    for i in 0..60 {
        s.assistant.tick(i as f64 * 60.0);
    }
    s
}

fn song(cover: Option<Rc<Pixmap>>) -> Track {
    Track { title: "Night Drive".into(), artist: "Neon Coast".into(), playing: true, cover, time: Some((96.0, 238.0)) }
}

pub fn shots(to: &str) {
    let cover = std::env::var("LITE_TOUCHBAR_COVER").ok().and_then(|p| lite_ui::image::cover_file(std::path::Path::new(&p), 2 * COVER as u32, 2 * COVER as u32, 0.5)).map(|mut p| {
        lite_ui::canvas::round_corners(&mut p, 10.0);
        Rc::new(p)
    });
    let mut files = home("files");
    files.controls = vec![control("New folder", "ui/folder-plus"), control("Search", "ui/search"), Control { on: true, ..control("Grid", "ui/grid") }, control("List", "ui/list")];
    files.track = Some(song(cover.clone()));
    let mut studio = home("studio");
    studio.controls = vec![
        Control { main: true, ..control("Play", "ui/play") },
        control("Record", "ui/record"),
        Control { on: true, ..control("Loop", "ui/loop") },
        control("Metronome", "ui/metronome"),
        control("Undo", "ui/undo"),
        control("Save", "ui/save"),
    ];
    let mut sound = home("files");
    sound.mode = Mode::Slide(Level::Sound);
    let mut light = home("files");
    light.mode = Mode::Slide(Level::Screen);
    let mut player = home("music");
    player.track = Some(song(cover));
    player.mode = Mode::Player;
    let mut keys = home("files");
    keys.mode = Mode::Keys;
    let mut text = Text::new();
    for (name, s) in [("files", files), ("studio", studio), ("player", player), ("sound", sound), ("light", light), ("fn", keys)] {
        let mut h = Hosted::new();
        h.resize((PANEL.0 / 2.0) as u32, H as u32, 2.0);
        let l = Layout::of(&s, &text, PANEL.0 / 2.0);
        h.paint((0.0, 0.0, PANEL.0 / 2.0, H), |cv| paint(cv, &mut text, &s, &l));
        let (w, dh) = h.device_size();
        let file = format!("{to}/{name}.png");
        let done = IntSize::from_wh(w, dh).and_then(|size| Pixmap::from_vec(h.data().to_vec(), size)).map(|p| p.save_png(&file));
        println!("{file}: {}", if matches!(done, Some(Ok(()))) { "ok" } else { "not written" });
    }
}
