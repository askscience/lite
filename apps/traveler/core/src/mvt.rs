//! Vector tiles: Mapbox Vector Tiles in the OpenMapTiles schema, decoded to
//! what the map draws and nothing else (LiteAura leaves this to MapLibre).
//!
//! A decoded tile is a few flat lists: points in `i16` tile units (0 to 4096),
//! the parts of each feature, its layer, class, rank and name. Layers and
//! classes the map does not draw are dropped while decoding.

/// Tile units across a tile.
pub const EXTENT: f32 = 4096.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
#[repr(u8)]
pub enum Layer {
    Landcover,
    Landuse,
    Park,
    Water,
    Waterway,
    Aeroway,
    Building,
    Road,
    Boundary,
    Place,
    RoadName,
    WaterName,
    Poi,
    Peak,
    HouseNumber,
}

/// Land cover classes.
pub mod land {
    pub const WOOD: u8 = 0;
    pub const GRASS: u8 = 1;
    pub const FARM: u8 = 2;
    pub const SAND: u8 = 3;
    pub const ICE: u8 = 4;
    pub const WETLAND: u8 = 5;
}

/// Land use classes.
pub mod usage {
    pub const HOMES: u8 = 0;
    pub const WORK: u8 = 1;
    pub const SCHOOL: u8 = 2;
    pub const HOSPITAL: u8 = 3;
    pub const CEMETERY: u8 = 4;
    pub const SPORT: u8 = 5;
}

/// Road classes, the most important first.
pub mod road {
    pub const MOTORWAY: u8 = 0;
    pub const TRUNK: u8 = 1;
    pub const PRIMARY: u8 = 2;
    pub const SECONDARY: u8 = 3;
    pub const TERTIARY: u8 = 4;
    pub const MINOR: u8 = 5;
    pub const SERVICE: u8 = 6;
    pub const TRACK: u8 = 7;
    pub const PATH: u8 = 8;
    pub const RAIL: u8 = 9;
    pub const FERRY: u8 = 10;
    pub const COUNT: usize = 11;
}

/// Place classes, the biggest first.
pub mod place {
    pub const COUNTRY: u8 = 0;
    pub const STATE: u8 = 1;
    pub const CITY: u8 = 2;
    pub const TOWN: u8 = 3;
    pub const VILLAGE: u8 = 4;
    pub const SUBURB: u8 = 5;
    pub const HAMLET: u8 = 6;
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Geom {
    Point,
    Line,
    Polygon,
}

#[derive(Clone, Debug)]
pub struct Feature {
    pub layer: Layer,
    pub class: u8,
    pub geom: Geom,
    /// Its importance in its layer (OpenMapTiles' `rank`; 255 when it has none).
    pub rank: u8,
    /// A tunnel (roads), a capital (places).
    pub flag: bool,
    /// Index into [`Tile::names`].
    pub name: Option<u32>,
    /// A road's number (`A4`), index into [`Tile::names`].
    pub refs: Option<u32>,
    /// Its parts: a range of [`Tile::parts`].
    pub parts: (u32, u32),
    /// Its box in tile units: left, top, right, bottom.
    pub bbox: [i16; 4],
}

#[derive(Default, Debug)]
pub struct Tile {
    /// Sorted by layer.
    pub features: Vec<Feature>,
    /// The points of each part: a range of [`Tile::points`].
    pub parts: Vec<(u32, u32)>,
    pub points: Vec<(i16, i16)>,
    pub names: Vec<String>,
}

impl Tile {
    /// The features of one layer.
    pub fn layer(&self, l: Layer) -> &[Feature] {
        let a = self.features.partition_point(|f| f.layer < l);
        let b = self.features.partition_point(|f| f.layer <= l);
        &self.features[a..b]
    }

    pub fn rings(&self, f: &Feature) -> impl Iterator<Item = &[(i16, i16)]> {
        self.parts[f.parts.0 as usize..f.parts.1 as usize].iter().map(|&(a, b)| &self.points[a as usize..b as usize])
    }

