//! Adding and managing CUPS queues with CUPS' own tools (`lpadmin`,
//! `cupsenable`, `cupsdisable`, `cupsaccept`).
//!
//! These tools need the
//! `lpadmin` group (the usual CUPS policy). Lite adds its own printers without
//! CUPS ([`crate::printers`]); this is for the queues CUPS already has.

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::discover::UriParts;

const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminError {
    /// The server's account is not in the `lpadmin` group (yet).
    NotAllowed,
    /// The printer did not answer while being added.
    Unreachable,
    Invalid(String),
    Failed(String),
}

impl AdminError {
    pub fn message(&self) -> String {
        match self {
            AdminError::NotAllowed => "Managing printers needs the printer administrators group (lpadmin). If you were just added to it, sign out and back in.".into(),
            AdminError::Unreachable => "The printer did not answer. Check that it is on and on this network.".into(),
            AdminError::Invalid(m) | AdminError::Failed(m) => m.clone(),
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            AdminError::NotAllowed => "not_allowed",
            AdminError::Unreachable => "unreachable",
            AdminError::Invalid(_) => "invalid",
            AdminError::Failed(_) => "failed",
        }
    }
}

/// A tool from `/usr/sbin` (not on a user's `PATH`), else by name.
fn tool(name: &str) -> String {
    let path = format!("/usr/sbin/{name}");
    if std::path::Path::new(&path).exists() { path } else { name.to_string() }
}

fn run(program: &str, args: &[&str], timeout: Duration) -> Result<(), AdminError> {
    let failed = |e: std::io::Error| AdminError::Failed(format!("cannot run {program}: {e}"));
    let mut child = Command::new(tool(program)).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(failed)?;
    let end = Instant::now() + timeout;
    let status = loop {
        match child.try_wait().map_err(failed)? {
            Some(s) => break s,
            None if Instant::now() >= end => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(AdminError::Unreachable);
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    if status.success() {
        return Ok(());
    }
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = std::io::Read::read_to_string(&mut e, &mut err);
    }
    Err(classify(err.trim()))
}

/// What a failed tool's message means.
pub fn classify(stderr: &str) -> AdminError {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("forbidden") || lower.contains("not authorized") || lower.contains("unauthorized") || lower.contains("permission denied") {
        AdminError::NotAllowed
    } else if lower.contains("unable to connect") || lower.contains("unable to get printer attributes") || lower.contains("timed out") || lower.contains("no route") {
        AdminError::Unreachable
    } else if lower.contains("not found") || lower.contains("does not exist") {
        AdminError::Invalid("no such printer".into())
    } else {
        AdminError::Failed(if stderr.is_empty() { "the print system refused the change".into() } else { stderr.to_string() })
    }
}

/// A CUPS queue name made from what people call the printer: letters,
/// digits, `_` and `-`, at most 60, not one of `taken` (a `_2`... is added).
pub fn queue_name(label: &str, taken: &[String]) -> String {
    let mut base: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    while base.contains("__") {
        base = base.replace("__", "_");
    }
    let mut base = base.trim_matches('_').chars().take(60).collect::<String>();
    if base.is_empty() {
        base = "Printer".into();
    }
    let free = |n: &str| !taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    if free(&base) {
        return base;
    }
    (2..1000).map(|i| format!("{base}_{i}")).find(|n| free(n)).unwrap_or(base)
}

/// Text for `-D`/`-L`: one line, printable, at most 127 characters.
pub fn clean_text(s: &str) -> Result<String, AdminError> {
    let s = s.trim();
    if s.chars().any(char::is_control) {
        return Err(AdminError::Invalid("names cannot contain line breaks".into()));
    }
    Ok(s.chars().take(127).collect())
}

/// A printer address CUPS can add driverless: `ipp://` or `ipps://`.
pub fn check_uri(uri: &str) -> Result<(), AdminError> {
    let uri = uri.trim();
    if uri.len() > 1024 || uri.chars().any(|c| c.is_whitespace() || c.is_control()) || !(uri.starts_with("ipp://") || uri.starts_with("ipps://")) || UriParts::parse(uri).is_none() {
        return Err(AdminError::Invalid("not a printer address (ipp://…)".into()));
    }
    Ok(())
}

fn check_queue(name: &str) -> Result<(), AdminError> {
    if shiny_print::valid_printer_name(name) { Ok(()) } else { Err(AdminError::Invalid("no such printer".into())) }
}

pub fn remove(queue: &str) -> Result<(), AdminError> {
    check_queue(queue)?;
    run("lpadmin", &["-x", queue], TIMEOUT)
}

pub fn make_default(queue: &str) -> Result<(), AdminError> {
    check_queue(queue)?;
    run("lpadmin", &["-d", queue], TIMEOUT)
}

pub fn pause(queue: &str) -> Result<(), AdminError> {
    check_queue(queue)?;
    run("cupsdisable", &[queue], TIMEOUT)
}

pub fn resume(queue: &str) -> Result<(), AdminError> {
    check_queue(queue)?;
    run("cupsenable", &[queue], TIMEOUT)?;
    run("cupsaccept", &[queue], TIMEOUT)
}

/// Rename (the shown name) and move (the location) a queue.
pub fn details(queue: &str, info: &str, location: &str) -> Result<(), AdminError> {
    check_queue(queue)?;
    let info = clean_text(info)?;
    let location = clean_text(location)?;
    if info.is_empty() {
        return Err(AdminError::Invalid("a printer needs a name".into()));
    }
    run("lpadmin", &["-p", queue, "-D", &info, "-L", &location], TIMEOUT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_names_are_safe_and_free() {
        assert_eq!(queue_name("HP OfficeJet 8010 [A1B2]", &[]), "HP_OfficeJet_8010_A1B2");
        assert_eq!(queue_name("Office", &["office".into()]), "Office_2");
        assert_eq!(queue_name("Ünïcode / #", &[]), "n_code");
        assert_eq!(queue_name("///", &[]), "Printer");
    }

    #[test]
    fn errors_are_told_apart() {
        assert_eq!(classify("lpadmin: Forbidden"), AdminError::NotAllowed);
        assert_eq!(classify("lpadmin: Unable to connect to \"x\": timed out"), AdminError::Unreachable);
        assert!(matches!(classify("lpadmin: something odd"), AdminError::Failed(_)));
    }

    #[test]
    fn only_ipp_addresses_are_added() {
        assert!(check_uri("ipp://office.local/ipp/print").is_ok());
        assert!(check_uri("ipps://office.local:443/ipp/print").is_ok());
        assert!(check_uri("file:///etc/passwd").is_err());
        assert!(check_uri("ipp://a b/").is_err());
        assert!(clean_text("two\nlines").is_err());
    }
}
