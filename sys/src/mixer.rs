//! Sound volume, mute and the output and input devices, whatever plays the sound:
//!
//! - a sound server (PipeWire with its Pulse side, or PulseAudio) when its socket
//!   is in `$XDG_RUNTIME_DIR` and `pactl` is installed: its sinks and sources;
//! - else ALSA's kernel control interface (`/dev/snd/controlC<n>` and its ioctls,
//!   no libasound: static musl binaries cannot dlopen it, see audio/README.md):
//!   the `Master` (else `PCM`, `Speaker`, `Headphone`) playback volume and switch
//!   and the `Capture` volume of the card lite-audio plays on. The devices are the
//!   cards, and choosing one writes `sink = alsa:hw:N,D` (or `source = ...`) in
//!   `~/.config/lite/audio.conf`, the file lite-audio reads.
//!
//! [`Watch`] wakes a poll loop when the volume changes anywhere: the control
//! device's events under ALSA, `pactl subscribe` under a sound server.
//! The status mirrors LiteAura's `/api/audio/status`.

use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    Sink,
    Source,
}

/// One output (sink) or input (source).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    /// The sink or source name, or `alsa:hw:N,D`.
    pub id: String,
    /// Short label ("Speaker", the card's name).
    pub label: String,
    /// The card and the port, for a tooltip line.
    pub detail: String,
    /// Percent (0..max).
    pub volume: u32,
    /// The slider's end: 150 % on a sound server, 100 % on ALSA.
    pub max: u32,
    pub muted: bool,
    pub default: bool,
    pub headphones: bool,
    pub hdmi: bool,
    pub running: bool,
    /// The volume can be changed (an ALSA card without a mixer cannot).
    pub has_volume: bool,
}

impl Node {
    /// The glyph for its state: mute, then form factor, then level (LiteAura's `nodeIcon`).
    pub fn icon(&self, target: Target) -> &'static str {
        match target {
            Target::Source if self.muted => "ui/mic-off",
            Target::Source => "ui/mic",
            Target::Sink if self.muted => "hud/volume-muted",
            Target::Sink if self.headphones => "hud/headphones",
            Target::Sink => volume_icon(self.volume),
        }
    }

    /// The row glyph: what the device is (LiteAura's `deviceIcon`).
    pub fn device_icon(&self, target: Target) -> &'static str {
        if self.headphones {
            "hud/headphones"
        } else if target == Target::Source {
            "ui/mic"
        } else if self.hdmi {
            "ui/monitor"
        } else {
            "ui/volume"
        }
    }
}

/// `hud/volume-0` (silent) to `hud/volume-3` (loud), as LiteAura's `volume_level`.
pub fn volume_icon(percent: u32) -> &'static str {
    match percent {
        0 => "hud/volume-0",
        p if p < 34 => "hud/volume-1",
        p if p < 67 => "hud/volume-2",
        _ => "hud/volume-3",
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub available: bool,
    pub reason: String,
    /// "PipeWire", "PulseAudio" or "ALSA".
    pub server: String,
    pub sinks: Vec<Node>,
    pub sources: Vec<Node>,
    /// The apps that play now, one each (a sound server knows them, ALSA does not);
    /// the id holds the numbers of an app's streams.
    pub apps: Vec<Node>,
}

impl Status {
    /// The node a panel speaks for: the default one, else the first.
    pub fn current(&self, t: Target) -> Option<&Node> {
        let list = match t {
            Target::Sink => &self.sinks,
            Target::Source => &self.sources,
        };
        list.iter().find(|n| n.default).or(list.first())
    }
}

/// Where the sound goes on this machine.
pub enum Mixer {
    Pactl,
    Alsa,
}

/// A sound server's socket in the runtime folder.
fn server_socket() -> bool {
    // A server named in the environment (a remote one, or one outside the runtime dir).
    if std::env::var_os("PULSE_SERVER").is_some_and(|v| !v.is_empty()) {
        return true;
    }
    let Some(run) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) else { return false };
    run.join("pulse/native").exists() || run.join("pipewire-0").exists()
}

fn have(cmd: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
}

impl Mixer {
    pub fn open() -> Mixer {
        if server_socket() && have("pactl") {
            Mixer::Pactl
        } else {
            Mixer::Alsa
        }
    }

