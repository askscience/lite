//! Between Bevy and the panels: shows each part's buffer as a picture over the
//! game, hands the pointer, the keys and the touches to the part under them or
//! to the game, and carries out what the player asked for.
//!
//! The panels are lite-ui's and live on the main thread (their fonts and theme
//! are thread-local). A part's texture is uploaded only when it was painted.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bevy::asset::RenderAssetUsages;
use bevy::input::keyboard::{Key as BevyKey, KeyboardInput};
use bevy::input::mouse::{MouseButtonInput, MouseScrollUnit, MouseWheel};
use bevy::input::touch::{TouchInput, TouchPhase};
use bevy::input::ButtonState;
use bevy::math::CompassOctant;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::window::{CursorLeft, CursorMoved, MonitorSelection, PrimaryWindow, WindowMode};
use happywalk_game::bridge::exports as game;
use lite_ui::hosted::{self, Hosted};
use lite_ui::keys::code;
use lite_ui::{theme, Key};
use lite_voice::client::{self as voice, Reply};
use serde_json::Value;

use crate::clip::{self, Clip, Say};
use crate::panels::{Act, Panels, Part, KNOB, STICK};
use crate::save::{self, Save};
use crate::APP;

/// The game is asked for the case and the map this often, as LiteAura's page.
const POLL: Duration = Duration::from_millis(150);
/// A press that moves less than this, and is short, is a tap.
const TAP_MOVE: f32 = 10.0;
const TAP_TIME: Duration = Duration::from_millis(450);
/// The strip at the top that moves the window, and the edges that resize it.
const STRIP: f32 = 38.0;
const EDGE: f32 = 6.0;

struct Layer {
    part: Part,
    buffer: Hosted,
    image: Handle<Image>,
    node: Entity,
}

struct Down {
    at: Vec2,
    since: Instant,
    /// The finger, for a touch.
    finger: Option<u64>,
}

/// Everything of the panels: on the main thread only.
pub struct Ui {
    panels: Panels,
    save: Save,
    layers: Vec<Layer>,
    scale: f32,
    pointer: Option<Vec2>,
    down: Option<Down>,
    /// The finger on the joystick.
    stick: Option<u64>,
    polled: Instant,
    /// The last answers of the game, to look only at new ones.
    case: String,
    map: String,
    voice: Receiver<Reply>,
    sound: Arc<AtomicBool>,
    watcher: Option<theme::Watcher>,
    clipboard: Option<lite_ui::clipboard::Clipboard>,
    clip: Clip,
}

impl Ui {
    pub fn new(save: Save, town: &str, sound: Arc<AtomicBool>, voice: Receiver<Reply>) -> Ui {
        let look = save.get(save::LOOK).cloned();
        let first = look.is_none();
        let look = numbers(&look.unwrap_or_else(|| parse(&game::hw_look_sample(0.0))));
        let mut panels = Panels::new(&game::hw_look_options(), look, town, sound.load(Ordering::Relaxed), voice::installed());
        // With no look kept, the first thing the player does is choose one.
        panels.set_wardrobe(first);
        if !first {
            game::hw_look(&look_json(&panels.look));
        }
        game::hw_wardrobe(first);
        if let Some(progress) = save.get(save::PROGRESS) {
            game::hw_progress(&progress.to_string());
        }
        Ui {
            panels,
            save,
            layers: Vec::new(),
            scale: 1.0,
            pointer: None,
            down: None,
            stick: None,
            polled: Instant::now(),
            case: String::new(),
            map: String::new(),
            voice,
            sound,
            watcher: theme::Watcher::new(),
            clipboard: None,
            clip: Clip::default(),
        }
    }
}

pub fn parse(json: &str) -> Value {
    serde_json::from_str(json).unwrap_or(Value::Null)
}

fn numbers(look: &Value) -> BTreeMap<String, u8> {
    look.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_u64()?.min(255) as u8))).collect()
}

fn look_json(look: &BTreeMap<String, u8>) -> String {
    serde_json::to_string(look).unwrap_or_default()
}

pub struct GluePlugin;

impl Plugin for GluePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, spawn)
            // Before the game reads its keys and taps (also PreUpdate).
            .add_systems(First, (listen, input).chain())
            .add_systems(Last, show);
    }
}

