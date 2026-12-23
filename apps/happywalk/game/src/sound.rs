//! `SoundPlugin`: what the character hears, for the page to play. The game
//! makes no sound itself: every frame it says where the character is and
//! which way it faces, what goes on making a sound around it (sirens, its
//! own car's engine), how much of the town's background there is (traffic,
//! birds by day, crickets at night), and what has just happened (a step and
//! on what, a horn, a bump, a quack, pigeons flying off, a reward). The
//! page (`web/sound.js`) synthesises all of it with WebAudio, placed
//! left or right and quieter with distance: no sound files.

use bevy::prelude::*;

use crate::city::CitySeed;
use crate::gen::{self, LotKind, PAVED};
use crate::player::{Bumped, Player, Ride};
use crate::traffic::{Hooted, Vehicle};

/// Something heard once, at a place.
#[derive(Message, Clone, Debug, PartialEq)]
pub struct Heard {
    pub kind: &'static str,
    /// What made it, or what it was on (a step's ground, a horn's car).
    pub what: &'static str,
    pub at: Vec2,
}

/// The ground under a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ground {
    Stone,
    Grass,
    Wood,
    Road,
    Floor,
}

impl Ground {
    pub fn name(self) -> &'static str {
        match self {
            Ground::Stone => "stone",
            Ground::Grass => "grass",
            Ground::Wood => "wood",
            Ground::Road => "road",
            Ground::Floor => "floor",
        }
    }
}

/// What is underfoot at a point of the city.
pub fn ground_at(seed: u64, at: Vec2) -> Ground {
    let coord = gen::chunk_of(at);
    let local = at - gen::centre(coord);
    if local.abs().max_element() > PAVED / 2.0 {
        return Ground::Road;
    }
    match gen::lot_kind(seed, coord) {
        LotKind::Pond => {
            let over =
                local.x > gen::BRIDGE_X[0] && local.x < gen::BRIDGE_X[1] && local.y.abs() < 3.6;
            if over {
                Ground::Wood
            } else {
                Ground::Grass
            }
        }
        LotKind::Park => Ground::Grass,
        _ => Ground::Stone,
    }
}

/// Metres between two steps, walking.
const STRIDE: f32 = 0.7;
/// Birds and crickets are heard on lots of these kinds near the character.
fn green(kind: LotKind) -> f32 {
    match kind {
        LotKind::Park | LotKind::Pond => 1.0,
        LotKind::Villas => 0.7,
        LotKind::Homes => 0.35,
        LotKind::Square => 0.25,
        _ => 0.1,
    }
}

/// How green it is round a point, 0 to 1: the lot it is on counts most.
pub fn greenery(seed: u64, at: Vec2) -> f32 {
    let home = gen::chunk_of(at);
    let mut sum = 0.0;
    let mut weight = 0.0;
    for dx in -1..=1 {
        for dz in -1..=1 {
            let w = if dx == 0 && dz == 0 { 3.0 } else { 1.0 };
            sum += green(gen::lot_kind(seed, home + IVec2::new(dx, dz))) * w;
            weight += w;
        }
    }
    sum / weight
}

pub struct SoundPlugin;

impl Plugin for SoundPlugin {
    fn build(&self, app: &mut App) {
        app.add_message::<Heard>().add_systems(PostUpdate, listen);
    }
}

#[derive(Default)]
struct Ears {
    last: Option<Vec2>,
    walked: f32,
    money: Option<u32>,
    quack_in: f32,
    green: (IVec2, f32),
}

