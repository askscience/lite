//! `lite-impress --mcp`: Impress's tools for AI clients, over MCP on stdin and stdout
//! (docs/mcp.md). Ported from LiteAura's Impress agent tools: the same names, aliases,
//! parameters and results, on the user's files instead of a table. `deck_id` is a
//! file's path (or its title). A deck another program made keeps its design: its text
//! and objects are changed in its own file.

use std::path::{Path, PathBuf};

use lite_compat::odp::{normalize_theme, Slide};
use lite_impress_core::model::{self, num_field, str_field, DeckSlide, Element, MAX_SLIDES};
use lite_impress_core::package;
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_office::files;
use lite_ui::text::Text;
use serde_json::{json, Value};

use crate::doc::{self, Doc, Format, Pictures, State};
use crate::foreign::edit;
use crate::{stage, APP, STORE};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");
const FILE_MAX: u64 = 128 << 20;

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Impress");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

fn err(m: impl Into<String>) -> ToolError {
    ToolError::new(m)
}

/* ── the model's JSON, read leniently ── */

fn string_list(v: &Value) -> Vec<String> {
    match v {
        Value::Array(a) => a.iter().map(str_field).collect(),
        other => Some(str_field(other)).filter(|s| !s.trim().is_empty()).into_iter().collect(),
    }
}

/// Columns: arrays of bullets; a flat list is one column.
fn columns(v: &Value) -> Vec<Vec<String>> {
    match v {
        Value::Array(a) if a.iter().any(Value::is_array) => a.iter().map(string_list).filter(|c| !c.is_empty()).collect(),
        _ => Some(string_list(v)).filter(|c| !c.is_empty()).into_iter().collect(),
    }
}

fn one_element(v: &Value) -> Element {
    let mut e = Element { header: true, ..Default::default() };
    model::patch_element(&mut e, v);
    if let Some(id) = v.get("id").map(str_field) {
        e.id = id;
    }
    e
}

fn one_slide(v: &Value) -> DeckSlide {
    let text = |k: &str| v.get(k).map(str_field).unwrap_or_default();
    let word = |k: &str, d: &str| v.get(k).and_then(Value::as_str).unwrap_or(d).to_string();
    let base = Slide {
        layout: word("layout", "content"),
        title: text("title"),
        subtitle: text("subtitle"),
        bullets: string_list(&v["bullets"]),
        columns: columns(&v["columns"]),
        body: text("body"),
        attribution: text("attribution"),
        notes: text("notes"),
        transition: word("transition", "none"),
        reveal: word("reveal", "all"),
        fit: 1.0,
    };
    let elements = v.get("elements").and_then(Value::as_array).map(|a| a.iter().map(one_element).collect()).unwrap_or_default();
    model::canonical_slide(DeckSlide { base, image_side: word("image_side", "none"), elements, more: None })
}

/// A slide written over `old` keeps its objects and picture side unless it names them:
/// rewriting the text should not erase the user's pictures.
fn keep_objects(new: &mut DeckSlide, raw: &Value, old: Option<&DeckSlide>) {
    let Some(old) = old else { return };
    if raw.get("elements").is_none() {
        new.elements = old.elements.clone();
    }
    if raw.get("image_side").is_none() {
        new.image_side = old.image_side.clone();
    }
}

fn slides_in(a: &Value) -> Result<Vec<(DeckSlide, Value)>, ToolError> {
    let raw = match a.get("slides") {
        Some(Value::Array(l)) => l.clone(),
        None | Some(Value::Null) => Vec::new(),
        Some(v) => vec![v.clone()],
    };
    if raw.len() > MAX_SLIDES {
        return Err(err(format!("Too many slides (max {MAX_SLIDES})")));
    }
    Ok(raw.into_iter().map(|v| (one_slide(&v), v)).collect())
}

/// The 0-based slide of a call: `index`, or a 1-based `slide`.
fn index_of(a: &Value) -> Option<usize> {
    match num_field(a.get("index")) {
        Some(i) => (i >= 0.0).then_some(i as usize),
        None => num_field(a.get("slide")).filter(|n| *n >= 1.0).map(|n| n as usize - 1),
    }
}

/* ── the deck a call works on ── */

struct Work {
    path: PathBuf,
    d: Doc,
    /// The slides as they were read.
    was: Vec<DeckSlide>,
}

