//! The bar's status chips, as LiteAura's top bar has them: the weather beside
//! the clock, then sound, network, Bluetooth and battery, each opening its menu
//! in lite-quick (`lite-quick toggle <menu> <x> <w>`).
//!
//! Every chip is read when something says it changed, never on a timer of its
//! own: the network from the kernel (an rtnetlink socket and `/dev/rfkill`),
//! the volume from the mixer's events (ALSA's control device, or `pactl
//! subscribe` when a sound server runs), Bluetooth from BlueZ's signals (only
//! when the kernel has an adapter). The minute tick that moves the clock also
//! reads the Wi-Fi signal and the battery, two small files.
//!
//! The weather is fetched by a short-lived child (`lite-bar-weather`, a
//! program of its own so the bar never maps the HTTP and TLS code) when the
//! cached reading is 30 minutes old and the machine is online; the child
//! writes the cache, and lite-quick's menu reads the same cache.

use std::os::fd::{AsFd, BorrowedFd};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use lite_core::bus;
use lite_sys::mixer::{self, Mixer, Target};
use lite_sys::{bt, link, power, rfkill, weather};
use lite_ui::{icon, Canvas, Text, Weight, R};

/// The chips, in the order they sit on the bar (weather apart).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Chip {
    Weather,
    Sound,
    Network,
    Bluetooth,
    Battery,
}

impl Chip {
    /// The lite-quick menu it opens.
    pub fn menu(self) -> &'static str {
        match self {
            Chip::Weather => "weather",
            Chip::Sound => "sound",
            Chip::Network => "network",
            Chip::Bluetooth => "bluetooth",
            Chip::Battery => "battery",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Source {
    Link,
    Rfkill,
    Mixer,
    Bluez,
    Fetch,
}

/// The program that fetches one reading into the cache.
const FETCHER: &str = "lite-bar-weather";

/// A reading older than this is not shown.
const STALE_SHOWN: Duration = Duration::from_secs(3 * 3600);

/// No second try within this after a failed fetch.
const RETRY: Duration = Duration::from_secs(5 * 60);

pub struct Status {
    link: link::Chip,
    link_watch: Option<link::Watch>,
    rf_watch: Option<rfkill::Watch>,
    mixer: Mixer,
    mixer_watch: Option<mixer::Watch>,
    /// Volume percent and mute of the default output.
    volume: Option<(u32, bool)>,
    bluez: Option<bt::Bluez>,
    bt_icon: Option<&'static str>,
    battery: Option<power::Battery>,
    /// A screen backlight: the battery chip then shows on a desktop too.
    backlight: bool,
    pub weather: Option<weather::Weather>,
    fetch: Option<Child>,
    last_fetch: Option<Instant>,
}

impl Status {
    pub fn new() -> Status {
        let mixer = Mixer::open();
        let mixer_watch = mixer.watch();
        let mut s = Status {
            link: link::Chip::read(),
            link_watch: link::Watch::open().ok(),
            rf_watch: rfkill::Watch::open(),
            mixer,
            mixer_watch,
            volume: None,
            bluez: bt::Bluez::open().ok(),
            bt_icon: None,
            battery: power::battery(),
            backlight: lite_core::system::Backlight::find().is_some(),
            weather: weather::load(),
            fetch: None,
            last_fetch: None,
        };
        s.read_volume();
        s.read_bt();
        s.fetch_if_due();
        s
    }

    fn read_volume(&mut self) {
        self.volume = self.mixer.status().current(Target::Sink).map(|n| (n.volume, n.muted));
    }

    fn read_bt(&mut self) {
        self.bt_icon = self.bluez.as_mut().and_then(|b| b.status().chip_icon());
    }

    /// The minute tick: the Wi-Fi signal (no event for it) and the battery.
    pub fn minute(&mut self) {
        self.link = link::Chip::read();
        self.battery = power::battery();
        self.fetch_if_due();
    }

    /// `status` from another app (a volume set by keys): read everything again.
    pub fn reread(&mut self) {
        self.link = link::Chip::read();
        self.read_volume();
        self.read_bt();
        self.battery = power::battery();
    }

    /// Starts a weather fetch when the reading is old, the machine is online
    /// and none is running; `now` skips the wait after a failure (a menu asked).
    pub fn fetch_weather(&mut self, now: bool) {
        if now {
            // Settings takes the readings away when the place changes.
            self.weather = weather::load();
        }
        if self.fetch.is_some() || !weather::stale(self.weather.as_ref()) || !link::online() {
            return;
        }
        if !now && self.last_fetch.is_some_and(|t| t.elapsed() < RETRY) {
            return;
        }
        self.last_fetch = Some(Instant::now());
        // The helper next to this program, else the one in PATH.
        let helper = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join(FETCHER))).filter(|p| p.is_file());
        let cmd = helper.map(|p| p.into_os_string()).unwrap_or_else(|| FETCHER.into());
        self.fetch = Command::new(cmd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok();
    }

    fn fetch_if_due(&mut self) {
        self.fetch_weather(false);
    }

    /// The sources with a descriptor, in [`Status::fds`] order.
    fn sources(&self) -> Vec<Source> {
        let mut v = Vec::new();
        if self.link_watch.is_some() {
            v.push(Source::Link);
        }
        if self.rf_watch.is_some() {
            v.push(Source::Rfkill);
        }
        if self.mixer_watch.is_some() {
            v.push(Source::Mixer);
        }
        if self.bluez.is_some() {
            v.push(Source::Bluez);
        }
        if self.fetch.as_ref().is_some_and(|c| c.stdout.is_some()) {
            v.push(Source::Fetch);
        }
        v
    }

    /// The descriptors to wait on.
    pub fn fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = Vec::new();
        if let Some(w) = &self.link_watch {
            v.push(w.as_fd());
        }
        if let Some(w) = &self.rf_watch {
            v.push(w.as_fd());
        }
        if let Some(w) = &self.mixer_watch {
            v.push(w.as_fd());
        }
        if let Some(b) = &self.bluez {
            v.push(b.bus.fd());
        }
        if let Some(out) = self.fetch.as_ref().and_then(|c| c.stdout.as_ref()) {
            v.push(out.as_fd());
        }
        v
    }

