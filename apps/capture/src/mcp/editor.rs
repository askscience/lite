//! The video editor's tools: LiteAura's, with its names, parameters and
//! results, on the same project files as the window ([`ops::change`] reads,
//! changes and writes under one lock). Proposals wait for the user on the
//! timeline; the services that listen and speak are the ones the user chose
//! in the editor.

use std::collections::{HashMap, HashSet};

use lite_capture_core::editor::project::{self, Project};
use lite_capture_core::editor::{ops, speech, summary, transcribe, voice};
use lite_capture_core::library;
use lite_mcp::{Args, Tool, ToolError};
use serde_json::{json, Value};

use crate::editor::services_file;
use crate::{home, job, APP};

/// Every operation, for the tools that take them.
const OPS: &str = "[{op, ...}], applied in order. Times are timeline seconds, clip is a clip id, rect is {x,y,w,h} 0..1 of the canvas, radius 0 square to 1 round. \
add_clip{media,track?,at?,in?,out?,speed?,volume?,rect?,radius?}, place_media{media,at?,track? id|new} (a video brings its sound as a linked clip; new makes tracks), move_clip{clip,at?,track?,alone?}, trim_clip{clip,in?,out?,at?,alone?}, \
set_clip{clip,speed?,volume?,fade_in?,fade_out?,opacity?,rect?,radius?,reverse?}, split_clip{clip,t}, razor{t,tracks?}, delete_clip{clip|clips}, ripple_delete{clips}, close_gaps{track?}, ripple_trim{clip,edge:in|out,t}, roll{clip,t} (the cut after clip), \
slip{clip,delta source s}, slide{clip,delta}, duplicate{clips,at?}, lift_range{from,to,tracks?}, cut_ranges{ranges:[[from,to]]} (every track, closes the gaps), insert_media{media,at,in?,out?,mode:insert|overwrite,track?}, remove_media{media} (with its clips), \
freeze_frame{clip,t,dur?}, link{clips}, unlink{clip|clips}, add_track{kind,name?}, delete_track{track}, move_track{track,index}, set_track{track,volume?,muted?,hidden?,locked?,solo?,name?}, \
set_fx{clip, brightness -1..1, contrast 0..3, saturation 0..3, gamma, temperature K, lut path, blur 0..10, sharpen 0..3, vignette 0..1, chroma #rrggbb|\"\", chroma_similarity, chroma_blend, crop_l/t/r/b 0..0.45, flip_h, flip_v, rotate deg, stabilize, gain_db, denoise 0..1}, \
set_keys{clip,prop:x|y|scale|rotate|opacity|volume,keys:[[t from the clip's start,v]]}, add_key{clip,prop,t,v}, delete_key{clip,prop,t}, \
add_transition{clip,edge:in|out,kind,dur} (dissolve, dip_black, dip_white, wipe_left/right/up/down, slide_left/right/up/down, push_left/right, circle_open/close, zoom_in, radial, pixelize, blur), set_transition{id,kind?,dur?}, delete_transition{id}, \
normalize{clips,target? LUFS -16}, duck{clips|track,voice? track,amount_db? -12}, add_overlay{html,at,dur,rect?,name?}, update_overlay{id,...}, delete_overlay{id}, add_caption{at,dur,text}, update_caption{id,at?,dur?,text?}, delete_caption{id}, \
set_captions{captions:[{at,dur,text}]}, add_marker{t,label}, set_style{guide?,css?}.";

const GRAPHIC: &str = "Create or replace (id) an HTML graphic over the video: a title, lower third, chart, diagram, slide, animated or 3D scene. Write one self-contained document: transparent page, no network (inline CSS, JS, SVG, data: images), sized in vw, vh or %. \
Motion follows capture.time (seconds since it appears) in requestAnimationFrame, or CSS animations; never setTimeout or unseeded random: the same time must draw the same frame. <script src=\"lib/three.js\"></script> gives three.js r160 (global THREE; software WebGL, keep scenes small). \
Use the style's CSS variables. With captions, keep the bottom fifth free.";

