//! The side column (LiteAura's `mail-rail`): the account with its menu, its
//! folders in LiteAura's order (Inbox, then Starred, Drafts, Sent, Archive,
//! Junk, Trash, then the rest) with their icons and unread counts, and under
//! them whether the account is connected.

use lite_mail_core::cache;
use lite_ui::canvas::{clipped, fill_circle};
use lite_ui::data::{self, NAV_ICON, NAV_ICON_X, NAV_LABEL_X, NAV_TEXT};
use lite_ui::feedback::Tone;
use lite_ui::parts::{self, ROW_PAD, SIDE_PAD, SMALL};
use lite_ui::text::baseline;
use lite_ui::{head, icon, theme, Weight, R};

use crate::model;
use crate::{icons, t, Hit, Mail};

pub const ROW_H: f32 = parts::ROW_ONE;
/// The account's row over the folders, and the line under them.
const ACCOUNT_H: f32 = 56.0;
const STATUS_H: f32 = 44.0;
const AVATAR: f32 = 34.0;

#[derive(Clone, Debug)]
pub struct RailRow {
    /// Top, from the top of the rail's content.
    pub y: f32,
    pub folder: String,
    pub label: String,
    pub icon: &'static str,
    pub count: i64,
    /// The starred view's count is a total, not an unread count: muted.
    pub starred: bool,
}

#[derive(Default)]
pub struct RailLay {
    pub rows: Vec<RailRow>,
    pub height: f32,
}

impl Mail {
    pub fn layout_rail(&mut self) {
        let mut rows = Vec::new();
        let a = self.lay.rail;
        // On a board the widget's name is over it, not the window's top.
        let from = if self.board { a.1 } else { parts::SIDE_TOP };
        self.lay.account = (a.0 + SIDE_PAD, from, (a.2 - 2.0 * SIDE_PAD).max(1.0), ACCOUNT_H);
        self.lay.status = (a.0, a.1 + a.3 - STATUS_H, a.2, STATUS_H);
        let top = from + ACCOUNT_H + 8.0;
        self.lay.folders = (a.0, top, a.2, (self.lay.status.1 - top).max(0.0));
        let mut y = 0.0;
        let has = self.account.is_some();
        for f in &self.folders {
            let role = self.roles.role(&f.name);
            rows.push(RailRow { y, folder: f.name.clone(), label: model::folder_label(&f.name), icon: icons::folder_icon(role, &f.name), count: f.unread, starred: false });
            y += ROW_H;
            // Starred sits under the Inbox (LiteAura's virtual folder).
            if f.name.eq_ignore_ascii_case("inbox") {
                rows.push(RailRow { y, folder: cache::STARRED.to_string(), label: t("plugin.mail.folder.starred").to_string(), icon: "ui/star", count: self.starred, starred: true });
                y += ROW_H;
            }
        }
        if has && self.folders.is_empty() {
            rows.push(RailRow { y, folder: "INBOX".into(), label: model::folder_label("INBOX"), icon: "ui/mail", count: 0, starred: false });
            y += ROW_H;
        }
        let height = y + 8.0;
        self.rail_scroll.layout(height, self.lay.folders.3);
        self.rail = RailLay { rows, height };
    }

