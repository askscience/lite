//! `lite-studio --mcp`: Studio's tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md). Ported from LiteAura's agent tools
//! (`plugins/studio/src/tools`): the same names, parameters and results, on
//! the window's database and the same engine. A tool that changes something
//! tells the window: the arrangement it changed, or a new track to place.

use lite_compat::Db;
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_studio_core::sound::Format;
use lite_studio_core::engine::{self, Arrangement, TrackConfig};
use lite_studio_core::{catalog, edit, files, store};
use serde_json::{json, Value};

use crate::{home, open_db, APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");
const TRACK: &str = "A track: its track_id or exact title.";
const ARR: &str = "An arrangement: its id or exact title. Default: the most recent one.";

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    crate::setup_core();
    std::thread::spawn(|| lite_studio_core::plug::find(|| {}));
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Studio");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// After a change: the window takes it in, the widgets read their data again.
fn tell(what: &str) {
    lite_core::bus::send(APP, what);
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

fn db() -> Result<Db, ToolError> {
    open_db().ok_or_else(|| ToolError::new("the Studio's projects cannot be opened"))
}

/// The voice of a pattern, for the schemas.
fn voice_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "kind": { "type": "string", "description": "kick snare hat clap tom perc rim cowbell shaker crash ride, bass sub pluck lead pad organ ep bell strings brass synthme fm, drumkit, grid, sample (a sound file), sampler and sfkit (SoundFonts), or a CLAP or VST3 instrument (clap:ID, vst3:ID: studio_catalog, plugins)." },
            "rhythm": { "type": "string", "description": "\"e4,0\" (hits,rotation) or \"x...x...\"." },
            "notes": { "type": "array", "items": { "type": "object" }, "description": "[{step, length, degree, octave, velocity?, nudge?, exact?}]; same step = chord. Finer than 16ths: nudge = where in the step it starts (0 to 1; 0.25 = one 64th later), exact = its length in steps (0.25 = a 64th). drumkit: degree = pad 0-15. A single drum plays its notes when its rhythm is empty." },
            "degree": { "type": "integer" },
            "octave": { "type": "integer" },
            "level": { "type": "number" },
            "pan": { "type": "number" },
            "accent": { "type": "number" },
            "synth": { "type": "object", "description": "Parameters by name (studio_catalog)." },
            "fx": { "type": "array", "items": { "type": "object" }, "description": "[{kind, params, file?}]: filter, eq, compressor, gate, deesser, distortion, bitcrush, chorus, phaser, delay, reverb, convolution (space 0 to 3: room, hall, cathedral, plate; 4: the sound file in file). Their params: studio_catalog." },
            "midi": { "type": "array", "items": { "type": "object" } },
            "pads": { "type": "array", "items": { "type": "object" } },
            "macros": { "type": "array", "items": { "type": "object" } },
            "grid": { "type": "object", "description": "{modules:[{id,kind,params,off}], cables:[{from:[id,port],to:[id,port]}], voices}: voices is how many notes sound together; macros and lines name a knob grid.<module id>.<key>." },
            "wave": { "type": "string" },
            "soundfont": { "type": "string" },
            "sample": { "type": "object", "description": "kind sample: {src, cuts?}; src as in audio clips, cuts in seconds. synth.slice: 0 keys play it by pitch, 1 a slice per attack, 2 equal parts (synth.parts), 3 at cuts. With slices the first is on key synth.root (MIDI, default 57 = degree 0 octave -1), the next ones a semitone up each." }
        },
        "required": ["kind"]
    })
}

fn pattern_props(voices: Value) -> Value {
    json!({
        "title": { "type": "string" },
        "bpm": { "type": "number", "minimum": 40, "maximum": 240 },
        "steps": { "type": "integer", "minimum": 4, "maximum": 64, "description": "16th notes, default 16." },
        "swing": { "type": "number", "minimum": 0, "maximum": 1 },
        "tuning": { "type": "string", "enum": engine::TUNINGS },
        "voices": { "type": "array", "items": voices },
        "fx": { "type": "object", "description": "reverb_mix, delay_mix, glue, ceiling, loudness, master_drive, master_width..." }
    })
}

fn pattern_schema(extra: Value, required: &[&str]) -> Value {
    let mut p = pattern_props(voice_schema());
    for (k, v) in extra.as_object().into_iter().flatten() {
        p[k] = v.clone();
    }
    json!({ "type": "object", "properties": p, "required": required })
}