impl Work {
    fn open(a: &Value) -> Result<Work, ToolError> {
        Work::read(STORE.target(a.param_str_any(&["deck_id", "id"]).as_deref()).map_err(err)?)
    }

    fn read(path: PathBuf) -> Result<Work, ToolError> {
        let l = doc::load(std::fs::read(&path)?).map_err(err)?;
        if l.damaged {
            return Err(err("the file is damaged: Impress can open what is left of it and save that as a new file"));
        }
        let title = files::title_of(&path);
        let d = Doc::opened(l, Some(path.clone()), &title);
        Ok(Work { was: if d.st.design.is_some() { d.st.slides.clone() } else { Vec::new() }, d, path })
    }

    fn reply(&self) -> Value {
        json!({ "deck_id": self.path.to_string_lossy(), "title": self.d.title, "count": self.d.st.slides.len() })
    }

    fn save(&mut self, a: &Value) -> Result<(), ToolError> {
        let st = &mut self.d.st;
        model::validate_slides(&st.slides).map_err(|e| err(e.to_string()))?;
        st.slides.iter_mut().for_each(|s| *s = model::canonical_slide(s.clone()));
        let text = Text::new();
        match self.d.st.design.clone() {
            Some(d) => {
                for s in &mut self.d.st.slides {
                    // Boxes and text follow each other, as when typing in the window.
                    let old = s.more.as_ref().and_then(|m| self.was.iter().find(|w| w.more.as_ref().is_some_and(|w| w.src == m.src)));
                    if let Some(old) = old {
                        edit::refit_all(&old.elements, &mut s.elements, d.unit, &text);
                    }
                }
            }
            None => self.d.st.slides.iter_mut().for_each(|s| s.base.fit = stage::fit(s, &text)),
        }
        let snap = self.d.snap();
        let w = snap.written(self.d.format).map_err(err)?;
        if !w.lost.is_empty() && a.param_bool("allow_loss") != Some(true) {
            let what: Vec<String> = w.lost.iter().map(|l| format!("{l:?}").to_lowercase()).collect();
            return Err(err(format!("Saving \"{}\" would remove content ({}). Ask the user, then call again with allow_loss: true, or work on a copy from slide_export", self.d.title, what.join(", "))));
        }
        let bytes = snap.sealed(w.bytes, self.d.format, false).map_err(err)?;
        STORE.write(&self.path, &bytes)?;
        changed(&self.path);
        Ok(())
    }

    /// The slide an object goes on: `index`, or a new one at the end.
    fn slide(&mut self, a: &Value) -> Result<usize, ToolError> {
        let l = &mut self.d.st.slides;
        match index_of(a) {
            Some(i) if i < l.len() => Ok(i),
            Some(i) => Err(err(format!("No slide at index {i}: the deck has {} slides (0-based)", l.len()))),
            None if l.len() >= MAX_SLIDES => Err(err(format!("Too many slides (max {MAX_SLIDES})"))),
            None => {
                let mut s = DeckSlide::blank();
                s.base.title = a.param_str("title").unwrap_or_default();
                // A blank slide shows no title.
                let layout = if s.base.title.trim().is_empty() { "blank" } else { "content" };
                s.base.layout = a.param_str("layout").unwrap_or_else(|| layout.into());
                s.base.transition = "fade".into();
                let s = edit::from_plain(&self.d.st, model::canonical_slide(s), None, false);
                self.d.st.slides.push(s);
                Ok(self.d.st.slides.len() - 1)
            }
        }
    }