    pub fn name(&self, i: Option<u32>) -> Option<&str> {
        i.and_then(|i| self.names.get(i as usize)).map(String::as_str)
    }

    /// Bytes held, roughly, for the cache's limit.
    pub fn size(&self) -> usize {
        self.features.len() * std::mem::size_of::<Feature>() + self.parts.len() * 8 + self.points.len() * 4 + self.names.iter().map(|n| n.len() + 24).sum::<usize>()
    }
}

// ---------- Protocol buffers ----------

struct Pb<'a> {
    b: &'a [u8],
    i: usize,
}

enum Wire<'a> {
    Int(u64),
    Fixed64([u8; 8]),
    Fixed32([u8; 4]),
    Bytes(&'a [u8]),
}

impl<'a> Pb<'a> {
    fn new(b: &'a [u8]) -> Pb<'a> {
        Pb { b, i: 0 }
    }

    fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = *self.b.get(self.i)?;
            self.i += 1;
            v |= ((b & 0x7f) as u64) << shift;
            if b < 0x80 {
                return Some(v);
            }
        }
        None
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.i..self.i.checked_add(n)?)?;
        self.i += n;
        Some(s)
    }

    /// The next field; `None` at the end or on bytes that make no sense.
    fn field(&mut self) -> Option<(u32, Wire<'a>)> {
        if self.i >= self.b.len() {
            return None;
        }
        let key = self.varint()?;
        let w = match key & 7 {
            0 => Wire::Int(self.varint()?),
            1 => Wire::Fixed64(self.take(8)?.try_into().ok()?),
            2 => {
                let n = self.varint()? as usize;
                Wire::Bytes(self.take(n)?)
            }
            5 => Wire::Fixed32(self.take(4)?.try_into().ok()?),
            _ => return None,
        };
        Some(((key >> 3) as u32, w))
    }
}

#[derive(Clone, Copy, Debug)]
enum Val<'a> {
    Str(&'a str),
    Num(f64),
    None,
}

fn value(b: &[u8]) -> Val<'_> {
    let mut pb = Pb::new(b);
    while let Some((n, w)) = pb.field() {
        return match (n, w) {
            (1, Wire::Bytes(s)) => std::str::from_utf8(s).map_or(Val::None, Val::Str),
            (2, Wire::Fixed32(f)) => Val::Num(f32::from_le_bytes(f) as f64),
            (3, Wire::Fixed64(f)) => Val::Num(f64::from_le_bytes(f)),
            (4, Wire::Int(v)) => Val::Num(v as i64 as f64),
            (5 | 7, Wire::Int(v)) => Val::Num(v as f64),
            (6, Wire::Int(v)) => Val::Num(zigzag(v) as f64),
            _ => continue,
        };
    }
    Val::None
}

#[inline]
fn zigzag(v: u64) -> i64 {
    (v >> 1) as i64 ^ -((v & 1) as i64)
}

// ---------- Schema ----------

fn layer_of(name: &str) -> Option<Layer> {
    Some(match name {
        "landcover" => Layer::Landcover,
        "landuse" => Layer::Landuse,
        "park" => Layer::Park,
        "water" => Layer::Water,
        "waterway" => Layer::Waterway,
        "aeroway" => Layer::Aeroway,
        "building" => Layer::Building,
        "transportation" => Layer::Road,
        "boundary" => Layer::Boundary,
        "place" => Layer::Place,
        "transportation_name" => Layer::RoadName,
        "water_name" => Layer::WaterName,
        "poi" => Layer::Poi,
        "mountain_peak" => Layer::Peak,
        "housenumber" => Layer::HouseNumber,
        _ => return None,
    })
}

/// A feature's properties that matter here.
#[derive(Default)]
struct Props<'a> {
    class: &'a str,
    subclass: &'a str,
    brunnel: &'a str,
    network: &'a str,
    reference: &'a str,
    house: &'a str,
    name: &'a str,
    name_latin: &'a str,
    name_lang: &'a str,
    rank: Option<f64>,
    capital: bool,
    admin: Option<f64>,
    maritime: bool,
}

