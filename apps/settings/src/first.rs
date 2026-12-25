//! `lite-settings first-ai`: what was chosen in the installer, done at the first sign-in
//! ([`lite_ai::first`]). The session starts it while its file is there; it sets the
//! choices at once, waits for the internet, starts the downloads of Settings and opens the
//! page where they go on. What did not start stays for the next sign-in.

use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use lite_ai::downloads::jobs::{self, Ask};
use lite_ai::first::{self, Assistant, First};
use lite_ai::music::{yue2, Kind};
use lite_ai::ollama::install::{Installer, Phase, Source};
use lite_ai::ollama::{self, Layout};
use lite_ai::qwen_tts;

/// Hosts the downloads come from: one that answers is internet enough.
const HOSTS: [&str; 2] = ["huggingface.co:443", "github.com:443"];
const EVERY: Duration = Duration::from_secs(20);

fn online() -> bool {
    HOSTS.iter().any(|h| h.to_socket_addrs().is_ok_and(|mut a| a.any(|a| TcpStream::connect_timeout(&a, Duration::from_secs(5)).is_ok())))
}

/// What can be set without the internet.
fn settings(f: &First) -> std::io::Result<()> {
    if f.assistant == Assistant::Ollama || f.songs {
        lite_ai::config::update(|c| {
            if f.assistant == Assistant::Ollama {
                c.provider = "ollama".into();
            }
            if f.songs {
                c.music.choose(Kind::Local);
            }
        })?;
    }
    if f.speak {
        let mut c = lite_voice::config::Config::load();
        c.tts = "qwen".into();
        c.save()?;
        lite_voice::client::reload();
    }
    Ok(())
}

fn install_ollama() -> bool {
    let layout = Layout::here();
    if ollama::program(&layout).is_some() {
        return true;
    }
    if ollama::no_download().is_some() {
        return false;
    }
    let work = Installer::default();
    if !work.start(layout, Source::official()) {
        return false;
    }
    while work.job().running() {
        std::thread::sleep(Duration::from_millis(500));
    }
    let job = work.job();
    if job.phase != Phase::Done {
        eprintln!("first-ai: Ollama: {}", job.detail);
    }
    job.phase == Phase::Done
}

pub fn run() -> i32 {
    let Some(mut todo) = first::load() else { return 0 };
    if let Err(e) = settings(&todo) {
        eprintln!("first-ai: {e}");
        return 1;
    }
    while !online() {
        std::thread::sleep(EVERY);
    }
    let done = |todo: &First| {
        if let Err(e) = first::save(todo) {
            eprintln!("first-ai: {e}");
        }
    };
    // The downloads of Settings, in the process that keeps them going without it.
    if todo.listen {
        let lang = lite_voice::lang::interface();
        if let Some(l) = lite_voice::lang::find(&lang) {
            lite_voice::client::download("lite-settings", l.code, if l.small.is_some() { "small" } else { "large" });
        }
        todo.listen = false;
        done(&todo);
    }
    if todo.speak {
        let job = qwen_tts::Ctx::here().job(&qwen_tts::MODELS[0]);
        todo.speak = job.is_some_and(|j| jobs::ask(&Ask::Add(Box::new(j))).is_err());
        done(&todo);
    }
    if todo.songs {
        let job = lite_ai::Config::load().music.current().and_then(|p| yue2::job(p, yue2::LANGUAGE_MODELS[0].0));
        todo.songs = job.is_some_and(|j| jobs::ask(&Ask::Add(Box::new(j))).is_err());
        done(&todo);
    }
    // Then its page: a model for Ollama, the key of a service.
    let page = matches!(todo.assistant, Assistant::Online | Assistant::Ollama | Assistant::Strata);
    let begun = match todo.assistant {
        Assistant::Ollama => install_ollama(),
        // It asks the password for its package, then goes on without Settings.
        Assistant::Strata => jobs::ask(&Ask::Add(Box::new(lite_ai::strata_install::job()))).is_ok(),
        _ => true,
    };
    if begun {
        todo.assistant = Assistant::Later;
        done(&todo);
    }
    if page {
        if let Ok(me) = std::env::current_exe() {
            let _ = std::process::Command::new(me).arg("assistant").spawn();
        }
    }
    0
}