    pub fn status(&self) -> Status {
        match self {
            Mixer::Pactl => pactl_status(),
            Mixer::Alsa => alsa_status(),
        }
    }

    pub fn set_volume(&self, t: Target, node: &Node, percent: u32) -> Result<(), String> {
        let percent = percent.min(node.max.max(100));
        match self {
            Mixer::Pactl => pactl(&[if t == Target::Sink { "set-sink-volume" } else { "set-source-volume" }, &node.id, &format!("{percent}%")]),
            Mixer::Alsa => alsa_card_ctl(&node.id).and_then(|c| c.set_volume(t, percent).map_err(|e| e.to_string())),
        }
    }

    /// The volume of one app ([`Status::apps`]).
    pub fn set_app_volume(&self, app: &Node, percent: u32) -> Result<(), String> {
        self.each_stream(app, "set-sink-input-volume", &format!("{}%", percent.min(app.max)))
    }

    pub fn set_app_mute(&self, app: &Node, muted: bool) -> Result<(), String> {
        self.each_stream(app, "set-sink-input-mute", if muted { "1" } else { "0" })
    }

    fn each_stream(&self, app: &Node, what: &str, to: &str) -> Result<(), String> {
        match self {
            // One that ended a moment ago is no failure while another goes on.
            Mixer::Pactl => app.id.split(' ').map(|id| pactl(&[what, id, to])).reduce(Result::or).unwrap_or(Ok(())),
            Mixer::Alsa => Err("ALSA has no volume for each app".into()),
        }
    }

    pub fn set_mute(&self, t: Target, node: &Node, muted: bool) -> Result<(), String> {
        match self {
            Mixer::Pactl => pactl(&[if t == Target::Sink { "set-sink-mute" } else { "set-source-mute" }, &node.id, if muted { "1" } else { "0" }]),
            Mixer::Alsa => alsa_card_ctl(&node.id).and_then(|c| c.set_mute(t, muted).map_err(|e| e.to_string())),
        }
    }

    pub fn set_default(&self, t: Target, node: &Node) -> Result<(), String> {
        match self {
            Mixer::Pactl => pactl(&[if t == Target::Sink { "set-default-sink" } else { "set-default-source" }, &node.id]),
            Mixer::Alsa => write_audio_conf(if t == Target::Sink { "sink" } else { "source" }, &node.id).map_err(|e| e.to_string()),
        }
    }

    /// Something to poll for changes made anywhere, or `None` (then re-read rarely).
    pub fn watch(&self) -> Option<Watch> {
        match self {
            Mixer::Pactl => {
                use std::os::unix::process::CommandExt;
                let mut cmd = Command::new("pactl");
                cmd.arg("subscribe").env("LC_ALL", "C").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
                // The watcher ends with its parent: a `pactl subscribe` left
                // behind by a bar that died keeps the old login session
                // "closing" in logind (seen on the Mac after a session restart).
                // SAFETY: prctl is async-signal-safe and touches only this child.
                unsafe {
                    cmd.pre_exec(|| {
                        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                        Ok(())
                    });
                }
                let mut child = cmd.spawn().ok()?;
                let out = child.stdout.take()?;
                set_nonblocking(out.as_raw_fd());
                Some(Watch::Pactl(child, out))
            }
            Mixer::Alsa => {
                let card = audio_card(Target::Sink)?;
                let ctl = Ctl::open(card, true).ok()?;
                ctl.subscribe().ok()?;
                Some(Watch::Alsa(ctl))
            }
        }
    }
}

fn set_nonblocking(fd: i32) {
    // SAFETY: fcntl on a descriptor we own.
    unsafe {
        let fl = libc::fcntl(fd, libc::F_GETFL);
        libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
    }
}

/// Wakes a poll loop when the mixer changes.
pub enum Watch {
    Pactl(Child, std::process::ChildStdout),
    Alsa(Ctl),
}

