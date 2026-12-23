//! The conversation laid out for drawing: one block per row the user sees
//! (questions, answers with their folded thinking, tool cards, approval and ask
//! cards, errors), measured once and kept, so a repaint only draws. A new row or
//! an answered card lays out again from that row on; the rows above keep their
//! blocks.

use std::collections::HashSet;

use lite_core::theme::c;
use lite_ui::button::{ButtonKind, IconButton};
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::chat::{self, AskOption, AskSpec, AskView, ToolCardSpec, ToolCardView};
use lite_ui::field::TextField;
use lite_ui::text::{self, Text, Weight};
use lite_ui::{i18n, Canvas, R};
use serde_json::Value;

use crate::md;
use crate::store::{Kind, Row};

/// Space between blocks.
pub const GAP: f32 = 10.0;
/// Padding inside a bubble.
pub const BPAD: f32 = 10.0;
pub const SIZE: f32 = 14.0;
pub const LH: f32 = 20.0;
/// Where a user bubble may reach, as a share of the width.
const USER_SHARE: f32 = 0.82;

/// What the pointer can press.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Hit {
    Close,
    Detach,
    History,
    Think,
    New,
    Settings,
    Send,
    Stop,
    Model,
    Configure,
    /// Copy the answer of row `.0`.
    Copy(u32),
    /// Link `.1` of the answer of row `.0`.
    Link(u32, u16),
    /// The thinking fold of row `.0` (`u32::MAX`: the live one).
    Fold(u32),
    /// The ↗ of the tool card of row `.0`.
    Open(u32),
    /// Button `.1` of the ask card of row `.0`.
    AskButton(u32, u8),
    AskOption(u32, u8),
    AskField(u32),
    MenuRow(u16),
    Form(lite_ui::dialog::FormPart),
    HistoryClose,
    HistoryBack,
    HistoryRow(u16),
    HistoryTrash(u16),
    HistoryNew,
    HistoryContinue,
    ConfirmOk,
    ConfirmCancel,
    /// A card that takes presses and does nothing with them.
    Block,
}

/// An answer laid out for drawing.
#[derive(Debug, Default)]
pub struct Md {
    pub lines: Vec<md::Line>,
    pub height: f32,
    pub links: Vec<String>,
}

pub fn md_layout(text: &Text, src: &str, w: f32) -> Md {
    let doc = md::parse(src);
    let mut m = |s: &str, size: f32, wt: Weight| text.width(s, size, wt);
    let (lines, height) = md::layout(&doc, w, &mut m);
    Md { lines, height: height.max(lite_ui::theme::line(md::LH)), links: doc.links }
}

/// The index of the first line that differs between two layouts of the same
/// growing text (for damage while an answer streams).
pub fn first_change(a: &Md, b: &Md) -> usize {
    a.lines
        .iter()
        .zip(&b.lines)
        .position(|(x, y)| x.y != y.y || x.frags.len() != y.frags.len() || x.frags.iter().zip(&y.frags).any(|(f, g)| f.text != g.text || f.x != g.x || f.dy != g.dy))
        .unwrap_or(a.lines.len().min(b.lines.len()))
}

