//! Account setup: the add-account form (LiteAura's `buildAccountForm`), the
//! Mail accounts card (`openSettings`, `renderAccountList`) and the signature
//! editor (`openSignatureEditor`).
//!
//! The form takes a provider from the core's presets (Gmail, Outlook, Yahoo,
//! iCloud, Zoho, Fastmail, Proton through its Bridge, or another provider),
//! which fills the IMAP and SMTP servers; typing an address of a known
//! provider picks it until the user picks one by hand. The provider's help
//! sits at the bottom with its links. Test connection checks the form
//! without saving it; Add account saves it and checks it (saved either way,
//! with the error, as in LiteAura). Passwords go to the core, which keeps
//! them encrypted at rest (AES-256-GCM, its key in a 0600 file next to the
//! database); the window never shows or logs them.

use lite_mail_core::api::AccountInput;
use lite_mail_core::markup;
use lite_ui::anim::Fades;
use lite_ui::app::{Pointer, BTN_LEFT};
use lite_ui::button::{tool_button, Button, ButtonKind};
use lite_ui::canvas::{clipped, fill_rect, fill_rrect};
use lite_ui::field::{self, FieldEvent, TextField};
use lite_ui::keys::{code, Key};
use lite_ui::menu::{select_button, Menu};
use lite_ui::overlay::Modal;
use lite_ui::richtext::{self, Block, Doc, Layout, Span, Style};
use lite_ui::scroll::Scroll;
use lite_ui::textarea::{TaEvent, TaStyle, TextArea};
use lite_ui::{editorial, feedback, inside, theme, Canvas, Text, Weight, R};

use crate::model::AccountInfo;
use crate::{icons, t};

/// The providers of the form: the core's presets, then any other.
pub const PROVIDERS: [&str; 8] = ["gmail", "outlook", "yahoo", "icloud", "zoho", "fastmail", "proton", "custom"];
const SECURITY: [&str; 3] = ["ssl", "starttls", "none"];

/// The help of a provider: its text and links (LiteAura's `PROVIDER_HELP`).
fn help_of(provider: &str) -> (&'static str, Vec<(&'static str, &'static str)>) {
    match provider {
        "gmail" => (
            "plugin.mail.provider.gmail.text",
            vec![
                ("plugin.mail.provider.gmail.imapLabel", "https://support.google.com/mail/answer/7126229"),
                ("plugin.mail.provider.gmail.appPasswordLabel", "https://myaccount.google.com/apppasswords"),
            ],
        ),
        "outlook" => (
            "plugin.mail.provider.outlook.text",
            vec![("plugin.mail.provider.outlook.settingsLabel", "https://support.microsoft.com/en-us/office/pop-imap-and-smtp-settings-for-outlook-com-d088b986-291d-42b8-9564-9c414e2aa040")],
        ),
        "yahoo" => ("plugin.mail.provider.yahoo.text", vec![("plugin.mail.provider.yahoo.appPasswordsLabel", "https://help.yahoo.com/kb/SLN4075.html")]),
        "icloud" => ("plugin.mail.provider.icloud.text", vec![("plugin.mail.provider.icloud.appPasswordsLabel", "https://support.apple.com/en-us/102525")]),
        "zoho" => ("plugin.mail.provider.zoho.text", vec![("plugin.mail.provider.zoho.settingsLabel", "https://www.zoho.com/mail/help/zoho-mail-apps.html")]),
        "fastmail" => ("plugin.mail.provider.fastmail.text", vec![("plugin.mail.provider.fastmail.settingsLabel", "https://www.fastmail.com/help/technical/smtp.html")]),
        "proton" => ("plugin.mail.provider.proton.text", vec![("plugin.mail.provider.proton.bridgeLabel", "https://proton.me/support/mail-bridge")]),
        _ => ("plugin.mail.provider.custom.text", Vec::new()),
    }
}

/// The provider an address belongs to, when its domain is a known one.
pub fn provider_for_email(email: &str) -> Option<&'static str> {
    let domain = email.rsplit_once('@')?.1.trim().to_ascii_lowercase();
    let p = match domain.as_str() {
        "gmail.com" | "googlemail.com" => "gmail",
        "outlook.com" | "hotmail.com" | "live.com" | "msn.com" | "outlook.it" | "hotmail.it" | "live.it" => "outlook",
        "icloud.com" | "me.com" | "mac.com" => "icloud",
        "zoho.com" | "zohomail.com" | "zoho.eu" => "zoho",
        "fastmail.com" | "fastmail.fm" => "fastmail",
        "proton.me" | "protonmail.com" | "pm.me" => "proton",
        d if d.starts_with("yahoo.") || d == "ymail.com" => "yahoo",
        _ => return None,
    };
    Some(p)
}

fn provider_label(p: &str) -> String {
    match lite_mail_core::mail::preset_for(p) {
        Some(pr) => pr.label.to_string(),
        None => t("plugin.mail.form.providerOther").to_string(),
    }
}

/// The form's controls.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum FPart {
    Provider,
    Email,
    Username,
    Password,
    ImapHost,
    ImapPort,
    ImapSec,
    SmtpHost,
    SmtpPort,
    SmtpSec,
    Test,
    Add,
    Help,
}

const TEXT_PARTS: [FPart; 7] = [FPart::Email, FPart::Username, FPart::Password, FPart::ImapHost, FPart::ImapPort, FPart::SmtpHost, FPart::SmtpPort];

/// What a form input asks of the app.
#[derive(Clone, Debug, PartialEq)]
pub enum FEvent {
    None,
    Repaint,
    Test,
    Add,
    Open(String),
}