impl Watch {
    /// Reads what is waiting: `Some(true)` for a volume change, `None` when the
    /// source went away (the sound server stopped).
    pub fn drain(&mut self) -> Option<bool> {
        let mut buf = [0u8; 4096];
        let mut any = false;
        match self {
            Watch::Pactl(_, out) => loop {
                match out.read(&mut buf) {
                    Ok(0) => return None,
                    Ok(n) => {
                        let s = String::from_utf8_lossy(&buf[..n]);
                        any |= s.contains(" sink") || s.contains(" source") || s.contains(" server");
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Some(any),
                    Err(_) => return None,
                }
            },
            Watch::Alsa(c) => loop {
                match c.f.read(&mut buf) {
                    Ok(0) => return Some(any),
                    Ok(_) => any = true,
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Some(any),
                    Err(_) => return None,
                }
            },
        }
    }
}

impl AsFd for Watch {
    fn as_fd(&self) -> BorrowedFd<'_> {
        match self {
            Watch::Pactl(_, out) => out.as_fd(),
            Watch::Alsa(c) => c.f.as_fd(),
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Watch::Pactl(child, _) = self {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

// ---------- sound server (pactl) ----------

fn pactl(args: &[&str]) -> Result<(), String> {
    let out = Command::new("pactl").args(args).env("LC_ALL", "C").stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn pactl_out(args: &[&str]) -> Option<String> {
    let out = Command::new("pactl").args(args).env("LC_ALL", "C").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn pactl_status() -> Status {
    let Some(info) = pactl_out(&["info"]) else {
        return Status { reason: "the sound server does not answer".into(), ..Default::default() };
    };
    let field = |k: &str| info.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string()));
    let server_name = field("Server Name:").unwrap_or_default();
    let server = if server_name.contains("PipeWire") { "PipeWire" } else { "PulseAudio" };
    let def_sink = field("Default Sink:").unwrap_or_default();
    let def_source = field("Default Source:").unwrap_or_default();
    let mut s = Status { available: true, server: server.into(), ..Default::default() };
    s.sinks = parse_pactl_list(&pactl_out(&["list", "sinks"]).unwrap_or_default(), "Sink #", &def_sink);
    s.sources = parse_pactl_list(&pactl_out(&["list", "sources"]).unwrap_or_default(), "Source #", &def_source)
        .into_iter()
        .filter(|n| !n.id.ends_with(".monitor"))
        .collect();
    s.apps = parse_streams(&pactl_out(&["list", "sink-inputs"]).unwrap_or_default());
    s
}

/// `pactl list sinks|sources` (in the C locale) as nodes.
pub fn parse_pactl_list(text: &str, head: &str, default: &str) -> Vec<Node> {
    let mut out = Vec::new();
    let mut props: Vec<(String, String)> = Vec::new();
    let mut cur: Option<Node> = None;
    let finish = |n: Option<Node>, props: &mut Vec<(String, String)>, out: &mut Vec<Node>| {
        let Some(mut n) = n else { return };
        let p = |k: &str| props.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone());
        let form = p("device.form_factor").unwrap_or_default();
        let icon = p("device.icon_name").unwrap_or_default();
        n.headphones |= form.contains("headphone") || form.contains("headset") || icon.contains("headphone");
        n.hdmi |= form.contains("hdmi") || n.detail.to_ascii_lowercase().contains("hdmi") || n.label.to_ascii_lowercase().contains("hdmi");
        if let Some(nick) = p("node.nick").or_else(|| p("device.product.name")) {
            if !nick.is_empty() && n.label.len() > nick.len() {
                n.detail = format!("{} · {}", n.label, n.detail).trim_end_matches(" · ").to_string();
                n.label = nick;
            }
        }
        out.push(n);
        props.clear();
    };
    for line in text.lines() {
        if line.starts_with(head) {
            finish(cur.take(), &mut props, &mut out);
            cur = Some(Node { max: 150, has_volume: true, ..Default::default() });
            continue;
        }
        let Some(n) = cur.as_mut() else { continue };
        let t = line.trim();
        if line.starts_with("\t\t") {
            if let Some((k, v)) = t.split_once(" = ") {
                props.push((k.to_string(), v.trim_matches('"').to_string()));
            }
            continue;
        }
        if let Some(v) = t.strip_prefix("Name: ") {
            n.id = v.to_string();
            n.default = v == default;
        } else if let Some(v) = t.strip_prefix("Description: ") {
            n.label = v.to_string();
        } else if let Some(v) = t.strip_prefix("Mute: ") {
            n.muted = v == "yes";
        } else if let Some(v) = t.strip_prefix("State: ") {
            n.running = v == "RUNNING";
        } else if let Some(v) = t.strip_prefix("Active Port: ") {
            n.detail = v.to_string();
            let l = v.to_ascii_lowercase();
            n.headphones |= l.contains("headphone");
            n.hdmi |= l.contains("hdmi");
        } else if let Some(v) = t.strip_prefix("Volume: ") {
            // "front-left: 65536 / 100% / 0.00 dB,   front-right: ..."
            n.volume = v.split('/').filter_map(|p| p.trim().strip_suffix('%')).filter_map(|p| p.trim().parse::<u32>().ok()).max().unwrap_or(0);
        }
    }
    finish(cur.take(), &mut props, &mut out);
    out
}

/// `pactl list sink-inputs` as one node for each app: a browser has a stream for
/// every tab.
pub fn parse_streams(text: &str) -> Vec<Node> {
    let mut out: Vec<Node> = Vec::new();
    for block in text.split("Sink Input #").skip(1) {
        let id: String = block.chars().take_while(char::is_ascii_digit).collect();
        let prop = |k: &str| {
            let v = block.lines().find_map(|l| l.trim().strip_prefix(k)?.strip_prefix(" = "))?;
            Some(v.trim_matches('"').to_string()).filter(|v| !v.is_empty())
        };
        let Some(name) = prop("application.name").or_else(|| prop("application.process.binary")).or_else(|| prop("media.name")) else { continue };
        let line = |k: &str| block.lines().find_map(|l| l.trim().strip_prefix(k)).unwrap_or("");
        let volume: u32 = line("Volume: ").split('/').filter_map(|p| p.trim().strip_suffix('%')?.trim().parse().ok()).max().unwrap_or(0);
        let muted = line("Mute: ") == "yes";
        match out.iter_mut().find(|n| n.label == name) {
            Some(n) => {
                n.id += &format!(" {id}");
                n.volume = n.volume.max(volume);
                n.muted &= muted;
            }
            None => out.push(Node { id, label: name, volume, max: volume.max(100), muted, has_volume: true, running: true, ..Default::default() }),
        }
    }
    out
}

// ---------- ALSA kernel control interface ----------

const fn iowr(nr: u32, size: usize) -> libc::c_ulong {
    ((3u32 << 30) | ((size as u32) << 16) | ((b'U' as u32) << 8) | nr) as libc::c_ulong
}

const ELEM_ID: usize = 64;
const ELEM_LIST: usize = 80;
const ELEM_INFO: usize = 272;
const ELEM_VALUE: usize = 1224;
const IOCTL_ELEM_LIST: libc::c_ulong = iowr(0x10, ELEM_LIST);
const IOCTL_ELEM_INFO: libc::c_ulong = iowr(0x11, ELEM_INFO);
const IOCTL_ELEM_READ: libc::c_ulong = iowr(0x12, ELEM_VALUE);
const IOCTL_ELEM_WRITE: libc::c_ulong = iowr(0x13, ELEM_VALUE);
const IOCTL_SUBSCRIBE: libc::c_ulong = iowr(0x16, 4);
const IFACE_MIXER: i32 = 2;
const TYPE_BOOLEAN: i32 = 1;
const TYPE_INTEGER: i32 = 2;

#[repr(C, align(8))]
struct Buf<const N: usize>([u8; N]);

impl<const N: usize> Buf<N> {
    fn new() -> Box<Self> {
        Box::new(Buf([0; N]))
    }
    fn u32(&self, at: usize) -> u32 {
        u32::from_ne_bytes(self.0[at..at + 4].try_into().unwrap())
    }
    fn i32(&self, at: usize) -> i32 {
        i32::from_ne_bytes(self.0[at..at + 4].try_into().unwrap())
    }
    fn i64(&self, at: usize) -> i64 {
        i64::from_ne_bytes(self.0[at..at + 8].try_into().unwrap())
    }
    fn put_u32(&mut self, at: usize, v: u32) {
        self.0[at..at + 4].copy_from_slice(&v.to_ne_bytes());
    }
    fn put_i64(&mut self, at: usize, v: i64) {
        self.0[at..at + 8].copy_from_slice(&v.to_ne_bytes());
    }
}

/// An integer or switch element: its id number, channel count and range.
#[derive(Clone, Copy, Debug)]
struct Elem {
    numid: u32,
    count: u32,
    min: i64,
    max: i64,
}

/// An open `/dev/snd/controlC<card>`.
pub struct Ctl {
    f: File,
    pub card: u32,
}

impl Ctl {
    pub fn open(card: u32, nonblock: bool) -> io::Result<Ctl> {
        use std::os::unix::fs::OpenOptionsExt;
        let flags = libc::O_CLOEXEC | if nonblock { libc::O_NONBLOCK } else { 0 };
        let f = std::fs::OpenOptions::new().read(true).write(true).custom_flags(flags).open(format!("/dev/snd/controlC{card}"))?;
        Ok(Ctl { f, card })
    }

    fn ioctl<const N: usize>(&self, req: libc::c_ulong, b: &mut Buf<N>) -> io::Result<()> {
        // SAFETY: `b` has the size the request encodes.
        let r = unsafe { libc::ioctl(self.f.as_raw_fd(), req as _, b.0.as_mut_ptr()) };
        if r < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// Asks for an event on every element change (read with `read`).
    pub fn subscribe(&self) -> io::Result<()> {
        let mut b = Buf::<4>([1, 0, 0, 0]);
        self.ioctl(IOCTL_SUBSCRIBE, &mut b)
    }

    /// The mixer elements' names and id numbers.
    fn names(&self) -> io::Result<Vec<(String, u32)>> {
        let mut list = Buf::<ELEM_LIST>::new();
        self.ioctl(IOCTL_ELEM_LIST, &mut list)?;
        let count = list.u32(12) as usize;
        let mut ids = vec![0u64; count * ELEM_ID / 8 + 1];
        list.put_u32(4, count as u32);
        list.put_i64(16, ids.as_mut_ptr() as i64);
        self.ioctl(IOCTL_ELEM_LIST, &mut list)?;
        let used = (list.u32(8) as usize).min(count);
        // SAFETY: the kernel wrote `used` ids into the u64 buffer, viewed as bytes.
        let bytes = unsafe { std::slice::from_raw_parts(ids.as_ptr() as *const u8, count * ELEM_ID) };
        let mut out = Vec::new();
        for i in 0..used {
            let id = &bytes[i * ELEM_ID..(i + 1) * ELEM_ID];
            let iface = i32::from_ne_bytes(id[4..8].try_into().unwrap());
            if iface != IFACE_MIXER || u32::from_ne_bytes(id[60..64].try_into().unwrap()) != 0 {
                continue;
            }
            let numid = u32::from_ne_bytes(id[0..4].try_into().unwrap());
            let name = &id[16..60];
            let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            out.push((String::from_utf8_lossy(&name[..end]).into_owned(), numid));
        }
        Ok(out)
    }

    fn info(&self, numid: u32, want: i32) -> Option<Elem> {
        let mut b = Buf::<ELEM_INFO>::new();
        b.put_u32(0, numid);
        self.ioctl(IOCTL_ELEM_INFO, &mut b).ok()?;
        if b.i32(64) != want {
            return None;
        }
        Some(Elem { numid, count: b.u32(72).clamp(1, 128), min: b.i64(80), max: b.i64(88) })
    }

    fn read(&self, e: &Elem) -> io::Result<Vec<i64>> {
        let mut b = Buf::<ELEM_VALUE>::new();
        b.put_u32(0, e.numid);
        self.ioctl(IOCTL_ELEM_READ, &mut b)?;
        Ok((0..e.count as usize).map(|i| b.i64(72 + i * 8)).collect())
    }

    fn write(&self, e: &Elem, v: i64) -> io::Result<()> {
        let mut b = Buf::<ELEM_VALUE>::new();
        b.put_u32(0, e.numid);
        for i in 0..e.count as usize {
            b.put_i64(72 + i * 8, v);
        }
        self.ioctl(IOCTL_ELEM_WRITE, &mut b)
    }

    /// The volume and switch elements of a direction, by the names mixers use.
    fn elems(&self, t: Target) -> (Option<Elem>, Option<Elem>) {
        let names = self.names().unwrap_or_default();
        let bases: &[&str] = match t {
            Target::Sink => &["Master", "PCM", "Speaker", "Headphone", "Front"],
            Target::Source => &["Capture", "Mic"],
        };
        let find = |suffix: &str, ty: i32| {
            bases.iter().find_map(|b| {
                let want = match t {
                    Target::Sink => format!("{b} Playback {suffix}"),
                    Target::Source if *b == "Capture" => format!("Capture {suffix}"),
                    Target::Source => format!("{b} Capture {suffix}"),
                };
                names.iter().find(|(n, _)| *n == want).and_then(|(_, id)| self.info(*id, ty))
            })
        };
        (find("Volume", TYPE_INTEGER), find("Switch", TYPE_BOOLEAN))
    }

    /// Volume (percent of the raw range, as `amixer` shows it), mute, and whether
    /// there is a volume at all.
    pub fn level(&self, t: Target) -> (u32, bool, bool) {
        let (vol, sw) = self.elems(t);
        let pct = vol
            .and_then(|e| {
                let v = self.read(&e).ok()?;
                let top = v.iter().copied().max()?;
                Some(if e.max > e.min { ((top - e.min) * 100 / (e.max - e.min)) as u32 } else { 0 })
            })
            .unwrap_or(0);
        let muted = sw.and_then(|e| self.read(&e).ok()).is_some_and(|v| v.iter().all(|&x| x == 0));
        (pct, muted, vol.is_some())
    }

    pub fn set_volume(&self, t: Target, percent: u32) -> io::Result<()> {
        let (vol, sw) = self.elems(t);
        let e = vol.ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "no volume control"))?;
        let v = e.min + (e.max - e.min) * percent.min(100) as i64 / 100;
        self.write(&e, v)?;
        // Raising the volume unmutes, as `amixer sset ... unmute` did.
        if let Some(s) = sw {
            self.write(&s, 1)?;
        }
        Ok(())
    }

    pub fn set_mute(&self, t: Target, muted: bool) -> io::Result<()> {
        match self.elems(t).1 {
            Some(s) => self.write(&s, (!muted) as i64),
            None => Err(io::Error::new(io::ErrorKind::Unsupported, "no mute switch")),
        }
    }
}

/// `/proc/asound/cards` as (number, name).
pub fn parse_cards(text: &str) -> Vec<(u32, String)> {
    text.lines()
        .filter_map(|l| {
            let (num, rest) = l.trim_start().split_once(' ')?;
            let n = num.parse().ok()?;
            let name = rest.split_once(" - ").map(|(_, n)| n.trim()).unwrap_or(rest.trim());
            Some((n, name.to_string()))
        })
        .collect()
}

/// The first PCM device of `card` for a direction.
fn first_pcm(card: u32, t: Target) -> Option<u32> {
    let suffix = if t == Target::Sink { 'p' } else { 'c' };
    let prefix = format!("pcmC{card}D");
    let mut devs: Vec<u32> = std::fs::read_dir("/dev/snd")
        .ok()?
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.strip_prefix(&prefix)?.strip_suffix(suffix)?.parse().ok()
        })
        .collect();
    devs.sort();
    devs.first().copied()
}