fn blank() -> Image {
    let size = Extent3d { width: 1, height: 1, depth_or_array_layers: 1 };
    Image::new(size, TextureDimension::D2, vec![0; 4], TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::default())
}

fn spawn(mut commands: Commands, mut ui: NonSendMut<Ui>, mut images: ResMut<Assets<Image>>) {
    for (i, part) in Part::ALL.into_iter().enumerate() {
        let image = images.add(blank());
        let node = commands
            .spawn((
                ImageNode::new(image.clone()),
                Node { position_type: PositionType::Absolute, ..default() },
                GlobalZIndex(10 + i as i32),
                Visibility::Hidden,
            ))
            .id();
        ui.layers.push(Layer { part, buffer: Hosted::new(), image, node });
    }
}

/// What the game, the voice daemon and the theme files have to say.
fn listen(mut ui: NonSendMut<Ui>) {
    let ui = &mut *ui;
    if ui.watcher.as_ref().is_some_and(|w| w.changed()) && theme::reload() {
        ui.panels.mark_all();
    }
    while let Ok(reply) = ui.voice.try_recv() {
        if !ui.panels.listening {
            continue;
        }
        match reply {
            Reply::Partial(text) => ui.panels.set_chat_text(&text),
            Reply::Text(text) => {
                ui.panels.set_listening(false, false);
                ui.panels.set_chat_text(&text);
                send(&mut ui.panels);
            }
            Reply::Nothing => ui.panels.set_listening(false, false),
            Reply::Error { code, message } => {
                eprintln!("{APP}: dictation: {code} {message}");
                ui.panels.set_listening(false, true);
            }
            _ => {}
        }
    }
    if ui.polled.elapsed() < POLL {
        return;
    }
    ui.polled = Instant::now();
    match ui.clip.poll() {
        Some(Say::Begins) => ui.panels.say("clipOn", None),
        Some(Say::Runs) => ui.panels.hush(),
        Some(Say::Ended) => ui.panels.say("clipDone", None),
        Some(Say::Missing) => ui.panels.say("clipNeeds", clip::installed(clip::STORE).then_some((Act::GetCapture, "clipGet"))),
        None => {}
    }
    let case = game::hw_case();
    if !case.is_empty() && case != ui.case {
        ui.panels.set_book(&case);
        ui.case = case;
        if let Some(book) = &ui.panels.book {
            let p = &book.progress;
            let kept = serde_json::json!({ "case": p.case, "solved": p.solved, "failed": p.failed, "money": p.money });
            if ui.save.get(save::PROGRESS) != Some(&kept) {
                ui.save.set(save::PROGRESS, kept);
                lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
            }
        }
        // The person walked away: nobody is dictated to.
        if ui.panels.listening && !ui.panels.talking() {
            voice::stop();
            ui.panels.set_listening(false, false);
        }
    }
    let map = game::hw_map();
    if !map.is_empty() && map != ui.map {
        ui.panels.set_map(&map);
        ui.map = map;
    }
    // {"x": ..., "ride": "walk"}: only the last field matters here.
    let state = game::hw_state();
    if let Some(ride) = state.rsplit("\"ride\":\"").next().and_then(|s| s.split('"').next()) {
        ui.panels.set_ride(ride);
    }
}

/// Sends what is in the chat field.
fn send(panels: &mut Panels) {
    let text = panels.chat.text().trim().to_string();
    if !text.is_empty() && panels.can_send() {
        game::hw_chat(&text);
        panels.set_chat_text("");
    }
}

