//! HTML graphics to video with alpha.
//!
//! The renderer is a separate program (`lite-browser --render-graphic`, Qt
//! WebEngine offscreen) so a heavy or hostile page never runs inside the
//! app. For every frame it moves the page's clock to `t` (CSS and Web
//! Animations seeked, `requestAnimationFrame` and `performance.now` virtual,
//! see [`RUNTIME`]), waits for the paint and writes the RGBA pixels to stdout;
//! ffmpeg turns them into an FFV1 file with alpha. The same HTML therefore
//! gives the same frames on every export.

use super::project::{Overlay, Project};
use crate::Result;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Injected first in every graphic: a virtual clock the page can read as
/// `capture.time` (seconds), and seeking for CSS and Web Animations.
pub const RUNTIME: &str = r#"<script>(()=>{
const real=performance.now.bind(performance),raf=requestAnimationFrame.bind(window),d0=Date.now();
let T=0,playing=false,origin=0,base=0;
const now=()=>playing?base+(real()-origin):T*1000;
const seekAnims=t=>{for(const a of document.getAnimations()){try{a.pause();a.currentTime=Math.max(0,t*1000);}catch(e){}}};
window.capture={get time(){return now()/1000},duration:__DUR__,width:__W__,height:__H__,
 seek(t){T=t;playing=false;seekAnims(t);},
 play(t){T=t;base=t*1000;origin=real();playing=true;for(const a of document.getAnimations()){try{a.currentTime=Math.max(0,t*1000);a.play();}catch(e){}}},
 pause(){T=now()/1000;playing=false;seekAnims(T);}};
performance.now=now;Date.now=()=>d0+now();
window.requestAnimationFrame=cb=>raf(()=>cb(now()));
addEventListener('message',e=>{const m=e.data||{};if(m.capture==='seek')capture.seek(+m.t||0);else if(m.capture==='play')capture.play(+m.t||0);else if(m.capture==='pause')capture.pause();});
document.addEventListener('DOMContentLoaded',()=>capture.seek(T));
})();</script>"#;

/// The style every graphic shares: the project's tokens plus a transparent
/// page.
fn style_block(p: &Project) -> String {
    let css = p.style.css.replace("</", "<\\/");
    // The style is custom properties (`--accent: #…;`), but a model may send
    // whole rules (`:root{--accent:…}`): wrapping those in `:root{}` again
    // nests them, the browser drops them and every `var()` without a
    // fallback leaves its element invisible.
    let tokens = if css.contains('{') {
        css
    } else {
        format!(":root{{{css}}}")
    };
    format!(
        "<style>html,body{{background:transparent!important;margin:0;width:100%;height:100%;overflow:hidden}}{tokens}</style>"
    )
}

/// The value of `name="…"` (or `'…'`, or bare) in one tag.
pub fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        let before = lower[..at].chars().next_back();
        if !before.is_some_and(|c| c.is_whitespace()) {
            continue;
        }
        let rest = tag[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let q = rest.chars().next()?;
        if q == '"' || q == '\'' {
            let body = &rest[1..];
            return Some(body[..body.find(q).unwrap_or(body.len())].to_string());
        }
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '>')
            .unwrap_or(rest.len());
        return Some(rest[..end].to_string());
    }
    None
}

/// The overlay as a complete document: runtime, shared style, then the
/// AI's HTML.
pub fn document(p: &Project, o: &Overlay, w: u32, h: u32) -> String {
    let rt = RUNTIME
        .replace("__DUR__", &format!("{:.3}", o.dur))
        .replace("__W__", &w.to_string())
        .replace("__H__", &h.to_string());
    let head = format!("<meta charset=\"utf-8\">{rt}{}", style_block(p));
    // `<script src="lib/three.js">` is put in by the renderer program, which
    // carries the libraries: this document stays small.
    let html = o.html.trim();
    // Put our head first, whatever the document looks like.
    let lower = html.to_ascii_lowercase();
    if let Some(i) = lower.find("<head>") {
        let at = i + "<head>".len();
        format!("{}{}{}", &html[..at], head, &html[at..])
    } else if let Some(i) = lower.find("<html") {
        let at = html[i..].find('>').map(|j| i + j + 1).unwrap_or(i);
        format!("{}<head>{}</head>{}", &html[..at], head, &html[at..])
    } else {
        format!("<!doctype html><html><head>{head}</head><body>{html}</body></html>")
    }
}