fn audio_conf() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("lite/audio.conf")
}

/// `alsa:hw:N[,D]` (or `hw:N`) as the card number.
pub fn card_of(spec: &str) -> Option<u32> {
    let s = spec.trim();
    let s = s.strip_prefix("alsa:").unwrap_or(s);
    s.strip_prefix("hw:")?.split(',').next()?.trim().parse().ok()
}

/// The card lite-audio uses for a direction: `LITE_AUDIO` / `audio.conf`, else the
/// first card with such a device.
pub fn audio_card(t: Target) -> Option<u32> {
    let key = if t == Target::Sink { "sink" } else { "source" };
    let env = if t == Target::Sink { "LITE_AUDIO" } else { "LITE_AUDIO_IN" };
    let from_conf = std::env::var(env).ok().or_else(|| {
        std::fs::read_to_string(audio_conf()).ok()?.lines().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == key).then(|| v.trim().to_string())
        })
    });
    if let Some(c) = from_conf.as_deref().and_then(card_of) {
        return Some(c);
    }
    let cards = parse_cards(&std::fs::read_to_string("/proc/asound/cards").unwrap_or_default());
    cards.iter().map(|(n, _)| *n).find(|&n| first_pcm(n, t).is_some())
}

fn alsa_card_ctl(id: &str) -> Result<Ctl, String> {
    let card = card_of(id).ok_or("no such card")?;
    Ctl::open(card, false).map_err(|e| e.to_string())
}