fn track_schema() -> Value {
    json!({ "type": "object", "properties": { "track_id": { "type": "string", "description": TRACK } }, "required": ["track_id"] })
}

fn delete_schema(id: &str, what: &str) -> Value {
    json!({ "type": "object", "properties": { id: { "type": "string", "description": what }, "confirm": { "type": "boolean", "description": "Must be true." } }, "required": [id, "confirm"] })
}

pub fn tools() -> Vec<Tool> {
    vec![
        Tool::new("studio_catalog", |a| match a.get("plugin").and_then(|v| v.as_str()) {
            Some(p) => catalog::plugin_json(p).ok_or_else(|| ToolError::new(format!("no plug-in {p} on this computer: studio_catalog lists them"))),
            None => Ok(catalog::catalog_json()),
        })
            .title("Studio catalog")
            .description("Every instrument, effect, Grid module, MIDI effect, tuning and master option, with parameter names, ranges and defaults, and the CLAP and VST3 plug-ins on this computer. With plugin: the parameters of that one.")
            .aliases(&["studio_instruments", "studio_params"])
            .schema(json!({ "type": "object", "properties": { "plugin": { "type": "string", "description": "The kind (clap:ID, vst3:ID) or the name of a plug-in." } } }))
            .read_only(),
        Tool::new("studio_list", |_| {
            let rows = store::list(&db()?, USER)?;
            let tracks: Vec<Value> = rows.iter().map(store::meta_json).collect();
            Ok(json!({ "count": tracks.len(), "tracks": tracks }))
        })
        .title("Saved patterns")
        .description("The user's saved patterns (tracks), newest first.")
        .aliases(&["list_tracks", "tracks"])
        .schema(json!({ "type": "object", "properties": {} }))
        .read_only(),
        Tool::new("studio_create", create)
            .title("Compose a pattern")
            .description("Compose a pattern, render it and put it on a new track of the open project. Returns its track_id, loudness and peak.")
            .aliases(&["make_beat", "compose_track", "new_track"])
            .schema(pattern_schema(json!({}), &["voices"])),
        Tool::new("studio_get", |a| {
            let db = db()?;
            let id = track_id(&db, a)?;
            Ok(store::full_json(&store::get(&db, USER, &id)?.ok_or_else(|| ToolError::new("studio track not found"))?))
        })
        .title("Read a pattern")
        .description("A saved pattern's metadata and its full config.")
        .aliases(&["get_track", "track_info"])
        .schema(track_schema())
        .read_only(),
        Tool::new("studio_update", update)
            .title("Change a pattern")
            .description("Replace a saved pattern's config (send it whole, from studio_get); then studio_render.")
            .aliases(&["update_track", "edit_track"])
            .schema(pattern_schema(json!({ "track_id": { "type": "string", "description": TRACK } }), &["track_id", "voices"]))
            .idempotent(),
        Tool::new("studio_render", render)
            .title("Render a pattern")
            .description("Render a saved pattern again from its config. Returns its length, loudness and peak.")
            .aliases(&["render_track", "re_render"])
            .schema(track_schema())
            .idempotent(),
        Tool::new("studio_delete", |a| {
            confirmed(a)?;
            let db = db()?;
            let id = track_id(&db, a)?;
            let title = store::delete(&db, &id, USER)?;
            tell("refresh");
            Ok(json!({ "track_id": id, "title": title.unwrap_or_default() }))
        })
        .title("Delete a pattern")
        .description("Permanently delete a saved pattern.")
        .aliases(&["delete_track", "remove_track"])
        .schema(delete_schema("track_id", TRACK))
        .destructive(),
        Tool::new("studio_analyze", |a| {
            let cfg = engine::parse_config(a).map_err(ToolError::new)?;
            let a = engine::analyze(&cfg).map_err(ToolError::new)?;
            serde_json::to_value(a).map_err(|e| ToolError::new(e.to_string()))
        })
        .title("Measure a pattern")
        .description("Render a pattern without saving it and measure it: lufs, peak, rms_db, crest_db, clipped, range_lu, bands (sub, low, mid, highmid, air).")
        .aliases(&["analyze_track", "measure_track", "check_mix"])
        .schema(pattern_schema(json!({}), &["voices"]))
        .read_only(),
        Tool::new("studio_preset_list", |_| {
            let presets: Vec<Value> = store::list_presets(&db()?, USER)?.iter().map(store::preset_json).collect();
            Ok(json!({ "count": presets.len(), "presets": presets }))
        })
        .title("Instrument presets")
        .description("Saved presets: instruments, SynthMe synths and WaveMe patches.")
        .aliases(&["list_presets", "presets"])
        .schema(json!({ "type": "object", "properties": {} }))
        .read_only(),
        Tool::new("studio_preset_save", preset_save)
            .title("Save a preset")
            .description("Save a reusable sound: params as in a voice (synth, midi, fx, level, pan; grid for a WaveMe patch).")
            .aliases(&["save_preset", "save_instrument"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "description": "An instrument kind, synthme (default) or grid." },
                    "name": { "type": "string" },
                    "params": { "type": "object" }
                },
                "required": ["name", "params"]
            })),
        Tool::new("studio_preset_delete", |a| {
            let id = a.param_str("id").ok_or_else(|| ToolError::new("id required"))?;
            let name = store::delete_preset(&db()?, &id, USER)?.ok_or_else(|| ToolError::new("preset not found"))?;
            tell("refresh");
            Ok(json!({ "id": id, "name": name }))
        })
        .title("Delete a preset")
        .description("Delete a saved preset.")
        .aliases(&["delete_preset"])
        .schema(json!({ "type": "object", "properties": { "id": { "type": "string", "description": "From studio_preset_list." } }, "required": ["id"] }))
        .destructive(),
        Tool::new("studio_arrangement_list", |_| {
            let v: Vec<Value> = store::list_arrangements(&db()?, USER)?.iter().map(store::arr_meta_json).collect();
            Ok(json!({ "count": v.len(), "arrangements": v }))
        })
        .title("Projects")
        .description("The user's arrangements (projects), newest first.")
        .aliases(&["list_arrangements", "arrangements"])
        .schema(json!({ "type": "object", "properties": {} }))
        .read_only(),
        Tool::new("studio_arrangement_get", |a| {
            let db = db()?;
            let wanted = a.param_str("id").ok_or_else(|| ToolError::new("id required"))?;
            let id = store::resolve_arrangement_id(&db, USER, &wanted)?.ok_or_else(|| ToolError::new("arrangement not found"))?;
            Ok(store::arr_full_json(&store::get_arrangement(&db, USER, &id)?.ok_or_else(|| ToolError::new("arrangement not found"))?))
        })
        .title("Read a project")
        .description("A full arrangement: tracks, clips, automation, master.")
        .aliases(&["get_arrangement"])
        .schema(json!({ "type": "object", "properties": { "id": { "type": "string", "description": "Its id or exact title." } }, "required": ["id"] }))
        .read_only(),
        Tool::new("studio_arrangement_save", arrangement_save)
            .title("Save a project")
            .description("Create an arrangement, or replace the one with this id. For later changes prefer studio_arrangement_edit.")
            .aliases(&["save_arrangement", "create_arrangement"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Only to replace an existing one." },
                    "title": { "type": "string" },
                    "bpm": { "type": "number" },
                    "length_beats": { "type": "number" },
                    "master": { "type": "number" },
                    "fx": { "type": "object", "description": "glue, ceiling, loudness, master_gain, master_drive, master_width." },
                    "master_fx": { "type": "array", "items": { "type": "object" } },
                    "returns": { "type": "object", "description": "{reverb:{size,damping,predelay,width}, delay:{sync,feedback,damp,ping_pong}, reverb_level, delay_level}." },
                    "tracks": { "type": "array", "items": { "type": "object" }, "description": "[{id, name, kind: instrument|audio|bus, color, mute, solo, level, pan, fx, sends:{reverb,delay}, out: a bus's id (none: the mix), to:[{bus,level,pre}], mods:[{kind: lfo|steps|envelope|follower, params, steps:[0..1], side: a track's id, to:[{param: as in automation, amount:-1..1}]}], automation:{lanes:[{param,points:[{beat,value}]}]}}]." },
                    "clips": { "type": "array", "items": { "type": "object" }, "description": "[{track, start, length_beats?, loop?, gain_db?, pattern (as studio_create) | audio:{src, offset (s), fade_in, fade_out, bpm (the file's own tempo), follow (true: stretched to the project's tempo), semitones}}]; start in beats." }
                },
                "required": ["tracks", "clips"]
            })),
        Tool::new("studio_arrangement_edit", arrangement_edit)
            .title("Edit a project")
            .description("Change an arrangement with up to 64 small operations, in order. op: set, add_track, update_track, remove_track, add_clip (without pattern or audio it is empty, with the track's own instrument), update_clip, remove_clip, set_automation. Returns the updated summary.")
            .aliases(&["edit_arrangement", "studio_edit"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "arrangement_id": { "type": "string", "description": ARR },
                    "ops": { "type": "array", "items": {
                        "type": "object",
                        "properties": {
                            "op": { "type": "string", "enum": ["set", "add_track", "update_track", "remove_track", "add_clip", "update_clip", "remove_clip", "set_automation"] },
                            "track": { "type": "string", "description": "A track's id or name." },
                            "index": { "type": "integer", "description": "A clip's, from studio_arrangement_get." },
                            "param": { "type": "string", "description": "track.level, track.pan, send.reverb, send.delay, voice.<i>.<param>, fx.<j>.<key>, master.master_gain, master.master_width." },
                            "points": { "type": "array", "items": { "type": "object" }, "description": "[{beat, value}]; empty removes the lane." }
                        },
                        "required": ["op"]
                    }, "description": "set: title, bpm, length_beats, master, fx (merged), master_fx, returns. Tracks: name, kind, level, pan, mute, solo, sends, out, to, fx, mods, color (a track of kind bus gathers others: they name it in out or to; a compressor or a gate in fx follows another track with side: its id). Clips: start, length_beats, gain_db, loop, offset_beats, pattern, audio." }
                },
                "required": ["ops"]
            })),
        Tool::new("studio_arrangement_delete", |a| {
            confirmed(a)?;
            let db = db()?;
            let id = a.param_str("id").ok_or_else(|| ToolError::new("id required"))?;
            let title = store::delete_arrangement(&db, &id, USER)?.ok_or_else(|| ToolError::new("arrangement not found"))?;
            tell("refresh");
            Ok(json!({ "id": id, "title": title }))
        })
        .title("Delete a project")
        .description("Permanently delete an arrangement, by its id.")
        .aliases(&["delete_arrangement"])
        .schema(delete_schema("id", "The arrangement's id."))
        .destructive(),
        Tool::new("studio_mix_analyze", |a| {
            let (id, v) = load(&db()?, a)?;
            let arr = engine::parse_arrangement(&v).map_err(ToolError::new)?;
            let mut out = files::analyze_mix(&arr, &home()).map_err(ToolError::new)?;
            out["id"] = json!(id);
            Ok(out)
        })
        .title("Measure a mix")
        .description("Render an arrangement and measure the master (as studio_analyze), the loudness trim, and each track's lufs and peak after its fader.")
        .aliases(&["analyze_mix", "studio_arrangement_analyze"])
        .schema(json!({ "type": "object", "properties": { "arrangement_id": { "type": "string", "description": ARR } } }))
        .read_only(),
        Tool::new("studio_export", export)
            .title("Export a song")
            .description("Master an arrangement and save it under Music/Studio/ as WAV (default), FLAC, MP3, Ogg or Opus, or its notes as a MIDI file. Returns its path and, for a sound, lufs, peak and duration_ms.")
            .aliases(&["export_song", "studio_bounce", "studio_arrangement_export"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "arrangement_id": { "type": "string", "description": ARR },
                    "name": { "type": "string" },
                    "format": { "type": "string", "enum": ["wav", "flac", "mp3", "ogg", "opus", "mid"] },
                    "bits": { "type": "integer", "enum": [16, 24], "description": "WAV and FLAC." }
                }
            })),
        Tool::new("studio_audio_info", |a| match a.param_str("path") {
            Some(p) => {
                let p = p.trim().trim_start_matches("~/").to_string();
                Ok(files::audio_info(&home(), &p, 16).map_err(ToolError::new)?.json(&p))
            }
            None => Ok(json!({ "files": files::library(&home()).iter().take(40).map(|e| e.json()).collect::<Vec<_>>() })),
        })
        .title("Audio file facts")
        .description("A sound file's duration, tempo (bpm, may be null) and loudness. Without path: the sound and MIDI files under Music/, newest first.")
        .aliases(&["audio_info", "song_tempo"])
        .schema(json!({ "type": "object", "properties": { "path": { "type": "string", "description": "Relative to the home folder: Music/song.wav." } } }))
        .read_only(),
        Tool::new("studio_import_audio", import_audio)
            .title("Place an audio file")
            .description("Put a sound file (WAV, FLAC, MP3, Ogg, Opus, M4A, AIFF) on a new audio track of an arrangement (the most recent, or a new one with create). A MIDI file becomes tracks of notes, one for each instrument.")
            .aliases(&["import_song", "add_audio_track", "studio_add_song"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative to the home folder: Music/song.wav." },
                    "arrangement_id": { "type": "string", "description": ARR },
                    "create": { "type": "boolean", "description": "Start a new arrangement around the file." },
                    "track_name": { "type": "string" },
                    "start_beat": { "type": "number", "minimum": 0 },
                    "match_tempo": { "type": "boolean", "description": "Set the project's bpm to the file's (default: with create)." },
                    "level": { "type": "number" }
                },
                "required": ["path"]
            })),
    ]
}

