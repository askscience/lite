//! The conversation laid out for drawing: one block per row the user sees
//! (questions, answers with their folded thinking, what the assistant did, approval
//! and ask cards, errors), measured once and kept, so a repaint only draws. A new row or
//! an answered card lays out again from that row on; the rows above keep their
//! blocks.

use std::collections::HashSet;

use lite_core::theme::c;
use lite_ui::button::{ButtonKind, IconButton};
use lite_ui::canvas::{fill_rect, fill_rrect};
use lite_ui::chat::{self, AskOption, AskSpec, AskView, ResultRow, StepDetails, StepRow, StepsHead};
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
    /// The thinking fold of row `.0` (`u32::MAX`: the live one), or the line of
    /// steps that starts there.
    Fold(u32),
    /// The step of row `.0` in an opened list.
    StepOf(u32),
    /// The result of row `.0`: opens its app.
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
    /// The same as `Fold` and `StepOf`, in the chat read from the history.
    HistoryFold(u32),
    HistoryStepOf(u32),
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

/// Verbs that make, change or remove something: what they did is a result the
/// user sees by itself.
const CHANGES: &[&str] = &[
    "create", "add", "new", "write", "append", "edit", "update", "set", "rename", "toggle", "complete", "delete", "remove", "trash", "save", "move", "restore", "insert", "replace", "import", "export", "send",
    "generate", "merge", "rotate", "reorder", "annotate", "watermark", "install", "take", "render",
];

/// The verb of a tool's action (`notes_create` → `create`) and the rest after the app.
fn tool_verb<'a>(action: &'a str, app: &str) -> (&'a str, &'a str) {
    // Some name the verb first: `create_trip`.
    if let Some((first, _)) = action.split_once('_').filter(|(f, _)| CHANGES.contains(f)) {
        return (first, action);
    }
    let rest = action.strip_prefix(app.trim_start_matches("lite-")).map(|r| r.trim_start_matches('_')).unwrap_or_else(|| action.split_once('_').map(|(_, r)| r).unwrap_or(action));
    (rest.rsplit('_').next().unwrap_or(rest), rest)
}

/// The status word of a tool by its verb (LiteAura's document card verbs), else
/// its name, readable.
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

/// One thing the assistant did, from its record.
#[derive(Debug, Default)]
pub struct ToolLook {
    pub icon: String,
    pub app: String,
    pub app_label: String,
    /// "Read"
    pub what: String,
    /// The same, or how many a search found.
    pub status: String,
    /// What it was about.
    pub title: String,
    pub error: Option<String>,
    pub fields: Vec<(String, String)>,
    /// It made, changed or removed something.
    pub result: bool,
    pub can_open: bool,
}

/// "PDF · Read"
fn dotted(app: &str, what: &str) -> String {
    if what.is_empty() {
        app.to_string()
    } else {
        format!("{app} · {what}")
    }
}

pub fn tool_look(d: &Value) -> ToolLook {
    let s = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let flag = |k: &str| d.get(k).and_then(Value::as_bool);
    let (action, app) = (s("action"), s("app"));
    let app_label = Some(s("app_label")).filter(|l| !l.is_empty()).unwrap_or_else(|| human_key(&app));
    let ok = flag("ok").unwrap_or(true);
    let what = if ok { tool_status(&action, &app) } else { i18n::t("lite.chat.tool.failed").to_string() };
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
    // A search says how many it found.
    let mut status = what.clone();
    if ok && matches!(tool_verb(&action, &app).0, "search" | "find" | "list") {
        let count = raw.iter().position(|(k, v)| (*k == "count" || *k == "total" || raw.len() == 1) && v.parse::<u64>().is_ok());
        if let Some(i) = count {
            let (_, n) = raw.remove(i);
            status = i18n::tp("lite.chat.tool.found", n.parse().unwrap_or(0), &[]);
        }
    }
    let title = step_title(&raw, &d["params"]);
    // Records of before have no mark: the name of the tool says it.
    let changes = flag("read_only") != Some(true) && action.split('_').any(|p| CHANGES.contains(&p));
    let can_open = !app.is_empty() && flag("foreign") != Some(true);
    let fields = raw.into_iter().map(|(k, v)| (human_key(k), yes_no(v))).collect();
    ToolLook { icon: s("icon"), app, app_label, what, status, title, error, fields, result: ok && changes, can_open }
}

