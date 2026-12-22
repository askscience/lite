//! Touchpad, mouse and keyboard, as Settings > Desktop leaves them: kept in
//! `~/.config/lite/input.conf`, given to sway by `swaymsg`-like commands when they
//! change and once at the start of a session (`lite-background fix-outputs`).
//!
//! Only what the user chose is written and sent: until then the lines of
//! `sway-config` hold, and whatever the user added there.

use std::path::PathBuf;

/// What the user chose; `None` where nothing was, and sway's own setting stays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Input {
    /// A tap of the finger is a click.
    pub tap: Option<bool>,
    /// The page follows the fingers.
    pub touchpad_natural: Option<bool>,
    /// The touchpad rests while the keyboard is used.
    pub typing: Option<bool>,
    /// The pointer's speeds, -1 to 1.
    pub touchpad_speed: Option<f32>,
    pub mouse_speed: Option<f32>,
    pub mouse_natural: Option<bool>,
    pub left_handed: Option<bool>,
    /// The keyboard's layouts as xkb names them (`it`, `us(intl)`): the first, and one
    /// more that Super+Space switches to. Empty: the system's.
    pub layout: String,
    pub second: String,
    /// Before a held key repeats (ms), and how many times a second it does.
    pub delay: Option<u32>,
    pub rate: Option<u32>,
}

pub fn path() -> PathBuf {
    crate::settings::config_dir().join("input.conf")
}

/// Whether `s` can stand in a sway command as an xkb layout.
fn is_layout(s: &str) -> bool {
    !s.is_empty() && s.len() < 40 && s.chars().all(|c| c.is_ascii_alphanumeric() || "_-()".contains(c))
}

/// `us(intl)` as its layout and variant.
fn split(l: &str) -> (&str, &str) {
    l.split_once('(').map_or((l, ""), |(a, b)| (a, b.trim_end_matches(')')))
}