    /// Adds `e`, or with `element_id` changes the object that is there, and saves.
    fn place(mut self, i: usize, e: Element, fields: &Value, a: &Value) -> Result<Value, ToolError> {
        let design = self.d.st.design.clone();
        let l = &mut self.d.st.slides[i].elements;
        let unknown = || err("unknown object kind");
        let want = element_id(a);
        let (id, replaced) = match want {
            Some(id) => {
                let k = l.iter().position(|x| x.id == id).ok_or_else(|| no_object(&id, i))?;
                let mut cur = l[k].clone();
                let kind = cur.kind.clone();
                model::patch_element(&mut cur, fields);
                cur.kind = kind;
                if let Some(d) = &design {
                    edit::named(&mut cur, d);
                }
                if !e.src.is_empty() {
                    cur.src = e.src;
                }
                l[k] = model::canonical_element(cur).ok_or_else(unknown)?;
                (id, true)
            }
            None if l.len() >= model::MAX_ELEMENTS => return Err(err(format!("Too many objects on one slide (max {})", model::MAX_ELEMENTS))),
            None => {
                let e = model::canonical_element(e).ok_or_else(unknown)?;
                l.push(match &design {
                    Some(d) => {
                        let covers = e.kind == "image" && e.fit == "cover";
                        let mut e = lite_impress_core::foreign::adopt(e, d);
                        if let Some(p) = self.d.pictures.get(e.src.trim_start_matches("media:")).filter(|_| covers) {
                            edit::cover(&mut e, (p.width, p.height));
                        }
                        e
                    }
                    None => e,
                });
                (l[l.len() - 1].id.clone(), false)
            }
        };
        self.save(a)?;
        let mut v = self.reply();
        v["index"] = json!(i);
        v["element_id"] = json!(id);
        v["replaced"] = json!(replaced);
        Ok(v)
    }
}

fn element_id(a: &Value) -> Option<String> {
    a.param_str("element_id").filter(|s| !s.trim().is_empty())
}

fn no_object(id: &str, i: usize) -> ToolError {
    err(format!("No object \"{id}\" on slide {i}: slide_read lists the ids"))
}

fn changed(path: &Path) {
    STORE.touch(path);
    lite_core::bus::send(APP, &format!("changed {}", path.display()));
    crate::notify_widgets();
}

/// A file of the user's, no larger than `max`.
fn user_file(raw: &str, max: u64) -> Result<PathBuf, ToolError> {
    let p = files::in_home(raw).map_err(err)?;
    if std::fs::metadata(&p)?.len() > max {
        return Err(err(format!("The file is too large (max {} MB)", max >> 20)));
    }
    Ok(p)
}

/* ── the tools ── */

fn create(a: &Value) -> Result<Value, ToolError> {
    let title = a.param_str("title").map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).unwrap_or_else(|| "Untitled".into());
    let theme = normalize_theme(&a.param_str("theme").unwrap_or_else(|| "aurora".into()));
    let mut slides: Vec<DeckSlide> = slides_in(a)?.into_iter().map(|(s, _)| s).collect();
    if slides.is_empty() {
        let mut s = DeckSlide::blank();
        s.base.layout = "title".into();
        s.base.title = title.clone();
        slides.push(model::canonical_slide(s));
    }
    let path = files::free_path(&files::documents(), &files::file_name(&title, "odp"));
    let d = Doc::of(State { theme, slides, design: None }, Pictures::new(), &files::title_of(&path));
    let mut w = Work { path, d, was: Vec::new() };
    w.save(a)?;
    let mut v = w.reply();
    v["theme"] = json!(w.d.st.theme);
    Ok(v)
}

fn write(a: &Value) -> Result<Value, ToolError> {
    let new = slides_in(a)?;
    if new.is_empty() {
        return Err(err("slides required: slide_write replaces the whole deck, so pass the complete list (slide_edit changes or adds one slide)"));
    }
    let mut w = Work::open(a)?;
    let old = std::mem::take(&mut w.d.st.slides);
    let slides = new
        .into_iter()
        .enumerate()
        .map(|(i, (mut s, raw))| {
            if w.d.st.design.is_some() {
                return edit::from_plain(&w.d.st, s, old.get(i), raw.get("elements").is_some());
            }
            keep_objects(&mut s, &raw, old.get(i));
            s
        })
        .collect();
    w.d.st.slides = slides;
    if let Some(t) = a.param_str("theme").filter(|t| !t.trim().is_empty()) {
        w.d.st.theme = normalize_theme(&t);
    }
    w.save(a)?;
    Ok(w.reply())
}

