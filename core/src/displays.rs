//! The screens: what each can do, how it is set, and the settings kept for it.
//!
//! [`Screen`] is what sway says of a connected screen, on or off. A change is a list
//! of [`Setting`]s, one per screen, applied at once with [`apply`] and kept with
//! [`save`] in `~/.config/lite/displays.conf`. That file is plain sway
//! configuration, one `output` line per screen, and the session's sway config
//! includes it, so the settings are there from the first frame of the next login and
//! when a screen is plugged in again. Lines of screens that are not connected are
//! kept.
//!
//! A screen is named by its make, model and serial, so that it keeps its settings on
//! another connector; by the connector when it says none of them or when two equal
//! screens are connected.
//!
//! [`reconcile`] is for the moments when nobody is in front of Settings: a login, a
//! screen plugged in or out. It never leaves the user without a screen.

use std::path::PathBuf;

use serde_json::Value;

use crate::sway;

/// A mode of a screen: size in device pixels and rate in mHz (as sway counts it).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Mode {
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
}

impl Mode {
    /// As sway's `output ... mode` takes it.
    fn command(&self) -> String {
        if self.refresh == 0 {
            return format!("{}x{}", self.width, self.height);
        }
        format!("{}x{}@{}.{:03}Hz", self.width, self.height, self.refresh / 1000, self.refresh % 1000)
    }
}

/// A connected screen.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    /// The connector (`eDP-1`, `HDMI-A-1`).
    pub name: String,
    pub make: String,
    pub model: String,
    pub serial: String,
    pub on: bool,
    /// The mode in use (`None` when off, or none known).
    pub mode: Option<Mode>,
    /// What it offers, the largest and fastest first, each once.
    pub modes: Vec<Mode>,
    pub scale: f32,
    /// Turned by 90 or 270 degrees: its width on the desk is the mode's height.
    pub turned: bool,
    /// Its place among the screens and its size there, in logical pixels.
    pub rect: (i32, i32, i32, i32),
    pub focused: bool,
}

/// What a screen is set to.
#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    /// The name sway knows it by: [`identity`].
    pub id: String,
    pub on: bool,
    pub scale: f32,
    pub mode: Option<Mode>,
    /// Its place among the screens; `None` with a single one.
    pub at: Option<(i32, i32)>,
}

/// The smallest room, in logical pixels, a scale may leave: below it panels and
/// windows no longer fit.
const LEAST: (f32, f32) = (800.0, 450.0);

/// The scales offered, those of the usual panels.
const SCALES: [f32; 10] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0, 3.5, 4.0];

impl Screen {
    /// The name to show: make and model, else the connector.
    pub fn title(&self) -> String {
        let t = [&self.make, &self.model].into_iter().filter(|s| known(s)).cloned().collect::<Vec<_>>().join(" ");
        if t.is_empty() {
            self.name.clone()
        } else {
            t
        }
    }

    /// The size on the desk of `mode` at `scale`, in logical pixels.
    pub fn room(&self, mode: Mode, scale: f32) -> (i32, i32) {
        let (w, h) = if self.turned { (mode.height, mode.width) } else { (mode.width, mode.height) };
        ((w as f32 / scale) as i32, (h as f32 / scale) as i32)
    }

    /// The scales that leave enough room in `mode`, and always the one in use.
    pub fn scales(&self, mode: Mode) -> Vec<f32> {
        let mut v: Vec<f32> = SCALES
            .into_iter()
            .filter(|&s| {
                let (w, h) = self.room(mode, s);
                s == 1.0 || (w.max(h) as f32 >= LEAST.0 && w.min(h) as f32 >= LEAST.1)
            })
            .collect();
        if !v.iter().any(|s| (s - self.scale).abs() < 0.01) {
            v.push(self.scale);
            v.sort_by(f32::total_cmp);
        }
        v
    }

    /// The resolutions it offers, the largest first.
    pub fn sizes(&self) -> Vec<(u32, u32)> {
        let mut v: Vec<(u32, u32)> = Vec::new();
        for m in &self.modes {
            if !v.contains(&(m.width, m.height)) {
                v.push((m.width, m.height));
            }
        }
        v
    }