impl Input {
    pub fn parse(text: &str) -> Input {
        let mut i = Input::default();
        for (k, v) in text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim(), v.trim())) {
            let on = Some(v == "1");
            let speed = || v.parse::<f32>().ok().filter(|s| s.is_finite()).map(|s| s.clamp(-1.0, 1.0));
            let layout = || if is_layout(v) { v.to_string() } else { String::new() };
            match k {
                "tap" => i.tap = on,
                "touchpad_natural" => i.touchpad_natural = on,
                "typing" => i.typing = on,
                "touchpad_speed" => i.touchpad_speed = speed(),
                "mouse_speed" => i.mouse_speed = speed(),
                "mouse_natural" => i.mouse_natural = on,
                "left_handed" => i.left_handed = on,
                "layout" => i.layout = layout(),
                "second" => i.second = layout(),
                "delay" => i.delay = v.parse().ok().map(|d: u32| d.clamp(100, 2000)),
                "rate" => i.rate = v.parse().ok().map(|r: u32| r.clamp(1, 100)),
                _ => {}
            }
        }
        i
    }

    pub fn load() -> Input {
        std::fs::read_to_string(path()).map(|t| Input::parse(&t)).unwrap_or_default()
    }

    pub fn text(&self) -> String {
        let mut s = String::new();
        let mut put = |k: &str, v: Option<String>| {
            if let Some(v) = v.filter(|v| !v.is_empty()) {
                s.push_str(&format!("{k}={v}\n"));
            }
        };
        let flag = |b: Option<bool>| b.map(|b| (b as u8).to_string());
        put("tap", flag(self.tap));
        put("touchpad_natural", flag(self.touchpad_natural));
        put("typing", flag(self.typing));
        put("touchpad_speed", self.touchpad_speed.map(|v| format!("{v:.2}")));
        put("mouse_speed", self.mouse_speed.map(|v| format!("{v:.2}")));
        put("mouse_natural", flag(self.mouse_natural));
        put("left_handed", flag(self.left_handed));
        put("layout", Some(self.layout.clone()));
        put("second", Some(self.second.clone()));
        put("delay", self.delay.map(|v| v.to_string()));
        put("rate", self.rate.map(|v| v.to_string()));
        s
    }

    pub fn save(&self) -> std::io::Result<()> {
        let p = path();
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = p.with_extension("tmp");
        std::fs::write(&tmp, self.text())?;
        std::fs::rename(tmp, p)
    }

    /// The sway commands that bring the devices from `was` to this.
    pub fn commands(&self, was: &Input) -> Vec<String> {
        let mut out = Vec::new();
        let mut flag = |to: Option<bool>, from: Option<bool>, kind: &str, what: &str| {
            if let Some(on) = to.filter(|_| to != from) {
                out.push(format!("input type:{kind} {what} {}", if on { "enabled" } else { "disabled" }));
            }
        };
        flag(self.tap, was.tap, "touchpad", "tap");
        flag(self.touchpad_natural, was.touchpad_natural, "touchpad", "natural_scroll");
        flag(self.typing, was.typing, "touchpad", "dwt");
        flag(self.mouse_natural, was.mouse_natural, "pointer", "natural_scroll");
        flag(self.left_handed, was.left_handed, "pointer", "left_handed");
        flag(self.left_handed, was.left_handed, "touchpad", "left_handed");
        for (to, from, kind) in [(self.touchpad_speed, was.touchpad_speed, "touchpad"), (self.mouse_speed, was.mouse_speed, "pointer")] {
            if let Some(v) = to.filter(|_| to != from) {
                out.push(format!("input type:{kind} pointer_accel {v:.2}"));
            }
        }
        if (&self.layout, &self.second) != (&was.layout, &was.second) {
            out.push(self.layout_command());
        }
        for (to, from, what) in [(self.delay, was.delay, "repeat_delay"), (self.rate, was.rate, "repeat_rate")] {
            if let Some(v) = to.filter(|_| to != from) {
                out.push(format!("input type:keyboard {what} {v}"));
            }
        }
        out
    }

    /// Layouts, variants and the switching key go together: sway reads them as one, and
    /// a variant left over from another layout would refuse them all.
    fn layout_command(&self) -> String {
        let both: Vec<&str> = [self.layout.as_str(), self.second.as_str()].into_iter().filter(|l| !l.is_empty()).collect();
        let (names, variants): (Vec<&str>, Vec<&str>) = both.iter().map(|l| split(l)).unzip();
        let options = if both.len() > 1 { "grp:win_space_toggle" } else { "" };
        // Emptied first: a new list with the old variants would not load.
        format!(
            "input type:keyboard {{ xkb_variant \"\"; xkb_options \"{options}\"; xkb_layout \"{}\"; xkb_variant \"{}\" }}",
            names.join(","),
            if variants.iter().all(|v| v.is_empty()) { String::new() } else { variants.join(",") },
        )
    }

    /// Gives sway what changed since `was`.
    pub fn apply(&self, was: &Input) {
        for c in self.commands(was) {
            for c in expand(&c) {
                crate::sway::run_checked(&c);
            }
        }
    }
}

/// A block of `input` settings as commands of their own (sway's IPC takes no blocks).
fn expand(c: &str) -> Vec<String> {
    match c.split_once(" { ") {
        Some((head, body)) => body.trim_end_matches(" }").split("; ").map(|l| format!("{head} {l}")).collect(),
        None => vec![c.to_string()],
    }
}

/// How the devices are set now, as sway tells; `None` for a kind the machine has not.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Now {
    pub touchpad: Option<Pad>,
    pub mouse: Option<Pad>,
    pub keyboard: Option<(u32, u32)>,
}

/// A touchpad or a mouse as it is set now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    pub tap: bool,
    pub natural: bool,
    pub typing: bool,
    pub left_handed: bool,
    pub speed: f32,
}

pub fn now() -> Now {
    crate::sway::inputs_raw().map(|b| parse_now(&b)).unwrap_or_default()
}

