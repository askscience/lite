//! `NavPlugin`: a tap on the ground sets a route there, and the character
//! walks it by itself until it arrives or is steered by hand. What it walks into
//! on the way it goes round, and stops when there is no way round.
//!
//! Routes follow the street grid: down the street the character is on to
//! the right crossing, then along the street the place is on. They are
//! plain lists of points, worked out by a function with no engine in it.
//! Between the streets and a door, a park or a yard, hedges and benches are in
//! the way: a leg that meets one is bent round it ([`around`]).

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};

use bevy::prelude::*;

use crate::city::{CitySeed, Solids, PITCH};
use crate::control::TapTo;
use crate::gen::Solid;
use crate::movers::Movers;
use crate::player::{Bumped, Player, PlayerSet, Ride, RADIUS};

/// Where the character is walking to by itself, and the way there.
#[derive(Resource, Default, Debug)]
pub struct Route {
    pub to: Option<Vec2>,
    points: VecDeque<Vec2>,
    /// Bumps since it last reached a point: after a few it gives up.
    bumps: u32,
    /// Seconds it still stands after a bump: people walk on by themselves.
    wait: f32,
}

impl Route {
    /// The points still to walk through, the last being where it goes.
    pub fn points(&self) -> impl Iterator<Item = &Vec2> {
        self.points.iter()
    }
}

/// How many chunks around the character a place is looked for in.
pub const REACH: i32 = 8;
/// A point of the route is reached within this many metres.
const CLOSE: f32 = 0.6;
/// A leg bent round something may pass this close to its corners: nearer than
/// `CLOSE`, or cutting the bend short would walk into them.
const CLOSE_BEND: f32 = 0.12;
/// The squares a way round is looked for on, and how far beside the leg.
const CELL: f32 = 0.5;
const ASIDE: f32 = 12.0;
/// Kept free between the character and what it goes round.
const SPARE: f32 = 0.08;
/// Bumps in a row before a walk is given up.
const TRIES: u32 = 10;
/// And how long it stands before each new try.
const WAIT: f32 = 0.5;
/// Moving things this near are gone round after a bump.
const NEAR: f32 = 6.0;

/// The middle line of the street nearest to a coordinate.
pub fn street(v: f32) -> f32 {
    ((v / PITCH - 0.5).round() + 0.5) * PITCH
}

/// The way from `from` to `to` along the streets: the points to walk
/// through, the last being `to`. Both are taken to the nearest street first.
pub fn route(from: Vec2, to: Vec2) -> Vec<Vec2> {
    // Is a point on a street that runs along `z` (at a fixed `x`)?
    let along_z = |p: Vec2| (p.x - street(p.x)).abs() <= (p.y - street(p.y)).abs();
    let onto = |p: Vec2| {
        if along_z(p) {
            Vec2::new(street(p.x), p.y)
        } else {
            Vec2::new(p.x, street(p.y))
        }
    };
    let start = onto(from);
    let end = onto(to);
    let mut points = vec![start];
    let mut go = |p: Vec2| {
        if points.last().is_none_or(|last| last.distance(p) > 0.01) {
            points.push(p);
        }
    };
    match (along_z(from), along_z(to)) {
        (true, false) => go(Vec2::new(start.x, end.y)),
        (false, true) => go(Vec2::new(end.x, start.y)),
        (true, true) if (start.x - end.x).abs() > 0.01 => {
            // Two streets side by side: across on the nearest cross street.
            let cross = street(start.y);
            go(Vec2::new(start.x, cross));
            go(Vec2::new(end.x, cross));
        }
        (false, false) if (start.y - end.y).abs() > 0.01 => {
            let cross = street(start.x);
            go(Vec2::new(cross, start.y));
            go(Vec2::new(cross, end.y));
        }
        _ => {}
    }
    go(end);
    go(to);
    points
}