fn confirmed(a: &Value) -> Result<(), ToolError> {
    if a.param_bool("confirm").unwrap_or(false) {
        Ok(())
    } else {
        Err(ToolError::new("confirm required: set `confirm: true` to delete"))
    }
}

fn track_id(db: &Db, a: &Value) -> Result<String, ToolError> {
    store::resolve_id(db, USER, &a.param_str("track_id").unwrap_or_default())?.ok_or_else(|| ToolError::new("studio track not found"))
}

fn title_of(t: &str) -> String {
    if t.trim().is_empty() {
        "Untitled".into()
    } else {
        t.trim().into()
    }
}

/* ── patterns ───────────────────────────────────────────────── */

fn create(a: &Value) -> Result<Value, ToolError> {
    let cfg = engine::parse_config(a).map_err(ToolError::new)?;
    let r = engine::render_track(&cfg).map_err(ToolError::new)?;
    let (id, title) = (store::new_id(), title_of(&cfg.title));
    store::insert(&db()?, &id, USER, &cfg, &title, r.duration_ms as i64, r.wav)?;
    tell(&format!("track {id}"));
    Ok(json!({
        "track_id": id,
        "title": title,
        "bpm": cfg.bpm,
        "steps": cfg.steps,
        "tuning": cfg.tuning,
        "duration_ms": r.duration_ms,
        "has_audio": true,
        "sample_rate": r.sample_rate,
        "lufs": r.lufs,
        "peak": r.peak,
        "voices": { "title": cfg.title, "bpm": cfg.bpm, "steps": cfg.steps, "tuning": cfg.tuning, "voices": cfg.voices.len(), "kinds": cfg.voices.iter().map(|v| v.kind.as_str()).collect::<Vec<_>>() },
    }))
}