    /// The rates of a resolution, the fastest first.
    pub fn rates(&self, size: (u32, u32)) -> Vec<Mode> {
        self.modes.iter().filter(|m| (m.width, m.height) == size).copied().collect()
    }

    /// The mode of `size` whose rate is nearest to the one in use.
    pub fn mode_of(&self, size: (u32, u32)) -> Option<Mode> {
        let hz = self.mode.map_or(60_000, |m| m.refresh);
        self.rates(size).into_iter().min_by_key(|m| m.refresh.abs_diff(hz))
    }

    /// Its settings as they are now, for [`apply`]; `several` when it has neighbours.
    pub fn setting(&self, all: &[Screen]) -> Setting {
        let several = all.iter().filter(|s| s.on).count() > 1;
        Setting {
            id: identity(self, all),
            on: self.on,
            scale: self.scale,
            mode: self.mode,
            at: (several && self.on).then_some((self.rect.0, self.rect.1)),
        }
    }
}

/// Whether sway gave a real value for a make, model or serial.
fn known(s: &str) -> bool {
    !s.is_empty() && s != "Unknown" && s != "(null)"
}

/// The name of a screen in sway's configuration: `make model serial` as sway writes
/// it (a missing one is `Unknown`), or its connector.
pub fn identity(s: &Screen, all: &[Screen]) -> String {
    let full = |s: &Screen| {
        let part = |v: &str| if v.is_empty() { "Unknown".to_string() } else { v.to_string() };
        format!("{} {} {}", part(&s.make), part(&s.model), part(&s.serial))
    };
    let id = full(s);
    let twin = all.iter().any(|o| o.name != s.name && full(o) == id);
    let odd = id.chars().any(|c| matches!(c, '"' | '\\' | '$' | '`') || c.is_control());
    if twin || odd || !(known(&s.make) || known(&s.model)) {
        s.name.clone()
    } else {
        id
    }
}

/// The connected screens in a `get_outputs` reply. Left out: those without a mode
/// that are only a second graphics card's idea of the same panel
/// (`Ipc::disable_phantom_outputs`), and headsets.
pub fn parse(body: &[u8]) -> Vec<Screen> {
    let Ok(Value::Array(list)) = serde_json::from_slice::<Value>(body) else { return Vec::new() };
    let mut out: Vec<Screen> = list.iter().filter_map(screen).collect();
    // From left to right as they stand, those that are off last.
    out.sort_by(|a, b| (!a.on, a.rect.0, a.rect.1, &a.name).cmp(&(!b.on, b.rect.0, b.rect.1, &b.name)));
    out
}

fn mode_of(v: &Value) -> Option<Mode> {
    let n = |k: &str| v[k].as_u64().unwrap_or(0) as u32;
    let m = Mode { width: n("width"), height: n("height"), refresh: n("refresh") };
    (m.width > 0 && m.height > 0).then_some(m)
}