/// The class of a feature, or `None` when the map does not draw it.
fn class_of(l: Layer, p: &Props) -> Option<u8> {
    Some(match l {
        Layer::Landcover => match p.class {
            "wood" | "forest" => land::WOOD,
            "grass" => land::GRASS,
            "farmland" => land::FARM,
            "sand" => land::SAND,
            "ice" => land::ICE,
            "wetland" => land::WETLAND,
            _ => return None,
        },
        Layer::Landuse => match p.class {
            "residential" | "suburb" | "quarter" | "neighbourhood" => usage::HOMES,
            "commercial" | "industrial" | "retail" | "garages" | "railway" => usage::WORK,
            "school" | "university" | "kindergarten" | "college" | "library" => usage::SCHOOL,
            "hospital" => usage::HOSPITAL,
            "cemetery" => usage::CEMETERY,
            "pitch" | "stadium" | "playground" | "track" | "theme_park" | "zoo" => usage::SPORT,
            _ => return None,
        },
        Layer::Water if p.brunnel == "tunnel" => return None,
        Layer::Waterway => {
            if p.brunnel == "tunnel" {
                return None;
            }
            u8::from(p.class != "river")
        }
        // Pools and ponds are named only up close.
        Layer::WaterName => u8::from(!matches!(p.class, "ocean" | "sea" | "bay" | "strait" | "lake" | "river")),
        Layer::Aeroway => match p.class {
            "runway" => 0,
            "taxiway" => 1,
            _ => 2,
        },
        Layer::Road | Layer::RoadName => match p.class {
            "motorway" | "motorway_construction" => road::MOTORWAY,
            "trunk" => road::TRUNK,
            "primary" => road::PRIMARY,
            "secondary" => road::SECONDARY,
            "tertiary" => road::TERTIARY,
            "minor" => road::MINOR,
            "service" => road::SERVICE,
            "track" => road::TRACK,
            "path" => road::PATH,
            "rail" | "transit" => road::RAIL,
            "ferry" => road::FERRY,
            _ => return None,
        },
        Layer::Boundary => match p.admin {
            Some(2.0) if !p.maritime => 0,
            Some(4.0) if !p.maritime => 1,
            _ => return None,
        },
        Layer::Place => match p.class {
            "country" => place::COUNTRY,
            "state" | "province" => place::STATE,
            "city" => place::CITY,
            "town" => place::TOWN,
            "village" => place::VILLAGE,
            "suburb" | "borough" | "quarter" | "neighbourhood" => place::SUBURB,
            "hamlet" | "isolated_dwelling" | "island" | "islet" => place::HAMLET,
            _ => return None,
        },
        Layer::Poi if matches!(p.class, "bollard" | "gate" | "lift_gate" | "cycle_barrier" | "bicycle_parking" | "waste_basket" | "entrance") => return None,
        _ => 0,
    })
}

/// Decodes a tile (already unpacked). `lang` picks `name:<lang>` where the map
/// has it, else the name in Latin letters, else the local one. Damaged data
/// gives what could be read.
pub fn decode(data: &[u8], lang: &str) -> Tile {
    let mut t = Tile::default();
    let lang_key = format!("name:{lang}");
    let mut pb = Pb::new(data);
    while let Some((n, w)) = pb.field() {
        if let (3, Wire::Bytes(b)) = (n, w) {
            layer(&mut t, b, &lang_key);
        }
    }
    t.features.sort_by_key(|f| f.layer);
    t
}

fn layer(t: &mut Tile, b: &[u8], lang_key: &str) {
    let (mut name, mut extent) = ("", 4096u64);
    let (mut keys, mut values, mut feats): (Vec<&str>, Vec<Val>, Vec<&[u8]>) = (Vec::new(), Vec::new(), Vec::new());
    let mut pb = Pb::new(b);
    while let Some((n, w)) = pb.field() {
        match (n, w) {
            (1, Wire::Bytes(s)) => {
                name = std::str::from_utf8(s).unwrap_or("");
                // Fields may come in any order, but every writer puts the name first.
                if layer_of(name).is_none() {
                    return;
                }
            }
            (2, Wire::Bytes(s)) => feats.push(s),
            (3, Wire::Bytes(s)) => keys.push(std::str::from_utf8(s).unwrap_or("")),
            (4, Wire::Bytes(s)) => values.push(value(s)),
            (5, Wire::Int(v)) => extent = v.max(1),
            _ => {}
        }
    }
    let Some(l) = layer_of(name) else { return };
    let k = EXTENT / extent as f32;
    for f in feats {
        feature(t, l, f, &keys, &values, k, lang_key);
    }
}