    /// The rows on screen: (index, rectangle).
    fn rail_visible(&self) -> Vec<(usize, R)> {
        let a = self.lay.folders;
        let off = self.rail_scroll.offset();
        self.rail
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| (i, (a.0 + SIDE_PAD, a.1 + r.y - off, a.2 - 2.0 * SIDE_PAD, ROW_H)))
            .filter(|(_, r)| r.1 + r.3 > a.1 && r.1 < a.1 + a.3)
            .collect()
    }

    pub fn paint_rail(&mut self, cv: &mut lite_ui::Canvas, hits: &mut Vec<(R, Hit)>) {
        let side = self.lay.rail;
        let a = self.lay.folders;
        let vis = self.rail_visible();
        for &(i, r) in &vis {
            let top = r.1.max(a.1);
            let bottom = (r.1 + r.3).min(a.1 + a.3);
            if bottom > top {
                hits.push(((r.0, top, r.2, bottom - top), Hit::Folder(i as u16)));
            }
        }
        hits.push((self.lay.account, Hit::AccountMenu));
        self.rail_scroll.pane(cv, a);
        if !cv.visible(side.0, side.1, side.2, side.3) {
            return;
        }
        if self.lay.stacked {
            head::still_tone(cv, (side.0, side.1, side.2, 190.0));
        }
        let muted = theme::current().color("palette.muted");
        // The account.
        let r = self.lay.account;
        let acc = self.current().cloned();
        let name = acc.as_ref().map(|a| a.name().to_string()).unwrap_or_else(|| t("plugin.mail.bar.noAccount").to_string());
        let mail = acc.as_ref().map(|a| a.email.clone()).filter(|e| *e != name).unwrap_or_default();
        data::row_ground(cv, r, false, self.fx.get(Hit::AccountMenu));
        data::avatar(cv, &mut self.text, r.0 + ROW_PAD + AVATAR / 2.0, r.1 + r.3 / 2.0, AVATAR, &name, &data::initials(&name), None);
        let tx = r.0 + ROW_PAD + AVATAR + 12.0;
        let end = r.0 + r.2 - ROW_PAD;
        icon::draw(cv, "ui/chevron-down", end - 7.0, r.1 + r.3 / 2.0, 15.0, muted);
        parts::row_text(cv, &mut self.text, r, tx, end - 22.0 - tx, &name, &mail, false);
        // The folders.
        let active = if self.query.is_empty() { Some(self.folder.clone()) } else { None };
        let stacked = self.lay.stacked;
        let Mail { rail, text, fx, rail_scroll, .. } = &mut *self;
        clipped(cv, a, |cv| {
            for &(i, r) in &vis {
                let row = &rail.rows[i];
                let on = active.as_deref() == Some(row.folder.as_str()) && !stacked;
                let mut right = r.0 + r.2 - ROW_PAD;
                let label_x = r.0 + NAV_LABEL_X;
                let count = if row.count > 0 { row.count.to_string() } else { String::new() };
                let badge = if row.starred { "" } else { count.as_str() };
                if !count.is_empty() {
                    right -= text.width(&count, SMALL, Weight::Bold) + 16.0;
                }
                let label = text.fit(&row.label, NAV_TEXT, Weight::Medium, (right - label_x).max(0.0));
                let fg = data::nav_row(cv, text, r, &label, badge, Tone::Neutral, on, fx.get(Hit::Folder(i as u16)));
                icon::draw(cv, row.icon, r.0 + NAV_ICON_X, r.1 + r.3 / 2.0, NAV_ICON, fg);
                if row.starred && !count.is_empty() {
                    parts::row_note(cv, text, r, r.0 + r.2 - ROW_PAD, &count);
                }
            }
        });
        if rail_scroll.scrolls() {
            rail_scroll.paint_bar(cv, a);
        }
        // Whether it is connected; a ring turns while it syncs.
        let s = self.lay.status;
        let state = match &acc {
            None => t("plugin.mail.bar.noAccount"),
            Some(a) if a.verified => t("plugin.mail.status.connected"),
            Some(_) => t("plugin.mail.status.notVerified"),
        };
        let (cx, cy) = (s.0 + SIDE_PAD + ROW_PAD + 7.0, s.1 + s.3 / 2.0);
        match self.syncing {
            Some(at) => lite_ui::feedback::spinner(cv, cx, cy, 14.0, lite_ui::feedback::spinner_angle(at.elapsed()), muted),
            None => {
                let on = acc.as_ref().is_some_and(|a| a.verified);
                fill_circle(cv, cx, cy, 3.5, if on { theme::current().accent_ink() } else { muted });
            }
        }
        let x = s.0 + SIDE_PAD + NAV_LABEL_X;
        self.text.draw_fit(cv, state, x, baseline(s.1, s.3, SMALL), SMALL, Weight::Regular, muted, s.0 + s.2 - SIDE_PAD - ROW_PAD - x);
    }
}
