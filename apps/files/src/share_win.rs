//! The share dialogs in the Files window: opening them, their presses and
//! keys, and the answers of the share worker (`share`).

use lite_ui::app::Cx;
use lite_ui::i18n;
use lite_ui::keys::code;
use lite_ui::Key;

use crate::share::{self, Fail, Msg, Op, Worker};
use crate::share_ui::{btn, fld, ListDlg, ListPhase, Phase, SHit, SetupDlg, ShareDlg, ShareUi};
use crate::{model, t, ConfirmFor, Dialog, Files};

impl Files {
    fn share_worker(&mut self) -> Option<&mut Worker> {
        if self.share.is_none() {
            self.share = Worker::start(crate::db_path());
        }
        self.share.as_mut()
    }

    pub fn share_send(&mut self, op: Op) -> u64 {
        match self.share_worker() {
            Some(w) => w.send(op),
            None => 0,
        }
    }

    fn push_share(&mut self, cx: &mut Cx<Self>, mut d: ShareUi) {
        d.sheet_mut().layout(&self.text, (self.w, self.h));
        self.close_menu();
        self.blur(cx);
        self.dialogs.push(Dialog::Share(Box::new(d)));
        self.fx.reset();
        cx.mark(self.id);
    }

    /// "Share link…" on one entry.
    pub fn open_share(&mut self, cx: &mut Cx<Self>, rel: &str) {
        let Some(abs) = model::abs(&self.home, rel) else { return };
        if rel.is_empty() {
            return;
        }
        let is_dir = abs.is_dir();
        let name = model::base_name(rel).to_string();
        let d = ShareDlg::new(rel.to_string(), name, abs, is_dir, share::sender_name());
        self.share_send(Op::Status { tailscale: false });
        self.push_share(cx, ShareUi::Share(d));
    }

    /// "Shared links" (app menu).
    pub fn open_shares(&mut self, cx: &mut Cx<Self>) {
        self.share_send(Op::Status { tailscale: false });
        self.share_send(Op::List);
        self.push_share(cx, ShareUi::List(ListDlg::new()));
    }

    /// "File sharing" (app menu, and Open Settings in the other two).
    pub fn open_sharing(&mut self, cx: &mut Cx<Self>) {
        // One settings dialog: the ones that led here close.
        while matches!(self.dialogs.last(), Some(Dialog::Share(_))) {
            self.dialogs.pop();
        }
        self.share_send(Op::Status { tailscale: true });
        self.push_share(cx, ShareUi::Setup(SetupDlg::new()));
    }

    fn top_share(&mut self) -> Option<&mut ShareUi> {
        match self.dialogs.last_mut() {
            Some(Dialog::Share(d)) => Some(d),
            _ => None,
        }
    }

    fn relayout_share(&mut self, cx: &mut Cx<Self>) {
        let win = (self.w, self.h);
        for d in &mut self.dialogs {
            if let Dialog::Share(s) = d {
                s.sheet_mut().layout(&self.text, win);
            }
        }
        cx.mark(self.id);
    }

    fn copy_text(&mut self, s: String, done_key: &'static str) {
        match &mut self.clipboard {
            Some(c) => {
                c.set(s);
                self.info(t(done_key).to_string());
            }
            None => self.error(t("plugin.files.toast.clipboardUnavailable").to_string()),
        }
    }

