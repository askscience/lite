//! What the window holds: the choices made so far, what they allow and the plan
//! they add up to. The window draws this and reports clicks and typing.

use crate::layout::{self, Gap, Sizes, Span};
use crate::plan::*;

const P: &str = "plugin.installer.account.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Region,
    Disk,
    Account,
    Profile,
    Review,
}

impl Step {
    /// The catalogue's name for the step (`plugin.installer.steps.<key>`).
    pub fn key(self) -> &'static str {
        match self {
            Step::Region => "region",
            Step::Disk => "disk",
            Step::Account => "account",
            Step::Profile => "profile",
            Step::Review => "review",
        }
    }
}

/// The account step's fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    FullName,
    Username,
    Hostname,
    Password,
    Password2,
}

#[derive(Debug, Clone, Default)]
pub struct Wizard {
    pub options: SystemOptions,
    pub hardware: HardwareInfo,
    pub disks: Vec<DiskInfo>,
    pub locale: String,
    pub keyboard: String,
    pub timezone: String,
    pub full_name: String,
    pub username: String,
    pub hostname: String,
    hostname_typed: bool,
    pub password: String,
    pub password2: String,
    pub profile: String,
    /// Path of the chosen disk.
    pub disk: Option<String>,
    pub mode: Mode,
    pub sizes: Sizes,
    /// Where the chosen free space starts.
    pub gap: Option<u64>,
    /// The partition [`Mode::Existing`] formats.
    pub root: Option<String>,
    pub root_confirmed: bool,
    /// The last page's "I understand".
    pub ack: bool,
    /// The helper's answer about the plan as it is now.
    pub checked: Option<ValidationResult>,
}

impl Wizard {
    pub fn new() -> Wizard {
        Wizard { hostname: "lite".into(), profile: PROFILE_GENERIC.into(), ..Default::default() }
    }

    /// The lists to choose from, preselected from what the live session uses
    /// (`lang`: its `LANG`, `layout`: its keyboard layouts).
    pub fn set_options(&mut self, options: SystemOptions, lang: &str, layout: &str) {
        let pick = |list: &[String], wanted: &str, fallback: &str| {
            let found = |w: &str| list.iter().find(|v| v.eq_ignore_ascii_case(w)).cloned();
            found(wanted).or_else(|| found(fallback)).unwrap_or_else(|| fallback.to_string())
        };
        let lang = crate::probe::canonical_locale(lang).unwrap_or_default();
        self.locale = pick(&options.locales, &lang, &options.default_locale);
        self.keyboard = pick(&options.keyboards, layout.split(',').next().unwrap_or(""), &options.default_keyboard);
        self.timezone = options.default_timezone.clone();
        self.options = options;
        self.touch();
    }

    /// A new reading of the machine. The choice of disk stays while that disk does.
    pub fn set_probe(&mut self, probe: ProbeResponse) {
        let before = self.disk_info().map(|d| (d.path.clone(), d.serial.clone(), d.size_bytes, d.children.clone()));
        self.hardware = probe.hardware;
        self.disks = probe.disks;
        self.profile = if self.hardware.is_t2 { PROFILE_T2 } else { PROFILE_GENERIC }.into();
        let same = before.is_some_and(|(path, serial, size, children)| self.disks.iter().any(|d| d.path == path && d.serial == serial && d.size_bytes == size && d.children == children));
        if !same {
            self.choose_defaults();
        }
        self.touch();
    }

    /// Any change makes the confirmation and the helper's check stale.
    pub fn touch(&mut self) {
        self.ack = false;
        self.checked = None;
    }

    pub fn steps(&self) -> Vec<Step> {
        let mut steps = vec![Step::Region, Step::Disk, Step::Account];
        if self.hardware.is_t2 {
            steps.push(Step::Profile);
        }
        steps.push(Step::Review);
        steps
    }

    fn live(&self) -> Option<&str> {
        self.hardware.live_medium.as_deref()
    }

    /// The disks to show: not the USB stick itself, virtual or optical drives.
    pub fn shown_disks(&self) -> Vec<&DiskInfo> {
        self.disks.iter().filter(|d| !d.reasons(Mode::Manual, self.live()).iter().any(|r| matches!(r, Reason::Live | Reason::Loop | Reason::Optical))).collect()
    }