/// What a step was about: a name in its result, else in what it was asked.
fn step_title(fields: &[(&str, &str)], params: &Value) -> String {
    const NAMES: &[&str] = &["title", "name", "subject", "summary"];
    let named = NAMES.iter().find_map(|n| fields.iter().find(|(k, _)| k == n).map(|(_, v)| *v)).filter(|v| !v.trim().is_empty());
    let asked = || NAMES.iter().chain(&["query", "q", "path", "file", "pdf_id", "url", "expression", "command"]).find_map(|n| params.get(*n).and_then(Value::as_str)).filter(|v| !v.trim().is_empty());
    let line = named.or_else(asked).and_then(|v| v.trim().lines().next()).unwrap_or("");
    // Of a file, its name.
    let line = if line.starts_with('/') || line.starts_with("~/") { line.trim_end_matches('/').rsplit('/').next().unwrap_or(line) } else { line };
    line.chars().take(120).collect()
}

/// One row of an opened list: equal steps together.
pub struct Step {
    /// The first of the equal rows.
    pub row: usize,
    icon: String,
    label: String,
    title: String,
    pub repeat: u32,
    pub failed: bool,
    can_open: bool,
    /// Laid out while the step is open.
    details: Option<StepDetails>,
}

/// Something made, changed or removed: a compact row of its own.
pub struct Made {
    /// The last of the rows it stands for.
    pub row: usize,
    icon: String,
    label: String,
    pub title: String,
    pub repeat: u32,
    can_open: bool,
}

/// What the assistant did between two pieces of its text: one line for the
/// steps, then a row for each kind of result.
pub struct Steps {
    /// The first app's icon and the line's text; none when every step has a result.
    pub head: Option<(String, String)>,
    pub failed: bool,
    pub open: bool,
    /// Only while open.
    pub list: Vec<Step>,
    pub made: Vec<Made>,
}

/// Space above each result's row.
const MADE_GAP: f32 = 6.0;

/// The line's text: "PDF · Read", "PDF · Read 12 times", "PDF, Files · 14 steps".
fn steps_label(looks: &[(usize, ToolLook)]) -> String {
    let Some((_, first)) = looks.first() else { return String::new() };
    let mut apps: Vec<&str> = Vec::new();
    for (_, l) in looks {
        if !apps.contains(&l.app_label.as_str()) {
            apps.push(&l.app_label);
        }
    }
    let n = looks.len();
    if n == 1 {
        return dotted(&first.app_label, &first.status);
    }
    if apps.len() == 1 && !first.what.is_empty() && looks.iter().all(|(_, l)| l.what == first.what) {
        return dotted(&first.app_label, &i18n::tp("lite.chat.steps.times", n as i64, &[("what", &first.what)]));
    }
    let more = if apps.len() > 3 { format!(" +{}", apps.len() - 3) } else { String::new() };
    apps.truncate(3);
    dotted(&format!("{}{more}", apps.join(", ")), &i18n::tp("lite.chat.steps.count", n as i64, &[]))
}

impl Steps {
    fn new(text: &Text, rows: &[Row], at: usize, end: usize, w: f32, open: &Open) -> Steps {
        let all = (at..end).filter(|&i| rows[i].kind == Kind::Tool).map(|i| (i, tool_look(&rows[i].data)));
        let (made, looks): (Vec<_>, Vec<_>) = all.partition(|(_, l)| l.result);
        let mut s = Steps { head: None, failed: looks.iter().any(|(_, l)| l.error.is_some()), open: open.folds.contains(&at), list: Vec::new(), made: Vec::new() };
        for (row, l) in made {
            let label = dotted(&l.app_label, &l.what);
            // Twenty new events are one row, not twenty.
            match s.made.iter_mut().find(|m| m.label == label && m.icon == l.icon) {
                Some(m) => {
                    m.row = row;
                    m.repeat += 1;
                    if !l.title.is_empty() && !m.title.split(", ").any(|t| t == l.title) && m.title.len() < 200 {
                        m.title = if m.title.is_empty() { l.title } else { format!("{}, {}", m.title, l.title) };
                    }
                }
                None => s.made.push(Made { row, icon: l.icon, label, title: l.title, repeat: 1, can_open: l.can_open }),
            }
        }
        s.head = looks.first().map(|(_, l)| (l.icon.clone(), steps_label(&looks)));
        if s.head.is_none() || !s.open {
            return s;
        }
        let mut members: Vec<Vec<&ToolLook>> = Vec::new();
        for (row, l) in &looks {
            let label = dotted(&l.app_label, &l.status);
            let same = s.list.iter().zip(&members).position(|(x, m)| x.label == label && x.title == l.title && m[0].error == l.error);
            match same {
                Some(i) => {
                    s.list[i].repeat += 1;
                    s.list[i].can_open |= !l.fields.is_empty();
                    members[i].push(l);
                }
                None => {
                    s.list.push(Step { row: *row, icon: l.icon.clone(), label, title: l.title.clone(), repeat: 1, failed: l.error.is_some(), can_open: l.error.is_some() || !l.fields.is_empty(), details: None });
                    members.push(vec![l]);
                }
            }
        }
        for (x, m) in s.list.iter_mut().zip(&members) {
            if !x.can_open || !open.steps.contains(&x.row) {
                continue;
            }
            // Equal steps: what they have in common once, what differs one by one.
            let mut fields: Vec<(&str, &str)> = Vec::new();
            for (k, v) in m.iter().flat_map(|l| &l.fields) {
                if !fields.contains(&(k.as_str(), v.as_str())) {
                    fields.push((k.as_str(), v.as_str()));
                }
            }
            x.details = Some(StepDetails::layout(text, m[0].error.as_deref(), fields, chat::steps_inset(w).1));
        }
        s
    }