fn parse_now(body: &[u8]) -> Now {
    let mut now = Now::default();
    let Ok(serde_json::Value::Array(list)) = serde_json::from_slice(body) else { return now };
    for d in &list {
        let li = &d["libinput"];
        let on = |k: &str| li[k].as_str() == Some("enabled");
        let pad = || Pad { tap: on("tap"), natural: on("natural_scroll"), typing: on("dwt"), left_handed: on("left_handed"), speed: li["accel_speed"].as_f64().unwrap_or(0.0) as f32 };
        match d["type"].as_str() {
            Some("touchpad") if now.touchpad.is_none() => now.touchpad = Some(pad()),
            // What has no speed is no mouse of the user's (a virtual pointer).
            Some("pointer") if now.mouse.is_none() && li["accel_speed"].is_number() => now.mouse = Some(pad()),
            Some("keyboard") if now.keyboard.is_none() => {
                let n = |k: &str, or: u64| d[k].as_u64().unwrap_or(or) as u32;
                now.keyboard = Some((n("repeat_delay", 600), n("repeat_rate", 25)));
            }
            _ => {}
        }
    }
    now
}

/// The keyboard layouts the system knows, as (xkb name, English name): the plain ones,
/// from xkeyboard-config's list.
pub fn layouts() -> Vec<(String, String)> {
    let dirs = ["/usr/share/X11/xkb/rules/evdev.lst", "/usr/share/xkeyboard-config-2/rules/evdev.lst"];
    dirs.iter().find_map(|p| std::fs::read_to_string(p).ok()).map(|t| parse_layouts(&t)).unwrap_or_default()
}

fn parse_layouts(text: &str) -> Vec<(String, String)> {
    let mut on = false;
    let mut out = Vec::new();
    for l in text.lines() {
        if let Some(h) = l.strip_prefix('!') {
            on = h.trim() == "layout";
        } else if let Some((name, title)) = l.trim().split_once(char::is_whitespace).filter(|_| on) {
            if is_layout(name) && name != "custom" {
                out.push((name.to_string(), title.trim().to_string()));
            }
        }
    }
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_chosen_is_kept_and_sent() {
        assert_eq!(Input::default().text(), "");
        let i = Input { tap: Some(false), mouse_speed: Some(0.5), layout: "it".into(), second: "us(intl)".into(), ..Default::default() };
        assert_eq!(Input::parse(&i.text()), i);
        let c = i.commands(&Input::default());
        assert_eq!(c[0], "input type:touchpad tap disabled");
        assert_eq!(c[1], "input type:pointer pointer_accel 0.50");
        assert_eq!(expand(&c[2]), [
            "input type:keyboard xkb_variant \"\"",
            "input type:keyboard xkb_options \"grp:win_space_toggle\"",
            "input type:keyboard xkb_layout \"it,us\"",
            "input type:keyboard xkb_variant \",intl\"",
        ]);
        assert!(i.commands(&i).is_empty());
        // Back to the system's layout.
        let back = Input { layout: String::new(), second: String::new(), ..i.clone() };
        assert_eq!(expand(&back.commands(&i)[0])[2], "input type:keyboard xkb_layout \"\"");
    }

    #[test]
    fn a_file_cannot_smuggle_commands() {
        assert_eq!(Input::parse("layout=it\"; exec evil\nmouse_speed=NaN\ntouchpad_speed=9"), Input { touchpad_speed: Some(1.0), ..Default::default() });
    }

    #[test]
    fn what_sway_says_of_the_devices() {
        let n = parse_now(br#"[{"type":"keyboard","repeat_delay":300,"repeat_rate":30},{"type":"pointer","libinput":{}},
            {"type":"touchpad","libinput":{"tap":"enabled","natural_scroll":"disabled","dwt":"enabled","accel_speed":0.25}}]"#);
        assert_eq!(n.touchpad, Some(Pad { tap: true, natural: false, typing: true, left_handed: false, speed: 0.25 }));
        assert_eq!((n.mouse, n.keyboard), (None, Some((300, 30))));
        assert_eq!(parse_now(b"nonsense"), Now::default());
    }

    #[test]
    fn the_layouts_of_the_system() {
        let l = parse_layouts("! model\n  pc105 Generic\n\n! layout\n  us   English (US)\n  it              Italian\n  custom A user-defined layout\n! variant\n  intl us: English\n");
        assert_eq!(l, [("us".into(), "English (US)".into()), ("it".into(), "Italian".into())]);
    }
}