    /// A press on a part of the top share dialog.
    pub fn share_press(&mut self, cx: &mut Cx<Self>, h: SHit, x: f32) {
        let text = &self.text;
        let Some(Dialog::Share(d)) = self.dialogs.last_mut() else { return };
        match h {
            SHit::Close => {
                self.dialogs.pop();
                self.fx.reset();
                cx.mark(self.id);
                return;
            }
            SHit::Card => {
                d.sheet_mut().set_focus(None);
            }
            SHit::Field(i) => {
                let editable = match &**d {
                    ShareUi::Share(s) => s.editable(),
                    ShareUi::Setup(s) => !s.busy,
                    ShareUi::List(_) => false,
                };
                if editable {
                    d.sheet_mut().click_field(text, i, x);
                }
            }
            SHit::Seg(i) => {
                if let ShareUi::Share(s) = &mut **d {
                    if s.editable() {
                        s.sheet.seg = i as usize;
                    }
                }
            }
            SHit::Toggle(i) => match &mut **d {
                ShareUi::Share(s) => {
                    if s.editable() {
                        s.sheet.toggles[i as usize].1 ^= true;
                    }
                }
                ShareUi::Setup(_) => return self.sharing_toggle(cx),
                ShareUi::List(_) => {}
            },
            SHit::Choice(i) => {
                if let ShareUi::Setup(s) = &mut **d {
                    if !s.busy {
                        s.mode = i;
                        s.edited = true;
                        s.warn = false;
                        if i == 1 {
                            s.sheet.set_focus(Some(fld::URL));
                        }
                        s.refresh(text);
                    }
                }
            }
            SHit::Btn(id) => return self.share_button(cx, id),
            SHit::RowCopy(i) => {
                if let ShareUi::List(l) = &**d {
                    if let Some(r) = l.rows().get(i as usize) {
                        let url = r.share.url.clone();
                        self.copy_text(url, "plugin.files.share.copied");
                    }
                }
            }
            SHit::RowRevoke(i) => {
                if let ShareUi::List(l) = &**d {
                    if let Some(r) = l.rows().get(i as usize) {
                        let (id, name) = (r.share.id.clone(), r.share.name.clone());
                        let msg = i18n::tf("plugin.files.share.revokeConfirm", &[("name", &name)]);
                        self.ask_confirm(cx, msg, t("plugin.files.share.revoke"), ConfirmFor::Revoke(id));
                        return;
                    }
                }
            }
        }
        cx.mark(self.id);
    }

    fn share_button(&mut self, cx: &mut Cx<Self>, id: u8) {
        match id {
            btn::CANCEL | btn::DONE => {
                self.dialogs.pop();
                self.fx.reset();
            }
            btn::SETTINGS => self.open_sharing(cx),
            btn::CREATE => self.share_create(cx),
            btn::COPY => {
                if let Some(ShareUi::Share(ShareDlg { phase: Phase::Done(s), .. })) = self.top_share() {
                    let url = s.url.clone();
                    self.copy_text(url, "plugin.files.share.copied");
                }
            }
            btn::APPLY => self.sharing_apply(cx),
            btn::COPY_URL => {
                let url = match self.top_share() {
                    Some(ShareUi::Setup(s)) => s.status.as_ref().and_then(|st| st.public_url.clone()),
                    _ => None,
                };
                if let Some(u) = url {
                    self.copy_text(u, "settings.remote.share.urlCopied");
                }
            }
            btn::TAILSCALE => crate::tailscale::open_settings(),
            btn::DOWNLOAD => {
                if let Some(ShareUi::Setup(s)) = self.top_share() {
                    s.installing = Some(0.0);
                    s.install_error = None;
                }
                self.share_send(Op::Install);
                self.relayout_share(cx);
            }
            _ => {}
        }
        cx.mark(self.id);
    }

    fn share_create(&mut self, cx: &mut Cx<Self>) {
        let req = match self.top_share() {
            Some(ShareUi::Share(s)) if s.editable() => s.request(),
            _ => return,
        };
        let job = self.share_send(Op::Create(Box::new(req)));
        let text = &self.text;
        if let Some(Dialog::Share(d)) = self.dialogs.last_mut() {
            if let ShareUi::Share(s) = &mut **d {
                s.set_phase(text, Phase::Busy { job, done: 0, total: 0 });
            }
        }
        cx.mark(self.id);
    }