/// The program that draws the graphics: lite-browser, the package that links
/// Qt WebEngine, next to this program or on `PATH`.
pub fn renderer() -> Option<Command> {
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::var_os("LITE_CAPTURE_RENDER").map(PathBuf::from).into_iter().chain(exe_dir.into_iter().chain(std::env::split_paths(&path)).map(|d| d.join("lite-browser"))).find(|p| p.is_file())?;
    let mut c = Command::new(found);
    c.arg("--render-graphic");
    Some(c)
}

const NO_RENDERER: &str = "graphics are drawn by the Lite browser (lite-browser), which is not installed";

/// Render `o` to `<work>/<id>.mkv` (FFV1, yuva420p) at its on-canvas size.
/// `progress` hears the share of frames done (0..1) as they arrive and answers
/// whether to go on.
pub fn render_overlay(
    p: &Project,
    o: &Overlay,
    work: &Path,
    progress: &mut dyn FnMut(f32) -> bool,
) -> Result<PathBuf> {
    use std::io::{Read, Write};
    let mut cmd = renderer().ok_or(NO_RENDERER)?;
    let w = (((o.rect.w * p.width as f64).round() as u32).max(16)) & !1;
    let h = (((o.rect.h * p.height as f64).round() as u32).max(16)) & !1;
    let html = work.join(format!("{}.html", o.id));
    std::fs::write(&html, document(p, o, w, h))?;
    let out = work.join(format!("{}.mkv", o.id));
    let fps = p.fps;
    let total = ((o.dur * fps as f64).round() as usize).max(1);
    cmd
        .args(["--html".into(), html.display().to_string()])
        .args([
            "--width".into(),
            w.to_string(),
            "--height".into(),
            h.to_string(),
        ])
        .args([
            "--fps".into(),
            fps.to_string(),
            "--duration".into(),
            format!("{:.3}", o.dur),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut rend = super::spawn_low(&mut cmd)?;
    let mut from = rend.stdout.take().ok_or("no renderer output")?;
    // Drain stderr as it comes: a chatty page must not block the renderer.
    let mut rerr = rend.stderr.take().ok_or("no renderer errors")?;
    let rerr = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = rerr.read_to_end(&mut v);
        v
    });
    let mut cmd = Command::new("ffmpeg");
    cmd
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
        ])
        .args([
            "-s".into(),
            format!("{w}x{h}"),
            "-r".into(),
            fps.to_string(),
        ])
        .args(["-i", "pipe:0", "-c:v", "ffv1", "-pix_fmt", "yuva420p"])
        .arg(&out)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut enc = super::spawn_low(&mut cmd)?;
    let mut to = enc.stdin.take().ok_or("no encoder input")?;
    let frame = w as usize * h as usize * 4;
    let mut buf = vec![0u8; frame];
    let (mut done, mut stopped) = (0usize, false);
    loop {
        match from.read_exact(&mut buf) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(_) => break,
        }
        if to.write_all(&buf).is_err() {
            break;
        }
        done += 1;
        if !progress((done as f32 / total as f32).min(1.0)) {
            stopped = true;
            let _ = rend.kill();
            break;
        }
    }
    // Closed first: a renderer still writing ends instead of waiting.
    drop((from, to));
    let rerr = rerr.join().unwrap_or_default();
    let rst = super::reap(&mut rend)?;
    let enc = super::reap(&mut enc)?;
    if stopped {
        return Err(super::export::CANCELLED.into());
    }
    if !rst.success() {
        return Err(format!(
            "the graphic \"{}\" did not render: {}",
            o.name,
            String::from_utf8_lossy(&rerr).trim()
        )
        .into());
    }
    if !enc.success() {
        return Err(format!("the graphic \"{}\" could not be stored", o.name).into());
    }
    Ok(out)
}