fn edit(a: &Value) -> Result<Value, ToolError> {
    let raw = a.get("slide").filter(|s| s.is_object()).ok_or_else(|| err("slide required: the slide object"))?;
    let mut s = one_slide(raw);
    let mut w = Work::open(a)?;
    let index = a.param_u32("index").map(|i| i as usize);
    if w.d.st.design.is_some() {
        let old = index.and_then(|i| w.d.st.slides.get(i));
        s = edit::from_plain(&w.d.st, s, old, raw.get("elements").is_some());
    }
    let l = &mut w.d.st.slides;
    let at = match a.param_u32("index").map(|i| i as usize) {
        Some(i) if i < l.len() => {
            if s.more.is_none() {
                keep_objects(&mut s, raw, l.get(i));
            }
            l[i] = s;
            i
        }
        _ if l.len() >= MAX_SLIDES => return Err(err(format!("Too many slides (max {MAX_SLIDES})"))),
        _ => {
            l.push(s);
            l.len() - 1
        }
    };
    w.save(a)?;
    let mut v = w.reply();
    v["index"] = json!(at);
    Ok(v)
}

fn read(a: &Value) -> Result<Value, ToolError> {
    let w = Work::open(a)?;
    let mut v = w.reply();
    v["theme"] = json!(w.d.st.theme);
    v["slides"] = json!(w.d.st.slides);
    if let Some(d) = &w.d.st.design {
        v["note"] = json!("Another program made this deck, with a design of its own: its text is in the elements. Change that with slide_element; slide_edit without an index adds a slide from title, bullets, columns or body on the deck's own layouts. The theme does not apply.");
        v["page"] = json!({ "w": model::PAGE_W, "h": d.height.round() });
    }
    v["hint"] = json!("Change or add one slide with slide_edit, an object (elements, by id) with slide_element; slide_write only for a complete rewrite.");
    Ok(v)
}

fn list(_: &Value) -> Result<Value, ToolError> {
    let v: Vec<Value> = STORE
        .recent()
        .iter()
        .map(|r| {
            let n = std::fs::read(&r.path).ok().and_then(|b| doc::load(b).ok()).map(|l| l.st.slides.len());
            json!({ "deck_id": r.path.to_string_lossy(), "title": r.title, "slide_count": n, "updated_at": files::local_time(r.at, "%Y-%m-%d %H:%M:%S") })
        })
        .collect();
    Ok(json!({ "count": v.len(), "presentations": v }))
}

fn delete(a: &Value) -> Result<Value, ToolError> {
    let id = a.param_str_any(&["deck_id", "id"]).ok_or_else(|| err("deck_id required"))?;
    if a.param_bool("confirm") != Some(true) {
        return Err(err("Deleting a whole presentation needs confirm: true: only when the user asks for it"));
    }
    let path = STORE.target(Some(&id)).map_err(err)?;
    files::trash(&path)?;
    STORE.forget(&path);
    crate::notify_widgets();
    Ok(json!({ "deck_id": path.to_string_lossy() }))
}

/// A picture that fills a half of the slide (a picture layout's picture).
fn on_side(e: &Element, side: &str) -> bool {
    let half = model::PAGE_W / 2.0;
    let x = if side == "left" { 0.0 } else { half };
    e.kind == "image" && (e.x - x).abs() < 1.0 && (e.w - half).abs() < 1.0 && e.y.abs() < 1.0 && (e.h - model::PAGE_H).abs() < 1.0
}

