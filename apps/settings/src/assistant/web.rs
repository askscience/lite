//! Settings › Assistant › Web search, in the session where the assistant can search the
//! web (docs/thread.md): the user's key of Brave Search; without one it is DuckDuckGo.
//! lite-thread owns the key: it tries it and keeps it (`lite-thread brave-key`).

use std::io::Write;
use std::process::{Command, Stdio};

use lite_ui::i18n;

pub const TITLE: &str = "lite.settings.search.title";

/// Whether the session has the thread, whose tool searches the web.
pub fn here() -> bool {
    std::env::var_os("LITE_CHAT_ON").is_some_and(|v| v == "lite-thread")
}

pub fn key() -> String {
    if !here() {
        return String::new();
    }
    std::fs::read_to_string(lite_core::settings::config_dir().join("brave-key")).map(|s| s.trim().to_string()).unwrap_or_default()
}

/// Has the key tried and kept, or forgotten when it is empty; the toast to show. It goes
/// through a pipe: a command line can be read by every program.
pub fn keep(key: &str) -> Option<(String, bool)> {
    let run = || {
        let mut c = Command::new("lite-thread").arg("brave-key").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
        c.stdin.take().map(|mut p| writeln!(p, "{}", key.trim())).transpose()?;
        c.wait()
    };
    match run().map(|s| s.code()) {
        Ok(Some(0)) => None,
        Ok(Some(2)) => Some((i18n::t("lite.music.fail.key").into(), true)),
        Ok(_) => Some((i18n::t("lite.settings.search.away").into(), true)),
        Err(e) => Some((i18n::tf("lite.music.fail.other", &[("reason", &e.to_string())]), true)),
    }
}