/// Draws a laid-out answer with its corner at (ox, oy); only lines inside the
/// vertical `clip` are drawn. Links report their rectangles to `link`.
#[allow(clippy::too_many_arguments)]
pub fn md_paint(cv: &mut Canvas, text: &mut Text, a: &Md, ox: f32, oy: f32, maxw: f32, clip: (f32, f32), mut link: impl FnMut(R, u16)) {
    let fg = c("chat.text");
    let dim = c("palette.muted");
    let code_c = c("chat.code_text");
    for line in &a.lines {
        let ly = oy + line.y;
        if ly + line.h < clip.0 || ly > clip.1 || !cv.visible(ox - 20.0, ly, maxw + 20.0, line.h) {
            continue;
        }
        for q in 0..line.quote {
            fill_rect(cv, ox + q as f32 * 14.0 + 1.0, ly, 3.0, line.h, c("chat.quote_bar"));
        }
        let in_code = matches!(line.deco, md::Deco::Code { .. });
        match line.deco {
            md::Deco::Code { first, last, x } => {
                let top = if first { 2.0 } else { 0.0 };
                let bot = if last { 2.0 } else { 0.0 };
                fill_rect(cv, ox + x, ly + top, maxw - x, line.h - top - bot, c("chat.code_background"));
            }
            md::Deco::Rule { x } => fill_rect(cv, ox + x, ly + 7.0, maxw - x, 1.0, c("chat.rule")),
            md::Deco::Table { top, head, x, w } => {
                if head {
                    fill_rect(cv, ox + x, ly, w, line.h, c("chat.table_header"));
                }
                if top {
                    fill_rect(cv, ox + x, ly, w, 1.0, c("chat.table_line"));
                }
            }
            md::Deco::None => {}
        }
        if let Some(mk) = &line.marker {
            text.draw(cv, &mk.text, ox + mk.x, ly + line.base, md::SIZE, Weight::Regular, dim);
        }
        for f in &line.frags {
            let st = f.style;
            let size = st.size();
            let (fx, base) = (ox + f.x, ly + line.base + f.dy);
            if st.rule {
                fill_rect(cv, fx, base, f.w, 1.0, fg);
                continue;
            }
            if st.mono && !in_code {
                fill_rrect(cv, fx - 3.0, ly + 2.0, f.w + 6.0, line.h - 4.0, 4.0, c("chat.inline_code"));
            }
            let color = if st.link.is_some() {
                c("chat.link")
            } else if st.dim {
                dim
            } else if st.mono {
                code_c
            } else {
                fg
            };
            text.draw(cv, &f.text, fx, base, size, st.weight(), color);
            if st.strike {
                fill_rect(cv, fx, base - size * 0.3, f.w, 1.2, color);
            }
            if let Some(li) = st.link {
                fill_rect(cv, fx, base + 2.0, f.w, 1.0, c("chat.link_underline"));
                link((fx, ly, f.w, line.h), li);
            }
        }
    }
}

/// "page_count" → "Page count" (LiteAura's humanKey).
pub fn human_key(key: &str) -> String {
    let s = key.replace(['_', '-'], " ");
    let s = s.trim();
    let mut ch = s.chars();
    match ch.next() {
        Some(f) => f.to_uppercase().chain(ch).collect(),
        None => String::new(),
    }
}

/// The status word of a tool by the verb its name ends with (LiteAura's
/// document card verbs), else the verb itself, readable.
/// The verb of a tool's action (`notes_create` → `create`) and the rest after the app.
fn tool_verb<'a>(action: &'a str, app: &str) -> (&'a str, &'a str) {
    let rest = action.strip_prefix(app.trim_start_matches("lite-")).map(|r| r.trim_start_matches('_')).unwrap_or_else(|| action.split_once('_').map(|(_, r)| r).unwrap_or(action));
    (rest.rsplit('_').next().unwrap_or(rest), rest)
}

fn tool_status(action: &str, app: &str) -> String {
    let (verb, rest) = tool_verb(action, app);
    let key = match verb {
        "create" | "add" | "new" => "lite.chat.tool.created",
        "write" | "append" => "lite.chat.tool.written",
        "edit" | "update" | "set" | "rename" | "toggle" | "complete" => "lite.chat.tool.edited",
        "delete" | "remove" => "lite.chat.tool.deleted",
        "trash" => "lite.chat.tool.trashed",
        "read" | "get" | "show" | "open" => "lite.chat.tool.read",
        "save" => "lite.chat.tool.saved",
        "move" => "lite.chat.tool.moved",
        "restore" => "lite.chat.tool.restored",
        "search" | "find" | "list" => "lite.chat.tool.search",
        _ => return human_key(rest),
    };
    i18n::t(key).to_string()
}

/// A tool card's look, from its record.
#[derive(Debug, Default)]
pub struct ToolLook {
    pub icon: String,
    pub label: String,
    pub app: String,
    pub error: Option<String>,
    pub fields: Vec<(String, String)>,
}