fn listen(
    time: Res<Time>,
    seed: Res<CitySeed>,
    daylight: Option<Res<crate::sky::Daylight>>,
    inside: Res<crate::rooms::Inside>,
    mystery: Option<Res<crate::mystery::Mystery>>,
    players: Query<(&Transform, &Player)>,
    vehicles: Query<&Vehicle>,
    ducks: Query<&crate::park::Duck>,
    mut hooted: MessageReader<Hooted>,
    mut bumped: MessageReader<Bumped>,
    mut heard: MessageReader<Heard>,
    mut ears: Local<Ears>,
    mut dice: Local<Option<crate::movers::Dice>>,
) {
    let dice = dice.get_or_insert(crate::movers::Dice(0x2545_f491_4f6c_dd1d));
    let Ok((transform, player)) = players.single() else {
        return;
    };
    let dt = time.delta_secs().min(0.1);
    let at = Vec2::new(transform.translation.x, transform.translation.z);
    let indoors = inside.0.is_some();
    let mut events: Vec<String> = Vec::new();
    let mut event = |kind: &str, what: &str, at: Vec2| {
        events.push(format!(
            r#"{{"kind":"{kind}","what":"{what}","x":{:.2},"z":{:.2}}}"#,
            at.x, at.y
        ));
    };
    // Steps: one every stride walked on foot (a jump to elsewhere is none).
    let moved = ears.last.map_or(0.0, |last| last.distance(at));
    ears.last = Some(at);
    if player.ride == Ride::Walk && moved < 1.0 {
        ears.walked += moved;
        if ears.walked >= STRIDE {
            ears.walked = 0.0;
            let ground = if indoors {
                Ground::Floor
            } else {
                ground_at(seed.0, at)
            };
            event("step", ground.name(), at);
        }
    } else {
        ears.walked = 0.0;
    }
    for hoot in hooted.read() {
        event("horn", hoot.what, at);
    }
    for bump in bumped.read() {
        event("bump", bump.what, bump.at);
    }
    for h in heard.read() {
        event(h.kind, h.what, h.at);
    }
    // Now and then a duck on a pond nearby quacks.
    ears.quack_in -= dt;
    if ears.quack_in <= 0.0 {
        ears.quack_in = 4.0 + dice.unit() * 7.0;
        if let Some(duck) = ducks
            .iter()
            .filter(|d| d.at.distance(at) < 18.0)
            .min_by(|a, b| a.at.distance(at).total_cmp(&b.at.distance(at)))
        {
            event("quack", "duck", duck.at);
        }
    }
    // A case solved: the reward.
    if let Some(mystery) = &mystery {
        let money = mystery.progress.money;
        if ears.money.is_some_and(|before| money > before) {
            event("cash", "reward", at);
        }
        ears.money = Some(money);
    }
    // What goes on sounding.
    let mut sources: Vec<String> = vehicles
        .iter()
        .filter(|v| v.siren && v.at().distance(at) < 80.0)
        .map(|v| {
            let p = v.at();
            format!(
                r#"{{"kind":"siren","what":"{}","x":{:.2},"z":{:.2}}}"#,
                v.model, p.x, p.y
            )
        })
        .collect();
    if player.ride == Ride::Car {
        sources.push(format!(
            r#"{{"kind":"engine","what":"car","x":{:.2},"z":{:.2},"speed":{:.2}}}"#,
            at.x,
            at.y,
            moved / dt.max(1e-3)
        ));
    }
    // The background: traffic, and birds by day or crickets at night where
    // it is green.
    let near_traffic = vehicles
        .iter()
        .filter(|v| v.at().distance(at) < 35.0)
        .count();
    let coord = gen::chunk_of(at);
    if ears.green.0 != coord || ears.green.1 < 0.0 {
        ears.green = (coord, greenery(seed.0, at));
    }
    let night = daylight.map_or(0.0, |d| d.night);
    let json = format!(
        r#"{{"listener":{{"x":{:.2},"z":{:.2},"facing":{:.3},"indoors":{}}},"ambience":{{"traffic":{:.2},"green":{:.2},"night":{:.2}}},"sources":[{}]}}"#,
        at.x,
        at.y,
        player.facing,
        indoors,
        (near_traffic as f32 / 6.0).min(1.0),
        ears.green.1,
        night,
        sources.join(",")
    );
    crate::bridge::publish_sound(json, events);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::city::seed_for;

    #[test]
    fn a_step_sounds_like_what_it_is_on() {
        let seed = seed_for("Pastel Town");
        // The street, a pavement, a park's grass, a footbridge.
        assert_eq!(ground_at(seed, Vec2::new(11.0, 3.0)), Ground::Road);
        let built = crate::city::a_built_lot(seed);
        assert_eq!(
            ground_at(seed, gen::centre(built) + Vec2::new(8.0, 0.0)),
            Ground::Stone
        );
        let pond = (-10..10)
            .flat_map(|x| (-10..10).map(move |z| IVec2::new(x, z)))
            .find(|c| gen::lot_kind(seed, *c) == LotKind::Pond)
            .expect("a pond");
        let lot = gen::centre(pond);
        let mid = (gen::BRIDGE_X[0] + gen::BRIDGE_X[1]) / 2.0;
        assert_eq!(ground_at(seed, lot + Vec2::new(mid, 0.0)), Ground::Wood);
        assert_eq!(ground_at(seed, lot + Vec2::new(-6.0, 6.0)), Ground::Grass);
    }

    #[test]
    fn parks_are_greener_than_car_parks() {
        let seed = seed_for("Pastel Town");
        let lots: Vec<IVec2> = (-10..10)
            .flat_map(|x| (-10..10).map(move |z| IVec2::new(x, z)))
            .collect();
        let of = |kind: LotKind| {
            lots.iter()
                .copied()
                .find(|c| gen::lot_kind(seed, *c) == kind)
                .unwrap()
        };
        let park = greenery(seed, gen::centre(of(LotKind::Pond)));
        let parking = greenery(seed, gen::centre(of(LotKind::Parking)));
        assert!(park > parking + 0.2, "{park} vs {parking}");
        assert!((0.0..=1.0).contains(&park));
    }
}