    pub fn disk_info(&self) -> Option<&DiskInfo> {
        let path = self.disk.as_deref()?;
        self.disks.iter().find(|d| d.path == path)
    }

    /// Why the disk cannot be used in any way; empty when some way works.
    pub fn refused(&self, disk: &DiskInfo) -> Vec<Reason> {
        if [Mode::Erase, Mode::Manual, Mode::Existing].iter().any(|m| self.offers(disk, *m)) {
            return Vec::new();
        }
        let mut reasons = disk.reasons(Mode::Erase, self.live());
        if reasons.is_empty() {
            reasons = disk.reasons(Mode::Manual, self.live());
        }
        reasons
    }

    /// Whether `mode` can be chosen on `disk`.
    pub fn offers(&self, disk: &DiskInfo, mode: Mode) -> bool {
        if !disk.reasons(mode, self.live()).is_empty() {
            return false;
        }
        match mode {
            Mode::Erase => !Sizes::recommended(Sizes::usable(mode, disk, None)).specs(Sizes::usable(mode, disk, None)).is_empty(),
            Mode::Manual => disk.pttype == "gpt" && layout::largest_gap(disk).is_some(),
            Mode::Existing => disk.pttype == "gpt" && disk.usable_esp().is_some() && disk.children.iter().any(DiskInfo::root_candidate),
        }
    }

    /// The first disk and way that lose nothing; erasing only a blank disk.
    fn choose_defaults(&mut self) {
        self.disk = None;
        self.root = None;
        self.gap = None;
        self.root_confirmed = false;
        let mut ranked: Vec<&DiskInfo> = self.shown_disks();
        ranked.sort_by_key(|d| (d.removable, d.tran == "usb", std::cmp::Reverse(d.size_bytes)));
        let blank = |d: &DiskInfo| d.children.is_empty() && d.fstype.is_empty();
        let choice = ranked
            .iter()
            .find(|d| self.offers(d, Mode::Manual))
            .map(|d| (d.path.clone(), Mode::Manual))
            .or_else(|| ranked.iter().find(|d| blank(d) && self.offers(d, Mode::Erase)).map(|d| (d.path.clone(), Mode::Erase)))
            .or_else(|| ranked.iter().find(|d| self.offers(d, Mode::Existing)).map(|d| (d.path.clone(), Mode::Existing)));
        match choice {
            Some((path, mode)) => {
                self.disk = Some(path);
                self.set_mode(mode);
            }
            // Nothing is safe to preselect: the disk is shown, the way is not.
            None => {
                self.disk = ranked.iter().find(|d| self.refused(d).is_empty()).map(|d| d.path.clone());
                self.mode = Mode::Manual;
            }
        }
    }

    pub fn choose_disk(&mut self, path: &str) {
        if self.disk.as_deref() == Some(path) {
            return;
        }
        let Some(disk) = self.disks.iter().find(|d| d.path == path) else { return };
        if !self.refused(disk).is_empty() {
            return;
        }
        let mode = [Mode::Manual, Mode::Existing, Mode::Erase].into_iter().find(|m| self.offers(disk, *m)).unwrap_or(Mode::Manual);
        self.disk = Some(path.to_string());
        self.set_mode(mode);
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.root = None;
        self.root_confirmed = false;
        self.gap = None;
        if mode == Mode::Manual {
            self.gap = self.disk_info().and_then(layout::largest_gap).map(|g| g.extent.start_bytes);
        }
        if mode == Mode::Existing {
            // A blank partition loses nothing, so it may be preselected.
            self.root = self.disk_info().and_then(|d| d.children.iter().find(|p| p.root_candidate() && p.fstype.is_empty())).map(|p| p.path.clone());
        }
        self.sizes = Sizes::recommended(self.usable());
        self.touch();
    }

    pub fn gap_info(&self) -> Option<Gap> {
        let start = self.gap?;
        layout::gaps(self.disk_info()?).into_iter().find(|g| g.extent.start_bytes == start)
    }

    pub fn choose_gap(&mut self, start: u64) {
        let fits = self.disk_info().is_some_and(|d| layout::gaps(d).iter().any(|g| g.extent.start_bytes == start && g.fits));
        if fits && self.mode == Mode::Manual {
            self.gap = Some(start);
            self.sizes = Sizes::recommended(self.usable());
            self.touch();
        }
    }