fn act(ui: &mut Ui, act: Act, window: &mut Window, exit: &mut MessageWriter<AppExit>) {
    match act {
        Act::Close => {
            exit.write(AppExit::Success);
        }
        Act::Fullscreen => toggle_full(window),
        Act::Ride(kind) => game::hw_ride(kind),
        Act::OpenWardrobe => {
            ui.panels.set_wardrobe(true);
            game::hw_wardrobe(true);
        }
        Act::Sound => {
            let on = !ui.panels.sound;
            ui.panels.set_sound(on);
            ui.sound.store(on, Ordering::Relaxed);
            ui.save.set(save::SOUND, if on { "on" } else { "off" }.into());
        }
        Act::Go(target) => game::hw_go(target),
        Act::Accuse(suspect) => game::hw_accuse(suspect),
        Act::NextCase => game::hw_next_case(),
        Act::Send => send(&mut ui.panels),
        Act::Question(i) => {
            if let Some(q) = ui.panels.question(i).filter(|_| ui.panels.can_send()) {
                game::hw_chat(&q);
            }
        }
        Act::Mic => {
            // The daemon ends by itself when the player stops speaking.
            if ui.panels.listening {
                voice::stop();
                ui.panels.set_listening(false, false);
                send(&mut ui.panels);
            } else {
                ui.panels.set_listening(true, false);
                voice::listen(APP);
            }
        }
        Act::Look => game::hw_look(&look_json(&ui.panels.look)),
        Act::Random => {
            let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u32).unwrap_or(1);
            let look = game::hw_look_sample(1.0 + n as f64);
            ui.panels.look = numbers(&parse(&look));
            ui.panels.mark_all();
            game::hw_look(&look);
        }
        Act::Done => {
            let mut town = ui.panels.town.text().trim().to_string();
            if town.is_empty() {
                town = crate::panels::suggest_town("");
                ui.panels.town.set(&town);
            }
            let look = parse(&look_json(&ui.panels.look));
            ui.save.set(save::LOOK, look);
            ui.save.set(save::CITY, town.as_str().into());
            lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
            // A new name is a new town: the game builds it while the panel closes.
            game::hw_city(&town);
            ui.panels.set_wardrobe(false);
            game::hw_wardrobe(false);
        }
        Act::GetCapture => {
            ui.panels.hush();
            // Its page, in the store's window or a new one.
            let page = format!("app {}", clip::CAPTURE);
            if !lite_core::bus::send(clip::STORE, &page) {
                std::thread::spawn(|| _ = std::process::Command::new(clip::STORE).args(["app", clip::CAPTURE]).status());
            }
        }
        // Done inside the panels.
        Act::MapSize | Act::Fold | Act::HideChat | Act::ShowChat | Act::ChatField | Act::TownField | Act::Suggest | Act::Pick(..) => {}
    }
}

fn toggle_full(window: &mut Window) {
    window.mode = match window.mode {
        WindowMode::Windowed => WindowMode::BorderlessFullscreen(MonitorSelection::Current),
        _ => WindowMode::Windowed,
    };
}

/// The edge or corner under a point.
fn edge(at: Vec2, size: Vec2) -> Option<CompassOctant> {
    let (w, e, n, s) = (at.x < EDGE, at.x > size.x - EDGE, at.y < EDGE, at.y > size.y - EDGE);
    Some(match (n, s, w, e) {
        (true, _, true, _) => CompassOctant::NorthWest,
        (true, _, _, true) => CompassOctant::NorthEast,
        (_, true, true, _) => CompassOctant::SouthWest,
        (_, true, _, true) => CompassOctant::SouthEast,
        (true, ..) => CompassOctant::North,
        (_, true, ..) => CompassOctant::South,
        (_, _, true, _) => CompassOctant::West,
        (_, _, _, true) => CompassOctant::East,
        _ => return None,
    })
}

/// A Bevy key press as lite-ui's fields take it.
fn key_of(e: &KeyboardInput, held: &ButtonInput<KeyCode>) -> Key {
    // By what the key means on the user's layout, not by where it is.
    let named = match &e.logical_key {
        BevyKey::Enter => code::ENTER,
        BevyKey::Escape => code::ESC,
        BevyKey::Backspace => code::BACKSPACE,
        BevyKey::Delete => code::DELETE,
        BevyKey::ArrowLeft => code::LEFT,
        BevyKey::ArrowRight => code::RIGHT,
        BevyKey::Home => code::HOME,
        BevyKey::End => code::END,
        _ => 0,
    };
    let letter = match &e.logical_key {
        BevyKey::Character(c) => c.chars().next().filter(char::is_ascii).map(|c| c.to_ascii_lowercase()),
        _ => None,
    };
    Key {
        code: named,
        ch: if named == 0 { e.text.as_ref().and_then(|t| t.chars().next()) } else { None },
        letter,
        ctrl: held.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]),
        shift: held.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]),
        alt: held.pressed(KeyCode::AltLeft),
    }
}

