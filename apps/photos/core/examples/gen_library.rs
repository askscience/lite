//! Generates a test library of JPEGs (no real photos are downloaded):
//!
//!     cargo run --release -p lite-photos-core --example gen_library -- DIR COUNT [BIG]
//!
//! COUNT pictures of 1024 x 768 in DIR, in folders by trip, a few a day over
//! eight years, with an EXIF block (camera, date, GPS near one of a few
//! cities) so the timeline, the places and the info panel have data; BIG more
//! at 4000 x 3000 (12 MP, a phone's photo) for the full-size decode times.
//! Each picture is a soft gradient with a few discs in the trip's colours, so
//! the thumbnails look different from each other.

use std::io::Cursor;
use std::path::Path;

use exif::experimental::Writer;
use exif::{Field, In, Rational, Tag, Value};
use image::{Rgb, RgbImage};

const CITIES: [(&str, f64, f64); 6] = [("Rome", 41.9, 12.5), ("Paris", 48.86, 2.35), ("Lisbon", 38.72, -9.14), ("Oslo", 59.91, 10.75), ("Athens", 37.98, 23.73), ("Home", 45.46, 9.19)];

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn f(&mut self) -> f32 {
        (self.next() % 10_000) as f32 / 10_000.0
    }
}

fn hsv(h: f32, s: f32, v: f32) -> [f32; 3] {
    let i = (h * 6.0).floor();
    let f = h * 6.0 - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - f * s), v * (1.0 - (1.0 - f) * s));
    match i as i32 % 6 {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

fn picture(w: u32, h: u32, hue: f32, rng: &mut Rng) -> RgbImage {
    let top = hsv(hue, 0.35, 0.95);
    let bottom = hsv((hue + 0.08) % 1.0, 0.6, 0.45);
    let discs: Vec<(f32, f32, f32, [f32; 3])> = (0..4).map(|_| (rng.f() * w as f32, rng.f() * h as f32, (0.08 + rng.f() * 0.2) * w as f32, hsv((hue + rng.f() * 0.3) % 1.0, 0.7, 0.9))).collect();
    RgbImage::from_fn(w, h, |x, y| {
        let t = y as f32 / h as f32;
        let mut c = [0.0; 3];
        for k in 0..3 {
            c[k] = top[k] * (1.0 - t) + bottom[k] * t;
        }
        for (cx, cy, r, col) in &discs {
            let d = ((x as f32 - cx).powi(2) + (y as f32 - cy).powi(2)).sqrt();
            if d < *r {
                let a = (1.0 - d / r).min(0.3) / 0.3 * 0.85;
                for k in 0..3 {
                    c[k] = c[k] * (1.0 - a) + col[k] * a;
                }
            }
        }
        Rgb([(c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8])
    })
}

fn app1(date: &str, lat: f64, lon: f64, model: &str) -> Vec<u8> {
    let dms = |v: f64| {
        let v = v.abs();
        let d = v.floor();
        let m = ((v - d) * 60.0).floor();
        let s = ((v - d) * 60.0 - m) * 60.0;
        Value::Rational(vec![Rational { num: d as u32, denom: 1 }, Rational { num: m as u32, denom: 1 }, Rational { num: (s * 1000.0).round() as u32, denom: 1000 }])
    };
    let fields = vec![
        Field { tag: Tag::Make, ifd_num: In::PRIMARY, value: Value::Ascii(vec![b"Lite".to_vec()]) },
        Field { tag: Tag::Model, ifd_num: In::PRIMARY, value: Value::Ascii(vec![model.as_bytes().to_vec()]) },
        Field { tag: Tag::Orientation, ifd_num: In::PRIMARY, value: Value::Short(vec![1]) },
        Field { tag: Tag::DateTimeOriginal, ifd_num: In::PRIMARY, value: Value::Ascii(vec![date.as_bytes().to_vec()]) },
        Field { tag: Tag::ExposureTime, ifd_num: In::PRIMARY, value: Value::Rational(vec![Rational { num: 1, denom: 250 }]) },
        Field { tag: Tag::FNumber, ifd_num: In::PRIMARY, value: Value::Rational(vec![Rational { num: 28, denom: 10 }]) },
        Field { tag: Tag::PhotographicSensitivity, ifd_num: In::PRIMARY, value: Value::Short(vec![100]) },
        Field { tag: Tag::GPSLatitudeRef, ifd_num: In::PRIMARY, value: Value::Ascii(vec![if lat < 0.0 { b"S".to_vec() } else { b"N".to_vec() }]) },
        Field { tag: Tag::GPSLatitude, ifd_num: In::PRIMARY, value: dms(lat) },
        Field { tag: Tag::GPSLongitudeRef, ifd_num: In::PRIMARY, value: Value::Ascii(vec![if lon < 0.0 { b"W".to_vec() } else { b"E".to_vec() }]) },
        Field { tag: Tag::GPSLongitude, ifd_num: In::PRIMARY, value: dms(lon) },
    ];
    let mut w = Writer::new();
    for f in &fields {
        w.push_field(f);
    }
    let mut buf = Cursor::new(Vec::new());
    w.write(&mut buf, false).expect("exif");
    let tiff = buf.into_inner();
    let mut seg = vec![0xFF, 0xE1];
    seg.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
    seg.extend_from_slice(b"Exif\0\0");
    seg.extend_from_slice(&tiff);
    seg
}

fn write(path: &Path, img: &RgbImage, exif: Vec<u8>) {
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img.clone()).write_to(&mut out, image::ImageOutputFormat::Jpeg(85)).expect("jpeg");
    let mut data = out.into_inner();
    data.splice(2..2, exif);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
    std::fs::write(path, data).expect("write");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = Path::new(args.first().map(String::as_str).unwrap_or("/tmp/lite-photos-lib"));
    let count: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(5000);
    let big: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(5);
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    // Trips of 10 to 60 photos over a few days, from 2019 to 2026.
    let mut made = 0;
    let mut day = chrono::NaiveDate::from_ymd_opt(2019, 1, 5).expect("date");
    let mut trip = 0;
    while made < count + big {
        let n = (10 + rng.next() % 50) as usize;
        let city = CITIES[(rng.next() % CITIES.len() as u64) as usize];
        let hue = rng.f();
        let days = 1 + rng.next() % 4;
        for k in 0..n.min(count + big - made) {
            let d = day + chrono::Duration::days((k as u64 * days / n as u64) as i64);
            let (hh, mm) = (8 + (k * 37 % 12), k * 13 % 60);
            let date = format!("{} {:02}:{:02}:00", d.format("%Y:%m:%d"), hh, mm);
            let (lat, lon) = (city.1 + (rng.f() as f64 - 0.5) * 0.05, city.2 + (rng.f() as f64 - 0.5) * 0.05);
            let large = made >= count;
            let (w, h) = if large { (4000, 3000) } else { (1024, 768) };
            let img = picture(w, h, hue, &mut rng);
            let name = format!("{}/{:03}-{}/IMG_{}_{:02}{:02}00{}.jpg", d.format("%Y"), trip, city.0, d.format("%Y%m%d"), hh, mm, if large { "_big" } else { "" });
            write(&dir.join(name), &img, app1(&date, lat, lon, if large { "Phone 12MP" } else { "Pocket" }));
            made += 1;
        }
        trip += 1;
        day += chrono::Duration::days((days + rng.next() % 20) as i64);
    }
    println!("{made} pictures in {}", dir.display());
}