fn update(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let id = track_id(&db, a)?;
    let cfg = engine::parse_config(a).map_err(ToolError::new)?;
    let title = title_of(&cfg.title);
    if !store::update_config(&db, &id, USER, &cfg, &title)? {
        return Err(ToolError::new("studio track not found"));
    }
    tell("refresh");
    Ok(json!({ "track_id": id, "title": title, "bpm": cfg.bpm, "steps": cfg.steps, "tuning": cfg.tuning, "has_audio": false }))
}

fn render(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let id = track_id(&db, a)?;
    let row = store::get(&db, USER, &id)?.ok_or_else(|| ToolError::new("studio track not found"))?;
    let cfg: TrackConfig = serde_json::from_str(&row.7).map_err(|e| ToolError::new(e.to_string()))?;
    let r = engine::render_track(&cfg).map_err(ToolError::new)?;
    store::update_render(&db, &id, USER, r.duration_ms as i64, r.wav)?;
    tell("refresh");
    Ok(json!({ "track_id": id, "title": row.1, "duration_ms": r.duration_ms, "has_audio": true, "lufs": r.lufs, "peak": r.peak }))
}

fn preset_save(a: &Value) -> Result<Value, ToolError> {
    let pick = |k: &str, d: &str| a.param_str(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| d.to_string());
    let (kind, name, id) = (pick("kind", "synthme"), pick("name", "Preset"), store::new_id());
    let params = a.get("params").cloned().unwrap_or(json!({}));
    store::insert_preset(&db()?, &id, USER, &kind, &name, &params.to_string())?;
    tell("refresh");
    Ok(json!({ "id": id, "kind": kind, "name": name }))
}