fn image(a: &Value) -> Result<Value, ToolError> {
    let path = a.param_str_any(&["path", "file"]).filter(|p| !p.trim().is_empty());
    let media = a.param_str("media").map(|m| if m.starts_with("media:") { m } else { format!("media:{m}") });
    let changing = element_id(a);
    if path.is_none() && media.is_none() && changing.is_none() {
        return Err(err("path required: the picture's path in the user's files"));
    }
    let mut w = Work::open(a)?;
    let (src, size, alt) = if let Some(p) = path {
        let p = user_file(&p, package::MAX_PICTURE as u64)?;
        let pic = doc::picture(std::fs::read(&p)?).map_err(err)?;
        let size = (pic.width, pic.height);
        (w.d.add_picture(pic), size, files::title_of(&p).replace(['-', '_'], " "))
    } else if let Some(m) = media {
        let p = w.d.pictures.get(m.trim_start_matches("media:")).ok_or_else(|| err("No picture with that media id in this deck"))?;
        let size = (p.width, p.height);
        (m, size, String::new())
    } else {
        (String::new(), (0, 0), String::new())
    };
    let i = w.slide(a)?;
    let placement = a.param_str("placement").unwrap_or_default().to_ascii_lowercase();
    let boxed = ["x", "y", "w", "h", "width", "height"].iter().any(|k| a.get(*k).is_some());
    // Without a place and a box: a framed picture at its own shape.
    let preset = model::placement_box(&placement).or_else(|| if changing.is_none() && !boxed { model::placement_box("center") } else { None });
    let mut e = Element { kind: "image".into(), alt, ..Default::default() };
    let mut fields = a.clone();
    if let Some((x, y, pw, ph, behind, fit, side)) = preset {
        let (tall, rich) = w.d.st.design.as_ref().map_or((1.0, false), |d| (d.height / model::PAGE_H, true));
        let (y, ph, side) = (y * tall, ph * tall, if rich { "none" } else { side });
        (e.x, e.y, e.w, e.h, e.behind, e.fit) = (x, y, pw, ph, behind, fit.into());
        let size = if size.0 > 0 { size } else { w.d.st.slides[i].elements.iter().find(|x| Some(&x.id) == changing.as_ref()).and_then(|x| w.d.pictures.get(x.src.trim_start_matches("media:"))).map_or((0, 0), |p| (p.width, p.height)) };
        if fit == "contain" && size.0 > 0 && size.1 > 0 {
            (e.x, e.y, e.w, e.h) = package::contain_box(x, y, pw, ph, size.0, size.1);
        }
        model::patch_element(&mut e, a);
        for (k, v) in [("x", json!(e.x)), ("y", json!(e.y)), ("w", json!(e.w)), ("h", json!(e.h)), ("behind", json!(e.behind)), ("fit", json!(e.fit))] {
            fields[k] = v;
        }
        let s = &mut w.d.st.slides[i];
        if side != "none" {
            // One picture a side: the new one takes the old one's place.
            if s.image_side == side {
                s.elements.retain(|x| !on_side(x, side) || Some(&x.id) == changing.as_ref());
            }
            s.image_side = side.into();
        } else if matches!(placement.as_str(), "full" | "background") {
            s.image_side = "none".into();
        }
    } else {
        model::patch_element(&mut e, a);
    }
    e.kind = "image".into();
    e.src = src;
    if let Some(o) = fields.as_object_mut() {
        o.remove("src");
    }
    w.place(i, e, &fields, a)
}

fn table(a: &Value) -> Result<Value, ToolError> {
    let rows = a.get("rows").or_else(|| a.get("table")).map(model::coerce_rows).unwrap_or_default();
    if rows.is_empty() && element_id(a).is_none() {
        return Err(err("rows required: an array of rows, each an array of cell texts"));
    }
    let mut w = Work::open(a)?;
    let i = w.slide(a)?;
    let b = &w.d.st.slides[i].base;
    let titled = w.d.st.slides[i].elements.iter().any(|e| !e.text.is_empty() && e.y < 80.0);
    let top = if titled || !b.title.trim().is_empty() || matches!(b.layout.as_str(), "content" | "two-column") { 120.0 } else { 40.0 };
    let h = (rows.len().max(1) as f64 * 30.0).min(330.0 - top).max(40.0);
    let mut e = Element { x: 52.0, y: top, w: 536.0, h, header: true, ..Default::default() };
    let mut fields = a.clone();
    if !rows.is_empty() {
        fields["rows"] = json!(rows);
    }
    model::patch_element(&mut e, &fields);
    e.kind = "table".into();
    w.place(i, e, &fields, a)
}

fn shape(a: &Value) -> Result<Value, ToolError> {
    let name = a.param_str_any(&["shape", "kind"]).unwrap_or_else(|| "text".into()).to_ascii_lowercase();
    let (kind, shape, x, y, ew, eh) = match name.as_str() {
        "text" | "textbox" | "text_box" => ("text", "", 180.0, 150.0, 280.0, 60.0),
        "line" | "arrow" => ("shape", name.as_str(), 220.0, 180.0, 200.0, 0.0),
        "rect" | "rectangle" | "square" | "box" => ("shape", "rect", 220.0, 110.0, 200.0, 140.0),
        "ellipse" | "circle" | "oval" => ("shape", "ellipse", 250.0, 110.0, 140.0, 140.0),
        o => return Err(err(format!("Unknown shape \"{o}\": use text, rect, ellipse, line or arrow"))),
    };
    let mut w = Work::open(a)?;
    let i = w.slide(a)?;
    let mut fields = a.clone();
    if let Some(o) = fields.as_object_mut() {
        o.remove("kind");
        o.remove("shape");
    }
    let mut e = Element { kind: kind.into(), shape: shape.into(), x, y, w: ew, h: eh, ..Default::default() };
    model::patch_element(&mut e, &fields);
    w.place(i, e, &fields, a)
}

