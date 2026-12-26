//! Slow work off the window's thread: reading audio files, measuring and
//! exporting mixes, saving patterns with their render. One thread, the least
//! important one: playback and the window go first.

use std::os::fd::{AsFd, BorrowedFd};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

use lite_studio_core::audio::HomeResolver;
use lite_studio_core::engine::{self, Arrangement, TrackConfig};
use lite_studio_core::files::{self, AudioInfo, Entry};
use lite_studio_core::mix::{self, MixOptions, TrackReport};
use lite_studio_core::sound::Format;
use lite_studio_core::store;

pub enum Work {
    Info(String),
    Library,
    /// Loudness of a mix, and the trim its target asks for. The number names
    /// the version of the project it is for.
    Measure(Arc<Arrangement>, u64),
    Export(Arc<Arrangement>, Format),
    ExportPattern(TrackConfig, Format),
    /// Files let go over the window: where a project finds them.
    BringIn(Vec<PathBuf>, f64),
    SavePattern(TrackConfig),
}

/// What the last measure said.
#[derive(Clone, Debug, Default)]
pub struct Measure {
    pub lufs: f64,
    pub peak: f32,
    pub trim_db: f64,
    pub tracks: Vec<(String, f64)>,
}

pub enum Done {
    Info(String, Result<AudioInfo, String>),
    Library(Vec<Entry>),
    Measured(u64, Result<Measure, String>),
    /// Path, and loudness when it is a sound.
    Exported(Result<(String, Option<f64>), String>),
    Brought(Vec<Result<String, String>>, f64),
    PatternSaved(Result<String, String>),
    /// More plug-ins were found.
    Plugins,
}

pub struct Worker {
    tx: Sender<Work>,
    rx: Receiver<Done>,
    wake: std::os::unix::net::UnixStream,
    pub running: usize,
}

impl Worker {
    pub fn new(home: PathBuf) -> Worker {
        let (tx, jobs) = channel::<Work>();
        let (out, rx) = channel();
        let found = out.clone();
        let (near, far) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
        let _ = near.set_nonblocking(true);
        let bell = far.try_clone().expect("a socket");
        let _ = std::thread::Builder::new().name("studio-work".into()).spawn(move || {
            lite_studio_core::rt::give_way(15);
            let mut held: Option<Work> = None;
            while let Some(w) = held.take().or_else(|| jobs.recv().ok()) {
                // Only the newest version of a mix is worth measuring.
                let w = match w {
                    Work::Measure(..) => {
                        let mut last = w;
                        while let Ok(next) = jobs.try_recv() {
                            if matches!(next, Work::Measure(..)) {
                                last = next;
                            } else {
                                held = Some(next);
                                break;
                            }
                        }
                        last
                    }
                    w => w,
                };
                if out.send(run(w, &home)).is_err() {
                    return;
                }
                let _ = std::io::Write::write(&mut &far, &[1]);
            }
        });
        if let (Ok(bell), found) = (bell.try_clone(), found.clone()) {
            lite_studio_core::plug::when_ready(move || {
                let _ = found.send(Done::Plugins);
                let _ = std::io::Write::write(&mut &bell, &[1]);
            });
        }
        // New plug-ins take a while to open: meanwhile the rest goes on.
        let _ = std::thread::Builder::new().name("studio-plugins".into()).spawn(move || {
            lite_studio_core::rt::give_way(15);
            lite_studio_core::plug::find(|| {
                let _ = found.send(Done::Plugins);
                let _ = std::io::Write::write(&mut &bell, &[1]);
            });
        });
        Worker { tx, rx, wake: near, running: 0 }
    }

    pub fn send(&mut self, w: Work) {
        self.running += 1;
        let _ = self.tx.send(w);
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    pub fn done(&mut self) -> Vec<Done> {
        let mut buf = [0u8; 64];
        while matches!(std::io::Read::read(&mut &self.wake, &mut buf), Ok(n) if n > 0) {}
        let v: Vec<Done> = self.rx.try_iter().collect();
        self.running = self.running.saturating_sub(v.iter().filter(|d| !matches!(d, Done::Plugins)).count());
        v
    }
}

fn run(w: Work, home: &std::path::Path) -> Done {
    match w {
        Work::Info(p) => {
            let i = files::audio_info(home, &p, 4000);
            Done::Info(p, i)
        }
        Work::Library => Done::Library(files::library(home)),
        Work::Measure(a, v) => Done::Measured(v, measure(&a, home)),
        Work::Export(a, f) => Done::Exported(files::export_to_home(&a, home, None, None, f).map(exported)),
        Work::ExportPattern(p, Format::Midi) => Done::Exported(files::export_to_home(&engine::pattern_arrangement(&p), home, Some(&p.title), None, Format::Midi).map(exported)),
        Work::ExportPattern(p, f) => Done::Exported(engine::render_planar_track(&p).and_then(|r| files::export_render(&r, home, &p.title, engine::pattern_bits(&p), f)).map(exported)),
        Work::BringIn(v, at) => Done::Brought(v.iter().map(|p| files::bring_in(home, p)).collect(), at),
        Work::SavePattern(p) => Done::PatternSaved((|| {
            let r = engine::render_track(&p)?;
            let db = crate::open_db().ok_or("the database cannot be opened")?;
            let title = if p.title.trim().is_empty() { "Pattern" } else { p.title.trim() };
            store::insert(&db, &store::new_id(), crate::USER, &p, title, r.duration_ms as i64, r.wav).map_err(|e| e.to_string())?;
            Ok(title.to_string())
        })()),
    }
}

fn exported(v: serde_json::Value) -> (String, Option<f64>) {
    (v["path"].as_str().unwrap_or("").to_string(), v["lufs"].as_f64())
}

fn measure(a: &Arrangement, home: &std::path::Path) -> Result<Measure, String> {
    let res = HomeResolver { home: home.to_path_buf() };
    // Every track on its own when the machine has the memory, else the mix.
    let m = mix::render_mix(a, &res, &MixOptions::monitor()).or_else(|_| mix::render_mix(a, &res, &MixOptions::export()))?;
    let rep = lite_studio_core::dsp::loudness::measure(&m.master.channels, m.sample_rate as f64);
    let tracks = mix::track_reports(a, &m).into_iter().filter(|t: &TrackReport| !t.muted && t.lufs > -69.0).map(|t| (t.track_id, t.lufs)).collect();
    Ok(Measure { lufs: rep.integrated_lufs, peak: rep.peak, trim_db: m.trim_db, tracks })
}