pub fn tool_look(d: &Value) -> ToolLook {
    let s = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let (action, app) = (s("action"), s("app"));
    let app_label = Some(s("app_label")).filter(|l| !l.is_empty()).unwrap_or_else(|| human_key(&app));
    let ok = d.get("ok").and_then(Value::as_bool).unwrap_or(true);
    let status = if ok { tool_status(&action, &app) } else { i18n::t("lite.chat.tool.failed").to_string() };
    let label = if status.is_empty() { app_label.clone() } else { format!("{app_label} · {status}") };
    let error = (!ok).then(|| Some(s("error")).filter(|e| !e.is_empty()).unwrap_or_else(|| i18n::t("lite.chat.tool.failed_body").to_string()));
    let yes_no = |v: &str| match v {
        "true" => i18n::t("lite.chat.tool.yes").to_string(),
        "false" => i18n::t("lite.chat.tool.no").to_string(),
        _ => v.to_string(),
    };
    let mut raw: Vec<(&str, &str)> = d
        .get("fields")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|p| Some((p.get(0)?.as_str()?, p.get(1)?.as_str()?))).collect())
        .unwrap_or_default();
    let mut label = label;
    // A search says how many it found, in its title.
    if ok && matches!(tool_verb(&action, &app).0, "search" | "find" | "list") {
        let count = raw.iter().position(|(k, v)| (*k == "count" || *k == "total" || raw.len() == 1) && v.parse::<u64>().is_ok());
        if let Some(i) = count {
            let (_, n) = raw.remove(i);
            label = format!("{app_label} · {}", i18n::tp("lite.chat.tool.found", n.parse().unwrap_or(0), &[]));
        }
    }
    let fields = raw.into_iter().map(|(k, v)| (human_key(k), yes_no(v))).collect();
    ToolLook { icon: s("icon"), label, app, error, fields }
}

/// The identity of a tool card, for folding identical calls into one.
fn tool_key(d: &Value) -> String {
    format!("{}\u{1f}{}\u{1f}{}", d["action"], d["params"], d["ok"])
}

/// An ask card's content, owned (the spec borrows from it).
#[derive(Debug, Default)]
pub struct AskLook {
    pub kind: String,
    pub icon: &'static str,
    pub title: String,
    pub text: String,
    pub code: String,
    pub steps: Vec<String>,
    /// label, hint, enabled
    pub options: Vec<(String, String, bool)>,
    pub rows: bool,
    pub field: bool,
    pub secret: bool,
    pub buttons: Vec<(String, ButtonKind)>,
    pub outcome: Option<(String, bool)>,
    /// An approval for a server the user added.
    pub foreign: bool,
}

pub fn ask_look(d: &Value) -> AskLook {
    let s = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let t = |k: &str| i18n::t(k).to_string();
    let kind = s("kind");
    let mut a = AskLook {
        text: s("text"),
        code: s("code"),
        steps: d.get("steps").and_then(Value::as_array).map(|v| v.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default(),
        options: d
            .get("options")
            .and_then(Value::as_array)
            .map(|v| {
                v.iter()
                    .map(|o| (o["label"].as_str().unwrap_or("").to_string(), o["hint"].as_str().unwrap_or("").to_string(), o["available"].as_bool().unwrap_or(true)))
                    .collect()
            })
            .unwrap_or_default(),
        secret: d.get("secret").and_then(Value::as_bool).unwrap_or(false),
        foreign: d.get("foreign").and_then(Value::as_bool).unwrap_or(false),
        outcome: d.get("outcome").filter(|o| o.is_object()).map(|o| (o["label"].as_str().unwrap_or("").to_string(), o["ok"].as_bool().unwrap_or(false))),
        ..Default::default()
    };
    let allow_text = d.get("allow_text").and_then(Value::as_bool).unwrap_or(false);
    match kind.as_str() {
        "approval" => {
            a.icon = "ui/shield";
            a.title = t("lite.chat.approval.title");
            let app = s("app");
            if !app.is_empty() {
                a.title = format!("{} · {app}", a.title);
            }
            a.buttons = vec![
                (t("lite.chat.approval.deny"), ButtonKind::Ghost),
                (t(if a.foreign { "lite.chat.approval.allow_tool" } else { "lite.chat.approval.allow_chat" }), ButtonKind::Secondary),
                (t("lite.chat.approval.allow"), ButtonKind::Primary),
            ];
        }
        "plan" => {
            a.icon = "ui/list-ordered";
            a.title = Some(s("title")).filter(|x| !x.is_empty()).unwrap_or_else(|| t("lite.chat.plan.title"));
            a.field = true;
            a.buttons = vec![
                (t("lite.chat.plan.cancel"), ButtonKind::Ghost),
                (t("lite.chat.plan.changes"), ButtonKind::Secondary),
                (t("lite.chat.plan.approve"), ButtonKind::Primary),
            ];
        }
        "choice" => {
            a.icon = "ui/puzzle";
            a.title = t("lite.chat.ask.choice");
            a.rows = true;
        }
        _ => {
            a.icon = "ui/message-circle";
            a.title = t("lite.chat.ask.question");
            a.field = allow_text || a.options.is_empty();
            if a.field {
                a.buttons = vec![(t("lite.chat.ask.send"), ButtonKind::Primary)];
            }
        }
    }
    a.kind = kind;
    a
}

impl AskLook {
    /// The spec of the card; `opts` and `buttons` are scratch lists the spec borrows.
    pub fn spec<'a>(&'a self, opts: &'a mut Vec<AskOption<'a>>, buttons: &'a mut Vec<(&'a str, ButtonKind)>) -> AskSpec<'a> {
        opts.clear();
        opts.extend(self.options.iter().map(|(l, h, e)| AskOption { label: l, hint: h, badge: "", enabled: *e }));
        buttons.clear();
        buttons.extend(self.buttons.iter().map(|(l, k)| (l.as_str(), *k)));
        AskSpec {
            icon: self.icon,
            title: &self.title,
            text: &self.text,
            code: &self.code,
            steps: &self.steps,
            options: opts,
            rows: self.rows,
            field: self.field,
            buttons,
            outcome: self.outcome.as_ref().map(|(l, ok)| (l.as_str(), *ok)),
        }
    }
}