/* ── arrangements ───────────────────────────────────────────── */

/// An arrangement by id or title, or the most recently edited one.
fn load(db: &Db, a: &Value) -> Result<(String, Value), ToolError> {
    let id = match a.param_str("arrangement_id").or_else(|| a.param_str("id")) {
        Some(w) => store::resolve_arrangement_id(db, USER, &w)?.ok_or_else(|| ToolError::new(format!("arrangement `{w}` not found")))?,
        None => store::list_arrangements(db, USER)?.into_iter().next().map(|r| r.0).ok_or_else(|| ToolError::new("there is no arrangement yet: create one with studio_arrangement_save"))?,
    };
    let row = store::get_arrangement(db, USER, &id)?.ok_or_else(|| ToolError::new("arrangement not found"))?;
    Ok((id, store::arr_full_json(&row)))
}

/// Validates and stores an arrangement.
fn save(db: &Db, id: &str, value: &Value) -> Result<Arrangement, ToolError> {
    let arr = engine::parse_arrangement(value).map_err(ToolError::new)?;
    store::update_arrangement(db, id, USER, &title_of(&arr.title), &arr)?;
    tell(&format!("changed {id}"));
    Ok(arr)
}

fn arrangement_save(a: &Value) -> Result<Value, ToolError> {
    let arr = engine::parse_arrangement(a).map_err(ToolError::new)?;
    let title = title_of(&arr.title);
    let db = db()?;
    let id = match a.param_str("id") {
        Some(id) => {
            if !store::update_arrangement(&db, &id, USER, &title, &arr)? {
                return Err(ToolError::new("arrangement not found"));
            }
            id
        }
        None => {
            let id = store::new_id();
            store::insert_arrangement(&db, &id, USER, &title, &arr)?;
            id
        }
    };
    tell(&format!("changed {id}"));
    Ok(json!({ "id": id, "title": title }))
}

