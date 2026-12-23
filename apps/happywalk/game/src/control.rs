//! `ControlPlugin`: how the player moves the character.
//!
//! * **Keys held**: arrows or WASD walk forward and back and turn; Shift
//!   runs. `H` waves, `C` keeps a clip.
//! * **A joystick** on a touch screen, drawn by the page (`hw_steer`): the
//!   way it is pushed is the way the character walks, as the screen showed
//!   it when the thumb came down (that view is kept while it is held, so the
//!   camera swinging round behind never changes where "right" is); pushed to
//!   the edge it runs.
//! * **A tap or a click on the ground** (`hw_tap`): the character walks
//!   there by itself (`nav.rs`).
//!
//! Every way ends up in [`Steer`] (held controls) or [`TapTo`] (a place to
//! walk to); the player module turns them into steps.

use std::sync::Mutex;

use bevy::prelude::*;

use crate::camera::FollowCamera;

/// Something to do once.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    /// Greet whoever is near.
    Wave,
    /// Get on (or off) the character's own bicycle: B.
    Bike,
    /// Get in (or out of) the character's own car: M, "macchina".
    Car,
    /// Keep the last seconds of play.
    Clip,
}

/// The held controls. From the keys: how much forward (-1 back .. 1), how
/// much turning (-1 left .. 1 right). From the joystick: the way it is
/// pushed on the screen (`x` right, `y` up, length up to 1). And whether to
/// run.
#[derive(Resource, Default, Clone, Copy, Debug, PartialEq)]
pub struct Steer {
    pub forward: f32,
    pub turn: f32,
    pub stick: Option<Vec2>,
    pub run: bool,
}

impl Steer {
    /// Is anything held?
    pub fn active(&self) -> bool {
        self.forward.abs() > DEAD || self.turn.abs() > DEAD || self.stick.is_some()
    }
}

/// Below this a joystick counts as at rest.
pub const DEAD: f32 = 0.15;

/// Walk to this point on the ground.
#[derive(Message, Clone, Copy, Debug, PartialEq)]
pub struct TapTo(pub Vec2);

/// Someone who can be talked to (the people of a case, the officer at the
/// scene): a tap on them walks the character up to them, and next to them
/// the chat opens.
#[derive(Component)]
pub struct Talkable;

/// How far from someone tapped the character stops, in metres.
pub const STOP_SHORT: f32 = 1.3;
/// How tall a person is to tap, in metres, and how many pixels round
/// them still count.
const TAP_HEIGHT: f32 = 1.3;
const TAP_SLACK: f32 = 14.0;

/// The page's joystick, as last reported: forward, turn.
static JOYSTICK: Mutex<(f32, f32)> = Mutex::new((0.0, 0.0));
/// Where the page was tapped, in CSS pixels from the canvas's top left.
static TAPPED: Mutex<Option<Vec2>> = Mutex::new(None);

/// The joystick moved (from the page): forward and turn, each -1..1.
pub fn steer(forward: f32, turn: f32) {
    if let Ok(mut joystick) = JOYSTICK.lock() {
        *joystick = (forward.clamp(-1.0, 1.0), turn.clamp(-1.0, 1.0));
    }
}

/// The ground was tapped (from the page), at this point of the canvas.
pub fn tap(x: f32, y: f32) {
    if let Ok(mut tapped) = TAPPED.lock() {
        *tapped = Some(Vec2::new(x, y));
    }
}

pub struct ControlPlugin;

impl Plugin for ControlPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Steer>()
            .add_message::<Order>()
            .add_message::<TapTo>()
            .add_systems(PreUpdate, (held, taps));
    }
}