fn screen(o: &Value) -> Option<Screen> {
    let s = |k: &str| o[k].as_str().unwrap_or("").trim().to_string();
    let name = s("name");
    if name.is_empty() || o["non_desktop"].as_bool() == Some(true) {
        return None;
    }
    let on = o["active"].as_bool() == Some(true);
    let mode = on.then(|| mode_of(&o["current_mode"])).flatten();
    let mut modes: Vec<Mode> = o["modes"].as_array().into_iter().flatten().filter_map(mode_of).collect();
    modes.sort_by_key(|m| std::cmp::Reverse((m.width as u64 * m.height as u64, m.width, m.refresh)));
    modes.dedup();
    // A window of another session (nested, headless) has no list of modes.
    let virtual_one = ["HEADLESS-", "WL-", "X11-"].iter().any(|p| name.starts_with(p));
    if (on && mode.is_none()) || (!on && modes.is_empty() && !virtual_one) {
        return None;
    }
    let r = |k: &str| o["rect"][k].as_i64().unwrap_or(0) as i32;
    let scale = o["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0) as f32;
    Some(Screen {
        name,
        make: s("make"),
        model: s("model"),
        serial: s("serial"),
        on,
        mode,
        modes,
        scale,
        turned: matches!(o["transform"].as_str(), Some(t) if t.contains("90") || t.contains("270")),
        rect: (r("x"), r("y"), r("width"), r("height")),
        focused: o["focused"].as_bool() == Some(true),
    })
}

/// The connected screens now.
pub fn screens_now() -> Vec<Screen> {
    sway::outputs_raw().map(|b| parse(&b)).unwrap_or_default()
}

impl Setting {
    /// The sway command (and the configuration line) that sets it.
    pub fn command(&self) -> String {
        let mut c = format!("output \"{}\"", self.id);
        if !self.on {
            c.push_str(" disable");
            return c;
        }
        c.push_str(" enable");
        if let Some(m) = self.mode {
            c.push_str(&format!(" mode {}", m.command()));
        }
        c.push_str(&format!(" scale {}", trim(self.scale)));
        if let Some((x, y)) = self.at {
            c.push_str(&format!(" position {x} {y}"));
        }
        c
    }

    /// Reads a line written by [`Setting::command`].
    fn parse(line: &str) -> Option<Setting> {
        let rest = line.trim().strip_prefix("output \"")?;
        let (id, rest) = rest.split_once('"')?;
        let mut s = Setting { id: id.to_string(), on: true, scale: 1.0, mode: None, at: None };
        let mut w = rest.split_whitespace();
        while let Some(k) = w.next() {
            match k {
                "disable" => s.on = false,
                "enable" => s.on = true,
                "scale" => s.scale = w.next()?.parse().ok().filter(|v: &f32| *v > 0.0)?,
                "position" => s.at = Some((w.next()?.parse().ok()?, w.next()?.parse().ok()?)),
                "mode" => {
                    let (size, hz) = w.next().map(|m| m.split_once('@').unwrap_or((m, "")))?;
                    let (a, b) = size.split_once('x')?;
                    let hz: f64 = hz.trim_end_matches("Hz").parse().unwrap_or(0.0);
                    s.mode = Some(Mode { width: a.parse().ok()?, height: b.parse().ok()?, refresh: (hz * 1000.0).round() as u32 });
                }
                _ => return None,
            }
        }
        Some(s)
    }

    /// Whether `now`, the same screen as it is, already has these settings.
    fn holds(&self, now: &Setting) -> bool {
        self.on == now.on
            && (!self.on
                || ((self.scale - now.scale).abs() < 0.01
                    && (self.mode.is_none() || now.mode.is_none() || self.mode == now.mode)
                    && (self.at.is_none() || now.at.is_none() || self.at == now.at)))
    }
}

/// A scale without needless digits.
fn trim(v: f32) -> String {
    let s = format!("{:.4}", v);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Sets the screens at once, those to turn on first, so that one is always lit.
pub fn apply(list: &[Setting]) -> bool {
    // Never the last one off.
    if !list.iter().any(|s| s.on) {
        return false;
    }
    let mut cmds: Vec<&Setting> = list.iter().collect();
    cmds.sort_by_key(|s| !s.on);
    let all = cmds.iter().map(|s| s.command()).collect::<Vec<_>>().join("; ");
    sway::run_checked(&all)
}

// ---------- the file ----------

const HEAD: &str = "# The screens, as set in Settings > Display (lite_core::displays).\n\
                    # sway includes this file; Settings writes it again at each change.\n";

/// `~/.config/lite/displays.conf`.
pub fn path() -> PathBuf {
    crate::settings::config_dir().join("displays.conf")
}

fn read(text: &str) -> Vec<Setting> {
    text.lines().filter(|l| !l.trim_start().starts_with('#')).filter_map(Setting::parse).collect()
}

/// The saved settings, also of screens that are not connected.
pub fn load() -> Vec<Setting> {
    std::fs::read_to_string(path()).map(|t| read(&t)).unwrap_or_default()
}

/// `list` over what was saved: the other screens keep their lines.
fn merged(mut saved: Vec<Setting>, list: &[Setting]) -> Vec<Setting> {
    for s in list {
        match saved.iter_mut().find(|o| o.id == s.id) {
            Some(o) => {
                // Alone or off, a screen keeps the place it had among the others.
                let (at, mode, scale) = (s.at.or(o.at), s.mode.or(o.mode), if s.on { s.scale } else { o.scale });
                *o = Setting { at, mode, scale, ..s.clone() };
            }
            None => saved.push(s.clone()),
        }
    }
    saved
}

/// Keeps `list` for the next logins.
pub fn save(list: &[Setting]) -> std::io::Result<()> {
    let mut text = String::from(HEAD);
    for s in merged(load(), list) {
        text.push_str(&s.command());
        text.push('\n');
    }
    crate::paths::write_atomic(&path(), text.as_bytes())
}

// ---------- nobody in front of Settings ----------

/// What to change so that the connected screens follow `saved`, and that at least
/// one is on: a laptop whose own panel was turned off for a monitor gets it back when
/// the monitor is not there.
fn wanted(screens: &[Screen], saved: &[Setting]) -> Vec<Setting> {
    let mut list: Vec<(Setting, bool)> = screens
        .iter()
        .map(|s| {
            let now = s.setting(screens);
            match saved.iter().find(|o| o.id == now.id || o.id == s.name) {
                Some(o) => {
                    let set = Setting { id: now.id.clone(), ..o.clone() };
                    let same = set.holds(&now);
                    (set, !same)
                }
                None => (now, false),
            }
        })
        .collect();
    if !list.iter().any(|(s, _)| s.on) {
        for (i, (s, change)) in list.iter_mut().enumerate() {
            s.on = true;
            *change = !screens[i].on;
        }
    }
    list.into_iter().filter(|(_, change)| *change).map(|(s, _)| s).collect()
}

/// Brings the screens to their saved settings (see the module); returns what it
/// changed. Costs one question to sway when all is as saved.
pub fn reconcile() -> Vec<Setting> {
    let screens = screens_now();
    let change = wanted(&screens, &load());
    if !change.is_empty() {
        let mut cmds: Vec<&Setting> = change.iter().collect();
        cmds.sort_by_key(|s| !s.on);
        sway::run_checked(&cmds.iter().map(|s| s.command()).collect::<Vec<_>>().join("; "));
    }
    change
}

/// The connectors that are plugged in and whether each is on, to tell a screen coming
/// or going from the other changes sway reports.
pub fn connected(screens: &[Screen]) -> Vec<(String, bool)> {
    let mut v: Vec<(String, bool)> = screens.iter().map(|s| (s.name.clone(), s.on)).collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two() -> Vec<Screen> {
        parse(
            br#"[{"name":"HDMI-A-1","make":"Dell Inc.","model":"U2720Q","serial":"ABC123","active":true,"focused":false,"scale":1.5,"transform":"normal",
              "rect":{"x":1536,"y":0,"width":2560,"height":1440},"current_mode":{"width":3840,"height":2160,"refresh":59997},
              "modes":[{"width":1920,"height":1080,"refresh":60000},{"width":3840,"height":2160,"refresh":30000},{"width":3840,"height":2160,"refresh":59997},{"width":3840,"height":2160,"refresh":59997}]},
             {"name":"eDP-1","make":"Apple Computer Inc","model":"Color LCD","serial":"Unknown","active":true,"focused":true,"scale":2.0,"transform":"normal",
              "rect":{"x":0,"y":0,"width":1536,"height":960},"current_mode":{"width":3072,"height":1920,"refresh":60000},
              "modes":[{"width":3072,"height":1920,"refresh":60000}]},
             {"name":"eDP-2","make":"Unknown","model":"Unknown","serial":"Unknown","active":false,"modes":[],"rect":{"x":0,"y":0,"width":0,"height":0}}]"#,
        )
    }

    #[test]
    fn screens_are_read_without_phantoms() {
        let s = two();
        assert_eq!(s.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["eDP-1", "HDMI-A-1"]);
        assert_eq!(s[1].sizes(), [(3840, 2160), (1920, 1080)]);
        assert_eq!(s[1].rates((3840, 2160)).iter().map(|m| m.refresh).collect::<Vec<_>>(), [59997, 30000]);
        assert_eq!(s[1].mode_of((1920, 1080)).unwrap().refresh, 60000);
        assert_eq!(s[0].title(), "Apple Computer Inc Color LCD");
    }

    #[test]
    fn a_scale_must_leave_room() {
        let s = two();
        assert_eq!(s[0].scales(s[0].mode.unwrap()), [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.0, 3.5]);
        let netbook = Mode { width: 1024, height: 600, refresh: 60000 };
        let one = Screen { scale: 1.0, ..s[0].clone() };
        assert_eq!(one.scales(netbook), [1.0, 1.25]);
        // The one in use is always there.
        assert_eq!(s[0].scales(netbook), [1.0, 1.25, 2.0]);
        assert_eq!(s[1].room(s[1].mode.unwrap(), 1.5), (2560, 1440));
    }

    #[test]
    fn names_fall_back_to_the_connector() {
        let mut s = two();
        assert_eq!(identity(&s[1], &s), "Dell Inc. U2720Q ABC123");
        assert_eq!(identity(&s[0], &s), "Apple Computer Inc Color LCD Unknown");
        // Two equal screens.
        s[0] = Screen { name: "DP-3".into(), ..s[1].clone() };
        assert_eq!(identity(&s[0], &s), "DP-3");
        // Nothing known, or something sway's parser would read.
        s[0].make = "Unknown".into();
        s[0].model = "Unknown".into();
        assert_eq!(identity(&s[0], &s), "DP-3");
        s[1].model = "$(x)".into();
        assert_eq!(identity(&s[1], &s), "HDMI-A-1");
    }

    #[test]
    fn settings_become_commands_and_back() {
        let s = two();
        let set = s[1].setting(&s);
        assert_eq!(set.command(), "output \"Dell Inc. U2720Q ABC123\" enable mode 3840x2160@59.997Hz scale 1.5 position 1536 0");
        assert_eq!(Setting::parse(&set.command()), Some(set.clone()));
        let off = Setting { on: false, ..set };
        assert_eq!(off.command(), "output \"Dell Inc. U2720Q ABC123\" disable");
        assert!(Setting::parse("output \"x\" bg red solid_color").is_none());
        assert!(!apply(&[off]), "the last screen stays on");
    }

    #[test]
    fn saving_keeps_the_other_screens() {
        let s = two();
        let saved: Vec<Setting> = s.iter().map(|x| x.setting(&s)).collect();
        // Only the laptop now, at another scale.
        let alone = vec![Screen { scale: 1.5, ..s[0].clone() }];
        let m = merged(saved.clone(), &[alone[0].setting(&alone)]);
        assert_eq!(m.len(), 2);
        assert_eq!((m[0].scale, m[0].at), (1.5, Some((0, 0))), "its place is kept");
        assert_eq!(m[1], saved[1]);
        let text = format!("{HEAD}{}\n{}\n", m[0].command(), m[1].command());
        assert_eq!(read(&text), m);
    }

    #[test]
    fn the_panel_comes_back_without_its_monitor() {
        let mut s = two();
        let mut saved: Vec<Setting> = s.iter().map(|x| x.setting(&s)).collect();
        assert!(wanted(&s, &saved).is_empty(), "nothing to do when all is as saved");
        saved[0].on = false;
        let w = wanted(&s, &saved);
        assert_eq!((w.len(), w[0].on), (1, false), "the panel goes off beside the monitor");
        // The monitor is unplugged while the panel is off.
        s.remove(1);
        (s[0].on, s[0].mode) = (false, None);
        let w = wanted(&s, &saved);
        assert_eq!((w.len(), w[0].on), (1, true));
        // And it stays on, once on.
        s[0].on = true;
        assert!(wanted(&s, &saved).is_empty());
    }
}
