//! `lite-voice`: the voice daemon and its command line.
//!
//! ```text
//! lite-voice listen --once [--source SPEC]   listen once, print the words
//! lite-voice listen --once --name NAME       the same, after "hey NAME"
//! lite-voice transcribe FILE [--stats]       print the words in a sound file
//! lite-voice transcribe FILE --words [--lang LANG]
//!                                            one `["word", start, end]` a line (seconds), heard on this computer
//! lite-voice say TEXT [--out SPEC]           speak TEXT
//! lite-voice tier [--json]                   this machine and the engines it gets
//! lite-voice models                          languages, models, what is downloaded
//! lite-voice download LANG [small|large]     download a model
//! lite-voice remove LANG [small|large]       delete a model
//! lite-voice voices [LANG]                   Piper's voices, how they suit this machine, what is downloaded
//! lite-voice download piper VOICE            download a Piper voice (and its engine the first time)
//! lite-voice remove piper VOICE              delete it
//! lite-voice download whisper MODEL          download Faster Whisper's `tiny` or `small` (and its engine the first time)
//! lite-voice remove whisper MODEL            delete it
//! lite-voice --daemon [REQUEST]              run the daemon (started on demand)
//! lite-voice wake APP NAME                   wait for "hey NAME" and give APP the request; without NAME no longer
//! lite-voice listen APP | speak APP TEXT | stop | preload | unload | reload | quit
//!                                            a request to the daemon (started when needed)
//! ```
//!
//! `SPEC` is lite-audio's source or sink: `auto`, `alsa:hw:0,0`, `pipe`,
//! `file:PATH`, `file-fast:PATH`, `null` (`LITE_AUDIO_IN`, `LITE_AUDIO`).

mod daemon;

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use lite_audio::capture::SourceSpec;
use lite_audio::sink::Spec;
use lite_voice::config::Config;
use lite_voice::engine::Event;
use lite_voice::{lang, models, piper, whisper, Voice};

const USAGE: &str = "usage: lite-voice listen --once [--name NAME] [--source SPEC] | transcribe FILE [--stats | --words [--lang LANG]] | say TEXT [--out SPEC] | tier [--json] | models | download LANG [small|large] | remove LANG [small|large] | voices [LANG] | download piper VOICE | remove piper VOICE | download whisper tiny|small | remove whisper tiny|small | --daemon [REQUEST] | listen APP | speak APP TEXT | stop | preload | unload | reload | state | quit";

/// Requests the daemon understands.
const REQUESTS: [&str; 12] = ["wake", "hear", "listen", "speak", "stop", "preload", "unload", "reload", "state", "ping", "quit", "download"];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(run(&args));
}

fn opt(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1).cloned())
}

fn verbose_events(e: Event) {
    match e {
        Event::State(s) => eprintln!("[{s}]"),
        Event::Download(p) => eprint!("\rdownload {p}%{}", if p == 100 { "\n" } else { "" }),
        Event::Partial(t) => eprintln!("… {t}"),
        Event::Woke => eprintln!("[woke]"),
        Event::Level(_) | Event::Wave(_) => {}
    }
}

/// `transcribe FILE --words`: for lite-capture's captions and text editing.
fn time_words(file: &str, lang: Option<String>) -> i32 {
    use std::io::Write;
    // This computer's own model, whatever dictation is set to.
    let mut cfg = Config { stt: "vosk".into(), ..Config::load() };
    if let Some(l) = lang {
        cfg.language = l;
    }
    let v = Voice::with(cfg, lite_hw::machine().tier);
    let mut out = std::io::stdout().lock();
    let stop = AtomicBool::new(false);
    let r = v.time_words(std::path::Path::new(file), &stop, &verbose_events, &mut |w| {
        // Who reads is gone: nothing more is wanted.
        if writeln!(out, "{}", serde_json::json!(w)).and_then(|_| out.flush()).is_err() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("lite-voice: {e}");
            1
        }
    }
}