fn summary(arr: &Arrangement) -> Value {
    json!({
        "title": arr.title,
        "bpm": arr.bpm,
        "length_beats": arr.length_beats,
        "tracks": arr.tracks.iter().map(|t| json!({
            "id": t.id, "name": t.name, "kind": t.kind, "level": t.level, "pan": t.pan,
            "mute": t.mute, "solo": t.solo, "sends": t.sends, "out": t.out, "to": t.to, "mods": t.mods, "fx": t.fx.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "clips": arr.clips.iter().enumerate().map(|(i, c)| json!({
            "index": i, "track": c.track, "start": c.start, "length_beats": c.length_beats,
            "audio": c.audio.as_ref().map(|a| a.src.as_str()),
            "pattern": if c.audio.is_none() { Some(c.pattern.title.as_str()) } else { None },
        })).collect::<Vec<_>>(),
    })
}

fn arrangement_edit(a: &Value) -> Result<Value, ToolError> {
    let ops = a.get("ops").and_then(|v| v.as_array()).ok_or_else(|| ToolError::new("ops required (an array)"))?;
    if ops.len() > 64 {
        return Err(ToolError::new("at most 64 ops per call"));
    }
    let db = db()?;
    let (id, mut value) = load(&db, a)?;
    let mut applied = Vec::new();
    for op in ops {
        applied.push(apply_op(&mut value, op)?);
    }
    let mut out = summary(&save(&db, &id, &value)?);
    out["id"] = json!(id);
    out["applied"] = json!(applied);
    Ok(out)
}

fn track_index(v: &Value, key: &str) -> Result<usize, ToolError> {
    let tracks = v["tracks"].as_array().ok_or_else(|| ToolError::new("arrangement has no tracks"))?;
    tracks
        .iter()
        .position(|t| t["id"].as_str() == Some(key) || t["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(key)))
        .ok_or_else(|| ToolError::new(format!("no track `{key}` (use a track id or name)")))
}

fn merge(dst: &mut Value, src: &Value, keys: &[&str]) {
    for k in keys {
        if let Some(v) = src.get(*k) {
            dst[*k] = v.clone();
        }
    }
}

fn push(v: &mut Value, list: &str, item: Value) {
    if let Some(a) = v[list].as_array_mut() {
        a.push(item);
    }
}

/// Apply one edit operation to an arrangement value.
fn apply_op(v: &mut Value, op: &Value) -> Result<String, ToolError> {
    let kind = op["op"].as_str().ok_or_else(|| ToolError::new("each op needs an `op` field"))?;
    let need = |k: &str| op[k].as_str().ok_or_else(|| ToolError::new(format!("{kind} needs `{k}`")));
    match kind {
        "set" => {
            merge(v, op, &["title", "bpm", "length_beats", "master", "master_fx", "returns"]);
            if let Some(fx) = op.get("fx").and_then(|f| f.as_object()) {
                if !v["fx"].is_object() {
                    v["fx"] = json!({});
                }
                for (k, val) in fx {
                    v["fx"][k] = val.clone();
                }
            }
            Ok("set".into())
        }
        "add_track" => {
            let id = op["id"].as_str().map(str::to_string).unwrap_or_else(|| format!("t-{}", store::short_id()));
            let mut t = json!({ "id": id, "name": op["name"].as_str().unwrap_or("Track"), "level": 0.8, "pan": 0.0 });
            merge(&mut t, op, &["kind", "level", "pan", "mute", "solo", "sends", "out", "to", "fx", "mods", "color", "automation"]);
            push(v, "tracks", t);
            Ok(format!("added track {id}"))
        }
        "update_track" => {
            let key = need("track")?;
            let i = track_index(v, key)?;
            merge(&mut v["tracks"][i], op, &["name", "kind", "level", "pan", "mute", "solo", "sends", "out", "to", "fx", "mods", "color"]);
            Ok(format!("updated track {key}"))
        }
        "remove_track" => {
            let key = need("track")?;
            let i = track_index(v, key)?;
            let id = v["tracks"][i]["id"].clone();
            if let Some(a) = v["tracks"].as_array_mut() {
                a.remove(i);
            }
            if let Some(a) = v["clips"].as_array_mut() {
                a.retain(|c| c["track"] != id);
            }
            Ok(format!("removed track {key}"))
        }
        "add_clip" => {
            let i = track_index(v, need("track")?)?;
            let mut c = json!({ "track": v["tracks"][i]["id"].clone(), "start": op["start"].as_f64().unwrap_or(0.0) });
            merge(&mut c, op, &["length_beats", "gain_db", "loop", "offset_beats", "pattern", "audio"]);
            if c.get("pattern").is_none() && c.get("audio").is_none() {
                let arr = engine::parse_arrangement(v).map_err(ToolError::new)?;
                let pattern = edit::track_pattern(&arr, i).ok_or_else(|| ToolError::new("add_clip on an audio track needs an `audio`"))?;
                c["pattern"] = json!(pattern);
            }
            push(v, "clips", c);
            Ok("added clip".into())
        }
        "update_clip" | "remove_clip" => {
            let i = op["index"].as_u64().ok_or_else(|| ToolError::new(format!("{kind} needs a clip `index`")))? as usize;
            let len = v["clips"].as_array().map_or(0, |a| a.len());
            if i >= len {
                return Err(ToolError::new(format!("no clip #{i} (there are {len})")));
            }
            if kind == "remove_clip" {
                if let Some(a) = v["clips"].as_array_mut() {
                    a.remove(i);
                }
                return Ok(format!("removed clip {i}"));
            }
            if let Some(key) = op["track"].as_str() {
                let t = track_index(v, key)?;
                v["clips"][i]["track"] = v["tracks"][t]["id"].clone();
            }
            merge(&mut v["clips"][i], op, &["start", "length_beats", "gain_db", "loop", "offset_beats", "pattern", "audio"]);
            Ok(format!("updated clip {i}"))
        }
        "set_automation" => {
            let (key, param) = (need("track")?, need("param")?);
            let i = track_index(v, key)?;
            let t = &mut v["tracks"][i];
            if !t["automation"]["lanes"].is_array() {
                t["automation"] = json!({ "lanes": [] });
            }
            if let Some(lanes) = t["automation"]["lanes"].as_array_mut() {
                lanes.retain(|l| l["param"].as_str() != Some(param));
                if let Some(points) = op.get("points").filter(|p| p.as_array().is_some_and(|p| !p.is_empty())) {
                    lanes.push(json!({ "param": param, "points": points }));
                }
            }
            Ok(format!("automation {param} on {key}"))
        }
        other => Err(ToolError::new(format!("unknown op `{other}` (set, add_track, update_track, remove_track, add_clip, update_clip, remove_clip, set_automation)"))),
    }
}

fn export(a: &Value) -> Result<Value, ToolError> {
    let (id, v) = load(&db()?, a)?;
    let arr = engine::parse_arrangement(&v).map_err(ToolError::new)?;
    let format = match a.param_str("format") {
        Some(f) => Format::from_ext(&f).ok_or_else(|| ToolError::new(format!("unknown format `{f}`")))?,
        None => Format::Wav,
    };
    let mut out = files::export_to_home(&arr, &home(), a.param_str("name").as_deref(), a.param_u32("bits").map(|b| b as u16), format).map_err(ToolError::new)?;
    out["id"] = json!(id);
    tell("refresh");
    Ok(out)
}

fn import_midi(a: &Value, path: &str) -> Result<Value, ToolError> {
    let rel = std::path::Path::new(path);
    if !rel.components().all(|c| matches!(c, std::path::Component::Normal(_))) {
        return Err(ToolError::new("path must be relative to the home folder"));
    }
    let bytes = std::fs::read(home().join(rel)).map_err(|e| ToolError::new(format!("{path}: {e}")))?;
    let name = lite_studio_core::sound::stem(path.rsplit('/').next().unwrap_or(path)).to_string();
    let db = db()?;
    let create = a.param_bool("create").unwrap_or(false);
    let (id, mut arr) = if create {
        (store::new_id(), lite_studio_core::edit::blank(&name))
    } else {
        let (id, v) = load(&db, a)?;
        (id, engine::parse_arrangement(&v).map_err(ToolError::new)?)
    };
    let tracks = lite_studio_core::midi::put_in(&mut arr, &bytes, a.param_f64("start_beat").unwrap_or(0.0).max(0.0)).map_err(ToolError::new)?;
    if create {
        store::insert_arrangement(&db, &id, USER, &name, &arr)?;
    }
    let arr = save(&db, &id, &serde_json::to_value(&arr).map_err(|e| ToolError::new(e.to_string()))?)?;
    Ok(json!({ "id": id, "arrangement_id": id, "title": arr.title, "path": path, "tracks_added": tracks, "project_bpm": arr.bpm, "length_beats": arr.length_beats }))
}

fn import_audio(a: &Value) -> Result<Value, ToolError> {
    let path = a.param_str("path").ok_or_else(|| ToolError::new("path required (relative to the home folder, e.g. Music/song.wav)"))?;
    let path = path.trim().trim_start_matches("~/").to_string();
    if lite_studio_core::midi::is_midi(&path) {
        return import_midi(a, &path);
    }
    let info = files::audio_info(&home(), &path, 16).map_err(ToolError::new)?;
    let stem = path.rsplit('/').next().unwrap_or("Audio");
    let name = a.param_str("track_name").unwrap_or_else(|| lite_studio_core::sound::stem(stem).to_string());
    let create = a.param_bool("create").unwrap_or(false);
    let db = db()?;
    let (id, mut value) = if create {
        let id = store::new_id();
        let v = json!({ "title": name, "bpm": info.bpm.unwrap_or(120.0), "length_beats": 16, "tracks": [], "clips": [], "fx": { "ceiling": -1.0 } });
        store::insert_arrangement(&db, &id, USER, &name, &engine::parse_arrangement(&v).map_err(ToolError::new)?)?;
        (id, v)
    } else {
        load(&db, a)?
    };
    if a.param_bool("match_tempo").unwrap_or(create) {
        if let Some(b) = info.bpm {
            value["bpm"] = json!(b);
        }
    }
    let bpm = value["bpm"].as_f64().unwrap_or(120.0).clamp(40.0, 240.0);
    let start = a.param_f64("start_beat").unwrap_or(0.0).max(0.0);
    let track_id = format!("audio-{}", store::short_id());
    push(&mut value, "tracks", json!({
        "id": track_id, "name": name, "kind": "audio", "level": a.param_f64("level").unwrap_or(0.8), "pan": 0.0, "color": 4, "sends": { "reverb": 0.0, "delay": 0.0 },
    }));
    push(&mut value, "clips", json!({
        "track": track_id, "start": start, "audio": { "src": path, "name": name, "fade_in": 0.005, "fade_out": 0.05, "bpm": info.bpm },
    }));
    let needed = (start + info.duration * bpm / 60.0).ceil();
    if value["length_beats"].as_f64().unwrap_or(16.0) < needed {
        value["length_beats"] = json!(needed.min(engine::MAX_BEATS));
    }
    let arr = save(&db, &id, &value)?;
    Ok(json!({
        "id": id, "arrangement_id": id, "title": arr.title, "track_id": track_id, "track_name": name,
        "path": path, "duration": info.duration, "bpm": info.bpm, "project_bpm": arr.bpm,
        "start_beat": start, "length_beats": arr.length_beats,
    }))
}
