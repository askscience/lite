//! A download of [`lite_ai::downloads`] on a page: its row, with pause,
//! resume and cancel, and the words around it.

use lite_ai::downloads::jobs::{self, Ask, Job, Phase, State};
use lite_ai::downloads::Failure;
use lite_core::theme::{c, dim, fg};
use lite_ui::button::tool_button;
use lite_ui::canvas::fill_rrect;
use lite_ui::feedback::progress;
use lite_ui::icons::{self, IconFn};
use lite_ui::{i18n, Canvas, Text, Weight, R};

/// Where the models come from.
pub const HUB: &str = "huggingface.co, hf.co";
const ROW: f32 = 48.0;
const PAD: f32 = 14.0;
const ICON_BTN: f32 = 32.0;

fn t(key: &str) -> &'static str {
    i18n::tn("lite.settings.download", key)
}

/// What a row's buttons do.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Ctl {
    Pause,
    Resume,
    Cancel,
}

impl Ctl {
    pub fn ask(self, j: &Job) -> Ask {
        let id = j.id.clone();
        match self {
            Ctl::Pause => Ask::Pause(id),
            Ctl::Resume => Ask::Resume(id),
            Ctl::Cancel => Ask::Cancel(id),
        }
    }
}

/// Asks the process that downloads (it blocks: never on the page's thread);
/// what to say when it cannot start.
pub fn ask(a: &Ask) -> Result<(), String> {
    let r = jobs::ask(a).map_err(|_| i18n::t("common.downloadStartFailed").to_string());
    // The page is read again right after: by then the process has listened.
    std::thread::sleep(std::time::Duration::from_millis(300));
    r
}

/// Bytes, short: `4.7 GB`, `29 MB`.
pub fn size(b: u64) -> String {
    match b {
        0..=999_999_999 => format!("{} MB", b.div_ceil(1_000_000)),
        _ => format!("{:.1} GB", b as f64 / 1e9),
    }
}

/// `From huggingface.co, hf.co, checked with SHA-256`.
pub fn from(hosts: &str) -> String {
    i18n::tf("lite.settings.download.from", &[("hosts", hosts)])
}

pub fn freed(bytes: u64) -> String {
    i18n::tf("lite.settings.download.freed", &[("size", &size(bytes))])
}

/// Why it ended.
fn why(f: Failure) -> &'static str {
    match f {
        Failure::Gone => t("gone"),
        Failure::Checksum => i18n::t("settings.remote.ts.problem.checksum"),
        Failure::Disk => t("noDisk"),
        Failure::Engine => t("noRun"),
        Failure::Host => t("noHost"),
        Failure::Network | Failure::Stopped => i18n::t("common.downloadFailed"),
    }
}

/// Where it is (`1.2 GB / 5.0 GB · 34.0 MB/s · 2 min`), and whether that is bad.
fn line(j: &Job) -> (String, bool) {
    let amount = format!("{} / {}", size(j.done), size(j.total()));
    match (j.state, j.phase) {
        // What the package manager or the converter said.
        (State::Failed, _) if j.engine && j.failure == Some(Failure::Engine) && !j.detail.is_empty() => (j.detail.clone(), true),
        (State::Failed, _) => (why(j.failure.unwrap_or(Failure::Network)).to_string(), true),
        (State::Paused, _) => (format!("{} · {amount}", t("paused")), false),
        (State::Queued, _) => (format!("{} · {}", t("queued"), size(j.total())), false),
        (State::Done, _) => (size(j.total()), false),
        (_, Phase::Check) => (i18n::tf("settings.assistant.local.phaseChecking", &[("file", &j.file)]), false),
        (_, Phase::Package) => (i18n::t("settings.assistant.local.phasePackage").to_string(), false),
        (_, Phase::Convert) => (i18n::tf("settings.assistant.local.phaseConvert", &[("step", &j.file)]), false),
        (_, Phase::Unpack) => (i18n::t("lite.settings.ai.unpacking").to_string(), false),
        _ => {
            let mut s = amount;
            if j.speed > 0 {
                s += &format!(" · {:.1} MB/s", j.speed as f64 / 1e6);
            }
            if let Some(n) = j.left() {
                s += &format!(" · {}", i18n::tf("settings.assistant.local.idleMin", &[("n", &n.div_ceil(60).to_string())]));
            }
            (s, false)
        }
    }
}

/// Paints a download in a tile; returns where it ends. `hit`: the page's
/// point for a button.
#[allow(clippy::too_many_arguments)]
pub fn row<H: Copy>(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, j: &Job, hit: impl Fn(Ctl) -> H, hover: &dyn Fn(H) -> f32, hits: &mut Vec<(R, H)>) -> f32 {
    let h = ROW + 14.0;
    fill_rrect(cv, x, y, w, h, 12.0, c("panel.tile"));
    let mut buttons: Vec<(Ctl, IconFn)> = vec![(Ctl::Cancel, icons::close)];
    match j.state {
        State::Queued | State::Running => buttons.push((Ctl::Pause, icons::pause)),
        State::Paused => buttons.push((Ctl::Resume, icons::play)),
        State::Failed => buttons.push((Ctl::Resume, icons::refresh)),
        State::Done => buttons.clear(),
    }
    let (mut right, mid) = (x + w - 8.0, y + ROW / 2.0);
    for (ctl, icon) in buttons {
        let id = hit(ctl);
        let r = (right - ICON_BTN, mid - ICON_BTN / 2.0, ICON_BTN, ICON_BTN);
        tool_button(cv, r.0 + ICON_BTN / 2.0, mid, ICON_BTN, icon, fg(), hover(id));
        hits.push((r, id));
        right -= ICON_BTN + 2.0;
    }
    let (said, bad) = line(j);
    let tw = right - 6.0 - x - PAD;
    text.draw_fit(cv, &j.title, x + PAD, mid - 3.0, 13.5, Weight::Medium, c("panel.label"), tw);
    text.draw_fit(cv, &said, x + PAD, mid + 14.0, 12.0, Weight::Regular, if bad { c("danger") } else { dim() }, tw);
    progress(cv, (x + PAD, y + ROW + 1.0, w - 2.0 * PAD, 5.0), j.fraction(), !j.active());
    y + h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_says_where_it_is() {
        i18n::load(crate::APP, include_str!("../i18n/en.json"));
        let mut j = Job { items: vec![jobs::Item { want: jobs::Want { size: 5_000_000_000, ..Default::default() }, ..Default::default() }], state: State::Running, done: 1_200_000_000, speed: 34_000_000, ..Job::default() };
        assert_eq!(line(&j), ("1.2 GB / 5.0 GB · 34.0 MB/s · 2 min".into(), false));
        j.state = State::Paused;
        assert_eq!(line(&j).0, "Paused · 1.2 GB / 5.0 GB");
        j.state = State::Queued;
        assert_eq!(line(&j).0, "Queued · 5.0 GB");
        for f in [Failure::Network, Failure::Host, Failure::Gone, Failure::Checksum, Failure::Disk, Failure::Engine] {
            (j.state, j.failure) = (State::Failed, Some(f));
            let (said, bad) = line(&j);
            assert!(bad && said.len() > 10 && !said.starts_with("lite."), "{said}");
        }
        assert!(from(HUB).contains("huggingface.co") && freed(2_000_000).contains("2 MB"));
    }
}