    pub fn choose_root(&mut self, path: &str) {
        let ok = self.mode == Mode::Existing && self.disk_info().is_some_and(|d| d.children.iter().any(|p| p.path == path && p.root_candidate()));
        if ok && self.root.as_deref() != Some(path) {
            self.root = Some(path.to_string());
            self.root_confirmed = false;
            self.touch();
        }
    }

    pub fn root_info(&self) -> Option<&DiskInfo> {
        let path = self.root.as_deref()?;
        self.disk_info()?.children.iter().find(|p| p.path == path)
    }

    /// The chosen partition holds something that will be lost.
    pub fn root_needs_confirm(&self) -> bool {
        self.mode == Mode::Existing && self.root_info().is_some_and(|p| !p.fstype.is_empty())
    }

    pub fn set_root_confirmed(&mut self, on: bool) {
        self.root_confirmed = on;
        self.touch();
    }

    /// Room for new partitions.
    pub fn usable(&self) -> u64 {
        self.disk_info().map_or(0, |d| Sizes::usable(self.mode, d, self.gap_info()))
    }

    pub fn set_sizes(&mut self, sizes: Sizes) {
        if sizes != self.sizes {
            self.sizes = sizes;
            self.touch();
        }
    }

    pub fn now_spans(&self) -> Vec<Span> {
        self.disk_info().map(layout::now).unwrap_or_default()
    }

    pub fn after_spans(&self) -> Vec<Span> {
        self.disk_info().map(|d| layout::after(d, self.mode, self.sizes, self.gap_info(), self.root.as_deref())).unwrap_or_default()
    }

    pub fn set(&mut self, field: Field, value: &str) {
        let target = match field {
            Field::FullName => &mut self.full_name,
            Field::Username => &mut self.username,
            Field::Hostname => &mut self.hostname,
            Field::Password => &mut self.password,
            Field::Password2 => &mut self.password2,
        };
        if target == value {
            return;
        }
        *target = value.to_string();
        match field {
            Field::Hostname => self.hostname_typed = true,
            Field::Username if !self.hostname_typed => {
                let name = self.username.trim().replace('_', "-");
                let name = name.trim_matches('-');
                self.hostname = if name.is_empty() { "lite".into() } else { format!("{name}-lite") };
            }
            _ => {}
        }
        self.touch();
    }

    /// The catalogue key of what is wrong with a field.
    pub fn problem(&self, field: Field) -> Option<String> {
        let key = match field {
            Field::FullName if self.full_name.trim().is_empty() => "fullName.required",
            Field::FullName if !valid_full_name(&self.full_name) => "fullName.invalid",
            Field::Username if self.username.trim() == "root" => "username.root",
            Field::Username if !valid_username(self.username.trim()) => "username.invalid",
            Field::Hostname if !valid_hostname(self.hostname.trim()) => "hostname.invalid",
            Field::Password => match password_problem(&self.password) {
                Some(p) => return Some(format!("{P}password.{p}")),
                None => return None,
            },
            Field::Password2 if self.password2 != self.password => "password.mismatch",
            _ => return None,
        };
        Some(format!("{P}{key}"))
    }

    pub fn step_done(&self, step: Step) -> bool {
        match step {
            Step::Region => {
                let ok = |v: &str, list: &[String]| !v.is_empty() && (list.is_empty() || list.iter().any(|l| l == v));
                ok(&self.locale, &self.options.locales) && ok(&self.keyboard, &self.options.keyboards) && ok(&self.timezone, &self.options.timezones)
            }
            Step::Disk => self.disk_done(),
            Step::Account => [Field::FullName, Field::Username, Field::Hostname, Field::Password, Field::Password2].iter().all(|f| self.problem(*f).is_none()),
            Step::Profile => true,
            Step::Review => self.ack && self.checked.as_ref().is_some_and(|c| c.ok),
        }
    }

    fn disk_done(&self) -> bool {
        let Some(disk) = self.disk_info() else { return false };
        if !self.offers(disk, self.mode) {
            return false;
        }
        match self.mode {
            Mode::Existing => self.root_info().is_some_and(DiskInfo::root_candidate) && (!self.root_needs_confirm() || self.root_confirmed),
            _ => !self.sizes.specs(self.usable()).is_empty(),
        }
    }