fn element(a: &Value) -> Result<Value, ToolError> {
    let id = element_id(a).ok_or_else(|| err("element_id required"))?;
    let action = a.param_str("action").unwrap_or_else(|| "update".into()).to_ascii_lowercase();
    let mut w = Work::open(a)?;
    let design = w.d.st.design.clone();
    let l = &mut w.d.st.slides;
    let i = index_of(a).filter(|i| *i < l.len()).or_else(|| l.iter().position(|s| s.elements.iter().any(|e| e.id == id))).ok_or_else(|| err("index required: the 0-based slide"))?;
    let s = &mut l[i];
    let k = s.elements.iter().position(|e| e.id == id).ok_or_else(|| no_object(&id, i))?;
    let last = s.elements.len() - 1;
    match action.as_str() {
        "delete" | "remove" => {
            let e = s.elements.remove(k);
            if on_side(&e, &s.image_side) {
                s.image_side = "none".into();
            }
        }
        "front" | "to_front" | "bring_to_front" | "back" | "to_back" | "send_to_back" | "forward" | "bring_forward" | "backward" | "send_backward" if design.is_some() => {
            // With the group it is in.
            let up = action.contains("front") || action.contains("forward");
            let mut k = k;
            loop {
                let to = lite_impress_core::foreign::order(&mut s.elements, k, up);
                if to == k || action.contains("ward") {
                    break;
                }
                k = to;
            }
        }
        "front" | "to_front" | "bring_to_front" => s.elements[k..].rotate_left(1),
        "back" | "to_back" | "send_to_back" => s.elements[..=k].rotate_right(1),
        "forward" | "bring_forward" => s.elements.swap(k, (k + 1).min(last)),
        "backward" | "send_backward" => s.elements.swap(k, k.saturating_sub(1)),
        "update" | "edit" | "move" | "resize" => {
            let mut e = s.elements[k].clone();
            model::patch_element(&mut e, a);
            if let Some(d) = &design {
                e.kind = s.elements[k].kind.clone();
                edit::named(&mut e, d);
            }
            e.id = id.clone();
            s.elements[k] = model::canonical_element(e).ok_or_else(|| err("unknown object kind"))?;
        }
        o => return Err(err(format!("Unknown action \"{o}\": use update, delete, front, back, forward or backward"))),
    }
    w.save(a)?;
    let mut v = w.reply();
    v["index"] = json!(i);
    v["element_id"] = json!(id);
    v["action"] = json!(action);
    Ok(v)
}

fn export(a: &Value) -> Result<Value, ToolError> {
    let name = a.param_str("format").unwrap_or_else(|| "pdf".into());
    let format = Format::of(&name).ok_or_else(|| err(format!("Unknown format \"{name}\": use pdf, pptx or odp")))?;
    let w = Work::open(a)?;
    let bytes = w.d.snap().encode(format).map_err(err)?;
    let path = files::free_path(&files::documents(), &files::file_name(&w.d.title, format.ext()));
    lite_core::paths::write_atomic(&path, &bytes)?;
    let mut v = w.reply();
    v["format"] = json!(format.ext());
    v["filename"] = json!(path.file_name().unwrap_or_default().to_string_lossy());
    v["path"] = json!(path.to_string_lossy());
    Ok(v)
}

fn import(a: &Value) -> Result<Value, ToolError> {
    let p = a.param_str_any(&["path", "file"]).ok_or_else(|| err("path required: a .pptx or .odp in the user's files"))?;
    let p = user_file(&p, FILE_MAX)?;
    let w = Work::read(p.clone())?;
    changed(&p);
    if !lite_ui::app::send(APP, &format!("open {}", p.display())) && std::env::var_os("WAYLAND_DISPLAY").is_some() {
        lite_core::widgets::open_app(APP, Some(&format!("open {}", p.display())));
    }
    Ok(w.reply())
}