pub enum Body {
    User { lines: Vec<(usize, usize)>, w: f32 },
    Answer { md: Md, stopped: bool },
    Error { lines: Vec<(usize, usize)> },
    Tool { view: ToolCardView, look: ToolLook, repeat: u32 },
    Ask { view: AskView, look: AskLook },
}

/// The folded thinking above an answer.
pub struct Fold {
    pub open: bool,
    pub lines: Vec<(usize, usize)>,
}

pub struct Block {
    /// The row it shows (the first of folded identical tool cards).
    pub row: usize,
    /// The rows it stands for.
    pub rows: usize,
    pub y: f32,
    pub h: f32,
    pub fold: Option<Fold>,
    pub body: Body,
}

impl Block {
    fn fold_h(&self) -> f32 {
        match &self.fold {
            None => 0.0,
            Some(f) if f.open => chat::FOLD_H + chat::fold_body_height(f.lines.len()) + 4.0,
            Some(_) => chat::FOLD_H + 4.0,
        }
    }
}

/// The conversation's blocks for one width.
#[derive(Default)]
pub struct Thread {
    pub blocks: Vec<Block>,
    pub height: f32,
    pub w: f32,
}

/// Wraps plain text into byte ranges of lines.
pub fn wrap(text: &Text, s: &str, size: f32, w: f32) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    text::wrap(text, s, size, Weight::Regular, w, &mut out);
    if out.is_empty() {
        out.push((0, 0));
    }
    out
}