/// One frame of a graphic at `t` as PNG (the agent's self-check with a
/// vision model, and the timeline's thumbnail).
pub fn snapshot(p: &Project, o: &Overlay, t: f64) -> Result<Vec<u8>> {
    let mut cmd = renderer().ok_or(NO_RENDERER)?;
    let w = (((o.rect.w * p.width as f64).round() as u32).max(16)) & !1;
    let h = (((o.rect.h * p.height as f64).round() as u32).max(16)) & !1;
    let dir = super::Work::new("snap")?;
    let html = dir.0.join("g.html");
    std::fs::write(&html, document(p, o, w, h))?;
    let out = cmd
        .args(["--html".into(), html.display().to_string()])
        .args([
            "--width".into(),
            w.to_string(),
            "--height".into(),
            h.to_string(),
        ])
        .args(["--at".into(), format!("{t:.3}"), "--png".into()])
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr)
            .trim()
            .to_string()
            .into());
    }
    Ok(out.stdout)
}

/// Where a graphic's rendered frames are kept: keyed by everything that
/// shapes them (the assembled document, size, rate and length), so the
/// preview and the export share one render and an unchanged graphic never
/// renders twice.
pub fn cache_path(p: &Project, o: &Overlay) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let w = (((o.rect.w * p.width as f64).round() as u32).max(16)) & !1;
    let h = (((o.rect.h * p.height as f64).round() as u32).max(16)) & !1;
    let mut a = std::collections::hash_map::DefaultHasher::new();
    let mut b = std::collections::hash_map::DefaultHasher::new();
    "capture-graphic-1".hash(&mut b);
    for x in [&mut a, &mut b] {
        document(p, o, w, h).hash(x);
        (w, h, p.fps, format!("{:.3}", o.dur)).hash(x);
    }
    super::media::cache_dir()
        .join("graphics")
        .join(format!("{:016x}{:016x}.mkv", a.finish(), b.finish()))
}

/// Render a graphic unless its frames are already in the cache.
pub fn render_cached(p: &Project, o: &Overlay, progress: &mut dyn FnMut(f32) -> bool) -> Result<PathBuf> {
    let out = cache_path(p, o);
    if out.is_file() {
        progress(1.0);
        return Ok(out);
    }
    let work = super::Work::new("g")?;
    let file = render_overlay(p, o, &work.0, progress)?;
    let dir = out.parent().ok_or("no cache dir")?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{}.part", uuid::Uuid::new_v4()));
    std::fs::copy(&file, &tmp)?;
    std::fs::rename(&tmp, &out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_tokens_work_as_properties_or_as_a_rule() {
        let mut p = Project::default();
        p.style.css = "--accent:#2f6bff;".into();
        assert!(style_block(&p).contains(":root{--accent:#2f6bff;}"));
        p.style.css = ":root{--ease-out:cubic-bezier(.16,1,.3,1)}".into();
        let b = style_block(&p);
        assert!(b.contains(":root{--ease-out"));
        assert!(
            !b.contains(":root{:root"),
            "a whole rule is not wrapped again"
        );
    }

    #[test]
    fn runtime_goes_first() {
        let p = Project::default();
        let o = Overlay {
            html: "<html><head><title>x</title></head><body>hi</body></html>".into(),
            ..Overlay::default()
        };
        let d = document(&p, &o, 100, 50);
        let rt = d.find("window.capture").unwrap();
        assert!(rt < d.find("<title>").unwrap());
        let frag = document(
            &p,
            &Overlay {
                html: "<div>x</div>".into(),
                ..Overlay::default()
            },
            10,
            10,
        );
        assert!(frag.starts_with("<!doctype html><html><head><meta charset"));
    }
}