pub struct AccountForm {
    pub onboarding: bool,
    pub provider: usize,
    /// The provider was picked by hand: typing an address no longer changes it.
    picked: bool,
    pub email: TextField,
    pub username: TextField,
    pub password: TextField,
    pub imap_host: TextField,
    pub imap_port: TextField,
    pub imap_sec: usize,
    pub smtp_host: TextField,
    pub smtp_port: TextField,
    pub smtp_sec: usize,
    pub status: String,
    pub busy: bool,
    pub focus: Option<FPart>,
    help: Doc,
    help_lay: Layout,
    help_r: R,
    /// Controls and section titles, in content coordinates.
    parts: Vec<(R, FPart)>,
    labels: Vec<(f32, f32, String, bool)>,
    status_y: f32,
    pub height: f32,
    width: f32,
    /// An open drop-down (in window coordinates) and what it chooses.
    pub select: Option<(FPart, Menu)>,
    pub fx: Fades<FPart>,
}

fn digits(c: char) -> bool {
    c.is_ascii_digit()
}

impl AccountForm {
    pub fn new(onboarding: bool) -> AccountForm {
        let port = |p: &str| {
            let mut f = TextField::new(p);
            f.allow = Some(digits);
            f.max_len = 5;
            f
        };
        let mut password = TextField::new("");
        password.secret = true;
        let mut f = AccountForm {
            onboarding,
            provider: 0,
            picked: false,
            email: TextField::new(""),
            username: TextField::new(""),
            password,
            imap_host: TextField::new(""),
            imap_port: port("993"),
            imap_sec: 0,
            smtp_host: TextField::new(""),
            smtp_port: port("465"),
            smtp_sec: 0,
            status: String::new(),
            busy: false,
            focus: None,
            help: Doc::default(),
            help_lay: Layout::default(),
            help_r: (0.0, 0.0, 0.0, 0.0),
            parts: Vec::new(),
            labels: Vec::new(),
            status_y: 0.0,
            height: 0.0,
            width: 0.0,
            select: None,
            fx: Fades::default(),
        };
        f.set_provider(0);
        f
    }

    /// Picks provider `i`: its servers fill the server fields.
    fn set_provider(&mut self, i: usize) {
        self.provider = i.min(PROVIDERS.len() - 1);
        let p = PROVIDERS[self.provider];
        if let Some(pr) = lite_mail_core::mail::preset_for(p) {
            self.imap_host.set(pr.imap_host);
            self.imap_port.set(&pr.imap_port.to_string());
            self.imap_sec = SECURITY.iter().position(|s| *s == pr.imap_security).unwrap_or(0);
            self.smtp_host.set(pr.smtp_host);
            self.smtp_port.set(&pr.smtp_port.to_string());
            self.smtp_sec = SECURITY.iter().position(|s| *s == pr.smtp_security).unwrap_or(0);
        } else {
            self.imap_host.set("");
            self.smtp_host.set("");
        }
        let (text, links) = help_of(p);
        let mut doc = Doc::default();
        let mut spans = vec![Span::new(format!("{}: ", provider_label(p)), Style { bold: true, ..Style::default() }), Span::plain(format!("{} ", t(text)))];
        for (label, href) in links {
            let l = doc.link(href);
            spans.push(Span::new(t(label), Style { link: Some(l), ..Style::default() }));
            spans.push(Span::plain(" "));
        }
        doc.push(Block::para(spans));
        self.help = doc;
        self.width = 0.0;
    }

    fn field(&self, p: FPart) -> Option<&TextField> {
        Some(match p {
            FPart::Email => &self.email,
            FPart::Username => &self.username,
            FPart::Password => &self.password,
            FPart::ImapHost => &self.imap_host,
            FPart::ImapPort => &self.imap_port,
            FPart::SmtpHost => &self.smtp_host,
            FPart::SmtpPort => &self.smtp_port,
            _ => return None,
        })
    }

    fn field_mut(&mut self, p: FPart) -> Option<&mut TextField> {
        Some(match p {
            FPart::Email => &mut self.email,
            FPart::Username => &mut self.username,
            FPart::Password => &mut self.password,
            FPart::ImapHost => &mut self.imap_host,
            FPart::ImapPort => &mut self.imap_port,
            FPart::SmtpHost => &mut self.smtp_host,
            FPart::SmtpPort => &mut self.smtp_port,
            _ => return None,
        })
    }

    /// The width the form was laid out for.
    pub fn width(&self) -> f32 {
        self.width
    }

    pub fn set_focus(&mut self, p: Option<FPart>) {
        for k in TEXT_PARTS {
            let on = Some(k) == p;
            if let Some(f) = self.field_mut(k) {
                f.focused = on;
            }
        }
        self.focus = p;
    }

    /// What the core's account setup takes.
    pub fn input(&self) -> AccountInput {
        let opt = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        AccountInput {
            label: None,
            email: self.email.text().trim().to_string(),
            provider: Some(PROVIDERS[self.provider].to_string()),
            imap_host: opt(self.imap_host.text()),
            imap_port: self.imap_port.text().parse().ok(),
            imap_security: Some(SECURITY[self.imap_sec].to_string()),
            smtp_host: opt(self.smtp_host.text()),
            smtp_port: self.smtp_port.text().parse().ok(),
            smtp_security: Some(SECURITY[self.smtp_sec].to_string()),
            username: opt(self.username.text()),
            password: self.password.text().to_string(),
        }
    }