fn alsa_status() -> Status {
    let cards = parse_cards(&std::fs::read_to_string("/proc/asound/cards").unwrap_or_default());
    if cards.is_empty() {
        return Status { reason: "no sound card".into(), server: "ALSA".into(), ..Default::default() };
    }
    let mut s = Status { available: true, server: "ALSA".into(), ..Default::default() };
    for t in [Target::Sink, Target::Source] {
        let current = audio_card(t);
        for (n, name) in &cards {
            let Some(dev) = first_pcm(*n, t) else { continue };
            let (volume, muted, has_volume) = Ctl::open(*n, false).map(|c| c.level(t)).unwrap_or((0, false, false));
            let node = Node {
                id: format!("alsa:hw:{n},{dev}"),
                label: name.clone(),
                detail: format!("hw:{n},{dev}"),
                volume,
                max: 100,
                muted,
                default: current == Some(*n),
                headphones: false,
                hdmi: name.to_ascii_lowercase().contains("hdmi"),
                running: false,
                has_volume,
            };
            match t {
                Target::Sink => s.sinks.push(node),
                Target::Source => s.sources.push(node),
            }
        }
    }
    if s.sinks.is_empty() {
        s.available = false;
        s.reason = "no output device".into();
    }
    s
}

/// Sets `key = value` in audio.conf, keeping its other lines.
pub fn write_audio_conf(key: &str, value: &str) -> io::Result<()> {
    let p = audio_conf();
    let old = std::fs::read_to_string(&p).unwrap_or_default();
    let mut lines: Vec<String> = old.lines().filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim() != key)).map(str::to_string).collect();
    lines.push(format!("{key} = {value}"));
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, lines.join("\n") + "\n")?;
    std::fs::rename(tmp, p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ioctl_numbers_match_asound_h() {
        // From include/uapi/sound/asound.h on 64-bit Linux.
        assert_eq!(IOCTL_ELEM_LIST, 0xc0505510);
        assert_eq!(IOCTL_ELEM_INFO, 0xc1105511);
        assert_eq!(IOCTL_ELEM_READ, 0xc4c85512);
        assert_eq!(IOCTL_ELEM_WRITE, 0xc4c85513);
        assert_eq!(IOCTL_SUBSCRIBE, 0xc0045516);
    }

    #[test]
    fn cards_and_specs() {
        let t = " 0 [PCH            ]: HDA-Intel - HDA Intel PCH\n                      HDA Intel PCH at 0xf7f10000 irq 32\n 1 [HDMI           ]: HDA-Intel - HDA ATI HDMI\n                      HDA ATI HDMI at 0xf7e60000 irq 33\n";
        assert_eq!(parse_cards(t), vec![(0, "HDA Intel PCH".to_string()), (1, "HDA ATI HDMI".to_string())]);
        assert_eq!(card_of("alsa:hw:1,0"), Some(1));
        assert_eq!(card_of("hw:2"), Some(2));
        assert_eq!(card_of("pipe"), None);
    }

    #[test]
    fn pactl_list_parsing() {
        let t = "Sink #56\n\tState: RUNNING\n\tName: alsa_output.pci.analog-stereo\n\tDescription: Built-in Audio Analog Stereo\n\tMute: no\n\tVolume: front-left: 42598 /  65% / -11.23 dB,   front-right: 45875 /  70% / -9.29 dB\n\tProperties:\n\t\tdevice.form_factor = \"internal\"\n\t\tnode.nick = \"Speaker\"\n\tActive Port: analog-output-speaker\n\
                 Sink #57\n\tState: SUSPENDED\n\tName: hdmi\n\tDescription: HDMI Output\n\tMute: yes\n\tVolume: mono: 65536 / 100% / 0.00 dB\n\tProperties:\n\t\tdevice.form_factor = \"headphone\"\n";
        let n = parse_pactl_list(t, "Sink #", "alsa_output.pci.analog-stereo");
        assert_eq!(n.len(), 2);
        assert_eq!((n[0].label.as_str(), n[0].volume, n[0].muted, n[0].default, n[0].running), ("Speaker", 70, false, true, true));
        assert_eq!(n[0].icon(Target::Sink), "hud/volume-3");
        assert!(n[1].muted && n[1].headphones && n[1].hdmi && !n[1].default);
        assert_eq!(n[1].icon(Target::Sink), "hud/volume-muted");
        assert_eq!(n[1].device_icon(Target::Sink), "hud/headphones");
        let st = Status { sinks: n, ..Default::default() };
        assert_eq!(st.current(Target::Sink).map(|n| n.id.as_str()), Some("alsa_output.pci.analog-stereo"));
    }

    #[test]
    fn volume_buckets() {
        assert_eq!(volume_icon(0), "hud/volume-0");
        assert_eq!(volume_icon(33), "hud/volume-1");
        assert_eq!(volume_icon(34), "hud/volume-2");
        assert_eq!(volume_icon(67), "hud/volume-3");
    }

    #[test]
    fn an_app_with_two_streams_is_one_row() {
        let text = "Sink Input #42\n\tDriver: PipeWire\n\tMute: no\n\tVolume: front-left: 32768 /  50% / -18.06 dB,   front-right: 32768 /  50% / -18.06 dB\n\t        balance 0.00\n\tProperties:\n\t\tmedia.name = \"A song\"\n\t\tapplication.name = \"Firefox\"\n\nSink Input #57\n\tMute: yes\n\tVolume: mono: 45875 /  70% / -9.29 dB\n\tProperties:\n\t\tapplication.name = \"Firefox\"\n\nSink Input #60\n\tMute: yes\n\tVolume: mono: 0 /   0% / -inf dB\n\tProperties:\n\t\tapplication.name = \"\"\n\t\tapplication.process.binary = \"mpv\"\n";
        let a = parse_streams(text);
        assert_eq!(a.iter().map(|n| (n.label.as_str(), n.id.as_str(), n.volume, n.muted)).collect::<Vec<_>>(), [("Firefox", "42 57", 70, false), ("mpv", "60", 0, true)]);
        assert!(parse_streams("").is_empty());
    }

    #[test]
    fn audio_conf_keeps_other_lines() {
        let dir = std::env::temp_dir().join(format!("lite-sys-conf-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("lite")).unwrap();
        std::fs::write(dir.join("lite/audio.conf"), "# mine\nsource = alsa:hw:0,0\nsink = pipe\n").unwrap();
        // Only this test sets XDG_CONFIG_HOME in this binary.
        std::env::set_var("XDG_CONFIG_HOME", &dir);
        write_audio_conf("sink", "alsa:hw:1,0").unwrap();
        let t = std::fs::read_to_string(dir.join("lite/audio.conf")).unwrap();
        assert_eq!(t, "# mine\nsource = alsa:hw:0,0\nsink = alsa:hw:1,0\n");
        std::env::remove_var("XDG_CONFIG_HOME");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Read-only: the first card's mixer, when the user may open it.
    #[test]
    fn reads_the_real_mixer() {
        for card in 0..4 {
            let Ok(c) = Ctl::open(card, false) else { continue };
            let names = c.names().unwrap();
            eprintln!("card {card}: {names:?}");
            // Every listed element has a name and an id number.
            assert!(names.iter().all(|(n, id)| !n.is_empty() && *id > 0));
            // The info and value layouts: a switch reads as booleans.
            for (_, id) in names.iter().filter(|(n, _)| n.ends_with(" Switch")) {
                let e = c.info(*id, TYPE_BOOLEAN).expect("a switch is boolean");
                assert!((e.min, e.max) == (0, 1) || e.max == 0, "{e:?}");
                assert!(c.read(&e).unwrap().iter().all(|v| *v == 0 || *v == 1));
            }
            let (v, _, _) = c.level(Target::Sink);
            assert!(v <= 100);
        }
    }
}
