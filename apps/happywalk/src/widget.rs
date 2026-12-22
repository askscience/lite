//! `lite-happywalk --widgets`: the desktop widget "play" (LiteAura's
//! `widget.js`): the market square full bleed, the next case and the play
//! button; at 4x2 also the town's name and three numbers. Everything comes from
//! the kept game ([`crate::save`]), read at start, on `refresh` and every half
//! minute. No game and no GPU: this path never touches Bevy.

use std::time::{Duration, Instant};

use lite_core::widgets::{self as dw, Host};
use lite_ui::app::{self, App, Cx, Id, Pointer, BTN_LEFT};
use lite_ui::canvas::{fill_circle, paint, round_corners};
use lite_ui::tiny_skia::{Color, GradientStop, LinearGradient, Pixmap, PixmapPaint, Point, Rect, SpreadMode, Transform};
use lite_ui::{i18n, icon, resvg, rgba, theme, Canvas, Text, Weight};
use serde_json::Value;

use crate::save::{self, Save};
use crate::APP;

const REFRESH: Duration = Duration::from_secs(30);
/// LiteAura's `widget-art.webp` (the market square), wrapped in an SVG so that
/// resvg, which lite-ui already has, decodes it.
static ART: &str = include_str!("../assets/widget-art.svg");

fn w(key: &str) -> &'static str {
    i18n::tn("plugin.happywalk.widget", key)
}

#[derive(Clone, PartialEq, Default)]
struct Kept {
    city: String,
    case: u64,
    solved: u64,
    failed: u64,
    money: u64,
}

impl Kept {
    fn load() -> Kept {
        let s = Save::user();
        let n = |k: &str| s.get(save::PROGRESS).and_then(|p| p.get(k)).and_then(Value::as_u64).unwrap_or(0);
        Kept { city: s.text(save::CITY).trim().to_string(), case: n("case"), solved: n("solved"), failed: n("failed"), money: n("money") }
    }

    fn started(&self) -> bool {
        self.case + self.solved + self.failed > 0
    }

    /// The level of the next case: one up every two solved (`mystery.rs`).
    fn level(&self) -> u64 {
        (1 + self.solved / 2).min(8)
    }
}

struct Widgets {
    host: Host,
    kept: Kept,
    text: Text,
    /// The picture at a card's device size, with its shade.
    art: Vec<((u32, u32), Pixmap)>,
    next: Instant,
    hover: Option<Id>,
}

impl Widgets {
    fn reload(&mut self, cx: &mut Cx<Self>) {
        self.next = Instant::now() + REFRESH;
        let kept = Kept::load();
        if kept != self.kept {
            self.kept = kept;
            for (id, _) in &self.host.shown {
                cx.mark(*id);
            }
        }
    }

    fn art(&mut self, size: (u32, u32)) -> Option<Pixmap> {
        if let Some((_, p)) = self.art.iter().find(|(s, _)| *s == size) {
            return Some(p.clone());
        }
        let full = cover(size)?;
        self.art.push((size, full.clone()));
        Some(full)
    }
}

/// The picture covering `size` device pixels, its edges cut.
fn cover(size: (u32, u32)) -> Option<Pixmap> {
    let tree = resvg::usvg::Tree::from_str(ART, &resvg::usvg::Options::default()).ok()?;
    let mut pm = Pixmap::new(size.0, size.1)?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let k = (size.0 as f32 / w).max(size.1 as f32 / h);
    let t = Transform::from_scale(k, k).post_translate((size.0 as f32 - w * k) / 2.0, (size.1 as f32 - h * k) / 2.0);
    resvg::render(&tree, t, &mut pm.as_mut());
    Some(pm)
}

impl App for Widgets {
    fn paint(&mut self, id: Id, cv: &mut Canvas) {
        let Some(wide) = self.host.item(id).map(|i| i.w >= 4) else { return };
        let card = dw::paint_card(cv, cv.width() as f32, cv.height() as f32);
        let s = cv.scale();
        let size = ((card.2 * s).round() as u32, (card.3 * s).round() as u32);
        let Some(mut pm) = self.art(size).or_else(|| Pixmap::new(size.0, size.1)) else { return };
        {
            let mut c = Canvas::scaled(pm.as_mut(), 0, 0, card.2 as u32, card.3 as u32, s);
            self.over_art(&mut c, card.2, card.3, wide, self.hover == Some(id));
        }
        round_corners(&mut pm, theme::current().num("widget.radius") * s);
        cv.draw_device_pixmap(card.0, card.1, pm.as_ref(), &PixmapPaint::default());
    }

    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {
        let over = match ev {
            Pointer::Leave => None,
            Pointer::Press { button: BTN_LEFT, .. } => {
                dw::open_app(APP, None);
                return;
            }
            _ => Some(id),
        };
        if over != self.hover {
            for i in [over, self.hover].into_iter().flatten() {
                cx.mark(i);
            }
            self.hover = over;
        }
    }

    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "reload" => {
                for id in self.host.sync(cx, APP) {
                    cx.mark(id);
                }
                if self.host.shown.is_empty() {
                    cx.quit();
                }
            }
            "refresh" => self.reload(cx),
            _ => {}
        }
    }

    fn tick(&mut self, cx: &mut Cx<Self>) {
        if Instant::now() >= self.next {
            self.reload(cx);
        }
    }

    fn wake_in(&self) -> Option<Duration> {
        Some(self.next.saturating_duration_since(Instant::now()))
    }
}

