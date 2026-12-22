//! Where lamps that light up are on their models: emergency vehicles'
//! beacons and traffic lights. Shared by the model recipes (`models.rs`,
//! which draw them) and the game (`traffic.rs`, `crossings.rs`, which
//! light them), so both agree on the place.

use crate::voxmesh::VOXEL;

/// How many voxels a car's design unit is.
pub const CAR_K: f32 = 1.25;
/// A car's width in design units.
pub const CAR_W: i32 = 36;

/// A beacon on an emergency vehicle's roof: its box in the car's design
/// units (`x0, y0, z0, x1, y1, z1`, `y` from the front), whether it is
/// blue (else red), and which half of the flashing it lights in.
pub type Beacon = ([i32; 6], bool, u8);

pub const POLICE_BEACONS: [Beacon; 2] = [
    ([9, 36, 34, 16, 41, 35], false, 0),
    ([19, 36, 34, 26, 41, 35], true, 1),
];
/// Ambulances and fire engines: two blue lamps over the cab.
pub const CAB_BEACONS: [Beacon; 2] = [
    ([4, 13, 34, 9, 16, 35], true, 0),
    ([26, 13, 34, 31, 16, 35], true, 1),
];

/// A vehicle's beacons and its length in design units; none for most.
pub fn beacons(model: &str) -> (&'static [Beacon], i32) {
    match model {
        "car_police" => (&POLICE_BEACONS, 72),
        "car_ambulance" => (&CAB_BEACONS, 72),
        "car_fire" => (&CAB_BEACONS, 104),
        _ => (&[], 72),
    }
}

/// A box in a car's design units, as its middle and size in metres in the
/// car's own space (the middle of its base at the origin, `-z` the front).
pub fn design_box(b: [i32; 6], length: i32) -> ([f32; 3], [f32; 3]) {
    let unit = CAR_K * VOXEL;
    let width = (CAR_W as f32 * CAR_K).round() * VOXEL;
    let long = (length as f32 * CAR_K).round() * VOXEL;
    let low = [b[0] as f32 * unit, b[1] as f32 * unit, b[2] as f32 * unit];
    let high = [
        (b[3] + 1) as f32 * unit,
        (b[4] + 1) as f32 * unit,
        (b[5] + 1) as f32 * unit,
    ];
    (
        [
            (low[0] + high[0]) / 2.0 - width / 2.0,
            (low[2] + high[2]) / 2.0,
            (low[1] + high[1]) / 2.0 - long / 2.0,
        ],
        [high[0] - low[0], high[2] - low[2], high[1] - low[1]],
    )
}

// ── Traffic lights ───────────────────────────────────────────────────────
//
// A post 12 x 12 voxels across, 3 m tall: a head with three lamps facing
// the traffic (its front, low `y`) and a small head for people on each
// side (`x`). Heights below are of each lamp's middle, in metres.

/// The voxel box of a traffic light post.
pub const TL_SIZE: [i32; 3] = [12, 12, 75];
/// The cars' lamps: red at the top, yellow, green; `z` from-to in voxels.
pub const TL_LAMPS_Z: [[i32; 2]; 3] = [[66, 69], [60, 63], [54, 57]];
/// The people's lamps: stop (red) above walk (green).
pub const TL_PEOPLE_Z: [[i32; 2]; 2] = [[45, 47], [41, 43]];

const fn lift(z: [i32; 2]) -> f32 {
    (z[0] + z[1] + 1) as f32 / 2.0 * VOXEL
}

pub const TL_RED_LIFT: f32 = lift(TL_LAMPS_Z[0]);
pub const TL_YELLOW_LIFT: f32 = lift(TL_LAMPS_Z[1]);
pub const TL_GREEN_LIFT: f32 = lift(TL_LAMPS_Z[2]);
pub const TL_STOP_LIFT: f32 = lift(TL_PEOPLE_Z[0]);
pub const TL_WALK_LIFT: f32 = lift(TL_PEOPLE_Z[1]);

/// The lit boxes drawn over a post's lamps: for the cars or for people,
/// where (from the foot of the post, in its own space; the height is set
/// by the light) and how big.
pub fn traffic_light_lamps() -> [(bool, [f32; 3], [f32; 3]); 3] {
    let half = TL_SIZE[0] as f32 / 2.0 * VOXEL;
    [
        (true, [0.0, 0.0, -half], [0.17, 0.17, 0.04]),
        (false, [-half, 0.0, 0.0], [0.04, 0.12, 0.12]),
        (false, [half, 0.0, 0.0], [0.04, 0.12, 0.12]),
    ]
}
