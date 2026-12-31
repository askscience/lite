//! The film being cut, as widgets of the board ([`crate::face`]): the picture and the
//! timeline have the window; the clip and its look come beside the clip that is touched,
//! the words and the export beside the picture. A tool that has grown holds the editor's
//! own panel.

use lite_ui::app::Cx;
use lite_ui::canvas::shade_down;
use lite_ui::loom::{Grow, Knot, Loom, Mark, Out, Pen, Place, Tile, AMBER, BLUE, GREEN, PINK, VIOLET};
use lite_ui::text::baseline;
use lite_ui::tiny_skia::Color;
use lite_ui::timeline::timecode;
use lite_ui::{i18n::t, inside, Weight, R};

use crate::editor::{Ed, Editor, Sec, Side, N};
use crate::{Capturer, Hit, View};

const VIEW: Place = [0.0, 0.0, 3.0, 2.4];
const LINE: Place = [0.0, 2.4, 5.0, 1.6];
const GROWN: Place = [3.0, 0.0, 2.0, 2.4];

pub const TILES: [Tile; 7] = [
    Tile::main("view", [0.0, 0.0, 5.0, 2.4], BLUE).grows(Grow::Places(&[("view", [0.0, 0.0, 5.0, 2.8]), ("line", [0.0, 2.8, 5.0, 1.2])])),
    Tile::tool("clip", [3.0, 0.0, 1.0, 1.2], AMBER).grows(Grow::Places(&[("clip", GROWN), ("view", VIEW), ("line", LINE)])),
    Tile::tool("look", [4.0, 0.0, 1.0, 1.2], PINK).grows(Grow::Places(&[("look", GROWN), ("view", VIEW), ("line", LINE)])),
    Tile::tool("title", [3.0, 1.2, 1.0, 1.2], VIOLET).filled().calm().grows(Grow::Places(&[("title", GROWN), ("view", VIEW), ("line", LINE)])),
    Tile::tool("out", [4.0, 1.2, 1.0, 1.2], GREEN).filled().grows(Grow::Places(&[("out", GROWN), ("view", VIEW), ("line", LINE)])),
    Tile::main("line", LINE, BLUE).grows(Grow::Places(&[("line", [0.0, 1.5, 3.8, 2.5]), ("media", [3.8, 0.0, 1.2, 4.0]), ("view", [0.0, 0.0, 2.0, 1.5]), ("clip", [2.0, 0.0, 0.9, 1.5]), ("look", [2.9, 0.0, 0.9, 1.5])])),
    Tile::tool("media", [0.0; 4], BLUE),
];