/// Does nothing touch the character on the straight line from `a` to `b`?
fn clear(solids: &[Solid], a: Vec2, b: Vec2, radius: f32) -> bool {
    let steps = (a.distance(b) / 0.15).ceil().max(1.0) as usize;
    (0..=steps).all(|i| {
        let p = a.lerp(b, i as f32 / steps as f32);
        !solids.iter().any(|s| s.touches(p, radius))
    })
}

/// The way from `from` to `to` round `solids`, `from` left out. When `to` cannot
/// be reached (inside a hedge, behind a wall) it ends as near to it as it gets.
pub fn around(solids: &[Solid], from: Vec2, to: Vec2) -> Vec<Vec2> {
    let wide = RADIUS + SPARE;
    if clear(solids, from, to, RADIUS) {
        return vec![to];
    }
    let low = from.min(to) - ASIDE;
    let high = from.max(to) + ASIDE;
    // Squares counted from the start, so it stands in the middle of one.
    let at = |c: IVec2| from + c.as_vec2() * CELL;
    let free = |p: Vec2| {
        // It may stand closer to something than a way passes: room to leave.
        let radius = if p.distance(from) < 0.9 { RADIUS } else { wide };
        p.cmpge(low).all() && p.cmple(high).all() && !solids.iter().any(|s| s.touches(p, radius))
    };
    // A* over the eight neighbours, in tenths of a square.
    let far = |c: IVec2| (at(c).distance(to) / CELL * 10.0) as u32;
    let mut open = BinaryHeap::from([Reverse((far(IVec2::ZERO), 0u32, [0i32, 0i32]))]);
    let mut came: HashMap<IVec2, (u32, IVec2)> = HashMap::from([(IVec2::ZERO, (0, IVec2::ZERO))]);
    let mut known: HashMap<IVec2, bool> = HashMap::new();
    let mut nearest = (far(IVec2::ZERO), IVec2::ZERO);
    while let Some(Reverse((_, cost, c))) = open.pop() {
        let c = IVec2::from(c);
        if came[&c].0 < cost {
            continue;
        }
        let left = far(c);
        if left < nearest.0 {
            nearest = (left, c);
        }
        if at(c).distance(to) < CELL {
            break;
        }
        let mut open_at = |c: IVec2| *known.entry(c).or_insert_with(|| free(at(c)));
        for x in -1..=1 {
            for y in -1..=1 {
                let step = IVec2::new(x, y);
                let next = c + step;
                // Not diagonally between two corners.
                if step == IVec2::ZERO
                    || !open_at(next)
                    || (x != 0 && y != 0 && !(open_at(c + IVec2::new(x, 0)) && open_at(c + IVec2::new(0, y))))
                {
                    continue;
                }
                let cost = cost + if x != 0 && y != 0 { 14 } else { 10 };
                if came.get(&next).is_none_or(|(before, _)| cost < *before) {
                    came.insert(next, (cost, c));
                    open.push(Reverse((cost + far(next), cost, next.to_array())));
                }
            }
        }
    }
    let mut squares = Vec::new();
    let mut c = nearest.1;
    while c != IVec2::ZERO {
        squares.push(at(c));
        c = came[&c].1;
    }
    squares.reverse();
    if squares.last().is_none_or(|last| clear(solids, *last, to, RADIUS)) && clear(solids, to, to, RADIUS) {
        squares.push(to);
    } else {
        // Right up to what is in the way: a door is gone through from there.
        let last = squares.last().copied().unwrap_or(from);
        let steps = (last.distance(to) / 0.05) as usize;
        let near = (1..=steps)
            .map(|i| last.lerp(to, i as f32 / steps as f32))
            .take_while(|p| !solids.iter().any(|s| s.touches(*p, RADIUS)))
            .last();
        squares.extend(near);
    }
    // Straight on past the squares that can be seen from each other.
    let mut points: Vec<Vec2> = Vec::new();
    let mut here = from;
    let mut i = 0;
    while i < squares.len() {
        let last = (i..squares.len()).rev().find(|&j| clear(solids, here, squares[j], wide)).unwrap_or(i);
        here = squares[last];
        points.push(here);
        i = last + 1;
    }
    points
}