impl Widgets {
    /// The words and the button over the picture.
    fn over_art(&mut self, cv: &mut Canvas, width: f32, height: f32, wide: bool, hover: bool) {
        let shade = |at: f32, a: f32| GradientStop::new(at, Color::from_rgba(0.08, 0.08, 0.16, a).unwrap_or(Color::BLACK));
        let stops = vec![shade(0.0, 0.0), shade(0.6, 0.62), shade(1.0, 0.72)];
        let (from, to) = (Point::from_xy(0.0, height * 0.35), Point::from_xy(0.0, height));
        if let (Some(g), Some(r)) = (LinearGradient::new(from, to, stops, SpreadMode::Pad, Transform::identity()), Rect::from_xywh(0.0, 0.0, width, height)) {
            let mut p = paint(Color::BLACK);
            p.shader = g;
            cv.fill_rect(r, &p, Transform::identity(), None);
        }
        let white = |a: f32| rgba(255, 255, 255, a);
        let k = self.kept.clone();
        let line = if !k.started() {
            w("firstCase").to_string()
        } else if wide && !k.city.is_empty() {
            i18n::tf("plugin.happywalk.widget.inCity", &[("city", &k.city)])
        } else {
            i18n::tf("plugin.happywalk.widget.nextCase", &[("n", &(k.case + 1).to_string())])
        };
        let side = if wide { 52.0 } else { 44.0 };
        let (bx, by) = (width - 12.0 - side / 2.0, height - 12.0 - side / 2.0);
        let max = width - 14.0 - side - 22.0;
        let stats = wide && k.started();
        let mut y = height - if stats { 19.0 + theme::line(21.0) + theme::line(14.0) } else { 18.0 };
        self.text.draw_fit(cv, w("title"), 14.0, y - theme::line(18.0), if wide { 19.0 } else { 14.5 }, Weight::Medium, white(1.0), max);
        self.text.draw_fit(cv, &line, 14.0, y, 12.5, Weight::Regular, white(0.88), max);
        if stats {
            y += theme::line(21.0);
            let mut x = 14.0;
            for (value, label) in [(k.solved.to_string(), w("solved")), (k.level().to_string(), w("level")), (format!("{} \u{20ac}", k.money), w("earned"))] {
                let wide = self.text.width(&value, 15.0, Weight::Medium).max(self.text.width(label, 11.0, Weight::Regular));
                if x + wide > 14.0 + max {
                    break;
                }
                self.text.draw(cv, &value, x, y, 15.0, Weight::Medium, white(1.0));
                self.text.draw(cv, label, x, y + theme::line(14.0), 11.0, Weight::Regular, white(0.78));
                x += wide + 18.0;
            }
        }
        let t = theme::current();
        let r = side / 2.0 * if hover { 1.05 } else { 1.0 };
        fill_circle(cv, bx, by + 2.0, r + 2.0, rgba(0, 0, 0, 0.25));
        fill_circle(cv, bx, by, r, t.color("palette.accent"));
        icon::draw(cv, "ui/play", bx + 1.0, by, side * 0.42, t.color("control.button_text"));
    }
}

pub fn run() {
    lite_core::theme::init();
    i18n::load(APP, include_str!("../i18n/en.json"));
    app::run(&dw::bus_name(APP), |cx: &mut Cx<Widgets>| {
        let mut a = Widgets { host: Host::default(), kept: Kept::load(), text: Text::new(), art: Vec::new(), next: Instant::now() + REFRESH, hover: None };
        a.host.sync(cx, APP);
        if a.host.shown.is_empty() {
            cx.quit();
        }
        a
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_picture_covers_the_card() {
        let pm = super::cover((400, 180)).unwrap();
        assert!(pm.pixels().iter().all(|p| p.alpha() == 255));
        assert!(pm.pixels().iter().any(|p| p.red() != pm.pixels()[0].red()));
    }
}