    /// Lays the form out `w` wide (content coordinates from the top left).
    pub fn layout(&mut self, text: &Text, w: f32) {
        let mut parts = Vec::new();
        let mut labels = Vec::new();
        let mut y = 0.0;
        let title = t(if self.onboarding { "plugin.mail.form.addFirst" } else { "plugin.mail.form.addAnother" });
        labels.push((0.0, y + 16.0, title.to_string(), true));
        y += 30.0;
        let label_h = field::LABEL_H + field::LABEL_GAP;
        let fh = field::CONTROL_H;
        let section = |y: &mut f32, key: &'static str, labels: &mut Vec<(f32, f32, String, bool)>| {
            *y += 6.0;
            labels.push((0.0, *y + 11.0, t_upper(key), false));
            *y += 22.0;
        };
        section(&mut y, "plugin.mail.form.section.account", &mut labels);
        let two = w >= 440.0;
        let col = if two { ((w - 12.0) / 2.0).floor() } else { w };
        let grid = [
            (FPart::Provider, "plugin.mail.form.provider"),
            (FPart::Email, "plugin.mail.form.email"),
            (FPart::Username, "plugin.mail.form.username"),
            (FPart::Password, "plugin.mail.form.password"),
        ];
        for (i, (p, key)) in grid.iter().enumerate() {
            let x = if two && i % 2 == 1 { col + 12.0 } else { 0.0 };
            labels.push((x, y + field::LABEL_SIZE, t(key).to_string(), false));
            parts.push(((x, y + label_h, col, fh), *p));
            if !two || i % 2 == 1 {
                y += label_h + fh + 12.0;
            }
        }
        for (sec, host, port, secp, host_key) in [
            ("plugin.mail.form.section.imap", FPart::ImapHost, FPart::ImapPort, FPart::ImapSec, "plugin.mail.form.imapServer"),
            ("plugin.mail.form.section.smtp", FPart::SmtpHost, FPart::SmtpPort, FPart::SmtpSec, "plugin.mail.form.smtpServer"),
        ] {
            section(&mut y, sec, &mut labels);
            if w >= 380.0 {
                let (pw, sw) = (76.0, 112.0);
                let hw = w - pw - sw - 24.0;
                labels.push((0.0, y + field::LABEL_SIZE, t(host_key).to_string(), false));
                labels.push((hw + 12.0, y + field::LABEL_SIZE, t("plugin.mail.form.port").to_string(), false));
                labels.push((hw + pw + 24.0, y + field::LABEL_SIZE, t("plugin.mail.form.security").to_string(), false));
                parts.push(((0.0, y + label_h, hw, fh), host));
                parts.push(((hw + 12.0, y + label_h, pw, fh), port));
                parts.push(((hw + pw + 24.0, y + label_h, sw, fh), secp));
                y += label_h + fh + 12.0;
            } else {
                for (p, key) in [(host, host_key), (port, "plugin.mail.form.port"), (secp, "plugin.mail.form.security")] {
                    labels.push((0.0, y + field::LABEL_SIZE, t(key).to_string(), false));
                    parts.push(((0.0, y + label_h, w, fh), p));
                    y += label_h + fh + 12.0;
                }
            }
        }
        // The provider's help.
        y += 4.0;
        let inner = w - 24.0 - 26.0;
        self.help_lay = richtext::layout(&self.help, 12.5, inner.max(80.0), text);
        let hh = self.help_lay.height + 24.0;
        self.help_r = (0.0, y, w, hh);
        parts.push((self.help_r, FPart::Help));
        y += hh + 14.0;
        let test = Button::new(t("plugin.mail.form.testConnection"), ButtonKind::Ghost).icon(icons::refresh).size(13.0);
        let add = Button::new(t("plugin.mail.form.addAccount"), ButtonKind::Primary).icon(icons::plus).size(13.0);
        let (tw, aw) = (test.width(text), add.width(text));
        if w >= tw + aw + 140.0 {
            parts.push(((w - aw, y, aw, 34.0), FPart::Add));
            parts.push(((w - aw - 8.0 - tw, y, tw, 34.0), FPart::Test));
            self.status_y = y + 17.0;
            y += 34.0;
        } else {
            self.status_y = y + 10.0;
            y += 24.0;
            parts.push(((w - aw, y, aw, 34.0), FPart::Add));
            parts.push(((w - aw - 8.0 - tw, y, tw, 34.0), FPart::Test));
            y += 34.0;
        }
        self.parts = parts;
        self.labels = labels;
        self.height = y + 4.0;
        self.width = w;
    }

    pub fn rect(&self, p: FPart) -> Option<R> {
        self.parts.iter().find(|(_, x)| *x == p).map(|(r, _)| *r)
    }

    fn part_at(&self, x: f32, y: f32) -> Option<FPart> {
        self.parts.iter().rev().find(|(r, _)| inside(*r, x, y)).map(|(_, p)| *p)
    }

    /// Pointer motion at content point (`x`, `y`) (window point for an open
    /// drop-down: `wx`, `wy`). True when something must repaint.
    pub fn hover(&mut self, x: f32, y: f32, wx: f32, wy: f32) -> bool {
        if let Some((_, m)) = &self.select {
            let _ = m.contains(wx, wy);
            return false;
        }
        let p = self.part_at(x, y).filter(|p| matches!(p, FPart::Test | FPart::Add | FPart::Provider | FPart::ImapSec | FPart::SmtpSec));
        !self.fx.hover(p).is_empty()
    }

    /// A press at content point (`x`, `y`); `origin` is where the content's
    /// top left is in the window (drop-downs open in window coordinates).
    pub fn press(&mut self, text: &Text, x: f32, y: f32, origin: (f32, f32), win: (f32, f32)) -> FEvent {
        let (wx, wy) = (x + origin.0, y + origin.1);
        if let Some((which, m)) = self.select.take() {
            if m.contains(wx, wy) {
                let row = (0..m.items.len()).find(|&i| m.row_rect(i).is_some_and(|r| inside(r, wx, wy)));
                if let Some(i) = row {
                    match which {
                        FPart::Provider => {
                            self.picked = true;
                            self.set_provider(i);
                            self.layout(text, self.width);
                        }
                        FPart::ImapSec => self.imap_sec = i,
                        FPart::SmtpSec => self.smtp_sec = i,
                        _ => {}
                    }
                } else {
                    self.select = Some((which, m));
                }
            }
            return FEvent::Repaint;
        }
        let Some(p) = self.part_at(x, y) else {
            self.set_focus(None);
            return FEvent::Repaint;
        };
        if self.busy && matches!(p, FPart::Test | FPart::Add) {
            return FEvent::None;
        }
        match p {
            FPart::Test => FEvent::Test,
            FPart::Add => FEvent::Add,
            FPart::Help => {
                let r = self.help_r;
                match richtext::hit(&self.help_lay, x - r.0 - 38.0, y - r.1 - 12.0) {
                    Some(richtext::Hit::Link(i)) => self.help.links.get(i as usize).map(|u| FEvent::Open(u.clone())).unwrap_or(FEvent::None),
                    _ => FEvent::None,
                }
            }
            FPart::Provider | FPart::ImapSec | FPart::SmtpSec => {
                self.set_focus(None);
                let r = self.rect(p).unwrap_or_default();
                let anchor = (r.0 + origin.0, r.1 + origin.1, r.2, r.3);
                let (items, sel): (Vec<String>, usize) = match p {
                    FPart::Provider => (PROVIDERS.iter().map(|p| provider_label(p)).collect(), self.provider),
                    FPart::ImapSec => (SECURITY.iter().map(|s| s.to_string()).collect(), self.imap_sec),
                    _ => (SECURITY.iter().map(|s| s.to_string()).collect(), self.smtp_sec),
                };
                self.select = Some((p, Menu::open(text, &items, Some(sel), anchor, win)));
                FEvent::Repaint
            }
            p => {
                self.set_focus(Some(p));
                let r = self.rect(p).unwrap_or_default();
                if let Some(f) = self.field_mut(p) {
                    f.click(text, r, x, 13.5);
                }
                FEvent::Repaint
            }
        }
    }

    pub fn key(&mut self, text: &Text, k: Key) -> FEvent {
        if let Some((which, m)) = &mut self.select {
            match k.code {
                code::ESC => self.select = None,
                code::DOWN => m.selected = Some(m.selected.map(|s| (s + 1).min(m.items.len() - 1)).unwrap_or(0)),
                code::UP => m.selected = Some(m.selected.map(|s| s.saturating_sub(1)).unwrap_or(0)),
                code::ENTER => {
                    let (which, i) = (*which, m.selected.unwrap_or(0));
                    self.select = None;
                    match which {
                        FPart::Provider => {
                            self.picked = true;
                            self.set_provider(i);
                            self.layout(text, self.width);
                        }
                        FPart::ImapSec => self.imap_sec = i,
                        _ => self.smtp_sec = i,
                    }
                }
                _ => {}
            }
            return FEvent::Repaint;
        }
        if k.code == code::TAB {
            let cur = self.focus.and_then(|f| TEXT_PARTS.iter().position(|p| *p == f));
            let n = TEXT_PARTS.len();
            let next = match cur {
                Some(c) if k.shift => (c + n - 1) % n,
                Some(c) => (c + 1) % n,
                None => 0,
            };
            self.set_focus(Some(TEXT_PARTS[next]));
            return FEvent::Repaint;
        }
        let Some(p) = self.focus else { return FEvent::None };
        let Some(f) = self.field_mut(p) else { return FEvent::None };
        match f.key(k) {
            FieldEvent::Changed => {
                if p == FPart::Email && !self.picked {
                    let found = provider_for_email(self.email.text()).and_then(|pr| PROVIDERS.iter().position(|x| *x == pr));
                    if let Some(i) = found.filter(|i| *i != self.provider) {
                        self.set_provider(i);
                        self.layout(text, self.width);
                    }
                }
                FEvent::Repaint
            }
            FieldEvent::Moved => FEvent::Repaint,
            FieldEvent::Submit => FEvent::Add,
            FieldEvent::Ignored => FEvent::None,
        }
    }

    pub fn paste(&mut self, s: &str) -> bool {
        let line = s.replace(['\n', '\r'], "");
        match self.focus.and_then(|p| self.field_mut(p)) {
            Some(f) => f.insert(line.trim()),
            None => false,
        }
    }

    /// Paints the form with its content's top left at `o`.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, o: (f32, f32)) {
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        for (x, y, s, title) in &self.labels {
            if *title {
                text.draw_fit(cv, s, o.0 + x, (o.1 + y).round(), 15.0, Weight::Medium, fg, self.width);
            } else if s.chars().all(|c| !c.is_lowercase()) {
                editorial::eyebrow(cv, text, o.0 + x, (o.1 + y).round(), s, None);
            } else {
                text.draw_fit(cv, s, o.0 + x, (o.1 + y).round(), field::LABEL_SIZE, Weight::Medium, fg, self.width - x);
            }
        }
        for (r, p) in &self.parts {
            let r = (o.0 + r.0, o.1 + r.1, r.2, r.3);
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            let hv = self.fx.get(*p);
            match p {
                FPart::Provider => {
                    let open = matches!(self.select, Some((FPart::Provider, _)));
                    let c = select_button(cv, text, r, &provider_label(PROVIDERS[self.provider]), hv, open);
                    lite_ui::icons::chevron_down(cv, c.0, c.1, 14.0, muted);
                }
                FPart::ImapSec | FPart::SmtpSec => {
                    let i = if *p == FPart::ImapSec { self.imap_sec } else { self.smtp_sec };
                    let open = matches!(&self.select, Some((x, _)) if x == p);
                    let c = select_button(cv, text, r, SECURITY[i], hv, open);
                    lite_ui::icons::chevron_down(cv, c.0, c.1, 14.0, muted);
                }
                FPart::Test => Button::new(t("plugin.mail.form.testConnection"), ButtonKind::Ghost).icon(icons::refresh).size(13.0).disabled(self.busy).paint(cv, text, r, hv),
                FPart::Add => Button::new(t("plugin.mail.form.addAccount"), ButtonKind::Primary).icon(icons::plus).size(13.0).disabled(self.busy).paint(cv, text, r, hv),
                FPart::Help => {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, 10.0, th.color("control.search"));
                    icons::info(cv, r.0 + 22.0, r.1 + 21.0, 16.0, muted);
                    let colors = richtext::Colors::current();
                    richtext::paint(cv, text, &self.help_lay, (r.0 + 38.0, r.1 + 12.0), &colors, |_, _, _| false);
                }
                p => {
                    let ph = match p {
                        FPart::Email => t("plugin.mail.form.emailPlaceholder"),
                        FPart::Username => t("plugin.mail.form.usernamePlaceholder"),
                        FPart::Password => t("plugin.mail.form.passwordPlaceholder"),
                        FPart::ImapHost => t("plugin.mail.form.imapHostPlaceholder"),
                        FPart::SmtpHost => t("plugin.mail.form.smtpHostPlaceholder"),
                        _ => "",
                    };
                    if let Some(f) = self.field(*p) {
                        f.paint(cv, text, r, 13.5, ph);
                    }
                }
            }
        }
        if !self.status.is_empty() {
            let room = self.rect(FPart::Test).map(|r| r.0 - 12.0).unwrap_or(self.width).max(60.0);
            let room = if self.status_y < self.rect(FPart::Test).map(|r| r.1).unwrap_or(0.0) { self.width } else { room };
            text.draw_fit(cv, &self.status, o.0, (o.1 + self.status_y + 12.5 * 0.36).round(), 12.5, Weight::Regular, muted, room);
        }
    }

    /// Paints an open drop-down (last, above everything).
    pub fn paint_select(&self, cv: &mut Canvas, text: &mut Text) {
        if let Some((_, m)) = &self.select {
            let accent = theme::current().color("palette.accent");
            m.paint(cv, text, |_| 0.0, |cv, x, y| {
                lite_ui::icons::check(cv, x, y, 14.0, accent);
            });
        }
    }
}