/// `points` with the legs that meet something bent round it. `more` stands in the
/// way too: people, cars.
fn bend(solids: &Solids, more: &[Solid], from: Vec2, points: impl IntoIterator<Item = Vec2>) -> VecDeque<Vec2> {
    let mut out = VecDeque::new();
    let mut at = from;
    for point in points {
        let mut there = solids.within(at.min(point) - ASIDE, at.max(point) + ASIDE);
        there.extend(more);
        out.extend(around(&there, at, point));
        at = out.back().copied().unwrap_or(at);
    }
    out
}

/// The way from one point of the city to another: along the streets when it is far.
pub fn way(solids: &Solids, from: Vec2, to: Vec2) -> VecDeque<Vec2> {
    let points = if from.distance(to) < 12.0 { vec![to] } else { route(from, to) };
    bend(solids, &[], from, points)
}

/// The length of a route from `from`.
pub fn length(from: Vec2, points: &[Vec2]) -> f32 {
    let mut total = 0.0;
    let mut at = from;
    for point in points {
        total += at.distance(*point);
        at = *point;
    }
    total
}

pub struct NavPlugin;

impl Plugin for NavPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Route>()
            .add_systems(Update, (set_out, steer).chain().before(PlayerSet))
            .add_systems(Update, go_round.after(PlayerSet));
    }
}

/// A tap starts a walk to that point: along the streets in the city, straight
/// across a room.
fn set_out(
    seed: Res<CitySeed>,
    inside: Res<crate::rooms::Inside>,
    mut taps: MessageReader<TapTo>,
    solids: Res<Solids>,
    players: Query<&Transform, With<Player>>,
    mut route: ResMut<Route>,
) {
    if seed.is_changed() && !seed.is_added() {
        *route = Route::default();
    }
    let Ok(player) = players.single() else { return };
    let at = Vec2::new(player.translation.x, player.translation.z);
    for TapTo(to) in taps.read() {
        *route = Route {
            to: Some(*to),
            points: if inside.0.is_some() {
                bend(&solids, &[], at, [*to])
            } else {
                way(&solids, at, *to)
            },
            bumps: 0,
            wait: 0.0,
        };
        if route.points.is_empty() {
            crate::bridge::host_log(&format!("no way from {at} to {to}"));
        }
    }
}