#[allow(clippy::too_many_arguments)]
fn input(
    mut ui: NonSendMut<Ui>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    held: Res<ButtonInput<KeyCode>>,
    mut moved: MessageReader<CursorMoved>,
    mut left: MessageReader<CursorLeft>,
    mut buttons: MessageReader<MouseButtonInput>,
    mut wheel: MessageReader<MouseWheel>,
    mut touches: MessageReader<TouchInput>,
    mut keys: MessageReader<KeyboardInput>,
    mut exit: MessageWriter<AppExit>,
) {
    let Ok(mut window) = windows.single_mut() else { return };
    let ui = &mut *ui;
    let size = window.size();
    hosted::turn(|| {
        let was_typing = ui.panels.typing();
        if let Some(m) = moved.read().last() {
            ui.pointer = Some(m.position);
            ui.panels.pointer(Some((m.position.x, m.position.y)));
            // A drag that starts on the strip moves the window; a tap there
            // still walks.
            if ui.down.as_ref().is_some_and(|d| d.finger.is_none() && d.at.y < STRIP && d.at.distance(m.position) > EDGE) {
                ui.down = None;
                window.start_drag_move();
            }
        }
        if left.read().count() > 0 {
            ui.pointer = None;
            ui.panels.pointer(None);
        }
        for b in buttons.read().filter(|b| b.button == MouseButton::Left) {
            let Some(at) = ui.pointer else { continue };
            if b.state == ButtonState::Released {
                release(ui, at);
            } else if let Some(side) = edge(at, size).filter(|_| window.mode == WindowMode::Windowed) {
                window.start_drag_resize(side);
            } else {
                press(ui, at, None, &mut window, &mut exit);
            }
        }
        for t in touches.read() {
            ui.panels.show_stick();
            touch(ui, t, size, &mut window, &mut exit);
        }
        for w in wheel.read() {
            if let Some(at) = ui.pointer {
                let step = if w.unit == MouseScrollUnit::Line { 48.0 } else { 1.0 };
                ui.panels.wheel(at.x, at.y, -w.y * step);
            }
        }
        for k in keys.read().filter(|k| k.state == ButtonState::Pressed) {
            if k.key_code == KeyCode::F11 && !k.repeat {
                toggle_full(&mut window);
                continue;
            }
            if !ui.panels.typing() {
                continue;
            }
            let key = key_of(k, &held);
            if key.ctrl && key.letter == Some('v') {
                paste(ui);
            } else if let Some(a) = ui.panels.key(key) {
                act(ui, a, &mut window, &mut exit);
            }
        }
        // A paste that was asked for and is read.
        if let Some(text) = ui.clipboard.as_mut().and_then(pasted) {
            ui.panels.paste(&text);
        }
        let typing = ui.panels.typing();
        if typing != was_typing {
            game::hw_typing(typing);
        }
    });
}

fn press(ui: &mut Ui, at: Vec2, finger: Option<u64>, window: &mut Window, exit: &mut MessageWriter<AppExit>) {
    // A press outside a field takes the keys away from it.
    let a = ui.panels.press(at.x, at.y);
    if let Some(a) = a {
        act(ui, a, window, exit);
    } else if ui.panels.part_at(at.x, at.y).is_none() {
        ui.down = Some(Down { at, since: Instant::now(), finger });
    }
}

/// The end of a press on the game: a tap walks there.
fn release(ui: &mut Ui, at: Vec2) {
    if let Some(d) = ui.down.take() {
        if d.at.distance(at) <= TAP_MOVE && d.since.elapsed() < TAP_TIME && !ui.panels.wardrobe {
            game::hw_tap(at.x, at.y);
        }
    }
}

fn touch(ui: &mut Ui, t: &TouchInput, size: Vec2, window: &mut Window, exit: &mut MessageWriter<AppExit>) {
    let at = t.position;
    let middle = Vec2::new(18.0 + STICK / 2.0, size.y - 18.0 - STICK / 2.0);
    match t.phase {
        TouchPhase::Started => {
            if ui.panels.part_at(at.x, at.y) == Some(Part::Stick) {
                ui.stick = Some(t.id);
                steer(ui, at - middle);
            } else {
                press(ui, at, Some(t.id), window, exit);
            }
        }
        TouchPhase::Moved if ui.stick == Some(t.id) => steer(ui, at - middle),
        TouchPhase::Moved => {}
        TouchPhase::Ended | TouchPhase::Canceled => {
            if ui.stick == Some(t.id) {
                ui.stick = None;
                steer(ui, Vec2::ZERO);
            } else if ui.down.as_ref().is_some_and(|d| d.finger == Some(t.id)) {
                release(ui, at);
            }
        }
    }
}