impl Thread {
    /// Lays the rows out `w` wide, keeping the blocks of the rows before `from`.
    pub fn update(&mut self, text: &Text, rows: &[Row], w: f32, open_folds: &HashSet<usize>, from: usize) {
        let from = if (w - self.w).abs() > 0.5 { 0 } else { from };
        self.w = w;
        let keep = self.blocks.iter().position(|b| b.row + b.rows > from).unwrap_or(self.blocks.len());
        self.blocks.truncate(keep);
        let mut i = self.blocks.last().map(|b| b.row + b.rows).unwrap_or(0);
        let mut y = self.blocks.last().map(|b| b.y + b.h + GAP).unwrap_or(GAP);
        while i < rows.len() {
            let r = &rows[i];
            let mut n = 1;
            let body = match r.kind {
                Kind::Note => {
                    i += 1;
                    continue;
                }
                Kind::User => {
                    let maxw = w * USER_SHARE - 2.0 * BPAD;
                    let lines = wrap(text, &r.text, SIZE, maxw);
                    let widest = lines.iter().map(|&(a, b)| text.width(r.text[a..b].trim_end(), SIZE, Weight::Regular)).fold(0.0f32, f32::max);
                    Body::User { lines, w: (widest + 2.0 * BPAD).clamp(40.0, w * USER_SHARE) }
                }
                Kind::Assistant => Body::Answer { md: md_layout(text, &r.text, w - 2.0 * BPAD), stopped: r.stopped },
                Kind::Error => Body::Error { lines: wrap(text, &r.text, SIZE, w - 2.0 * BPAD) },
                Kind::Tool => {
                    // Identical calls in a row fold into one card with ×N.
                    let key = tool_key(&r.data);
                    while i + n < rows.len() && rows[i + n].kind == Kind::Tool && tool_key(&rows[i + n].data) == key {
                        n += 1;
                    }
                    let look = tool_look(&r.data);
                    let mut view = ToolCardView::default();
                    let spec = ToolCardSpec { icon: &look.icon, label: &look.label, repeat: n as u32, can_open: !look.app.is_empty() && look.error.is_none(), error: look.error.as_deref() };
                    view.layout(text, &spec, look.fields.iter().map(|(k, v)| (k.as_str(), v.as_str())), w);
                    Body::Tool { view, look, repeat: n as u32 }
                }
                Kind::Approval | Kind::Ask => {
                    let look = ask_look(&r.data);
                    let mut view = AskView::default();
                    let (mut o, mut b) = (Vec::new(), Vec::new());
                    view.layout(text, &look.spec(&mut o, &mut b), w);
                    Body::Ask { view, look }
                }
            };
            let fold = (r.kind == Kind::Assistant && !r.thinking.trim().is_empty()).then(|| {
                let open = open_folds.contains(&i);
                let lines = if open { wrap(text, &r.thinking, chat::FOLD_TEXT, w - 10.0) } else { Vec::new() };
                Fold { open, lines }
            });
            let mut b = Block { row: i, rows: n, y, h: 0.0, fold, body };
            let body_h = match &b.body {
                Body::User { lines, .. } | Body::Error { lines } => lines.len() as f32 * lite_ui::theme::line(LH) + 2.0 * BPAD,
                Body::Answer { md, stopped } => md.height + 2.0 * BPAD + if *stopped { 16.0 } else { 0.0 },
                Body::Tool { view, .. } => view.height,
                Body::Ask { view, .. } => view.height,
            };
            b.h = b.fold_h() + body_h;
            y += b.h + GAP;
            self.blocks.push(b);
            i += n;
        }
        self.height = y;
    }

    /// The block that shows row `row`.
    pub fn block_of(&self, row: usize) -> Option<&Block> {
        self.blocks.iter().find(|b| row >= b.row && row < b.row + b.rows)
    }
}

/// What a thread paints with, besides its blocks.
pub struct PaintCx<'a> {
    pub rows: &'a [Row],
    /// Where the thread's top is on the canvas, and its left edge.
    pub x: f32,
    pub top: f32,
    /// The visible band (the conversation area).
    pub clip: R,
    pub hover: &'a dyn Fn(Hit) -> f32,
    /// The answer under the pointer (its copy button shows).
    pub hover_row: Option<usize>,
    /// The ask card waiting for an answer, and its text field.
    pub field: Option<(usize, &'a TextField, bool)>,
    /// Inert: a chat read from the history (no buttons, no copy).
    pub inert: bool,
}