    /// Descriptor `index` (of [`Status::fds`]) is ready: true when a chip changed.
    pub fn ready(&mut self, index: usize) -> bool {
        let before = (self.link.icon(), self.link.dim(), self.volume, self.bt_icon, self.weather.as_ref().map(|w| w.at));
        match self.sources().get(index) {
            Some(Source::Link) | Some(Source::Rfkill) => {
                let mut net = self.link_watch.as_mut().is_some_and(|w| w.drain());
                net |= self.rf_watch.as_mut().is_some_and(|w| w.drain());
                if net {
                    self.link = link::Chip::read();
                    // Back online: a reading may be due.
                    self.fetch_if_due();
                }
            }
            Some(Source::Mixer) => match self.mixer_watch.as_mut().and_then(|w| w.drain()) {
                Some(true) => self.read_volume(),
                Some(false) => {}
                // The sound server went away: the mixer may be ALSA's now.
                None => {
                    self.mixer = Mixer::open();
                    self.mixer_watch = self.mixer.watch();
                    self.read_volume();
                }
            },
            Some(Source::Bluez) => match self.bluez.as_mut().map(|b| b.changed()) {
                Some(Ok(true)) => self.read_bt(),
                Some(Err(_)) => {
                    self.bluez = None;
                    self.bt_icon = None;
                }
                _ => {}
            },
            // The child writes nothing: its output is ready when it closes.
            Some(Source::Fetch) => self.reap_fetch(),
            None => {}
        }
        before != (self.link.icon(), self.link.dim(), self.volume, self.bt_icon, self.weather.as_ref().map(|w| w.at))
    }