/// The room of the controls the editor draws itself: its timeline and one panel.
fn rooms(loom: &Loom<Hit>, e: &Editor, page: Side) -> (R, Option<(R, Side, Option<&'static [Sec]>)>) {
    // A panel has its own edges.
    let wide = |r: R| (r.0 - 8.0, r.1, r.2 + 16.0, r.3);
    let at = |id: &str, head: f32| loom.body(id, head).map(wide);
    let panel = match loom.grown() {
        Some("clip") => at("clip", 44.0).map(|r| (r, Side::Clip, Some(&[Sec::Clip, Sec::Audio, Sec::Trans][..]))),
        Some("look") => at("look", 44.0).map(|r| (r, Side::Clip, Some(&[Sec::Motion, Sec::Color, Sec::Effects][..]))),
        Some("title") if e.chosen_words() => at("title", 44.0).map(|r| (r, Side::Clip, None)),
        Some("title") => at("title", 88.0).map(|r| (r, page, None)),
        Some("line") => at("media", 40.0).map(|r| (r, Side::Media, None)),
        _ => None,
    };
    (loom.body("line", 46.0).unwrap_or_default(), panel)
}

impl Capturer {
    /// The film is being cut on the board.
    pub(crate) fn cutting(&self) -> bool {
        self.face.is_some() && self.view == View::Edit && self.editor.is_some()
    }

    pub(crate) fn lay_out_cut(&mut self) {
        let (Some(f), Some(e)) = (&mut self.face, &mut self.editor) else { return };
        e.on_board();
        f.loom.set(&TILES);
        f.loom.resize(self.w, self.h);
        let (line, panel) = rooms(&f.loom, e, f.page);
        f.live = [line, panel.map_or((0.0, 0.0, 0.0, 0.0), |p| p.0)];
        let view = f.loom.area("view").unwrap_or_default();
        e.lay_board(&self.text, view, line, f.loom.grown() == Some("line"), panel);
        let Some(b) = &e.board else { return };
        let mut v = vec![Knot { name: t("plugin.capture.title").into(), hue: BLUE }];
        v.extend(b.steps.iter().map(|s| Knot { name: s.name.clone(), hue: s.hue }));
        let at = b.cur + 1;
        f.loom.knots(v, at);
    }

    /// What was touched on a widget of the film; false: it is none of the editor's.
    pub(crate) fn cut_out(&mut self, cx: &mut Cx<Self>, out: &Out<Hit>) -> bool {
        let (h, part, done, press) = match out {
            Out::Press(Hit::Ed(h), at) => (*h, at.0, false, true),
            Out::Drag(Hit::Ed(h), at, done) => (*h, at.0, *done, false),
            Out::Go(0) => {
                self.show(cx, View::Record);
                self.relayout(cx);
                return true;
            }
            Out::Go(i) => {
                if let Some(e) = &mut self.editor {
                    e.go_step(i - 1);
                }
                self.edited(cx);
                return true;
            }
            _ => return false,
        };
        let Some(e) = &mut self.editor else { return true };
        match h {
            Ed::Num(_) if done => e.release(0.0, 0.0),
            Ed::Num(n) => e.slide_part(n, part),
            Ed::SpeedAt => e.slide_speed(part, done, &self.text),
            _ if !press => return true,
            _ => {
                if let (Some(f), Ed::Side(s)) = (&mut self.face, h) {
                    f.page = s;
                }
                self.press_editor(cx, h, 0.0, 0.0);
                if let (Some(f), Ed::Caption) = (&mut self.face, h) {
                    f.loom.grow(Some("title"));
                }
                self.relayout(cx);
                return true;
            }
        }
        self.edited(cx);
        true
    }

    /// Over the timeline or a panel: the pointer is the editor's.
    pub(crate) fn on_live(&self, x: f32, y: f32) -> bool {
        self.cutting() && self.face.as_ref().is_some_and(|f| !f.loom.growing() && f.live.iter().any(|r| inside(*r, x, y)))
    }

    pub(crate) fn draw_cut(&self, id: &str, p: &mut Pen<Hit>, page: Side, live: &[R; 2]) {
        let Some(e) = &self.editor else { return };
        let fx = |k: Ed| self.fx.get(Hit::Ed(k));
        let panel = |p: &mut Pen<Hit>| {
            let r = live[1];
            p.window(|cv, text| lite_ui::canvas::clipped(cv, r, |cv| e.paint_side(cv, text, &fx)));
        };
        match id {
            "view" => draw_view(e, p),
            "line" => {
                p.title(t("lite.capture.timeline"), "");
                if p.big {
                    draw_tools(e, p);
                }
                p.window(|cv, text| e.paint_timeline(cv, text, &fx));
            }
            "clip" => {
                if p.big {
                    p.title(t("plugin.capture.insp.clip"), "");
                    return panel(p);
                }
                draw_clip(e, p);
            }
            "look" => {
                p.title(t("plugin.capture.insp.color"), "");
                if p.big {
                    return panel(p);
                }
                let numbers = [N::Brightness, N::Saturation, N::Temperature];
                match e.chosen_clip() {
                    Some((_, _, true, _)) => {
                        for n in numbers {
                            if let Some((name, value, at)) = e.number_now(n) {
                                p.slider(name, &value, at, Hit::Ed(Ed::Num(n)));
                            }
                        }
                    }
                    _ => p.words(t("plugin.capture.editor.noSelection"), 16.0, p.pad),
                }
            }
            "title" => draw_words(e, p, page, panel),
            "media" => {
                p.title(t("plugin.capture.editor.media"), "");
                panel(p);
            }
            _ => draw_out(e, p),
        }
    }
}

fn draw_view(e: &Editor, p: &mut Pen<Hit>) {
    p.hit((0.0, if p.big { 46.0 } else { 0.0 }, p.w, p.h), t("lite.capture.timeline"), false, Hit::Stage);
    p.window(|cv, text| e.paint_stage(cv, text));
    if e.p.duration() <= 0.0 {
        p.button(t("plugin.capture.editor.import"), false, Hit::Ed(Ed::Import));
        return;
    }
    shade_down(p.cv, (0.0, p.h - 96.0, p.w, 96.0), 0.0, 0.0, Color::BLACK, 0.7, 1.0);
    let cy = p.h - 44.0;
    let base = baseline(cy - 12.0, 24.0, 17.0);
    let time = format!("{} / {}", timecode(e.player.time(), 1), timecode(e.p.duration(), 0));
    p.text.draw_fit(p.cv, &time, 20.0, base, 17.0, Weight::Medium, Color::WHITE, p.w * 0.4);
    // On the picture the marks are light in every look.
    let own = p.skin;
    (p.skin.accent, p.skin.on) = (Color::WHITE, lite_ui::loom::hex(0x131418));
    let mut x = p.w - 48.0;
    let (mark, name) = if e.player.playing() { (Mark::Pause, "plugin.capture.action.pause") } else { (Mark::Play, "plugin.capture.editor.play") };
    p.round_at((x, cy), 24.0, mark, t(name), Hit::Ed(Ed::Play));
    x -= 24.0 + 10.0 + 17.0;
    for (icon, name, k) in [("ui/skip-next", "plugin.capture.editor.nextEdit", Ed::Next), ("ui/skip-previous", "plugin.capture.editor.prevEdit", Ed::Prev)] {
        p.round_at((x, cy), 17.0, Mark::Icon(icon), t(name), Hit::Ed(k));
        x -= 42.0;
    }
    if p.big {
        for (icon, name, k) in [("ui/ramp-right", "plugin.capture.editor.markOut", Ed::MarkOut), ("ui/ramp-left", "plugin.capture.editor.markIn", Ed::MarkIn)] {
            p.round_at((x, cy), 17.0, Mark::Icon(icon), t(name), Hit::Ed(k));
            x -= 42.0;
        }
        if let Some(r) = e.range_label() {
            p.round_at((x, cy), 17.0, Mark::Icon("ui/close"), t("plugin.capture.editor.clearRange"), Hit::Ed(Ed::ClearRange));
            p.text.draw_right(p.cv, &r, x - 28.0, base, 15.0, Weight::Regular, Color::WHITE);
        }
    }
    p.skin = own;
}

/// The tools of the timeline beside its name.
fn draw_tools(e: &Editor, p: &mut Pen<Hit>) {
    let mut x = p.w - p.pad - 15.0;
    let list: Vec<_> = e.tools();
    for (k, icon, name, on) in list.into_iter().rev() {
        let own = p.skin;
        if !on {
            (p.skin.accent, p.skin.on) = (p.skin.line, p.skin.ink);
        }
        p.round_at((x, 25.0), 15.0, Mark::Icon(icon), name, Hit::Ed(k));
        p.skin = own;
        x -= 36.0;
    }
}

fn draw_clip(e: &Editor, p: &mut Pen<Hit>) {
    let Some((name, long, _, speed)) = e.chosen_clip() else {
        p.title(t("plugin.capture.insp.clip"), "");
        p.words(t("plugin.capture.editor.noSelection"), 16.0, p.pad + 40.0);
        p.chips(&[(t("plugin.capture.editor.import"), false, Hit::Ed(Ed::Import))], true);
        return;
    };
    p.title(name.rsplit_once('.').map_or(name.as_str(), |n| n.0), &format!("{long:.1} s"));
    if let Some((value, at)) = speed {
        p.slider(t("plugin.capture.editor.speed"), &value, at, Hit::Ed(Ed::SpeedAt));
    }
    let r = 15.0;
    if p.y + 36.0 <= p.h - p.pad - 2.0 * r {
        if let Some((name, value, at)) = e.number_now(N::Volume) {
            p.slider(name, &value, at, Hit::Ed(Ed::Num(N::Volume)));
        }
    }
    let mut x = p.pad + r;
    for (icon, name, k) in [("ui/scissors", "plugin.capture.editor.split", Ed::Split), ("ui/copy", "plugin.capture.insp.duplicate", Ed::Duplicate), ("ui/trash", "plugin.capture.editor.delete", Ed::Delete)] {
        let own = p.skin;
        (p.skin.accent, p.skin.on) = (p.skin.line, p.skin.ink);
        p.round_at((x, p.h - p.pad - r), r, Mark::Icon(icon), t(name), Hit::Ed(k));
        p.skin = own;
        x += 2.0 * r + 8.0;
    }
}

/// The captions, the transcript and what the assistant proposes.
fn draw_words(e: &Editor, p: &mut Pen<Hit>, page: Side, panel: impl Fn(&mut Pen<Hit>)) {
    let waiting = e.p.proposals.len();
    if p.big {
        p.title(t(if e.chosen_words() { "plugin.capture.editor.caption" } else { "plugin.capture.editor.text" }), "");
        if !e.chosen_words() {
            let chips = [(t("plugin.capture.editor.text"), page == Side::Text, Hit::Ed(Ed::Side(Side::Text))), (t("plugin.capture.editor.ai"), page == Side::Ai, Hit::Ed(Ed::Side(Side::Ai))), (t("plugin.capture.editor.addCaption"), false, Hit::Ed(Ed::Caption))];
            p.chips(&chips, false);
        }
        return panel(p);
    }
    if waiting > 0 {
        p.title(t("plugin.capture.ai.proposals"), &waiting.to_string());
        return p.words(&e.p.proposals[0].summary, 17.0, p.pad);
    }
    p.title(t("lite.capture.track.captions"), &e.p.captions.len().to_string());
    if let Some(s) = e.caption_now() {
        p.words(s, 18.0, p.pad + 40.0);
    }
    p.chips(&[(t("plugin.capture.editor.addCaption"), true, Hit::Ed(Ed::Caption))], true);
}

fn draw_out(e: &Editor, p: &mut Pen<Hit>) {
    let going = e.exported();
    p.title(t("plugin.capture.export.label"), &format!("{} \u{00d7} {}", e.p.width, e.p.height));
    p.number(&going.map_or_else(|| timecode(e.p.duration(), 0), |f| format!("{}%", (f * 100.0) as i32)));
    if going.is_some() {
        p.button(t("plugin.capture.cancel"), true, Hit::Ed(Ed::Export));
        return;
    }
    if p.big {
        for (i, name) in e.presets() {
            p.choice(name, "", false, Hit::Ed(Ed::Preset(i)));
        }
        return;
    }
    if e.p.duration() > 0.0 {
        p.button(t("plugin.capture.export.label"), true, Hit::Ed(Ed::Preset(0)));
    }
}
