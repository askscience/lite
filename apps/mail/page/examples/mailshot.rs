//! Draws a mail to a PNG: `mailshot MAIL.html OUT.png [width] [scale] [pictures folder]`.
//! A picture is looked for in the folder by the last part of its address.

use std::collections::HashMap;

use lite_ui::tiny_skia::{IntSize, Pixmap};
use lite_ui::tiny_skia::Color;
use lite_ui::{Canvas, Text};

fn main() {
    if std::env::args().nth(1).as_deref() == Some(lite_mail_page::FLAG) {
        lite_mail_page::serve();
    }
    let a: Vec<String> = std::env::args().skip(1).collect();
    let html = std::fs::read(&a[0]).expect("the mail");
    let num = |i: usize, d: f32| a.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    let (w, k) = (num(2, 760.0), num(3, 1.0));
    let mut page = lite_mail_page::Page::new(&String::from_utf8_lossy(&html)).expect("a page");
    let t = std::time::Instant::now();
    page.layout(w, &HashMap::new()).expect("laid out");
    let mut have = HashMap::new();
    if let Some(dir) = a.get(4) {
        for url in page.pictures() {
            let name = url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("");
            let Ok(img) = image::open(std::path::Path::new(dir).join(name)) else { continue };
            let img = img.to_rgba8();
            let (iw, ih) = img.dimensions();
            let mut data = img.into_raw();
            for p in data.chunks_exact_mut(4) {
                for i in 0..3 {
                    p[i] = (p[i] as u16 * p[3] as u16 / 255) as u8;
                }
            }
            have.insert(url.clone(), Pixmap::from_vec(data, IntSize::from_wh(iw, ih).unwrap()).unwrap());
        }
    }
    let sizes = have.iter().map(|(u, p)| (u.clone(), (p.width() as f32, p.height() as f32))).collect();
    let h = page.layout(w, &sizes).expect("laid out").clamp(1.0, 6000.0);
    let laid = t.elapsed();
    let mut pm = Pixmap::new((w * k) as u32, (h * k) as u32).unwrap();
    let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, w as u32, h as u32, k);
    cv.fill(Color::WHITE);
    let mut text = Text::new();
    let t = std::time::Instant::now();
    page.paint(&mut cv, &mut text, 0.0, 0.0, &|u| have.get(u));
    println!("{}: {w} x {h}, laid out in {laid:?}, painted in {:?}, {} pictures, {} from the web", a[0], t.elapsed(), have.len(), page.remote);
    pm.save_png(&a[1]).expect("saved");
}