fn run(args: &[String]) -> i32 {
    let Some(cmd) = args.first().map(String::as_str) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let stop = AtomicBool::new(false);
    match cmd {
        "--daemon" => daemon::run((args.len() > 1).then(|| args[1..].join(" "))),
        "listen" if args.iter().any(|a| a == "--once") => {
            let src = opt(args, "--source").map(|s| SourceSpec::parse(&s)).unwrap_or_else(SourceSpec::from_env);
            let v = Voice::new();
            let heard = match opt(args, "--name") {
                Some(name) => v.wait_for(&name, &src, &stop, &verbose_events),
                None => v.listen_once(&src, &stop, &verbose_events),
            };
            match heard {
                Ok(Some(t)) => {
                    println!("{t}");
                    0
                }
                Ok(None) => {
                    eprintln!("lite-voice: nothing heard");
                    1
                }
                Err(e) => {
                    eprintln!("lite-voice: {e}");
                    1
                }
            }
        }
        "transcribe" => {
            let Some(file) = args.get(1) else {
                eprintln!("{USAGE}");
                return 2;
            };
            if args.iter().any(|a| a == "--words") {
                return time_words(file, opt(args, "--lang"));
            }
            let v = Voice::new();
            let stats = args.iter().any(|a| a == "--stats");
            // With --stats the model loads first, so loading and decoding are timed apart.
            let t0 = Instant::now();
            if stats {
                let _ = match v.stt_plan().first().copied() {
                    Some(lite_voice::plan::Stt::Vosk(m)) => v.model(&m, true, &stop, &verbose_events).map(|_| ()),
                    Some(lite_voice::plan::Stt::Whisper(m)) => v.whisper_ready(m, &verbose_events),
                    _ => Ok(()),
                };
            }
            let load = t0.elapsed().as_secs_f64();
            let t0 = Instant::now();
            let r = v.transcribe_file(std::path::Path::new(file), &stop, &verbose_events);
            let took = t0.elapsed().as_secs_f64();
            match r {
                Ok(t) => {
                    println!("{t}");
                    if stats {
                        let secs = audio_seconds(file);
                        eprintln!(
                            "engine {} · load {load:.2} s · decode {took:.2} s for {secs:.2} s of audio (RTF {:.3}) · peak RSS {} MB",
                            v.stt_plan().first().map(|s| s.name()).unwrap_or_default(),
                            took / secs.max(0.001),
                            peak_rss_mb()
                        );
                    }
                    0
                }
                Err(e) => {
                    eprintln!("lite-voice: {e}");
                    1
                }
            }
        }
        "say" => {
            let text: Vec<&str> = args[1..].iter().take_while(|a| *a != "--out").map(String::as_str).collect();
            let text = text.join(" ");
            if text.trim().is_empty() {
                eprintln!("{USAGE}");
                return 2;
            }
            let out = opt(args, "--out").map(|s| Spec::parse(&s)).unwrap_or_else(Spec::from_env);
            let v = Voice::new();
            match v.say(&text, &out, &stop, &|_| {}) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("lite-voice: {e}");
                    1
                }
            }
        }
        "tier" => {
            let m = lite_hw::machine();
            let v = Voice::new();
            if args.iter().any(|a| a == "--json") {
                let j = serde_json::json!({
                    "machine": m,
                    "cpu_tier": m.cpu_tier(),
                    "gpu_backend": m.gpu_backend(),
                    "language": v.cfg.language(),
                    "stt": v.stt_plan().iter().map(|s| s.name()).collect::<Vec<_>>(),
                    "tts": v.tts_plan().iter().map(|t| t.name()).collect::<Vec<_>>(),
                    "offline": lite_voice::offline::BUILT,
                });
                println!("{}", serde_json::to_string_pretty(&j).unwrap_or_default());
            } else {
                println!("{}", m.summary());
                println!("language {} · listens with {} · speaks with {}", v.cfg.language(), names(v.stt_plan().iter().map(|s| s.name())), names(v.tts_plan().iter().map(|t| t.name().to_string())));
                if !lite_voice::offline::BUILT {
                    println!("offline engines: not in this build");
                }
            }
            0
        }
        "models" => {
            for l in lang::LANGS.iter() {
                let show = |m: Option<lang::VoskModel>| match m {
                    Some(m) => format!("{} ({} MB{})", m.name, m.size >> 20, if models::installed(&m) { ", downloaded" } else { "" }),
                    None => "-".into(),
                };
                println!("{:3} small {} · large {} · voice {}", l.code, show(l.small), show(l.large), l.espeak);
            }
            for m in &whisper::MODELS {
                println!("whisper {} ({} MB{})", m.id, m.size() >> 20, if whisper::installed(m) { ", downloaded" } else { "" });
            }
            0
        }
        "voices" => {
            let tier = lite_hw::machine().tier;
            let only = args.get(1).and_then(|c| lang::find(c)).map(|l| l.code);
            println!("engine: {}", piper::speaking_helper().map(|p| p.display().to_string()).unwrap_or_else(|| if piper::available() { "downloaded with the first voice".into() } else { "not available on this machine".into() }));
            for v in piper::VOICES.iter().filter(|v| only.is_none_or(|c| c == v.lang)) {
                let suit = match piper::suits(v.quality, tier) {
                    piper::Suit::Good => "",
                    piper::Suit::Slow => " · slow on this machine",
                    piper::Suit::No => " · too heavy for this machine",
                };
                println!("{:3} {} ({} MB, {} Hz{}{})", v.lang, v.key, v.size >> 20, v.rate, if piper::installed(v) { ", downloaded" } else { "" }, suit);
            }
            0
        }
        "download" | "remove" if args.get(1).map(String::as_str) == Some("whisper") => {
            let Some(m) = args.get(2).and_then(|k| whisper::find(k)) else {
                eprintln!("lite-voice: no such model of Faster Whisper (tiny, small)");
                return 1;
            };
            let mut last = u64::MAX;
            let show = |d: u64, t: u64| {
                let p = d * 100 / t.max(1);
                if p != last {
                    last = p;
                    eprint!("\r{} {p}%{}", m.id, if p == 100 { "\n" } else { "" });
                }
            };
            let r = if cmd == "remove" { whisper::remove(m).map_err(|e| e.to_string()) } else { whisper::download(m, &stop, show).map(|p| println!("{}", p.display())) };
            match r {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("lite-voice: {e}");
                    1
                }
            }
        }
        "download" | "remove" if args.get(1).map(String::as_str) == Some("piper") => {
            let Some(v) = args.get(2).and_then(|k| piper::find(k)) else {
                eprintln!("lite-voice: no such Piper voice (lite-voice voices lists them)");
                return 1;
            };
            if cmd == "remove" {
                return match piper::remove(v) {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("lite-voice: {e}");
                        1
                    }
                };
            }
            let mut last = u64::MAX;
            match piper::download(v, &stop, |d, t| {
                let p = d * 100 / t.max(1);
                if p != last {
                    last = p;
                    eprint!("\r{} {p}%", v.key);
                }
            }) {
                Ok(p) => {
                    eprintln!();
                    println!("{}", p.display());
                    0
                }
                Err(e) => {
                    eprintln!("\nlite-voice: {e}");
                    1
                }
            }
        }
        "download" | "remove" if args.len() >= 2 && lang::find(&args[1]).is_some() => {
            let l = lang::find(&args[1]).expect("language");
            let large = args.get(2).map(String::as_str) == Some("large");
            let Some(m) = (if large { l.large } else { l.small }) else {
                eprintln!("lite-voice: no {} model for {}", if large { "large" } else { "small" }, l.code);
                return 1;
            };
            if cmd == "remove" {
                return match models::remove(&m) {
                    Ok(()) => 0,
                    Err(e) => {
                        eprintln!("lite-voice: {e}");
                        1
                    }
                };
            }
            let mut last = u64::MAX;
            let show = |d: u64, t: u64| {
                let p = d * 100 / t.max(1);
                if p != last {
                    last = p;
                    eprint!("\r{} {p}%", m.name);
                }
            };
            match models::download(&m, &stop, show) {
                Ok(p) => {
                    eprintln!();
                    println!("{}", p.display());
                    0
                }
                Err(e) => {
                    eprintln!("\nlite-voice: {e}");
                    1
                }
            }
        }
        c if REQUESTS.contains(&c) => {
            lite_voice::client::send_or_start(&args.join(" "));
            0
        }
        _ => {
            eprintln!("{USAGE}");
            2
        }
    }
}

fn names(it: impl Iterator<Item = String>) -> String {
    let v: Vec<String> = it.collect();
    if v.is_empty() {
        "nothing".into()
    } else {
        v.join(", then ")
    }
}

/// Seconds of sound in a file (decoded once).
fn audio_seconds(file: &str) -> f64 {
    let Ok(mut c) = lite_audio::capture::open(&SourceSpec::File(file.into(), true), 16_000) else { return 0.0 };
    let mut n = 0usize;
    let mut buf = Vec::new();
    while let Ok(k) = c.read(16_000, &mut buf) {
        if k == 0 {
            break;
        }
        n += k;
        buf.clear();
    }
    n as f64 / 16_000.0
}

/// `VmHWM` of this process, in MB.
fn peak_rss_mb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("VmHWM:").and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())))
        .map(|kib| kib / 1024)
        .unwrap_or(0)
}