    fn list_h(&self) -> f32 {
        self.list.iter().map(|x| chat::STEP_H + x.details.as_ref().map_or(0.0, |d| d.height)).sum()
    }

    fn height(&self) -> f32 {
        let head = if self.head.is_some() { chat::STEP_H + self.list_h() } else { -MADE_GAP };
        head + self.made.len() as f32 * (chat::RESULT_H + MADE_GAP)
    }

    /// `live`: the current step and the spinner's angle while it still works.
    #[allow(clippy::too_many_arguments)]
    fn paint(&self, cv: &mut Canvas, text: &mut Text, (x, y, w): (f32, f32, f32), row: u32, p: &PaintCx, live: Option<(&str, f32)>, hits: &mut Vec<(R, Hit)>) {
        let failed = self.failed.then(|| i18n::t("lite.chat.tool.failed"));
        let mut y = y;
        if let Some((icon, label)) = &self.head {
            let r = line_rect(x, y, w);
            let spec = StepsHead { icon, label: live.map_or(label.as_str(), |l| l.0), failed, open: self.open, busy: live.map(|l| l.1) };
            chat::steps_head(cv, text, r, &spec, (p.hover)(Hit::Fold(row)));
            hits.push((r, Hit::Fold(row)));
            y += chat::STEP_H;
            if !self.list.is_empty() {
                chat::steps_rule(cv, x + 2.0, y, self.list_h());
                let (dx, lw) = chat::steps_inset(w);
                for s in &self.list {
                    let r = (x + dx, y, lw, chat::STEP_H);
                    let hit = Hit::StepOf(s.row as u32);
                    let spec = StepRow { icon: &s.icon, label: &s.label, title: &s.title, repeat: s.repeat, failed: failed.filter(|_| s.failed), can_open: s.can_open, open: s.details.is_some() };
                    chat::step_row(cv, text, r, &spec, (p.hover)(hit));
                    if s.can_open {
                        hits.push((r, hit));
                    }
                    y += chat::STEP_H;
                    if let Some(d) = &s.details {
                        d.paint(cv, text, r.0, y, lw);
                        y += d.height;
                    }
                }
            }
            y += MADE_GAP;
        }
        for m in &self.made {
            let r = (x, y, w, chat::RESULT_H);
            let hit = Hit::Open(m.row as u32);
            let can_open = m.can_open && !p.inert;
            chat::result_row(cv, text, r, &ResultRow { icon: &m.icon, label: &m.label, title: &m.title, repeat: m.repeat, can_open }, (p.hover)(hit));
            if can_open {
                hits.push((r, hit));
            }
            y += chat::RESULT_H + MADE_GAP;
        }
    }
}

/// Where the line of a block of steps is, for a block at (`x`, `y`), `w` wide.
fn line_rect(x: f32, y: f32, w: f32) -> R {
    (x + 2.0, y, w - 4.0, chat::STEP_H)
}

/// What the user opened, by row.
#[derive(Debug, Default)]
pub struct Open {
    /// Thinking folds, and lines of steps by their first row.
    pub folds: HashSet<usize>,
    /// Steps of an opened list.
    pub steps: HashSet<usize>,
}

impl Open {
    pub fn clear(&mut self) {
        self.folds.clear();
        self.steps.clear();
    }

    pub fn toggle(&mut self, step: bool, row: usize) {
        let set = if step { &mut self.steps } else { &mut self.folds };
        if !set.remove(&row) {
            set.insert(row);
        }
    }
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
    Steps(Steps),
    Ask { view: AskView, look: AskLook },
}

/// The folded thinking above an answer.
pub struct Fold {
    pub open: bool,
    pub lines: Vec<(usize, usize)>,
}