    /// The switch of File sharing: on runs the setup, off disables.
    fn sharing_toggle(&mut self, cx: &mut Cx<Self>) {
        let text = &self.text;
        let Some(Dialog::Share(d)) = self.dialogs.last_mut() else { return };
        let ShareUi::Setup(s) = &mut **d else { return };
        let Some(st) = &s.status else { return };
        if s.busy || !st.installed {
            return;
        }
        let op = if st.enabled {
            Op::Disable
        } else {
            if s.mode == 0 && !s.funnel_ready() {
                // Funnel cannot work now: say why, in the hint, no error.
                s.warn = true;
                s.refresh(text);
                cx.mark(self.id);
                return;
            }
            if s.mode == 1 && lite_files_core::share::server::normalize_url(s.sheet.fields[fld::URL as usize].text()).is_err() {
                s.sheet.set_focus(Some(fld::URL));
                s.warn = true;
                s.refresh(text);
                cx.mark(self.id);
                return;
            }
            s.sheet.toggles[0].1 = true;
            Op::Setup { mode: s.mode_str().into(), url: s.sheet.fields[fld::URL as usize].text().trim().to_string() }
        };
        s.busy = true;
        s.refresh(text);
        self.share_send(op);
        cx.mark(self.id);
    }

    fn sharing_apply(&mut self, cx: &mut Cx<Self>) {
        let text = &self.text;
        let Some(Dialog::Share(d)) = self.dialogs.last_mut() else { return };
        let ShareUi::Setup(s) = &mut **d else { return };
        if s.busy || !s.changed() {
            return;
        }
        if s.mode == 0 && !s.funnel_ready() {
            s.warn = true;
            s.refresh(text);
            cx.mark(self.id);
            return;
        }
        let op = Op::Setup { mode: s.mode_str().into(), url: s.sheet.fields[fld::URL as usize].text().trim().to_string() };
        s.busy = true;
        s.refresh(text);
        self.share_send(op);
        cx.mark(self.id);
    }

    /// Keys while a share dialog is on top.
    pub fn share_key(&mut self, cx: &mut Cx<Self>, k: Key) {
        if k.code == code::ESC {
            self.dialogs.pop();
            self.fx.reset();
            cx.mark(self.id);
            return;
        }
        // 0: Share link, 1: File sharing.
        let (enter, kind) = {
            let Some(d) = self.top_share() else { return };
            let kind = match d {
                ShareUi::Share(s) if s.editable() => 0,
                ShareUi::Setup(s) if !s.busy => 1,
                _ => return,
            };
            (d.sheet_mut().key(k), kind)
        };
        match (enter, kind) {
            (Some(true), 0) => self.share_create(cx),
            (Some(true), _) => {
                let (changed, enabled) = match self.top_share() {
                    Some(ShareUi::Setup(s)) => (s.changed(), s.status.as_ref().is_some_and(|st| st.enabled)),
                    _ => return,
                };
                if changed {
                    self.sharing_apply(cx);
                } else if !enabled {
                    self.sharing_toggle(cx);
                }
            }
            (Some(false), kind) => {
                if kind == 1 {
                    let text = &self.text;
                    if let Some(Dialog::Share(d)) = self.dialogs.last_mut() {
                        if let ShareUi::Setup(s) = &mut **d {
                            s.edited = true;
                            s.refresh(text);
                        }
                    }
                }
                cx.mark(self.id);
            }
            (None, _) => {}
        }
    }

    /// The wheel over a share dialog.
    pub fn share_scroll(&mut self, cx: &mut Cx<Self>, dy: f32) {
        if let Some(d) = self.top_share() {
            if d.sheet_mut().scroll.by(dy) {
                cx.mark(self.id);
            }
        }
    }

    /// Paste into the focused field of a share dialog.
    pub fn share_paste(&mut self, cx: &mut Cx<Self>, s: &str) -> bool {
        let Some(d) = self.top_share() else { return false };
        if d.sheet_mut().paste(s) {
            cx.mark(self.id);
        }
        true
    }

    /// A revoke was confirmed.
    pub fn share_revoke(&mut self, cx: &mut Cx<Self>, id: String) {
        self.share_send(Op::Revoke(id));
        cx.mark(self.id);
    }

    pub fn share_ready(&mut self, cx: &mut Cx<Self>) {
        let msgs = match &mut self.share {
            Some(w) => w.take(),
            None => return,
        };
        for m in msgs {
            self.share_msg(cx, m);
        }
        cx.mark(self.id);
    }

    fn each_share(&mut self, mut f: impl FnMut(&mut ShareUi, &lite_ui::Text)) {
        let text = &self.text;
        for d in &mut self.dialogs {
            if let Dialog::Share(s) = d {
                f(s, text);
            }
        }
    }