fn feature(t: &mut Tile, l: Layer, b: &[u8], keys: &[&str], values: &[Val], k: f32, lang_key: &str) {
    let (mut tags, mut geometry): (&[u8], &[u8]) = (&[], &[]);
    let mut kind = 0;
    let mut pb = Pb::new(b);
    while let Some((n, w)) = pb.field() {
        match (n, w) {
            (2, Wire::Bytes(s)) => tags = s,
            (3, Wire::Int(v)) => kind = v,
            (4, Wire::Bytes(s)) => geometry = s,
            _ => {}
        }
    }
    let geom = match kind {
        1 => Geom::Point,
        2 => Geom::Line,
        3 => Geom::Polygon,
        _ => return,
    };
    let mut p = Props::default();
    let mut tb = Pb::new(tags);
    while let (Some(ki), Some(vi)) = (tb.varint(), tb.varint()) {
        let (Some(&key), Some(&val)) = (keys.get(ki as usize), values.get(vi as usize)) else { continue };
        match val {
            Val::Str(s) => match key {
                "class" => p.class = s,
                "subclass" => p.subclass = s,
                "brunnel" => p.brunnel = s,
                "network" => p.network = s,
                "ref" => p.reference = s,
                "housenumber" => p.house = s,
                "name" => p.name = s,
                "name:latin" => p.name_latin = s,
                _ if key == lang_key => p.name_lang = s,
                _ => {}
            },
            Val::Num(v) => match key {
                "rank" => p.rank = Some(v),
                "capital" => p.capital = v == 2.0,
                "admin_level" => p.admin = Some(v),
                "maritime" => p.maritime = v != 0.0,
                _ => {}
            },
            Val::None => {}
        }
    }
    let Some(class) = class_of(l, &p) else { return };
    let start = t.parts.len() as u32;
    let mut bbox = [i16::MAX, i16::MAX, i16::MIN, i16::MIN];
    read_geometry(t, geometry, geom, k, &mut bbox);
    let end = t.parts.len() as u32;
    if start == end {
        return;
    }
    let text = if l == Layer::HouseNumber { p.house } else { [p.name_lang, p.name_latin, p.name].into_iter().find(|s| !s.is_empty()).unwrap_or("") };
    let named = l >= Layer::Place;
    let mut keep = |s: &str| {
        (named && !s.is_empty()).then(|| {
            t.names.push(s.to_string());
            t.names.len() as u32 - 1
        })
    };
    let (name, refs) = (keep(text), if l == Layer::RoadName { keep(p.reference) } else { None });
    if named && name.is_none() && refs.is_none() {
        t.parts.truncate(start as usize);
        return;
    }
    let flag = match l {
        Layer::Place => p.capital,
        _ => p.brunnel == "tunnel",
    };
    let rank = p.rank.map_or(255, |r| r.clamp(0.0, 254.0) as u8);
    t.features.push(Feature { layer: l, class, geom, rank, flag, name, refs, parts: (start, end), bbox });
}