fn project_schema(more: Value, required: &[&str]) -> Value {
    let mut p = json!({ "project": { "type": "string", "description": "A project id, from capture_projects." } });
    if let (Some(p), Value::Object(m)) = (p.as_object_mut(), more) {
        p.extend(m);
    }
    let required: Vec<&str> = std::iter::once("project").chain(required.iter().copied()).collect();
    json!({ "type": "object", "properties": p, "required": required })
}

pub fn tools() -> Vec<Tool> {
    let ops_schema = |d: &str| json!({ "type": "array", "items": { "type": "object" }, "description": d });
    let files = json!({ "type": "array", "items": { "type": "string" }, "description": "Recording ids or paths of video, sound or pictures in the user's home." });
    vec![
        Tool::new("capture_projects", |_| Ok(json!({ "projects": project::list(&home()) })))
            .title("Video projects")
            .description("The video editor's projects, last changed first.")
            .schema(json!({ "type": "object", "properties": {} }))
            .read_only(),
        Tool::new("capture_project_create", create)
            .title("New video project")
            .description("New video project, optionally with media placed one after another.")
            .schema(json!({ "type": "object", "properties": { "title": { "type": "string" }, "media": files } })),
        Tool::new("capture_project_get", get)
            .title("Read a video project")
            .description("The project as you work on it: tracks, clips with ids and seconds, each media's transcript in segments with ids, fillers and pauses, the recording's events and markers, scenes, style, open proposals, the last export.")
            .schema(project_schema(json!({}), &[]))
            .read_only(),
        Tool::new("capture_import", import)
            .title("Add media")
            .description("Add files to a project, placed at the end of the timeline unless place is false.")
            .schema(project_schema(json!({ "files": files, "place": { "type": "boolean" } }), &["files"])),
        Tool::new("capture_transcribe", listen)
            .title("Transcribe")
            .description("Transcribe the project's media with the service the user chose (words with times, in the background; read them with capture_project_get).")
            .schema(project_schema(json!({ "lang": { "type": "string", "description": "Such as it or en." } }), &[]))
            .idempotent()
            .open_world(),
        Tool::new("capture_edit", edit)
            .title("Edit the video")
            .description("Apply edits now: only when the user asked for that exact change or to edit everything, else capture_propose. All or nothing; returns the new ids.")
            .schema(project_schema(json!({ "ops": ops_schema(OPS) }), &["ops"])),
        Tool::new("capture_propose", propose)
            .title("Propose edits")
            .description("Propose edits the user accepts, rejects or refines on the timeline (new clips and graphics show as ghosts).")
            .schema(project_schema(json!({ "summary": { "type": "string", "description": "One sentence, in the user's language." }, "ops": ops_schema("As in capture_edit.") }), &["summary", "ops"])),
        Tool::new("capture_proposal", proposal)
            .title("Accept or drop a proposal")
            .description("Accept or drop a proposal, only when the user says so.")
            .schema(project_schema(json!({ "proposal": { "type": "string" }, "accept": { "type": "boolean" } }), &["proposal", "accept"])),
        Tool::new("capture_graphic", graphic).title("Draw a graphic").description(GRAPHIC).schema(project_schema(
            json!({
                "html": { "type": "string" },
                "at": { "type": "number" },
                "dur": { "type": "number" },
                "rect": { "type": "object", "description": "{x,y,w,h} 0..1 of the canvas; the whole canvas when left out." },
                "name": { "type": "string" },
                "id": { "type": "string", "description": "The graphic to replace." },
                "propose": { "type": "boolean", "description": "Let the user accept it first." }
            }),
            &[],
        )),
        Tool::new("capture_style", style)
            .title("Set the style")
            .description("Set the project's visual language, kept by every later graphic. After the first graphic the user approves, or when they ask for a new look.")
            .schema(project_schema(
                json!({
                    "guide": { "type": "string", "description": "Palette, type, radii, easing and durations, entrances and exits, density." },
                    "css": { "type": "string", "description": "Custom property declarations only, such as --accent: #2f6bff;" }
                }),
                &[],
            ))
            .idempotent(),
        Tool::new("capture_undo", undo)
            .title("Undo")
            .description("Restore the project as it was before the last change, or a given version.")
            .schema(project_schema(json!({ "version": { "type": "number" } }), &[])),
        Tool::new("capture_export", export)
            .title("Export the video")
            .description("Render the project to a file in the recordings folder's Exports, in the background; capture_project_get says how it goes and where the file is.")
            .schema(project_schema(json!({ "preset": { "type": "string", "enum": ["source", "1080p", "720p", "4k", "vertical", "square", "gif"], "description": "vertical and square crop to fill, the others keep the whole picture." } }), &[])),
        Tool::new("capture_voices", voices)
            .title("Voices")
            .description("The service the user chose to speak, and its voices.")
            .schema(json!({ "type": "object", "properties": { "lang": { "type": "string" } } }))
            .read_only()
            .open_world(),
        Tool::new("capture_voice", speak)
            .title("Record a voice")
            .description("Speak lines with the service the user chose and put them on the timeline: a narrator, or a dialogue with a voice for each speaker. Returns every line's timeline time.")
            .schema(project_schema(
                json!({
                    "lines": { "type": "array", "description": "[{speaker?, text, pause? (seconds after, 0.35)}], or plain strings for one narrator." },
                    "voices": { "type": "object", "description": "{speaker: voice}, from capture_voices." },
                    "voice": { "type": "string", "description": "For every speaker without one." },
                    "lang": { "type": "string", "description": "The video's language, such as it or en." },
                    "speed": { "type": "number", "description": "0.7 to 2." },
                    "at": { "type": "number", "description": "Timeline seconds; the end of the track when left out." },
                    "track": { "type": "string", "description": "a1 (voice) or another sound track." },
                    "captions": { "type": "boolean", "description": "A caption for each line." }
                }),
                &["lines"],
            ))
            .open_world(),
    ]
}