    /// The fetch child ended: read the cache it wrote.
    fn reap_fetch(&mut self) {
        if let Some(mut c) = self.fetch.take() {
            let _ = c.wait();
        }
        if let Some(w) = weather::load() {
            if self.weather.as_ref().map(|o| o.at) != Some(w.at) {
                self.weather = Some(w);
                bus::send(bus::QUICK, "refresh weather");
            }
        }
    }

    /// The chips right to left from `right`; returns their rectangles and the x
    /// where they end on the left.
    pub fn paint_right(&self, cv: &mut Canvas, text: &mut Text, right: f32, bg: &mut dyn FnMut(&mut Canvas, R, Chip)) -> (Vec<(R, Chip)>, f32) {
        let ink = lite_core::theme::c("bar.icon");
        let off = lite_core::theme::c("bar.icon_off");
        let dim = lite_core::theme::c("bar.date");
        let mut out = Vec::new();
        let mut x = right;
        let mut chip = |cv: &mut Canvas, text: &mut Text, glyph: &str, label: Option<(&str, lite_ui::tiny_skia::Color)>, color: lite_ui::tiny_skia::Color, kind: Chip| {
            let lw = label.map(|(l, _)| text.width(l, 12.5, Weight::Regular) + 4.0).unwrap_or(0.0);
            let w = 30.0 + lw;
            let r = (x - w, 3.0, w, 24.0);
            bg(cv, r, kind);
            icon::draw(cv, glyph, r.0 + 15.0, 15.0, 18.0, color);
            if let Some((l, c)) = label {
                text.draw(cv, l, (r.0 + 26.0).round(), 20.0, 12.5, Weight::Regular, c);
            }
            out.push((r, kind));
            x = r.0 - 2.0;
        };
        let low = lite_core::theme::c("bar.battery_low");
        if let Some(b) = &self.battery {
            let pct = format!("{}%", b.percent);
            chip(cv, text, b.icon(), Some((&pct, if b.low() { low } else { dim })), if b.low() { low } else { ink }, Chip::Battery);
        } else if self.backlight {
            chip(cv, text, "ui/brightness", None, ink, Chip::Battery);
        }
        if let Some(g) = self.bt_icon {
            chip(cv, text, g, None, if g == "hud/bluetooth-off" { off } else { ink }, Chip::Bluetooth);
        }
        if let Some(g) = self.link.icon() {
            chip(cv, text, g, None, if self.link.dim() { off } else { ink }, Chip::Network);
        }
        let (glyph, muted) = match self.volume {
            Some((v, m)) => (if m { "hud/volume-muted" } else { mixer::volume_icon(v) }, m),
            None => ("hud/volume-muted", true),
        };
        chip(cv, text, glyph, None, if muted { off } else { ink }, Chip::Sound);
        (out, x)
    }

    /// The weather chip (icon and temperature) at `x`; `None` without a reading.
    pub fn paint_weather(&self, cv: &mut Canvas, text: &mut Text, x: f32, bg: &mut dyn FnMut(&mut Canvas, R, Chip)) -> Option<R> {
        let w = self.weather.as_ref()?;
        // A reading from hours ago (offline since) says nothing about now.
        let age = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0).saturating_sub(w.at);
        if age > STALE_SHOWN.as_secs() {
            return None;
        }
        let temp = weather::temp_text(w.temp);
        let r = (x, 3.0, 30.0 + text.width(&temp, 12.5, Weight::Regular) + 4.0, 24.0);
        bg(cv, r, Chip::Weather);
        icon::draw(cv, weather::icon(w.code), r.0 + 15.0, 15.0, 18.0, lite_core::theme::c("bar.icon"));
        text.draw(cv, &temp, (r.0 + 26.0).round(), 20.0, 12.5, Weight::Regular, lite_core::theme::c("bar.text"));
        Some(r)
    }
}