fn read_geometry(t: &mut Tile, b: &[u8], geom: Geom, k: f32, bbox: &mut [i16; 4]) {
    let mut pb = Pb::new(b);
    let (mut x, mut y) = (0i64, 0i64);
    let mut open: Option<u32> = None;
    let min = match geom {
        Geom::Point => 1,
        Geom::Line => 2,
        Geom::Polygon => 3,
    };
    let finish = |t: &mut Tile, open: &mut Option<u32>| {
        if let Some(a) = open.take() {
            let n = t.points.len() as u32;
            if n - a >= min {
                t.parts.push((a, n));
            } else {
                t.points.truncate(a as usize);
            }
        }
    };
    while let Some(cmd) = pb.varint() {
        let (id, count) = (cmd & 7, cmd >> 3);
        match id {
            1 | 2 => {
                for _ in 0..count {
                    let (Some(dx), Some(dy)) = (pb.varint(), pb.varint()) else {
                        finish(t, &mut open);
                        return;
                    };
                    x += zigzag(dx);
                    y += zigzag(dy);
                    if id == 1 {
                        finish(t, &mut open);
                        open = Some(t.points.len() as u32);
                    }
                    let q = |v: i64| (v as f32 * k).round().clamp(-16_000.0, 24_000.0) as i16;
                    let (px, py) = (q(x), q(y));
                    *bbox = [bbox[0].min(px), bbox[1].min(py), bbox[2].max(px), bbox[3].max(py)];
                    t.points.push((px, py));
                }
            }
            7 => {}
            _ => break,
        }
    }
    finish(t, &mut open);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut v: u64, out: &mut Vec<u8>) {
        while v >= 0x80 {
            out.push(v as u8 | 0x80);
            v >>= 7;
        }
        out.push(v as u8);
    }

    fn bytes(n: u32, b: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        varint((n as u64) << 3 | 2, &mut out);
        varint(b.len() as u64, &mut out);
        out.extend_from_slice(b);
        out
    }

    fn packed(v: &[u64]) -> Vec<u8> {
        let mut out = Vec::new();
        for &x in v {
            varint(x, &mut out);
        }
        out
    }

    fn zz(v: i64) -> u64 {
        ((v << 1) ^ (v >> 63)) as u64
    }

    fn feat(kind: u64, tags: &[u64], geometry: &[u64]) -> Vec<u8> {
        let mut f = bytes(2, &packed(tags));
        varint(3 << 3, &mut f);
        varint(kind, &mut f);
        f.extend(bytes(4, &packed(geometry)));
        bytes(2, &f)
    }

    fn road_tile() -> Vec<u8> {
        let mut l = bytes(1, b"transportation_name");
        // Move to (2, 3), line to (12, 3) and (12, 13).
        let line = [9, zz(2), zz(3), 2 << 3 | 2, zz(10), zz(0), zz(0), zz(10)];
        l.extend(feat(2, &[0, 0, 1, 1, 2, 2], &line));
        l.extend(feat(2, &[0, 0], &line));
        l.extend(feat(2, &[0, 3, 1, 1], &line));
        for k in ["class", "name", "name:it"] {
            l.extend(bytes(3, k.as_bytes()));
        }
        for v in ["primary", "Rome Street", "Via Roma", "raceway"] {
            l.extend(bytes(4, &bytes(1, v.as_bytes())));
        }
        varint(5 << 3, &mut l);
        varint(2048, &mut l);
        let mut other = bytes(1, b"unknown_layer");
        other.extend(feat(2, &[], &line));
        let mut t = bytes(3, &other);
        t.extend(bytes(3, &l));
        t
    }

    #[test]
    fn decodes_what_the_map_draws_and_scales_to_4096() {
        let t = decode(&road_tile(), "it");
        // The nameless road and the class the map does not draw are gone.
        assert_eq!(t.features.len(), 1);
        let f = &t.layer(Layer::RoadName)[0];
        assert_eq!((f.class, t.name(f.name)), (road::PRIMARY, Some("Via Roma")));
        assert_eq!(t.rings(f).next().unwrap(), &[(4, 6), (24, 6), (24, 26)]);
        assert_eq!(f.bbox, [4, 6, 24, 26]);
        assert!(t.layer(Layer::Road).is_empty());
        assert_eq!(decode(&road_tile(), "de").names, ["Rome Street"]);
    }

    #[test]
    fn damaged_tiles_never_panic() {
        let whole = road_tile();
        for n in 0..whole.len() {
            decode(&whole[..n], "en");
            let mut b = whole.clone();
            b[n] ^= 0xff;
            decode(&b, "en");
        }
    }
}