    fn share_msg(&mut self, _cx: &mut Cx<Self>, m: Msg) {
        match m {
            Msg::Status(st) => self.each_share(|d, text| match d {
                ShareUi::Share(s) if s.phase == Phase::Loading => s.set_phase(text, if st.enabled { Phase::Form } else { Phase::Off }),
                ShareUi::List(l) => {
                    l.status = Some((*st).clone());
                    l.refresh(text);
                }
                ShareUi::Setup(s) => {
                    if st.tailscale.is_some() || s.status.is_none() {
                        s.set_status((*st).clone());
                    } else {
                        let ts = s.status.as_ref().and_then(|o| o.tailscale.clone());
                        let mut n = (*st).clone();
                        n.tailscale = ts;
                        s.set_status(n);
                    }
                    s.refresh(text);
                }
                _ => {}
            }),
            Msg::Installing(f) => self.each_share(|d, text| {
                if let ShareUi::Setup(s) = d {
                    s.installing = Some(f);
                    s.refresh(text);
                }
            }),
            Msg::Installed(r) => {
                let err = r.err();
                if let Some(e) = &err {
                    self.fail("settings.remote.share.downloadFailedToast", e);
                }
                self.each_share(|d, text| {
                    if let ShareUi::Setup(s) = d {
                        s.installing = None;
                        s.install_error = err.clone();
                        s.refresh(text);
                    }
                });
            }
            Msg::SetUp(r) | Msg::Disabled(r) => {
                let on = matches!(&r, Ok(()));
                match r {
                    Ok(()) => {
                        let enabled = share::status(false).enabled;
                        self.info(t(if enabled { "settings.remote.share.enabled" } else { "settings.remote.share.disabled" }).to_string());
                    }
                    Err(e) => self.fail("settings.remote.share.enableFailed", e),
                }
                self.each_share(|d, text| {
                    if let ShareUi::Setup(s) = d {
                        s.busy = false;
                        if on {
                            s.edited = false;
                        }
                        s.refresh(text);
                    }
                });
            }
            Msg::Uploading { id, done, total } => self.each_share(|d, text| {
                if let ShareUi::Share(s) = d {
                    if matches!(s.phase, Phase::Busy { job, .. } if job == id) {
                        s.set_phase(text, Phase::Busy { job: id, done, total });
                    }
                }
            }),
            Msg::Created { id, result } => {
                let mut shown = false;
                self.each_share(|d, text| {
                    if let ShareUi::Share(s) = d {
                        if matches!(s.phase, Phase::Busy { job, .. } if job == id) {
                            shown = true;
                            match &result {
                                Ok(sh) => s.set_phase(text, Phase::Done(sh.clone())),
                                Err(Fail::NotEnabled) => s.set_phase(text, Phase::Off),
                                Err(Fail::Error(_)) => s.set_phase(text, Phase::Form),
                            }
                        }
                    }
                });
                match result {
                    Ok(sh) if !shown => {
                        // The dialog was closed during the upload: the link
                        // goes to the clipboard.
                        self.copy_text(sh.url, "plugin.files.share.copied");
                    }
                    Ok(_) | Err(Fail::NotEnabled) => {}
                    Err(Fail::Error(e)) => self.fail("plugin.files.share.failed", e),
                }
                if self.dialogs.iter().any(|d| matches!(d, Dialog::Share(b) if matches!(**b, ShareUi::List(_)))) {
                    self.share_send(Op::List);
                }
            }
            Msg::Listed(r) => self.each_share(|d, text| {
                if let ShareUi::List(l) = d {
                    l.phase = match &r {
                        Ok((rows, live)) => ListPhase::Loaded(rows.clone(), *live),
                        Err(e) => ListPhase::Failed(e.clone()),
                    };
                    l.refresh(text);
                }
            }),
            Msg::Revoked { id: _, result } => {
                match result {
                    Ok(()) => self.info(t("plugin.files.share.revoked").to_string()),
                    Err(e) => self.fail("plugin.files.share.revokeFailed", e),
                }
                self.share_send(Op::List);
            }
        }
    }
}