/// Walk the route: face the next point, keep walking, tick points off.
fn steer(time: Res<Time>, mut route: ResMut<Route>, mut players: Query<(&mut Player, &Transform)>) {
    if route.to.is_none() {
        return;
    }
    let Ok((mut player, transform)) = players.single_mut() else {
        return;
    };
    if route.wait > 0.0 {
        route.wait -= time.delta_secs();
        player.walking = false;
        return;
    }
    let at = Vec2::new(transform.translation.x, transform.translation.z);
    // Where it goes, and a point in the middle of a street, need not be met exactly;
    // on a ride no point can be.
    let street_line = |p: Vec2| (p.x - street(p.x)).abs() < 0.01 || (p.y - street(p.y)).abs() < 0.01;
    while let Some(next) = route.points.front().copied() {
        let loose = player.ride != Ride::Walk || route.to == Some(next) || street_line(next);
        if next.distance(at) >= if loose { CLOSE } else { CLOSE_BEND } {
            break;
        }
        route.points.pop_front();
        route.bumps = 0;
    }
    let Some(next) = route.points.front().copied() else {
        *route = Route::default();
        player.walking = false;
        return;
    };
    // The heading nearest to where it faces now, so it never spins round.
    let towards = (-(next.x - at.x)).atan2(-(next.y - at.y));
    let turn = (towards - player.facing + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI;
    player.heading = player.facing + turn;
    player.walking = true;
    player.backing = false;
    player.pace = crate::player::Pace::Walk;
}

/// Walking into something: round it and on, or an end to the walk when that does
/// not help. Without the end the character would go on treading on the spot.
fn go_round(
    mut bumps: MessageReader<Bumped>,
    mut route: ResMut<Route>,
    solids: Res<Solids>,
    movers: Res<Movers>,
    mut players: Query<(&mut Player, &Transform)>,
) {
    if bumps.read().count() == 0 {
        return;
    }
    let (Some(to), Ok((mut player, transform))) = (route.to, players.single_mut()) else {
        return;
    };
    route.bumps += 1;
    // The next one is told again, even with no step in between.
    player.blocked = false;
    let at = Vec2::new(transform.translation.x, transform.translation.z);
    route.wait = WAIT;
    if route.bumps > TRIES || player.ride != Ride::Walk {
        crate::bridge::host_log(&format!("the walk to {to} ends at {at}: {} in the way", player.hit_model));
        *route = Route::default();
        player.walking = false;
        return;
    }
    let near: Vec<Solid> = movers
        .all()
        .filter(|m| m.at.distance(at) < NEAR + m.half.max_element())
        .map(|m| Solid { min: m.at - m.half, max: m.at + m.half, kind: m.kind, model: m.model })
        .collect();
    let rest = if route.points.is_empty() { vec![to] } else { route.points.iter().copied().collect() };
    let round = bend(&solids, &near, at, rest);
    // Shut in for now: the same way again, once they have moved.
    if !round.is_empty() {
        route.points = round;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gen::{self, PlaceKind, SolidKind};

    fn hedge(min: [f32; 2], max: [f32; 2]) -> Solid {
        Solid { min: min.into(), max: max.into(), kind: SolidKind::Planter, model: "hedge" }
    }

    /// Every step of the way is free, and none cuts through a corner.
    fn walks_free(solids: &[Solid], from: Vec2, points: &[Vec2]) {
        let mut at = from;
        for p in points {
            assert!(clear(solids, at, *p, RADIUS), "{at:?} to {p:?}");
            at = *p;
        }
    }

    #[test]
    fn a_hedge_in_the_way_is_gone_round() {
        let hedges = [hedge([-4.0, -3.0], [4.0, -2.0]), hedge([4.0, -3.0], [5.0, 3.0])];
        let (from, to) = (Vec2::ZERO, Vec2::new(0.0, -6.0));
        let points = around(&hedges, from, to);
        assert_eq!(points.last(), Some(&to));
        walks_free(&hedges, from, &points);
        assert!(points.iter().any(|p| p.x < -4.0), "by the open end: {points:?}");
        assert!(length(from, &points) < 13.0, "{points:?}");
        // Nothing in the way: straight there.
        assert_eq!(around(&hedges, from, Vec2::new(0.0, 5.0)), [Vec2::new(0.0, 5.0)]);
    }

    #[test]
    fn a_place_shut_in_is_walked_up_to() {
        let hedges = [hedge([-2.0, -7.0], [2.0, -3.0])];
        let points = around(&hedges, Vec2::ZERO, Vec2::new(0.0, -5.0));
        walks_free(&hedges, Vec2::ZERO, &points);
        let last = points.last().unwrap();
        assert!(last.distance(Vec2::new(0.0, -5.0)) < 3.2, "{points:?}");
    }

    #[test]
    fn from_anywhere_free_in_the_city_the_way_to_a_street_is_free() {
        for seed in [1u64, 2026] {
            let city = Solids::new(seed);
            for i in 0..60 {
                let from = Vec2::new((i * 37 % 131) as f32 * 0.7 - 40.0, (i * 53 % 127) as f32 * 0.7 - 40.0);
                if city.hit(from, RADIUS).is_some() {
                    continue;
                }
                let to = Vec2::new(11.0, 11.0);
                let points = bend(&city, &[], from, route(from, to));
                let mut at = from;
                for p in &points {
                    let there = city.within(at.min(*p) - 1.0, at.max(*p) + 1.0);
                    walks_free(&there, at, &[*p]);
                    at = *p;
                }
            }
        }
    }

    /// The walk itself: a hedge between the character and where it goes.
    #[test]
    fn a_walk_goes_round_and_arrives() {
        let solids = {
            let mut s = Solids::new(1);
            s.set_room(vec![hedge([-4.0, -3.0], [4.0, -2.0])]);
            s
        };
        let to = Vec2::new(0.0, -6.0);
        let mut app = App::new();
        app.insert_resource(solids)
            .init_resource::<Movers>()
            .add_message::<Bumped>()
            .insert_resource(Route { to: Some(to), points: VecDeque::from([to]), ..default() })
            .init_resource::<Time>()
            .add_systems(Update, (tick, steer, step, go_round).chain());
        fn tick(mut time: ResMut<Time>) {
            time.advance_by(std::time::Duration::from_millis(16));
        }
        app.world_mut().spawn((Player::default(), Transform::default()));
        fn step(
            solids: Res<Solids>,
            movers: Res<Movers>,
            mut bumps: MessageWriter<Bumped>,
            mut players: Query<(&mut Player, &mut Transform)>,
        ) {
            let (mut player, mut t) = players.single_mut().unwrap();
            let at = Vec2::new(t.translation.x, t.translation.z);
            let (at, hit) = player.step(at, 1.0 / 60.0, &solids, &movers);
            t.translation = Vec3::new(at.x, 0.0, at.y);
            if let Some(into) = hit {
                bumps.write(Bumped { into, what: "", at, pace: player.pace });
            }
        }
        // The leg was laid through the hedge, as when something came in the way.
        for _ in 0..60 * 20 {
            app.update();
        }
        let mut players = app.world_mut().query::<(&Player, &Transform)>();
        let (player, t) = players.single(app.world()).unwrap();
        assert!(Vec2::new(t.translation.x, t.translation.z).distance(to) < 1.0, "{:?}", t.translation);
        assert!(!player.walking, "and it stands still there");
    }

    /// Every leg of a route runs along one axis, on a street line.
    fn follows_streets(from: Vec2, points: &[Vec2]) {
        let mut at = points[0];
        // The first point is the nearest street; the last leg leaves the
        // middle line to reach the place itself.
        for point in &points[1..points.len() - 1] {
            assert!(
                (point.x - at.x).abs() < 0.01 || (point.y - at.y).abs() < 0.01,
                "{at:?} to {point:?} is not along a street"
            );
            let on_street = (point.x - street(point.x)).abs() < 0.01
                || (point.y - street(point.y)).abs() < 0.01;
            assert!(on_street, "{point:?} from {from:?}");
            at = *point;
        }
    }

    #[test]
    fn routes_follow_the_streets() {
        let from = Vec2::new(11.0, 11.0);
        for to in [
            Vec2::new(40.0, 32.0),
            Vec2::new(-4.0, -12.0),
            Vec2::new(10.0, -60.0),
            Vec2::new(-55.0, 12.0),
            Vec2::new(32.0, 40.0),
        ] {
            let points = route(from, to);
            assert_eq!(*points.last().unwrap(), to);
            follows_streets(from, &points);
            // Never much longer than walking round the blocks would be.
            let direct = (to - from).abs();
            assert!(
                length(from, &points) <= direct.x + direct.y + 2.0 * PITCH,
                "{to:?}: {points:?}"
            );
        }
    }

    #[test]
    fn a_route_to_every_kind_of_place_is_clear_of_the_city() {
        for seed in [1u64, 2026] {
            let city = Solids::new(seed);
            let from = Vec2::new(11.0, 11.0);
            for kind in PlaceKind::ALL {
                let place =
                    gen::nearest_place(seed, from, kind, REACH).expect("a place of every kind");
                let points = route(from, place.at);
                let mut at = from;
                for point in &points {
                    let steps = (at.distance(*point) / 0.3).ceil().max(1.0) as usize;
                    for i in 0..=steps {
                        let p = at.lerp(*point, i as f32 / steps as f32);
                        assert_eq!(city.hit(p, 0.38), None, "seed {seed}, to {kind:?} at {p:?}");
                    }
                    at = *point;
                }
            }
        }
    }

    #[test]
    fn standing_at_the_place_is_no_walk() {
        let here = Vec2::new(11.0, 4.0);
        let points = route(here, here);
        assert!(length(here, &points) < 0.01);
    }
}