fn t_upper(key: &'static str) -> String {
    t(key).to_uppercase()
}

// ---------- The Mail accounts card ----------

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MHit {
    Test(u16),
    Signature(u16),
    Remove(u16),
    Done,
    Close,
    Form,
}

/// What the accounts card asks of the app.
#[derive(Clone, Debug, PartialEq)]
pub enum MEvent {
    None,
    Repaint,
    Close,
    Test(String),
    Signature(String),
    Remove(String),
    Form(FEvent),
}

const ACC_ROW: f32 = 56.0;

pub struct Manager {
    pub accounts: Vec<AccountInfo>,
    /// An account being tested shows it in its badge.
    pub testing: Option<String>,
    pub form: AccountForm,
    modal: Modal,
    scroll: Scroll,
    head_h: f32,
    rows_y: f32,
    form_y: f32,
    done_r: R,
    rows: Vec<(R, MHit)>,
    pub fx: Fades<MHit>,
    win: (f32, f32),
}

impl Manager {
    pub fn new(accounts: Vec<AccountInfo>) -> Manager {
        Manager {
            accounts,
            testing: None,
            form: AccountForm::new(false),
            modal: Modal::place((0.0, 0.0), true, 0.0),
            scroll: Scroll::default(),
            head_h: 0.0,
            rows_y: 0.0,
            form_y: 0.0,
            done_r: (0.0, 0.0, 0.0, 0.0),
            rows: Vec::new(),
            fx: Fades::default(),
            win: (0.0, 0.0),
        }
    }