    /// The plan the choices add up to.
    pub fn plan(&self) -> Option<InstallPlan> {
        let disk = self.disk_info()?;
        let existing = self.mode == Mode::Existing;
        let part = |p: Option<&DiskInfo>| p.map(|p| PartitionRef::of(disk, p));
        Some(InstallPlan {
            mode: self.mode,
            target: TargetDisk { path: disk.path.clone(), serial: disk.serial.clone(), model: disk.model.clone(), size_bytes: disk.size_bytes },
            target_partition: if existing { part(self.root_info()) } else { None },
            esp_partition: if existing { part(disk.usable_esp()) } else { None },
            free_extent: if self.mode == Mode::Manual { self.gap_info().map(|g| g.extent) } else { None },
            partitions: if existing { Vec::new() } else { self.sizes.specs(self.usable()) },
            profile: self.profile.clone(),
            locale: self.locale.clone(),
            keyboard: self.keyboard.clone(),
            timezone: self.timezone.clone(),
            full_name: self.full_name.trim().to_string(),
            username: self.username.trim().to_string(),
            password: self.password.clone(),
            hostname: self.hostname.trim().to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{probe, sim};

    fn wizard(machine: &str) -> Wizard {
        let mut w = Wizard::new();
        w.set_options(sim::options(), "it_IT.utf8", "it,us");
        w.set_probe(sim::machine(machine).unwrap());
        w
    }

    fn account(w: &mut Wizard) {
        w.set(Field::FullName, "Ada Lovelace");
        w.set(Field::Username, "ada");
        w.set(Field::Password, "correct-horse");
        w.set(Field::Password2, "correct-horse");
    }

    #[test]
    fn the_session_preselects_language_and_keyboard() {
        let w = wizard("pc");
        assert_eq!((w.locale.as_str(), w.keyboard.as_str()), ("it_IT.UTF-8", "it"));
        assert!(w.step_done(Step::Region));
    }

    #[test]
    fn defaults_lose_nothing() {
        let w = wizard("pc");
        assert_eq!((w.disk.as_deref(), w.mode), (Some("/dev/nvme0n1"), Mode::Manual));
        assert!(w.step_done(Step::Disk));
        assert_eq!(w.shown_disks().len(), 2, "the USB stick is hidden");
        let w = wizard("blank");
        assert_eq!((w.disk.as_deref(), w.mode), (Some("/dev/nvme0n1"), Mode::Erase));
        assert!(wizard("none").disk.is_none());
        let w = wizard("mac");
        assert_eq!(w.mode, Mode::Manual);
        assert!(!w.offers(w.disk_info().unwrap(), Mode::Erase), "macOS is never erased");
        assert_eq!(w.steps().len(), 5);
    }

    #[test]
    fn a_data_disk_is_never_preselected_for_erasing() {
        let mut w = wizard("pc");
        w.disks.retain(|d| d.path == "/dev/sda");
        w.disk = None;
        w.choose_defaults();
        assert!(w.disk.is_none() || w.mode != Mode::Erase);
    }

    #[test]
    fn every_way_makes_a_plan_the_helper_accepts() {
        for machine in ["pc", "blank", "mac"] {
            let mut w = wizard(machine);
            account(&mut w);
            let plan = w.plan().unwrap();
            let result = probe::validate(&plan, &sim::machine(machine).unwrap());
            assert!(result.ok, "{machine}: {:?}", result.errors);
        }
        let mut w = wizard("pc");
        account(&mut w);
        w.set_mode(Mode::Erase);
        assert!(probe::validate(&w.plan().unwrap(), &sim::machine("pc").unwrap()).ok);
        w.choose_disk("/dev/sda");
        assert_eq!(w.disk.as_deref(), Some("/dev/sda"));
    }

    #[test]
    fn the_hostname_follows_the_username_until_typed() {
        let mut w = Wizard::new();
        w.set(Field::Username, "ada_");
        assert_eq!(w.hostname, "ada-lite");
        w.set(Field::Hostname, "engine");
        w.set(Field::Username, "bob");
        assert_eq!(w.hostname, "engine");
        assert!(w.problem(Field::Password).unwrap().ends_with("password.short"));
    }

    #[test]
    fn a_change_withdraws_the_confirmation() {
        let mut w = wizard("pc");
        w.ack = true;
        w.set(Field::FullName, "B");
        assert!(!w.ack);
    }
}