fn id_of(a: &Value) -> Result<String, ToolError> {
    a.require_str("project")
}

/// Changes the project of the arguments; the window follows.
fn change<T>(a: &Value, f: impl FnOnce(&mut Project) -> Result<T, String>) -> Result<(Project, T), ToolError> {
    let r = ops::change(&home(), &id_of(a)?, f)?;
    tell(&r.0.id);
    Ok(r)
}

fn tell(id: &str) {
    lite_core::bus::send(APP, &format!("project {id}"));
}

/// The list under `key`, as JSON or as the text of one (models do both).
fn list(a: &Value, key: &str) -> Vec<Value> {
    match a.get(key) {
        Some(Value::Array(v)) => v.clone(),
        Some(Value::String(s)) => serde_json::from_str(s).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn some_ops(a: &Value) -> Result<Vec<Value>, ToolError> {
    let v = list(a, "ops");
    if v.is_empty() {
        return Err(ToolError::new("missing \"ops\""));
    }
    Ok(v)
}

/// Transcribes new media at once, as the window does, once the user chose who
/// listens (the choice is saved); the desktop's voice listens only when asked.
fn hear(p: &Project) {
    let chosen = services_file().is_file() && speech::Settings::load(&services_file()).transcribe.chosen();
    if chosen && job::heard(&p.media).any(|m| transcribe::cached(&m.path).is_none()) {
        let _ = job::start(&["transcribe", &p.id]);
    }
}

fn create(a: &Value) -> Result<Value, ToolError> {
    let p = ops::create(&home(), a.param_str("title").as_deref(), &a.param_str_list("media").unwrap_or_default())?;
    tell(&p.id);
    hear(&p);
    Ok(json!({ "project": p.id, "summary": summary::summary(&p, false) }))
}

fn get(a: &Value) -> Result<Value, ToolError> {
    let p = ops::load(&home(), &id_of(a)?)?;
    let mut v = summary::summary(&p, false);
    let states = |want: &str| p.media.iter().filter_map(|m| transcribe::state(&m.path).filter(|s| s.state == want).map(|s| (m, s))).collect::<Vec<_>>();
    v["transcribing"] = states("running").iter().map(|(m, s)| json!([m.id, s.progress])).collect();
    let failed = states("failed");
    if !failed.is_empty() {
        v["transcribe_errors"] = failed.iter().map(|(m, s)| json!([m.id, s.error])).collect();
    }
    if let Some(e) = job::exported(&p.id) {
        v["export"] = e;
    }
    Ok(v)
}

fn import(a: &Value) -> Result<Value, ToolError> {
    let files = a.param_str_list("files").unwrap_or_default();
    if files.is_empty() {
        return Err(ToolError::new("missing \"files\""));
    }
    let (p, ids) = change(a, |p| ops::import(&home(), p, &files, a.param_bool("place").unwrap_or(true)))?;
    hear(&p);
    Ok(json!({ "project": p.id, "media": ids }))
}

fn listen(a: &Value) -> Result<Value, ToolError> {
    let p = ops::load(&home(), &id_of(a)?)?;
    let service = speech::Settings::load(&services_file()).transcribe;
    if !service.chosen() {
        return Err(ToolError::new("nobody was chosen to transcribe: the user picks a service in the Capture editor, Text panel"));
    }
    service.check().map_err(|e| ToolError::new(e.to_string()))?;
    let media: Vec<Value> = job::heard(&p.media).map(|m| json!({ "media": m.id, "state": if transcribe::cached(&m.path).is_some() { "done" } else { "running" } })).collect();
    if media.iter().any(|m| m["state"] == "running") {
        let lang = a.param_str("lang").filter(|l| !l.is_empty());
        let args: Vec<&str> = ["transcribe", &p.id].into_iter().chain(lang.as_deref()).collect();
        job::start(&args)?;
    }
    Ok(json!({ "media": media }))
}

fn edit(a: &Value) -> Result<Value, ToolError> {
    let list = some_ops(a)?;
    let (p, ids) = change(a, |p| project::apply_all_ai(p, &list))?;
    Ok(json!({ "project": p.id, "created": ids, "duration": p.duration(), "revision": p.revision }))
}

fn propose(a: &Value) -> Result<Value, ToolError> {
    let list = some_ops(a)?;
    let (p, id) = change(a, |p| ops::propose(p, &a.param_str("summary").unwrap_or_default(), list))?;
    Ok(json!({ "project": p.id, "proposal": id }))
}

fn proposal(a: &Value) -> Result<Value, ToolError> {
    let id = a.require_str("proposal")?;
    let accept = a.param_bool("accept").unwrap_or(false);
    let (p, _) = change(a, |p| {
        if !p.proposals.iter().any(|x| x.id == id) {
            return Err("proposal not found".into());
        }
        if accept {
            ops::accept(p, &id)?;
        } else {
            ops::reject(p, &id);
        }
        Ok(())
    })?;
    Ok(json!({ "project": p.id, "accepted": accept, "duration": p.duration() }))
}

fn graphic(a: &Value) -> Result<Value, ToolError> {
    let replaces = a.param_str("id").is_some();
    if !replaces && a.param_str("html").is_none_or(|h| h.trim().is_empty()) {
        return Err(ToolError::new("missing \"html\""));
    }
    let mut op = a.clone();
    if let Some(o) = op.as_object_mut() {
        o.remove("project");
        o.remove("propose");
        o.insert("op".into(), json!(if replaces { "update_overlay" } else { "add_overlay" }));
    }
    let name = a.param_str("name").unwrap_or_else(|| "Graphic".into());
    if a.param_bool("propose").unwrap_or(false) {
        let (p, id) = change(a, |p| ops::propose(p, &name, vec![op]))?;
        let ghost = p.proposals.iter().find(|x| x.id == id).and_then(|x| x.ops.first()?.get("_ghost_id").cloned());
        return Ok(json!({ "project": p.id, "proposal": id, "graphic": ghost }));
    }
    let (p, ids) = change(a, |p| project::apply_all_ai(p, &[op]))?;
    Ok(json!({ "project": p.id, "graphic": ids.first() }))
}

fn style(a: &Value) -> Result<Value, ToolError> {
    let mut op = json!({ "op": "set_style" });
    for k in ["guide", "css"] {
        if let Some(v) = a.param_str(k) {
            op[k] = json!(v);
        }
    }
    let (p, _) = change(a, |p| project::apply_all_ai(p, &[op]))?;
    Ok(json!({ "project": p.id, "style": p.style }))
}

fn undo(a: &Value) -> Result<Value, ToolError> {
    let (p, ts) = ops::undo(&home(), &id_of(a)?, a.param_f64("version").map(|v| v as u64))?;
    tell(&p.id);
    Ok(json!({ "project": p.id, "restored": ts }))
}

fn export(a: &Value) -> Result<Value, ToolError> {
    let p = ops::load(&home(), &id_of(a)?)?;
    if p.duration() <= 0.0 {
        return Err(ToolError::new("the timeline is empty"));
    }
    if job::exported(&p.id).is_some_and(|e| matches!(e["state"].as_str(), Some("rendering" | "encoding"))) {
        return Err(ToolError::new("an export of this project is already running"));
    }
    let preset = a.param_str("preset").unwrap_or_else(|| "source".into());
    job::start(&["export", &p.id, &preset])?;
    Ok(json!({ "project": p.id, "preset": preset, "state": "rendering" }))
}

/// Who speaks, once the user chose.
fn speaker() -> Result<speech::Service, ToolError> {
    let s = speech::Settings::load(&services_file()).speak;
    if !s.chosen() {
        return Err(ToolError::new("nobody was chosen to speak: the user picks a service in the Capture editor, AI panel"));
    }
    Ok(s)
}

fn voices(a: &Value) -> Result<Value, ToolError> {
    let s = speaker()?;
    let list = speech::voices(&s, &a.param_str("lang").unwrap_or_else(|| "en".into())).map_err(|e| ToolError::new(e.to_string()))?;
    Ok(json!({ "service": s.id, "voices": list, "narrator": s.voice }))
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// The lines, in the few ways models write them: objects, plain strings, or
/// one text.
fn lines(a: &Value) -> Vec<voice::Line> {
    let pause = a.param_f64("pause").unwrap_or(0.35);
    let raw = match a.get("lines") {
        Some(Value::Array(v)) => v.clone(),
        Some(t @ Value::String(_)) => vec![t.clone()],
        _ => a.get("text").cloned().into_iter().collect(),
    };
    let one = |l: &Value| {
        let text = l.as_str().or(l["text"].as_str())?.trim().to_string();
        let speaker = l["speaker"].as_str().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("narrator").to_string();
        (!text.is_empty()).then(|| voice::Line { speaker, text, pause: l["pause"].as_f64().unwrap_or(pause) })
    };
    raw.iter().filter_map(one).collect()
}

fn speak(a: &Value) -> Result<Value, ToolError> {
    let lines = lines(a);
    if lines.is_empty() {
        return Err(ToolError::new("missing \"lines\": [{speaker?, text, pause?}] or [\"text\", ...]"));
    }
    let service = speaker()?;
    let id = id_of(a)?;
    let track = a.param_str("track").unwrap_or_else(|| "a1".into());
    if ops::load(&home(), &id)?.track(&track).is_none() {
        return Err(ToolError::new(format!("no track {track}")));
    }
    let mut voices: HashMap<String, String> = a.get("voices").and_then(Value::as_object).into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect();
    if let Some(v) = a.param_str("voice") {
        for l in &lines {
            voices.entry(l.speaker.clone()).or_insert_with(|| v.clone());
        }
    }
    let rq = voice::Request { service, lang: a.param_str("lang").unwrap_or_else(|| "en".into()), speed: a.param_f64("speed").unwrap_or(1.0) as f32, lines, voices };
    let dir = library::capture_dir(&home()).join("Voices");
    let (file, timed) = voice::render(&rq, &dir, &format!("voice-{}", project::now_ms())).map_err(|e| ToolError::new(e.to_string()))?;
    let several = timed.iter().map(|t| &t.speaker).collect::<HashSet<_>>().len() > 1;
    let captions = a.param_bool("captions").unwrap_or(false);
    let r = change(a, |p| {
        let end = p.clips.iter().filter(|c| c.track == track).map(|c| c.end()).fold(0.0, f64::max);
        let at = a.param_f64("at").unwrap_or(end).max(0.0);
        let media = ops::import(&home(), p, &[file.display().to_string()], false)?.pop().ok_or("the voice could not be added")?;
        let mut list = vec![json!({ "op": "add_clip", "media": media, "track": track, "at": at })];
        if captions {
            list.extend(timed.iter().map(|t| {
                let text = if several { format!("{}: {}", t.speaker, t.text) } else { t.text.clone() };
                json!({ "op": "add_caption", "at": at + t.at, "dur": t.dur.max(0.6), "text": text })
            }));
        }
        let created = project::apply_all_ai(p, &list)?;
        Ok((at, media, created.first().cloned()))
    });
    let (p, (at, media, clip)) = r.inspect_err(|_| {
        let _ = std::fs::remove_file(&file);
    })?;
    let said: Vec<Value> = timed.iter().map(|t| json!({ "speaker": t.speaker, "voice": t.voice, "text": t.text, "at": round2(at + t.at), "dur": round2(t.dur) })).collect();
    let end = timed.last().map_or(at, |t| at + t.at + t.dur);
    Ok(json!({ "project": p.id, "media": media, "clip": clip, "track": track, "at": at, "end": round2(end), "lines": said, "revision": p.revision }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_come_in_a_few_shapes() {
        let said = |v: Value| lines(&v).into_iter().map(|l| (l.speaker, l.text, l.pause)).collect::<Vec<_>>();
        assert_eq!(said(json!({ "lines": ["one", " ", { "speaker": "Ann", "text": "two", "pause": 1 }] })), [("narrator".into(), "one".into(), 0.35), ("Ann".into(), "two".into(), 1.0)]);
        assert_eq!(said(json!({ "text": "all", "pause": 0 })), [("narrator".to_string(), "all".to_string(), 0.0)]);
        assert!(said(json!({})).is_empty());
    }

    /// Every operation the tools name exists: each is known, whatever it
    /// thinks of its missing arguments.
    #[test]
    fn the_operations_named_exist() {
        let named = |s: &str| s.split(|c: char| !(c.is_ascii_lowercase() || c == '_' || c == '{')).filter_map(|w| w.split_once('{').map(|w| w.0.to_string())).filter(|w| w.contains('_') || ["razor", "roll", "slip", "slide", "duplicate", "link", "unlink", "normalize", "duck"].contains(&w.as_str())).collect::<Vec<_>>();
        let all = named(OPS);
        assert!(all.len() > 40, "{all:?}");
        for op in all {
            if let Err(e) = project::apply_all_ai(&mut Project::default(), &[json!({ "op": op })]) {
                assert!(!e.contains("unknown op"), "{op}: {e}");
            }
        }
    }
}
