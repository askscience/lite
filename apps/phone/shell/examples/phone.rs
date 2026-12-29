//! An app on a phone that is not there: `phone W H SCALE PROGRAM [ARGS]`, with what the
//! person does on standard input, a line each:
//!
//! ```text
//! tap X Y | drag X Y X2 Y2 MS | text WORDS | key CODE | back | clip | size W H
//! wait MS | shot FILE | cost NAME | bus APP MESSAGE | hold X Y X2 Y2 (held, then moved)
//! ```
//!
//! `shot` writes the screen as a PNG. `cost` prints what was shown since the last one:
//! pictures, the longest wait between two and the pixels. News goes to standard output.

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lite_phone_shell::{Do, News, Screen, Shell};

#[derive(Default)]
struct Glass {
    px: Vec<u8>,
    w: u32,
    h: u32,
    times: Vec<Instant>,
    area: u64,
}

struct Pane(Arc<Mutex<Glass>>);
impl Screen for Pane {
    fn show(&mut self, px: &[u8], stride: usize, w: u32, h: u32, (x, y, pw, ph): (u32, u32, u32, u32)) -> bool {
        let mut g = self.0.lock().unwrap();
        if (g.w, g.h) != (w, h) {
            (g.w, g.h, g.px) = (w, h, vec![0; w as usize * h as usize * 4]);
        }
        // Only the part that is said to be new: a wrong one shows in the pictures.
        for r in y as usize..(y + ph) as usize {
            let (a, n) = (r * stride + x as usize * 4, pw as usize * 4);
            let b = r * w as usize * 4 + x as usize * 4;
            g.px[b..b + n].copy_from_slice(&px[a..a + n]);
        }
        g.times.push(Instant::now());
        g.area += pw as u64 * ph as u64;
        true
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let n = |i: usize| a[i].parse::<f32>().expect("a number");
    let files = PathBuf::from(std::env::var_os("PHONE_FILES").expect("PHONE_FILES: a folder"));
    let assets = PathBuf::from(std::env::var_os("PHONE_ASSETS").expect("PHONE_ASSETS: icons/ and fonts/"));
    for d in ["home", "run/lite"] {
        std::fs::create_dir_all(files.join(d)).unwrap();
    }
    let glass = Arc::new(Mutex::new(Glass::default()));
    let start = Instant::now();
    let (tell, told) = std::sync::mpsc::channel();
    let shell = Shell::open(files.join("run/window"), Box::new(Pane(glass.clone())), Box::new(move |n| {
        println!("{:5} ms {n:?}", start.elapsed().as_millis());
        let _ = tell.send(n);
    })).unwrap();
    shell.tell(Do::Size { w: n(0) as u32, h: n(1) as u32, scale: n(2), hz: 60.0 });
    let mut app = std::process::Command::new(&a[3]).args(&a[4..]).envs(shell.env(&files, &assets)).spawn().unwrap();
    while told.recv_timeout(Duration::from_secs(20)).expect("a picture") != News::Shown {}
    let wait = |ms: f32| std::thread::sleep(Duration::from_secs_f32(ms / 1000.0));
    for l in std::io::stdin().lock().lines().map_while(Result::ok) {
        let (what, rest) = l.split_once(' ').unwrap_or((&l, ""));
        let v: Vec<f32> = rest.split(' ').filter_map(|x| x.parse().ok()).collect();
        match what {
            "tap" => {
                shell.tell(Do::Down { id: 0, x: v[0], y: v[1] });
                wait(50.0);
                shell.tell(Do::Up { id: 0 });
            }
            "bus" => {
                let (app, m) = rest.split_once(' ').unwrap_or((rest, ""));
                let to = files.join(format!("run/lite/{app}.sock"));
                std::os::unix::net::UnixDatagram::unbound().and_then(|s| s.send_to(m.as_bytes(), to)).unwrap();
            }
            "hold" => {
                shell.tell(Do::Down { id: 0, x: v[0], y: v[1] });
                wait(400.0);
                for i in 1..=30 {
                    let k = i as f32 / 30.0;
                    shell.tell(Do::Move { id: 0, x: v[0] + (v[2] - v[0]) * k, y: v[1] + (v[3] - v[1]) * k });
                    wait(16.0);
                }
            }
            "up" => shell.tell(Do::Up { id: 0 }),
            "drag" => {
                shell.tell(Do::Down { id: 0, x: v[0], y: v[1] });
                let steps = (v[4] / 8.0).max(1.0);
                for i in 1..=steps as u32 {
                    wait(8.0);
                    let k = i as f32 / steps;
                    shell.tell(Do::Move { id: 0, x: v[0] + (v[2] - v[0]) * k, y: v[1] + (v[3] - v[1]) * k });
                }
                shell.tell(Do::Up { id: 0 });
            }
            "text" => shell.tell(Do::Text(rest.replace("\\n", "\n"))),
            "key" => shell.tell(Do::Key { code: v[0] as u32, ctrl: false, shift: false }),
            "ctrl" => shell.tell(Do::Key { code: v[0] as u32, ctrl: true, shift: false }),
            "back" => shell.tell(Do::Back),
            "close" => shell.tell(Do::Close),
            "clip" => shell.tell(Do::Clip(true)),
            "paste" => shell.tell(Do::Paste(rest.into())),
            "size" => shell.tell(Do::Size { w: v[0] as u32, h: v[1] as u32, scale: n(2), hz: 60.0 }),
            "wait" => wait(v[0]),
            "shot" => {
                let g = glass.lock().unwrap();
                let p = lite_ui::tiny_skia::PixmapRef::from_bytes(&g.px, g.w, g.h).expect("a picture");
                p.to_owned().save_png(rest).unwrap();
            }
            "cost" => {
                let mut g = glass.lock().unwrap();
                let t = std::mem::take(&mut g.times);
                let mut gaps: Vec<f32> = t.windows(2).map(|w| (w[1] - w[0]).as_secs_f32() * 1e3).collect();
                gaps.sort_by(f32::total_cmp);
                let at = |q: f32| gaps.get(((gaps.len() as f32 - 1.0) * q) as usize).copied().unwrap_or(0.0);
                println!("{rest}: {} pictures, {:.1} ms apart (half), {:.1} (95%), {:.1} at most, {} Mpx", t.len(), at(0.5), at(0.95), at(1.0), g.area / 1_000_000);
                g.area = 0;
            }
            "" => {}
            _ => eprintln!("what is {what}?"),
        }
        std::io::stdout().flush().unwrap();
    }
    let _ = app.kill();
    let _ = app.wait();
}