    pub fn layout(&mut self, text: &Text, w: f32, h: f32) {
        self.win = (w, h);
        let bw = Modal::body_width(w, true);
        self.form.layout(text, bw);
        self.head_h = 18.0 + 22.0 + 12.0;
        self.rows_y = self.head_h;
        let n = self.accounts.len().max(1);
        let rows_h = n as f32 * ACC_ROW + 8.0;
        self.form_y = self.rows_y + rows_h + 16.0;
        let content = self.form_y + self.form.height + 20.0 + 36.0;
        self.modal = Modal::place((w, h), true, content);
        self.scroll.layout(content, self.modal.body.3);
        let b = self.modal.body;
        let mut rows = Vec::new();
        for i in 0..self.accounts.len() {
            let y = self.rows_y + i as f32 * ACC_ROW;
            let right = b.2;
            rows.push(((right - 32.0, y + 12.0, 32.0, 32.0), MHit::Remove(i as u16)));
            rows.push(((right - 68.0, y + 12.0, 32.0, 32.0), MHit::Signature(i as u16)));
            let tw = Button::new(t("plugin.mail.settings.test"), ButtonKind::Ghost).icon(icons::refresh).size(13.0).width(text);
            rows.push(((right - 76.0 - tw, y + 12.0, tw, 32.0), MHit::Test(i as u16)));
        }
        self.rows = rows;
        let dw = Button::new(t("plugin.mail.settings.done"), ButtonKind::Primary).icon(icons::check).width(text);
        self.done_r = (b.2 - dw, content - 36.0, dw, 36.0);
    }