/// The keys and the joystick, as one set of held controls.
fn held(
    pressed: Res<ButtonInput<KeyCode>>,
    wardrobe: Res<crate::bridge::Wardrobe>,
    typing: Res<crate::bridge::Typing>,
    mut steer: ResMut<Steer>,
    mut orders: MessageWriter<Order>,
) {
    let mut next = Steer::default();
    // While the player types in the chat, letters are not commands.
    if !wardrobe.0 && !typing.0 {
        let any = |keys: &[KeyCode]| pressed.any_pressed(keys.iter().copied());
        if any(&[KeyCode::ArrowUp, KeyCode::KeyW]) {
            next.forward += 1.0;
        }
        if any(&[KeyCode::ArrowDown, KeyCode::KeyS]) {
            next.forward -= 1.0;
        }
        if any(&[KeyCode::ArrowLeft, KeyCode::KeyA]) {
            next.turn -= 1.0;
        }
        if any(&[KeyCode::ArrowRight, KeyCode::KeyD]) {
            next.turn += 1.0;
        }
        next.run = any(&[KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        if pressed.just_pressed(KeyCode::KeyH) {
            orders.write(Order::Wave);
        }
        if pressed.just_pressed(KeyCode::KeyC) {
            orders.write(Order::Clip);
        }
        if pressed.just_pressed(KeyCode::KeyB) {
            orders.write(Order::Bike);
        }
        if pressed.just_pressed(KeyCode::KeyM) {
            orders.write(Order::Car);
        }
    }
    let (forward, turn) = JOYSTICK.lock().map(|j| *j).unwrap_or_default();
    let pushed = Vec2::new(turn, forward);
    if !wardrobe.0 && pushed.length() > DEAD {
        next = Steer {
            stick: Some(pushed.clamp_length_max(1.0)),
            run: pushed.length() > 0.9,
            ..default()
        };
    }
    if *steer != next {
        *steer = next;
    }
}

/// A tap on the canvas: the point of the ground under it.
fn taps(
    cameras: Query<(&Camera, &GlobalTransform), With<FollowCamera>>,
    wardrobe: Res<crate::bridge::Wardrobe>,
    people: Query<&GlobalTransform, With<Talkable>>,
    players: Query<&GlobalTransform, (With<crate::player::Player>, Without<Talkable>)>,
    mut to: MessageWriter<TapTo>,
) {
    let Some(screen) = TAPPED.lock().ok().and_then(|mut t| t.take()) else {
        return;
    };
    let Ok((camera, view)) = cameras.single() else {
        return;
    };
    if wardrobe.0 {
        return;
    }
    // On someone to talk to: up to them, stopping a step short.
    let tapped = people
        .iter()
        .filter_map(|person| {
            let feet = person.translation();
            let low = camera.world_to_viewport(view, feet).ok()?;
            let high = camera
                .world_to_viewport(view, feet + Vec3::Y * TAP_HEIGHT)
                .ok()?;
            on_figure(screen, low, high).then(|| (feet, feet.distance(view.translation())))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(feet, _)| Vec2::new(feet.x, feet.z));
    if let Some(person) = tapped {
        let from = players
            .single()
            .map(|p| Vec2::new(p.translation().x, p.translation().z))
            .unwrap_or(person + Vec2::Y);
        to.write(TapTo(stop_short(person, from)));
        return;
    }
    if let Some(point) = ground_under(camera, view, screen) {
        to.write(TapTo(point));
    }
}

/// Is a point of the screen on a figure standing from `low` (its feet) to
/// `high` (its head), as seen?
pub fn on_figure(screen: Vec2, low: Vec2, high: Vec2) -> bool {
    let tall = (low - high).length();
    let wide = (tall * 0.3).max(TAP_SLACK);
    let (top, bottom) = (low.y.min(high.y) - TAP_SLACK, low.y.max(high.y) + TAP_SLACK);
    let middle = (low.x + high.x) / 2.0;
    screen.y >= top && screen.y <= bottom && (screen.x - middle).abs() <= wide
}

/// Where to stop to talk to someone at `person`, coming from `from`.
pub fn stop_short(person: Vec2, from: Vec2) -> Vec2 {
    person + (from - person).normalize_or(Vec2::Y) * STOP_SHORT
}

/// Where a ray through a point of the screen meets the ground.
pub fn ground_under(camera: &Camera, view: &GlobalTransform, screen: Vec2) -> Option<Vec2> {
    let ray = camera.viewport_to_world(view, screen).ok()?;
    let distance = ray.intersect_plane(Vec3::ZERO, InfinitePlane3d::new(Vec3::Y))?;
    let point = ray.get_point(distance);
    Some(Vec2::new(point.x, point.z))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_on_someone_hits_them_and_not_beside() {
        // Someone standing 120 px tall, feet at (400, 500).
        let (low, high) = (Vec2::new(400.0, 500.0), Vec2::new(400.0, 380.0));
        assert!(on_figure(Vec2::new(400.0, 440.0), low, high));
        assert!(on_figure(Vec2::new(430.0, 390.0), low, high));
        assert!(!on_figure(Vec2::new(470.0, 440.0), low, high));
        assert!(!on_figure(Vec2::new(400.0, 300.0), low, high));
        // Far away and small, there is still a little slack round them.
        let (low, high) = (Vec2::new(100.0, 200.0), Vec2::new(100.0, 190.0));
        assert!(on_figure(Vec2::new(110.0, 195.0), low, high));
    }

    #[test]
    fn the_walk_stops_close_enough_to_talk() {
        let person = Vec2::new(3.0, -4.0);
        let stop = stop_short(person, Vec2::new(3.0, 10.0));
        assert!((stop.distance(person) - STOP_SHORT).abs() < 1e-4);
        // On the side the character comes from.
        assert!(stop.y > person.y);
        // Close enough for the chat to open (`mystery.rs` talks within 2.6 m).
        const { assert!(STOP_SHORT + 0.5 < 2.6) };
    }

    #[test]
    fn a_joystick_at_rest_holds_nothing() {
        assert!(!Steer::default().active());
        assert!(!Steer {
            forward: 0.1,
            turn: -0.1,
            ..default()
        }
        .active());
        assert!(Steer {
            forward: 0.5,
            ..default()
        }
        .active());
        assert!(Steer {
            stick: Some(Vec2::Y),
            ..default()
        }
        .active());
    }
}