impl Thread {
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, p: &PaintCx, hits: &mut Vec<(R, Hit)>) {
        let (x, w) = (p.x, self.w);
        let clip = (p.clip.1, p.clip.1 + p.clip.3);
        for b in &self.blocks {
            let y = p.top + b.y;
            if y + b.h < clip.0 || y > clip.1 {
                continue;
            }
            let row = b.row as u32;
            let mut by = y;
            if let Some(f) = &b.fold {
                let r = (x + 2.0, by, w - 4.0, chat::FOLD_H);
                chat::fold_head(cv, text, r, i18n::t("lite.chat.thinking"), f.open, (p.hover)(Hit::Fold(row)));
                hits.push((r, Hit::Fold(row)));
                by += chat::FOLD_H + 4.0;
                if f.open {
                    let fh = chat::fold_body_height(f.lines.len());
                    chat::fold_body(cv, text, (x + 2.0, by, w - 4.0, fh), &p.rows[b.row].thinking, &f.lines);
                    by += fh;
                }
            }
            match &b.body {
                Body::User { lines, w: bw } => {
                    let bx = x + w - bw;
                    let bh = b.h;
                    fill_rrect(cv, bx, by, *bw, bh, 12.0, c("chat.user_bubble"));
                    let src = &p.rows[b.row].text;
                    let mut ly = by + BPAD;
                    for &(a, e) in lines {
                        let s = src[a..e].trim_end_matches('\n');
                        if !s.is_empty() {
                            text.draw(cv, s, bx + BPAD, ly + 15.0, SIZE, Weight::Regular, c("chat.user_text"));
                        }
                        ly += lite_ui::theme::line(LH);
                    }
                }
                Body::Error { lines } => {
                    let bh = lines.len() as f32 * lite_ui::theme::line(LH) + 2.0 * BPAD;
                    fill_rrect(cv, x, by, w, bh, 12.0, c("chat.error_bubble"));
                    let src = &p.rows[b.row].text;
                    let mut ly = by + BPAD;
                    for &(a, e) in lines {
                        text.draw(cv, src[a..e].trim_end_matches('\n'), x + BPAD, ly + 15.0, SIZE, Weight::Regular, c("chat.error_text"));
                        ly += lite_ui::theme::line(LH);
                    }
                }
                Body::Answer { md, stopped } => {
                    let bh = md.height + 2.0 * BPAD + if *stopped { 16.0 } else { 0.0 };
                    fill_rrect(cv, x, by, w, bh, 12.0, c("chat.assistant_bubble"));
                    md_paint(cv, text, md, x + BPAD, by + BPAD, w - 2.0 * BPAD, clip, |r, li| hits.push((r, Hit::Link(row, li))));
                    if *stopped {
                        chat::stopped_mark(cv, text, x + BPAD, by + bh - BPAD - 2.0, &i18n::t("lite.chat.stopped").to_uppercase());
                    }
                    if !p.inert && md.height > 0.0 {
                        // The copy button of the hovered answer. Its hit exists on
                        // every answer, so a click lands before the hover repaint.
                        let cr = (x + w - 30.0, by + bh - 28.0, 26.0, 24.0);
                        hits.push((cr, Hit::Copy(row)));
                        if p.hover_row == Some(b.row) {
                            IconButton::new("ui/copy").corner(7.0).fill(c("chat.copy_button")).color(c("chat.text")).size(16.0).paint(cv, cr, (p.hover)(Hit::Copy(row)));
                        }
                    }
                }
                Body::Tool { view, look, repeat } => {
                    let spec = ToolCardSpec { icon: &look.icon, label: &look.label, repeat: *repeat, can_open: view.open.is_some(), error: look.error.as_deref() };
                    view.paint(cv, text, x, by, &spec, (p.hover)(Hit::Open(row)));
                    if let Some(o) = view.open.filter(|_| !p.inert) {
                        hits.push(((x + o.0, by + o.1, o.2, o.3), Hit::Open(row)));
                    }
                }
                Body::Ask { view, look } => {
                    let (mut o, mut bt) = (Vec::new(), Vec::new());
                    let spec = look.spec(&mut o, &mut bt);
                    let hover = p.hover;
                    view.paint(cv, text, x, by, &spec, |k, i| hover(if k == 0 { Hit::AskButton(row, i as u8) } else { Hit::AskOption(row, i as u8) }));
                    if look.outcome.is_none() && !p.inert {
                        for (i, r) in view.buttons.iter().enumerate() {
                            hits.push(((x + r.0, by + r.1, r.2, r.3), Hit::AskButton(row, i as u8)));
                        }
                        for (i, r) in view.options.iter().enumerate() {
                            if look.options.get(i).is_some_and(|o| o.2) {
                                hits.push(((x + r.0, by + r.1, r.2, r.3), Hit::AskOption(row, i as u8)));
                            }
                        }
                        if let (Some(fr), Some((frow, field, focused))) = (view.field, p.field) {
                            if frow == b.row {
                                let r = (x + fr.0, by + fr.1, fr.2, fr.3);
                                let mut f = field.clone();
                                f.focused = focused;
                                let ph = if look.secret {
                                    i18n::t("lite.chat.ask.password")
                                } else if look.kind == "plan" {
                                    i18n::t("lite.chat.plan.remark")
                                } else {
                                    i18n::t("lite.chat.ask.answer")
                                };
                                f.paint(cv, text, r, 13.0, ph);
                                hits.push((r, Hit::AskField(row)));
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tool_cards_read_their_record() {
        let l = tool_look(&json!({"action": "notes_create", "app": "lite-notes", "app_label": "Notes", "icon": "apps/notes", "ok": true, "fields": [["title", "Milk"], ["pinned", "false"]]}));
        assert!(l.label.starts_with("Notes · "));
        assert_eq!(l.fields[0], ("Title".to_string(), "Milk".to_string()));
        assert!(l.error.is_none());
        let e = tool_look(&json!({"action": "notes_delete", "app": "lite-notes", "ok": false, "error": "No such note"}));
        assert_eq!(e.error.as_deref(), Some("No such note"));
        assert_eq!(human_key("page_count"), "Page count");
        assert_eq!(tool_status("calendar_events_frobnicate", "lite-calendar"), "Events frobnicate");
    }

    #[test]
    fn ask_cards_have_their_buttons() {
        let a = ask_look(&json!({"kind": "approval", "id": 3, "code": "notes_delete {}", "app": "Notes"}));
        assert_eq!(a.buttons.len(), 3);
        // A server the user added is never allowed for a whole chat.
        let f = ask_look(&json!({"kind": "approval", "id": 3, "code": "files__write {}", "app": "Files", "foreign": true}));
        assert!(f.foreign && f.buttons[1].0 != a.buttons[1].0);
        let q = ask_look(&json!({"kind": "question", "text": "Which?", "options": [{"label": "A"}, {"label": "B"}], "allow_text": false}));
        assert!(!q.field && q.buttons.is_empty() && q.options.len() == 2);
        let done = ask_look(&json!({"kind": "plan", "steps": ["a"], "outcome": {"label": "Approved", "ok": true}}));
        assert_eq!(done.outcome, Some(("Approved".to_string(), true)));
    }

    /// What an answer with math costs to lay out and paint, against the same
    /// answer without math (`cargo test --release -p lite-chat paint_cost -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn paint_cost_of_math() {
        use std::time::Instant;
        let math = "Il risultato della divisione:\n\n\\[ \\frac{4.848.487.575.783.893.894.985.857}{94.949.585.885.939.393} \\approx 51.063.809{,}6053 \\]\n\nQuindi $x^2 + y^2 = r^2$ e \\(\\alpha \\le \\beta\\), con $$\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}$$ come prima.";
        let plain = "Il risultato della divisione:\n\n4.848.487.575.783.893.894.985.857 / 94.949.585.885.939.393 = 51.063.809,6053\n\nQuindi x2 + y2 = r2 e alfa minore di beta, con la somma di i da 1 a n = n(n+1)/2 come prima.";
        let mut text = Text::rich();
        let (w, h) = (360u32, 400u32);
        let mut pm = lite_ui::tiny_skia::Pixmap::new(w, h).unwrap();
        for (name, src) in [("plain", plain), ("math", math)] {
            let n = 200;
            let t0 = Instant::now();
            let mut a = Md::default();
            for _ in 0..n {
                a = md_layout(&text, src, w as f32 - 20.0);
            }
            let lay = t0.elapsed() / n;
            let mut paint = |text: &mut Text| {
                let mut cv = Canvas::new(pm.as_mut(), 0, 0, w, h);
                md_paint(&mut cv, text, &a, 10.0, 10.0, w as f32 - 20.0, (0.0, h as f32), |_, _| {});
            };
            let t1 = Instant::now();
            paint(&mut text);
            let first = t1.elapsed();
            let t2 = Instant::now();
            for _ in 0..n {
                paint(&mut text);
            }
            let warm = t2.elapsed() / n;
            println!("{name}: parse+layout {lay:?}, first paint {first:?}, paint {warm:?}, {} lines, {} px tall", a.lines.len(), a.height);
        }
    }
}