    fn origin(&self) -> (f32, f32) {
        let b = self.modal.body;
        (b.0, b.1 - self.scroll.offset())
    }

    fn hit(&self, x: f32, y: f32) -> Option<MHit> {
        if inside(self.modal.close, x, y) {
            return Some(MHit::Close);
        }
        let b = self.modal.body;
        if !inside(b, x, y) {
            return None;
        }
        let (ox, oy) = self.origin();
        let (cx, cy) = (x - ox, y - oy);
        if inside(self.done_r, cx, cy) {
            return Some(MHit::Done);
        }
        if let Some((_, h)) = self.rows.iter().find(|(r, _)| inside(*r, cx, cy)) {
            return Some(*h);
        }
        (cy >= self.form_y).then_some(MHit::Form)
    }

    pub fn running(&mut self) -> bool {
        let a = !self.fx.running().is_empty();
        let b = !self.form.fx.running().is_empty();
        a || b || self.scroll.running()
    }

    pub fn pointer(&mut self, text: &Text, ev: Pointer) -> MEvent {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                let h = self.hit(x, y);
                let a = !self.fx.hover(h.filter(|h| *h != MHit::Form)).is_empty();
                let (ox, oy) = self.origin();
                let b = h == Some(MHit::Form) && self.form.hover(x - ox, y - oy - self.form_y, x, y);
                if a || b {
                    MEvent::Repaint
                } else {
                    MEvent::None
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => {
                if self.form.select.is_some() {
                    let (ox, oy) = self.origin();
                    let o = (ox, oy + self.form_y);
                    return MEvent::Form(self.form.press(text, x - o.0, y - o.1, o, self.win));
                }
                match self.hit(x, y) {
                    Some(MHit::Close) | Some(MHit::Done) => MEvent::Close,
                    Some(MHit::Test(i)) => self.accounts.get(i as usize).map(|a| MEvent::Test(a.id.clone())).unwrap_or(MEvent::None),
                    Some(MHit::Signature(i)) => self.accounts.get(i as usize).map(|a| MEvent::Signature(a.id.clone())).unwrap_or(MEvent::None),
                    Some(MHit::Remove(i)) => self.accounts.get(i as usize).map(|a| MEvent::Remove(a.id.clone())).unwrap_or(MEvent::None),
                    Some(MHit::Form) => {
                        let (ox, oy) = self.origin();
                        let o = (ox, oy + self.form_y);
                        MEvent::Form(self.form.press(text, x - o.0, y - o.1, o, self.win))
                    }
                    None => {
                        self.form.set_focus(None);
                        if inside(self.modal.card, x, y) {
                            MEvent::Repaint
                        } else {
                            MEvent::None
                        }
                    }
                }
            }
            Pointer::Scroll { dy } => {
                if self.form.select.is_some() {
                    return MEvent::None;
                }
                if self.scroll.by(dy) {
                    MEvent::Repaint
                } else {
                    MEvent::None
                }
            }
            _ => MEvent::None,
        }
    }

    pub fn key(&mut self, text: &Text, k: Key) -> MEvent {
        if k.code == code::ESC && self.form.select.is_none() {
            return MEvent::Close;
        }
        MEvent::Form(self.form.key(text, k))
    }

    pub fn paint(&self, cv: &mut Canvas, text: &mut Text) {
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        self.modal.paint(cv, text, self.win, t("plugin.mail.settings.title"), self.fx.get(MHit::Close));
        let b = self.modal.body;
        let (ox, oy) = self.origin();
        clipped(cv, b, |cv| {
            editorial::eyebrow(cv, text, ox, (oy + 11.0).round(), &t("plugin.mail.settings.kicker").to_uppercase(), None);
            text.draw_fit(cv, t("plugin.mail.settings.subtitle"), ox, (oy + 36.0).round(), 13.0, Weight::Regular, muted, b.2);
            if self.accounts.is_empty() {
                text.draw(cv, t("plugin.mail.settings.noAccounts"), ox, (oy + self.rows_y + 28.0).round(), 13.0, Weight::Regular, muted);
            }
            for (i, a) in self.accounts.iter().enumerate() {
                let y = oy + self.rows_y + i as f32 * ACC_ROW;
                if i > 0 {
                    fill_rect(cv, ox, y, b.2, 1.0, th.color("control.separator"));
                }
                fill_rrect(cv, ox, y + 12.0, 32.0, 32.0, 9.0, th.color("control.search"));
                icons::mail(cv, ox + 16.0, y + 28.0, 16.0, muted);
                let test_x = self.rows.iter().find(|(_, h)| *h == MHit::Test(i as u16)).map(|(r, _)| r.0).unwrap_or(b.2);
                let badge = if self.testing.as_deref() == Some(a.id.as_str()) {
                    t("plugin.mail.status.testing")
                } else if a.verified {
                    t("plugin.mail.status.connected")
                } else if !a.last_error.is_empty() {
                    t("plugin.mail.status.failed")
                } else {
                    t("plugin.mail.status.notTested")
                };
                let tone = if a.verified { feedback::Tone::Accent } else if a.last_error.is_empty() { feedback::Tone::Neutral } else { feedback::Tone::Danger };
                let bw = feedback::badge_width(text, badge);
                feedback::badge(cv, text, ox + test_x - 8.0, y + 28.0, badge, tone);
                let room = (test_x - 8.0 - bw - 8.0 - 44.0).max(40.0);
                text.draw_fit(cv, a.name(), ox + 44.0, (y + 24.0).round(), 13.5, Weight::Medium, fg, room);
                text.draw_fit(cv, &a.email, ox + 44.0, (y + 41.0).round(), 12.0, Weight::Regular, muted, room);
            }
            for (r, h) in &self.rows {
                let r = (ox + r.0, oy + r.1, r.2, r.3);
                let hv = self.fx.get(*h);
                match h {
                    MHit::Test(_) => Button::new(t("plugin.mail.settings.test"), ButtonKind::Ghost).icon(icons::refresh).size(13.0).disabled(self.testing.is_some()).paint(cv, text, r, hv),
                    MHit::Signature(_) => tool_button(cv, r.0 + 16.0, r.1 + 16.0, 32.0, icons::pencil, muted, hv),
                    MHit::Remove(_) => tool_button(cv, r.0 + 16.0, r.1 + 16.0, 32.0, icons::trash, th.color("palette.danger"), hv),
                    _ => {}
                }
            }
            fill_rect(cv, ox, oy + self.form_y - 8.0, b.2, 1.0, th.color("control.separator"));
            self.form.paint(cv, text, (ox, oy + self.form_y));
            let d = self.done_r;
            Button::new(t("plugin.mail.settings.done"), ButtonKind::Primary).icon(icons::check).paint(cv, text, (ox + d.0, oy + d.1, d.2, d.3), self.fx.get(MHit::Done));
            let _ = accent;
        });
        if self.scroll.scrolls() {
            self.scroll.paint_bar(cv, (b.0, b.1, b.2 + 14.0, b.3));
        }
        self.form.paint_select(cv, text);
    }
}

