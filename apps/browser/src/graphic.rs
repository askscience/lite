//! `lite-browser --render-graphic`: one HTML graphic of a Capture project
//! (LiteAura's crates/capture-render), for lite-capture.
//!
//! ```text
//! lite-browser --render-graphic --html g.html --width 960 --height 216 --fps 30 --duration 4
//!     width x height x 4 RGBA bytes per frame on stdout (straight alpha)
//! lite-browser --render-graphic --html g.html --width 960 --height 216 --at 1.5 --png
//!     one PNG on stdout
//! ```
//!
//! The page runs offscreen in a process of its own with no network (only
//! `data:`, `blob:` and `about:` load), a throw-away profile and a virtual
//! clock: before each frame it is told `capture.seek(t)` (put in the page by
//! lite-capture), so the same HTML renders to the same frames every time. It
//! lives here because this is the one package that links Qt WebEngine.

use std::ffi::CString;

pub const FLAG: &str = "--render-graphic";

const USAGE: &str = "usage: lite-browser --render-graphic --html FILE --width W --height H [--fps F --duration S | --at T --png]";

/// Libraries a graphic can ask for by name: the tag is replaced by the code,
/// because graphics render with no network.
const THREE_JS: &str = include_str!("../vendor/three.min.js");

#[derive(Debug, PartialEq)]
struct Args {
    html: String,
    width: i32,
    height: i32,
    fps: i32,
    duration: f64,
    at: f64,
    png: bool,
}

fn parse(args: impl Iterator<Item = String>) -> Option<Args> {
    let mut a = Args { html: String::new(), width: 640, height: 360, fps: 30, duration: 4.0, at: -1.0, png: false };
    let mut args = args;
    while let Some(name) = args.next() {
        if name == "--png" {
            a.png = true;
            continue;
        }
        let v = args.next()?;
        match name.as_str() {
            "--html" => a.html = v,
            "--width" => a.width = v.parse().ok()?,
            "--height" => a.height = v.parse().ok()?,
            "--fps" => a.fps = v.parse().ok()?,
            "--duration" => a.duration = v.parse().ok()?,
            "--at" => a.at = v.parse().ok()?,
            _ => return None,
        }
    }
    let numbers = a.duration.is_finite() && a.at.is_finite();
    (numbers && !a.html.is_empty()).then(|| Args { width: a.width.clamp(16, 3840), height: a.height.clamp(16, 3840), fps: a.fps.clamp(1, 60), duration: a.duration.clamp(0.04, 3600.0), ..a })
}

/// The program's whole run; its exit code.
pub fn run() -> i32 {
    let Some(a) = parse(std::env::args().skip(2)) else {
        eprintln!("{USAGE}");
        return 2;
    };
    let page = match std::fs::read(&a.html) {
        Ok(b) => inline_libraries(&String::from_utf8_lossy(&b).replace('\0', "")),
        Err(e) => {
            eprintln!("{}: {e}", a.html);
            return 2;
        }
    };
    let page = CString::new(page).unwrap_or_default();
    // SAFETY: the page outlives the call, which only reads it.
    unsafe { crate::ffi::lbh_graphic(page.as_ptr(), a.width, a.height, a.fps, a.duration, a.at, a.png as i32) }
}

fn library(src: &str) -> Option<&'static str> {
    let s = src.trim().trim_start_matches("./").to_ascii_lowercase();
    matches!(s.as_str(), "lib/three.js" | "lib/three.min.js" | "three.js" | "three.min.js" | "lib:three").then_some(THREE_JS)
}

/// The value of `src` in a `<script …>` tag.
fn src(tag: &str) -> Option<&str> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.match_indices("src").find(|(i, _)| lower[..*i].ends_with(char::is_whitespace))?.0;
    let rest = tag[at + 3..].trim_start().strip_prefix('=')?.trim_start();
    match rest.chars().next()? {
        q @ ('"' | '\'') => rest[1..].split(q).next(),
        _ => rest.split(|c: char| c.is_whitespace() || c == '>').next(),
    }
}

/// Puts the library in place of each `<script src="lib/…"></script>`.
fn inline_libraries(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut from = 0;
    while let Some(start) = lower[from..].find("<script").map(|i| from + i) {
        let Some(gt) = lower[start..].find('>').map(|i| start + i) else { break };
        let Some(close) = lower[gt..].find("</script>").map(|i| gt + i) else { break };
        let end = close + "</script>".len();
        match src(&html[start..=gt]).and_then(library) {
            Some(code) if html[gt + 1..close].trim().is_empty() => {
                out.push_str(&html[from..start]);
                out.push_str("<script>");
                out.push_str(&code.replace("</script", "<\\/script"));
                out.push_str("</script>");
            }
            _ => out.push_str(&html[from..end]),
        }
        from = end;
    }
    out.push_str(&html[from..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libraries_are_put_in_by_name() {
        let html = r#"<head><script src="lib/three.js"></script><script src='x.js'></script><script>let a=1</script></head>"#;
        let out = inline_libraries(html);
        assert!(out.contains("THREE"), "three.js is in the page");
        assert!(!out.contains(r#"src="lib/three.js""#));
        assert!(out.contains("<script src='x.js'></script>"), "other scripts are left alone");
        assert!(out.contains("<script>let a=1</script>"));
        assert_eq!(inline_libraries("<p>no scripts</p>"), "<p>no scripts</p>");
    }

    #[test]
    fn arguments_are_read_and_kept_in_range() {
        let args = |s: &str| parse(s.split_whitespace().map(String::from));
        let a = args("--html g.html --width 99999 --height 216 --at 1.5 --png").unwrap();
        assert_eq!((a.width, a.height, a.at, a.png), (3840, 216, 1.5, true));
        assert!(args("--html g.html --duration 2 --fps 24").is_some_and(|a| a.at < 0.0 && a.fps == 24));
        for wrong in ["", "--width 3", "--html g.html --fps", "--html g.html --at NaN", "--html g.html --other 1"] {
            assert!(args(wrong).is_none(), "{wrong}");
        }
    }
}