/// An object schema: a property given as a string is of that type, null is left out.
fn schema(mut props: Value, need: &[&str], writes: bool) -> Value {
    let p = props.as_object_mut().expect("an object");
    for v in p.values_mut() {
        if let Some(t) = v.as_str() {
            *v = json!({ "type": t });
        }
    }
    p.entry("deck_id").or_insert(json!({ "type": "string", "description": "File path or title; default: the one used last" }));
    p.retain(|_, v| !v.is_null());
    if writes {
        p.insert("allow_loss".into(), json!({ "type": "boolean", "description": "Write even when content Impress cannot keep is removed" }));
    }
    json!({ "type": "object", "properties": props, "required": need })
}

/// The fields of an object, with `more` of the tool's own.
fn object(more: Value, need: &[&str]) -> Value {
    let mut p = json!({
        "index": { "type": "integer", "description": "0-based slide; without it a new slide is added" },
        "element_id": { "type": "string", "description": "Change this object instead of adding one" },
        "x": "number", "y": "number", "w": "number", "h": "number"
    });
    for (k, v) in more.as_object().into_iter().flatten() {
        p[k] = v.clone();
    }
    schema(p, need, true)
}

pub fn tools() -> Vec<Tool> {
    let strings = json!({ "type": "array", "items": { "type": "string" } });
    let slide = json!({ "type": "object", "properties": {
        "layout": { "type": "string", "enum": ["title", "section", "content", "two-column", "quote", "blank"] },
        "title": { "type": "string" }, "subtitle": { "type": "string" }, "bullets": strings,
        "columns": { "type": "array", "items": strings },
        "body": { "type": "string" }, "attribution": { "type": "string" }, "notes": { "type": "string" },
        "transition": { "type": "string", "enum": ["none", "fade", "slide", "push", "zoom"] },
        "reveal": { "type": "string", "enum": ["all", "bullets"] },
        "elements": { "type": "array", "description": "Objects: {id, kind: image|text|table|shape, x, y, w, h, ...}" }
    } });
    let slides = json!({ "type": "array", "items": slide });
    let theme = json!({ "type": "string", "enum": ["aurora", "slate", "ocean", "mono", "ember"] });
    let color = json!({ "type": "string", "description": "auto, accent, ink, body, light, onDark, darkA, darkB, none or #rrggbb" });
    let align = json!({ "type": "string", "enum": ["left", "center", "right"] });
    let valign = json!({ "type": "string", "enum": ["top", "middle", "bottom"] });
    let fit = json!({ "type": "string", "enum": ["contain", "cover"] });
    let rows = json!({ "type": ["array", "string"], "description": "Rows of cell texts, or a markdown table" });
    vec![
        Tool::new("slide_create", create)
            .description("Create a presentation, filled in the same call from `slides`. Give every slide a transition and lists reveal: \"bullets\" unless asked otherwise.")
            .aliases(&["create_presentation", "new_presentation", "new_deck"])
            .schema(schema(json!({ "deck_id": null, "title": "string", "theme": theme, "slides": slides }), &[], false)),
        Tool::new("slide_delete", delete).description("Move a whole presentation to the Trash.").aliases(&["delete_presentation", "remove_presentation", "delete_deck"]).destructive().schema(schema(json!({ "deck_id": "string", "confirm": "boolean" }), &["deck_id"], false)),
        Tool::new("slide_edit", edit)
            .description("Replace the slide at `index` (0-based), or append one without it. The slide is replaced whole, so read it first; its objects stay unless `elements` is given.")
            .aliases(&["edit_presentation", "update_slide", "add_slide", "change_slide", "modify_slide"])
            .schema(schema(json!({ "slide": slide, "index": "integer" }), &["slide"], true)),
        Tool::new("slide_element", element)
            .description("Change, reorder or delete one object of a slide, by the id slide_read gives.")
            .aliases(&["slide_object", "edit_slide_object", "move_slide_object"])
            .schema(object(json!({ "index": "integer", "element_id": "string", "action": { "type": "string", "enum": ["update", "delete", "front", "back", "forward", "backward"] }, "text": "string", "rows": rows, "size": "number", "color": color, "fill": color, "stroke": color, "bold": "boolean", "italic": "boolean", "align": align, "valign": valign, "fit": fit, "alt": "string", "behind": "boolean" }), &["element_id"])),
        Tool::new("slide_export", export).description("Save a copy in Documents as pdf (a page a slide), pptx or odp.").aliases(&["export_presentation", "save_presentation_as", "presentation_pdf", "presentation_pptx"]).schema(schema(json!({ "format": { "type": "string", "enum": ["pdf", "pptx", "odp"] } }), &[], false)),
        Tool::new("slide_image", image)
            .description("Put a picture on a slide: `full` behind the text, `left` or `right` beside it, `center` framed, or a box of its own.")
            .aliases(&["slide_picture", "add_slide_image", "presentation_image", "insert_slide_image"])
            .schema(object(json!({ "path": { "type": "string", "description": "The picture in the user's files" }, "media": { "type": "string", "description": "A picture already in the deck (media:<id>)" }, "placement": { "type": "string", "enum": ["full", "left", "right", "center"] }, "fit": fit, "alt": "string" }), &[])),
        Tool::new("slide_import", import).description("Open a .pptx or .odp file from the user's home in Impress.").aliases(&["import_presentation", "open_pptx", "open_odp"]).schema(schema(json!({ "deck_id": null, "path": "string" }), &["path"], false)),
        Tool::new("slide_list", list).description("List the recent presentations, latest first.").aliases(&["list_presentations", "presentations", "list_decks"]).read_only().schema(json!({ "type": "object", "properties": {} })),
        Tool::new("slide_read", read).description("Read a presentation: theme and slides, in the shape slide_edit and slide_write take.").aliases(&["read_presentation", "open_presentation", "get_presentation"]).read_only().schema(schema(json!({}), &[], false)),
        Tool::new("slide_shape", shape)
            .description("Put a text box or a shape on a slide; a line or arrow runs from x,y to x+w,y+h.")
            .aliases(&["slide_text_box", "add_slide_shape", "slide_textbox", "presentation_shape"])
            .schema(object(json!({ "shape": { "type": "string", "enum": ["text", "rect", "ellipse", "line", "arrow"] }, "text": "string", "size": "number", "color": color, "bold": "boolean", "italic": "boolean", "align": align, "valign": valign, "fill": color, "stroke": color, "stroke_width": "number", "behind": "boolean" }), &[])),
        Tool::new("slide_table", table)
            .description("Put a table on a slide, in the theme's colors; keep it to about 6 rows by 5 columns of short text.")
            .aliases(&["add_slide_table", "presentation_table", "insert_slide_table"])
            .schema(object(json!({ "rows": rows, "header": "boolean", "size": "number", "title": { "type": "string", "description": "Title of a new slide" } }), &[])),
        Tool::new("slide_write", write)
            .description("Replace every slide of a presentation, and its theme when given; only for full rewrites. A slide without `elements` keeps the objects at its position.")
            .aliases(&["write_presentation", "set_slides", "rewrite_deck"])
            .schema(schema(json!({ "slides": slides, "theme": theme }), &["slides"], true)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slides_are_read_leniently() {
        let s = one_slide(&json!({ "title": 3, "transition": "Fade", "reveal": "later", "bullets": "one", "columns": ["a", "b"], "elements": [{ "kind": "table", "rows": "| a | b |\n|---|---|\n| 1 | 2 |" }, { "kind": "video" }] }));
        assert_eq!((s.base.title.as_str(), s.base.transition.as_str(), s.base.reveal.as_str()), ("3", "fade", "all"));
        assert_eq!((s.base.bullets.len(), s.elements.len()), (1, 1));
        assert_eq!(s.elements[0].rows, [["a", "b"], ["1", "2"]]);
        assert_eq!(index_of(&json!({ "slide": 3 })), Some(2));
    }

    #[test]
    fn a_rewritten_slide_keeps_its_objects() {
        let old = one_slide(&json!({ "image_side": "left", "elements": [{ "kind": "text", "text": "keep" }] }));
        for (raw, n) in [(json!({ "title": "New" }), 1), (json!({ "elements": [] }), 0)] {
            let mut new = one_slide(&raw);
            keep_objects(&mut new, &raw, Some(&old));
            assert_eq!((new.elements.len(), new.image_side.as_str()), (n, "left"));
        }
    }
}