pub struct Block {
    /// The row it shows (the first of a group of steps).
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
    pub fn update(&mut self, text: &Text, rows: &[Row], w: f32, open: &Open, from: usize) {
        let from = if (w - self.w).abs() > 0.5 { 0 } else { from };
        self.w = w;
        // A step belongs to the ones before it.
        let grouped = |i: usize| rows.get(i).is_some_and(|r| matches!(r.kind, Kind::Tool | Kind::Note));
        let from = (0..=from).rev().find(|&i| i == 0 || !grouped(i) || !grouped(i - 1)).unwrap_or(0);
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
                    // Everything up to the next piece of text or card (a note is not shown).
                    n = rows[i..].iter().take_while(|r| matches!(r.kind, Kind::Tool | Kind::Note)).count();
                    Body::Steps(Steps::new(text, rows, i, i + n, w, open))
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
                let opened = open.folds.contains(&i);
                let lines = if opened { wrap(text, &r.thinking, chat::FOLD_TEXT, w - 10.0) } else { Vec::new() };
                Fold { open: opened, lines }
            });
            let mut b = Block { row: i, rows: n, y, h: 0.0, fold, body };
            let body_h = match &b.body {
                Body::User { lines, .. } | Body::Error { lines } => lines.len() as f32 * lite_ui::theme::line(LH) + 2.0 * BPAD,
                Body::Answer { md, stopped } => md.height + 2.0 * BPAD + if *stopped { 16.0 } else { 0.0 },
                Body::Steps(s) => s.height(),
                Body::Ask { view, .. } => view.height,
            };
            b.h = b.fold_h() + body_h;
            y += b.h + GAP;
            self.blocks.push(b);
            i += n;
        }
        self.height = y;
    }

    /// The line of steps at the end: while the assistant works, the current step
    /// shows in it. From the thread's top, `x` from its left edge.
    pub fn last_line(&self) -> Option<R> {
        let b = self.blocks.last()?;
        matches!(&b.body, Body::Steps(s) if s.head.is_some()).then(|| line_rect(0.0, b.y, self.w))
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
    /// The current step and the spinner's angle, for the line of steps at the end.
    pub live: Option<(&'a str, f32)>,
    /// Inert: a chat read from the history (nothing but its folds opens).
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
                Body::Steps(s) => {
                    let live = p.live.filter(|_| b.row + b.rows == self.blocks.last().map_or(0, |l| l.row + l.rows));
                    s.paint(cv, text, (x, by, w), row, p, live, hits);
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
        assert!(l.app_label == "Notes" && l.result && l.can_open && l.title == "Milk");
        assert_eq!(l.fields[0], ("Title".to_string(), "Milk".to_string()));
        assert!(l.error.is_none());
        let e = tool_look(&json!({"action": "notes_delete", "app": "lite-notes", "ok": false, "error": "No such note"}));
        assert_eq!(e.error.as_deref(), Some("No such note"));
        assert_eq!(human_key("page_count"), "Page count");
        assert_eq!(tool_status("calendar_events_frobnicate", "lite-calendar"), "Events frobnicate");
    }

    fn did(action: &str, app: &str, title: &str) -> Row {
        let label = human_key(app.trim_start_matches("lite-"));
        Row::with_data(Kind::Tool, json!({"action": action, "app": app, "app_label": label, "icon": format!("apps/{app}"), "ok": true, "fields": [["title", title], ["content", format!("text of {title}")]]}))
    }

    fn failed(action: &str, app: &str) -> Row {
        let mut r = did(action, app, "x");
        r.data["ok"] = json!(false);
        r.data["error"] = json!("No such page");
        r
    }

    fn thread(rows: &[Row], open: &Open) -> Thread {
        i18n::load("lite-chat", include_str!("../i18n/en.json"));
        let mut t = Thread::default();
        t.update(&Text::rich(), rows, 336.0, open, 0);
        t
    }

    fn steps(t: &Thread, i: usize) -> &Steps {
        match &t.blocks[i].body {
            Body::Steps(s) => s,
            _ => panic!("block {i} is not steps"),
        }
    }

    #[test]
    fn everything_between_two_texts_is_one_line() {
        let mut rows = vec![Row::new(Kind::User, "What is it about?")];
        rows.extend((0..12).map(|_| did("pdf_read", "lite-pdf", "Report")));
        rows.push(Row::new(Kind::Assistant, "Forecasts."));
        rows.push(did("files_search", "lite-files", "a"));
        rows.push(did("pdf_read", "lite-pdf", "b"));
        let mut open = Open::default();
        let t = thread(&rows, &open);
        assert_eq!(t.blocks.len(), 4);
        let s = steps(&t, 1);
        assert_eq!((t.blocks[1].row, t.blocks[1].rows, t.blocks[1].h), (1, 12, chat::STEP_H));
        let label = &s.head.as_ref().unwrap().1;
        assert_eq!(label, "Pdf · Read 12 times");
        assert!(s.list.is_empty() && s.made.is_empty() && !s.failed, "a closed line lays out nothing else");
        let two = &steps(&t, 3).head.as_ref().unwrap().1;
        assert_eq!(two, "Files, Pdf · 2 steps");
        // Opened: equal steps together; one opened: its fields, the common ones once.
        open.toggle(false, 1);
        let t = thread(&rows, &open);
        let s = steps(&t, 1);
        assert_eq!((s.list.len(), s.list[0].repeat), (1, 12));
        assert_eq!(t.blocks[1].h, 2.0 * chat::STEP_H);
        open.toggle(true, 1);
        assert!(thread(&rows, &open).blocks[1].h > 2.0 * chat::STEP_H);
        // Closing puts it back.
        open.toggle(false, 1);
        assert_eq!(thread(&rows, &open).blocks[1].h, chat::STEP_H);
    }

    #[test]
    fn live_and_reloaded_group_the_same() {
        let rows = vec![
            Row::new(Kind::User, "Go"),
            did("pdf_list", "lite-pdf", "a"),
            did("pdf_read", "lite-pdf", "a"),
            did("notes_create", "lite-notes", "Milk"),
            failed("pdf_read", "lite-pdf"),
            Row::with_data(Kind::Ask, json!({"kind": "question", "text": "Which?", "options": [{"label": "A"}]})),
            did("pdf_read", "lite-pdf", "b"),
            Row::new(Kind::Assistant, "Done."),
        ];
        let open = Open::default();
        // One row after the other, as they come in.
        i18n::load("lite-chat", include_str!("../i18n/en.json"));
        let (text, mut live) = (Text::rich(), Thread::default());
        for n in 1..=rows.len() {
            live.update(&text, &rows[..n], 336.0, &open, n - 1);
            assert_eq!(live.last_line().is_some(), matches!(n, 2..=5 | 7), "{n}");
        }
        let saved: Vec<Row> = rows.iter().map(|r| Row::from_json(&serde_json::from_str(&r.to_json().to_string()).unwrap()).unwrap()).collect();
        let again = thread(&saved, &open);
        let shape = |t: &Thread| t.blocks.iter().map(|b| (b.row, b.rows, b.y, b.h)).collect::<Vec<_>>();
        assert_eq!(shape(&live), shape(&again));
        assert_eq!(live.height, again.height);
        // The question parts the steps; the note is a row; the failure a mark.
        assert_eq!(again.blocks.iter().map(|b| b.row).collect::<Vec<_>>(), [0, 1, 5, 6, 7]);
        let s = steps(&again, 1);
        assert!(s.failed && s.made.len() == 1 && s.made[0].title == "Milk" && s.made[0].row == 3);
        assert!(s.head.as_ref().unwrap().1.contains('3'));
        assert!(!steps(&again, 3).failed);
    }

    #[test]
    fn results_are_rows_and_failures_only_a_mark() {
        let rows: Vec<Row> = ["Dentist", "Lunch", "Lunch"].iter().map(|t| did("calendar_create", "lite-calendar", t)).collect();
        let t = thread(&rows, &Open::default());
        let s = steps(&t, 0);
        assert!(s.head.is_none() && t.last_line().is_none());
        assert_eq!((s.made.len(), s.made[0].repeat, s.made[0].title.as_str()), (1, 3, "Dentist, Lunch"));
        assert_eq!(t.blocks[0].h, chat::RESULT_H);
        // A change that failed made nothing.
        let mut open = Open::default();
        open.toggle(false, 0);
        open.toggle(true, 0);
        let t = thread(&[failed("notes_delete", "lite-notes")], &open);
        let s = steps(&t, 0);
        assert!(s.failed && s.made.is_empty() && s.list[0].failed && s.list[0].details.is_some());
        // The app's own mark wins over the name; a foreign server opens no program.
        let l = tool_look(&json!({"action": "notes_update_check", "app": "lite-notes", "read_only": true}));
        assert!(!l.result);
        assert!(!tool_look(&json!({"action": "write", "app": "files", "foreign": true})).can_open);
        let l = tool_look(&json!({"action": "pdf_read", "app": "lite-pdf", "ok": false, "error": "x", "params": {"pdf_id": "/srv/docs/Report.pdf"}}));
        assert_eq!(l.title, "Report.pdf");
        assert!(tool_look(&json!({"action": "create_trip", "app": "lite-maps"})).result);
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