// ---------- The signature editor ----------

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SHit {
    Bold,
    Italic,
    Underline,
    Link,
    Clear,
    Save,
    Close,
    Text,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SEvent {
    None,
    Repaint,
    Close,
    Save,
    Link,
    Paste,
    Copy(String),
}

pub struct Signature {
    pub account_id: String,
    pub email: String,
    pub editor: TextArea,
    pub saving: bool,
    modal: Modal,
    tools: Vec<(R, SHit)>,
    save_r: R,
    pub fx: Fades<SHit>,
    win: (f32, f32),
}

impl Signature {
    pub fn new(text: &Text, a: &AccountInfo) -> Signature {
        let mut editor = TextArea::new(TaStyle::field(14.0));
        editor.max_len = 20_000;
        let start = if a.signature_html.trim().is_empty() { a.signature_text.clone() } else { markup::from_html(&a.signature_html) };
        editor.set_text(&start, text);
        editor.focused = true;
        Signature {
            account_id: a.id.clone(),
            email: a.email.clone(),
            editor,
            saving: false,
            modal: Modal::place((0.0, 0.0), true, 0.0),
            tools: Vec::new(),
            save_r: (0.0, 0.0, 0.0, 0.0),
            fx: Fades::default(),
            win: (0.0, 0.0),
        }
    }

    /// The signature's plain text and HTML (empty when blank).
    pub fn values(&self) -> (String, String) {
        let src = self.editor.text();
        let plain = markup::to_plain(&src).trim().to_string();
        let html = if plain.is_empty() { String::new() } else { markup::to_html(&src) };
        (plain, html)
    }

    pub fn layout(&mut self, text: &Text, w: f32, h: f32) {
        self.win = (w, h);
        let content = 30.0 + 8.0 + 160.0 + 16.0 + 36.0;
        self.modal = Modal::place((w, h), true, content);
        let b = self.modal.body;
        self.tools = [SHit::Bold, SHit::Italic, SHit::Underline, SHit::Link, SHit::Clear].iter().enumerate().map(|(i, s)| ((b.0 + i as f32 * 32.0, b.1, 30.0, 30.0), *s)).collect();
        let eh = (b.3 - 38.0 - 52.0).max(60.0);
        self.editor.set_rect((b.0, b.1 + 38.0, b.2, eh), text);
        let sw = Button::new(t("plugin.mail.settings.save"), ButtonKind::Primary).icon(icons::check).width(text);
        self.save_r = (b.0 + b.2 - sw, b.1 + 38.0 + eh + 16.0, sw, 36.0);
    }

    fn hit(&self, x: f32, y: f32) -> Option<SHit> {
        if inside(self.modal.close, x, y) {
            return Some(SHit::Close);
        }
        if inside(self.save_r, x, y) {
            return Some(SHit::Save);
        }
        if let Some((_, h)) = self.tools.iter().find(|(r, _)| inside(*r, x, y)) {
            return Some(*h);
        }
        inside(self.editor.rect(), x, y).then_some(SHit::Text)
    }

    fn format(&mut self, text: &Text, marker: &str) -> SEvent {
        let value = self.editor.text();
        let sel = self.editor.selection_offsets();
        let (next, s) = if marker.is_empty() { markup::clear(&value, sel) } else { markup::toggle_inline(&value, sel, marker) };
        self.editor.apply(&next, s, text);
        SEvent::Repaint
    }

    pub fn link(&mut self, text: &Text, url: &str) {
        let value = self.editor.text();
        if let Some((next, s)) = markup::link(&value, self.editor.selection_offsets(), url) {
            self.editor.apply(&next, s, text);
        }
    }

    pub fn running(&mut self) -> bool {
        !self.fx.running().is_empty() || self.editor.dragging() || self.editor.scrolling()
    }

    pub fn pointer(&mut self, text: &Text, ev: Pointer, shift: bool) -> SEvent {
        match ev {
            Pointer::Enter { x, y } | Pointer::Motion { x, y } => {
                if self.editor.dragging() {
                    return if self.editor.drag(x, y, text) { SEvent::Repaint } else { SEvent::None };
                }
                let h = self.hit(x, y).filter(|h| *h != SHit::Text);
                if self.fx.hover(h).is_empty() {
                    SEvent::None
                } else {
                    SEvent::Repaint
                }
            }
            Pointer::Press { button: BTN_LEFT, x, y } => match self.hit(x, y) {
                Some(SHit::Close) => SEvent::Close,
                Some(SHit::Save) if !self.saving => SEvent::Save,
                Some(SHit::Bold) => self.format(text, "**"),
                Some(SHit::Italic) => self.format(text, "*"),
                Some(SHit::Underline) => self.format(text, "++"),
                Some(SHit::Clear) => self.format(text, ""),
                Some(SHit::Link) => SEvent::Link,
                Some(SHit::Text) => {
                    self.editor.press(x, y, shift, text);
                    SEvent::Repaint
                }
                _ => SEvent::None,
            },
            Pointer::Release { .. } => {
                self.editor.release();
                SEvent::None
            }
            Pointer::Scroll { dy } => {
                if self.editor.scroll_by(dy) {
                    SEvent::Repaint
                } else {
                    SEvent::None
                }
            }
            _ => SEvent::None,
        }
    }

    pub fn key(&mut self, text: &Text, k: Key) -> SEvent {
        if k.code == code::ESC {
            return SEvent::Close;
        }
        if k.ctrl && !k.alt {
            match k.letter {
                Some('b') => return self.format(text, "**"),
                Some('i') => return self.format(text, "*"),
                Some('u') => return self.format(text, "++"),
                Some('k') => return SEvent::Link,
                Some('s') => return SEvent::Save,
                _ => {}
            }
        }
        match self.editor.key(k, text) {
            TaEvent::Changed | TaEvent::Moved => SEvent::Repaint,
            TaEvent::Copy(s) | TaEvent::Cut(s) => SEvent::Copy(s),
            TaEvent::Paste => SEvent::Paste,
            TaEvent::Submit => SEvent::Save,
            TaEvent::Ignored => SEvent::None,
        }
    }

    pub fn paint(&self, cv: &mut Canvas, text: &mut Text) {
        let th = theme::current();
        let muted = th.color("palette.muted");
        let title = lite_ui::i18n::tf("plugin.mail.settings.signatureTitle", &[("email", &self.email)]);
        self.modal.paint(cv, text, self.win, &title, self.fx.get(SHit::Close));
        for (r, h) in &self.tools {
            let icon: lite_ui::icons::IconFn = match h {
                SHit::Bold => icons::bold,
                SHit::Italic => icons::italic,
                SHit::Underline => icons::underline,
                SHit::Link => icons::link,
                _ => icons::clear_format,
            };
            tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, r.2, icon, muted, self.fx.get(*h));
        }
        self.editor.paint(cv, text, t("plugin.mail.settings.signaturePlaceholder"));
        Button::new(t("plugin.mail.settings.save"), ButtonKind::Primary).icon(icons::check).disabled(self.saving).paint(cv, text, self.save_r, self.fx.get(SHit::Save));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_domains_pick_their_provider() {
        assert_eq!(provider_for_email("ann@gmail.com"), Some("gmail"));
        assert_eq!(provider_for_email("ann@Hotmail.com"), Some("outlook"));
        assert_eq!(provider_for_email("ann@yahoo.co.uk"), Some("yahoo"));
        assert_eq!(provider_for_email("ann@me.com"), Some("icloud"));
        assert_eq!(provider_for_email("ann@example.org"), None);
        assert_eq!(provider_for_email("no-at-sign"), None);
    }

    #[test]
    fn a_provider_fills_the_servers_and_the_form_never_keeps_a_label() {
        let mut f = AccountForm::new(true);
        assert_eq!(f.imap_host.text(), "imap.gmail.com");
        f.set_provider(PROVIDERS.iter().position(|p| *p == "outlook").unwrap());
        assert_eq!(f.smtp_host.text(), "smtp-mail.outlook.com");
        assert_eq!(f.smtp_port.text(), "587");
        assert_eq!(SECURITY[f.smtp_sec], "starttls");
        f.email.set("sam@example.com");
        f.password.set("pw");
        let i = f.input();
        assert_eq!(i.provider.as_deref(), Some("outlook"));
        assert_eq!(i.smtp_port, Some(587));
        assert_eq!(i.username, None);
        f.set_provider(PROVIDERS.len() - 1);
        assert_eq!(f.imap_host.text(), "", "another provider starts with empty servers");
    }

    #[test]
    fn typing_a_known_address_picks_the_provider_until_one_is_picked() {
        let text = Text::new();
        let mut f = AccountForm::new(true);
        f.layout(&text, 500.0);
        f.set_focus(Some(FPart::Email));
        for c in "a@icloud.com".chars() {
            f.key(&text, Key { code: 0, ch: Some(c), letter: Some(c), ctrl: false, shift: false, alt: false });
        }
        assert_eq!(PROVIDERS[f.provider], "icloud");
        assert_eq!(f.imap_host.text(), "imap.mail.me.com");
        f.picked = true;
        f.email.set("");
        for c in "a@gmail.com".chars() {
            f.key(&text, Key { code: 0, ch: Some(c), letter: Some(c), ctrl: false, shift: false, alt: false });
        }
        assert_eq!(PROVIDERS[f.provider], "icloud", "a hand-picked provider stays");
    }

    #[test]
    fn signatures_keep_markup_and_a_plain_twin() {
        let text = Text::new();
        let a = AccountInfo { id: "a".into(), email: "a@x.org".into(), signature_html: "<p><strong>Ann</strong><br>CEO</p>".into(), ..AccountInfo::default() };
        let s = Signature::new(&text, &a);
        assert_eq!(s.editor.text(), "**Ann**\nCEO");
        let (plain, html) = s.values();
        assert_eq!(plain, "Ann\nCEO");
        assert!(html.contains("<strong>Ann</strong>"));
    }
}