fn steer(ui: &mut Ui, push: Vec2) {
    let reach = (STICK - KNOB) / 2.0;
    let push = push.clamp_length_max(reach);
    ui.panels.move_knob((push.x, push.y));
    game::hw_steer(-push.y / reach, push.x / reach);
}

fn paste(ui: &mut Ui) {
    if ui.clipboard.is_none() {
        ui.clipboard = lite_ui::clipboard::Clipboard::connect();
    }
    if let Some(text) = ui.clipboard.as_mut().and_then(|c| c.request()) {
        ui.panels.paste(&text);
    }
}

/// The text of a paste in progress, when its pipe has it: never waits.
fn pasted(c: &mut lite_ui::clipboard::Clipboard) -> Option<String> {
    use std::os::fd::AsRawFd;
    let fd = c.paste_fd()?.as_raw_fd();
    let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    // SAFETY: one valid pollfd, no waiting.
    if unsafe { libc::poll(&mut p, 1, 0) } <= 0 {
        return None;
    }
    c.paste_ready()
}

/// Puts every part where it belongs and uploads the ones that changed.
fn show(mut ui: NonSendMut<Ui>, windows: Query<&Window, With<PrimaryWindow>>, mut images: ResMut<Assets<Image>>, mut nodes: Query<(&mut Node, &mut Visibility)>) {
    let Ok(window) = windows.single() else { return };
    let ui = &mut *ui;
    let scale = window.scale_factor();
    hosted::turn(|| {
        if scale != ui.scale {
            ui.scale = scale;
            ui.panels.mark_all();
        }
        ui.panels.resize(window.width(), window.height());
        ui.panels.set_full(window.mode != WindowMode::Windowed);
        ui.panels.animate();
        for layer in &mut ui.layers {
            let Ok((mut node, mut visibility)) = nodes.get_mut(layer.node) else { continue };
            let Some(r) = ui.panels.rect(layer.part) else {
                if *visibility != Visibility::Hidden {
                    *visibility = Visibility::Hidden;
                }
                continue;
            };
            let place = [Val::Px(r.0), Val::Px(r.1), Val::Px(r.2), Val::Px(r.3)];
            if [node.left, node.top, node.width, node.height] != place {
                [node.left, node.top, node.width, node.height] = place;
            }
            let appears = *visibility == Visibility::Hidden;
            if appears {
                *visibility = Visibility::Visible;
            }
            let resized = layer.buffer.resize(r.2 as u32, r.3 as u32, scale);
            if !(ui.panels.take_dirty(layer.part) | resized | appears) {
                continue;
            }
            crate::probe::PAINTED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let panels = &mut ui.panels;
            layer.buffer.paint((0.0, 0.0, r.2, r.3), |cv| panels.paint(layer.part, cv, r));
            if let Some(mut image) = images.get_mut(&layer.image) {
                let (width, height) = layer.buffer.device_size();
                image.texture_descriptor.size = Extent3d { width, height, depth_or_array_layers: 1 };
                straight(layer.buffer.data(), image.data.get_or_insert_default());
            }
        }
    });
}

/// lite-ui's pixels are premultiplied, Bevy's interface wants them straight.
fn straight(from: &[u8], to: &mut Vec<u8>) {
    to.clear();
    to.extend_from_slice(from);
    for p in to.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiplied_becomes_straight() {
        let mut out = Vec::new();
        straight(&[64, 0, 128, 128, 9, 8, 7, 255, 0, 0, 0, 0], &mut out);
        assert_eq!(out, [128, 0, 255, 128, 9, 8, 7, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn the_edges_resize() {
        let size = Vec2::new(800.0, 600.0);
        assert_eq!(edge(Vec2::new(2.0, 2.0), size), Some(CompassOctant::NorthWest));
        assert_eq!(edge(Vec2::new(400.0, 598.0), size), Some(CompassOctant::South));
        assert_eq!(edge(Vec2::new(400.0, 300.0), size), None);
    }
}
