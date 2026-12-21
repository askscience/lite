//! The folder rail (LiteAura's `mail-rail`): the account's address, its
//! folders in LiteAura's order (Inbox, then Starred, Drafts, Sent, Archive,
//! Junk, Trash, then the rest) with their icons and unread counts, and the
//! Mail accounts pill at the bottom.

use lite_mail_core::cache;
use lite_ui::canvas::{clipped, fill_rrect};
use lite_ui::{theme, widgets, Weight, R};

use crate::model;
use crate::{icons, t, Hit, Mail};

pub const ROW_H: f32 = 34.0;
const GAP: f32 = 1.0;
/// The account line above the folders.
const HEAD_H: f32 = 40.0;
/// The Mail accounts pill.
const PILL_H: f32 = 34.0;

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
        let mut y = HEAD_H;
        let has = self.account.is_some();
        for f in &self.folders {
            let role = self.roles.role(&f.name);
            rows.push(RailRow { y, folder: f.name.clone(), label: model::folder_label(&f.name), icon: icons::folder_icon(role, &f.name), count: f.unread, starred: false });
            y += ROW_H + GAP;
            // Starred sits under the Inbox (LiteAura's virtual folder).
            if f.name.eq_ignore_ascii_case("inbox") {
                rows.push(RailRow { y, folder: cache::STARRED.to_string(), label: t("plugin.mail.folder.starred").to_string(), icon: "ui/star", count: self.starred, starred: true });
                y += ROW_H + GAP;
            }
        }
        if has && self.folders.is_empty() {
            rows.push(RailRow { y, folder: "INBOX".into(), label: model::folder_label("INBOX"), icon: "ui/mail", count: 0, starred: false });
            y += ROW_H + GAP;
        }
        let height = y + 16.0 + PILL_H + 16.0;
        self.rail_scroll.layout(height, self.lay.rail.3);
        self.rail = RailLay { rows, height };
    }

    /// The rows on screen: (index, rectangle).
    fn rail_visible(&self) -> Vec<(usize, R)> {
        let a = self.lay.rail;
        let off = self.rail_scroll.offset();
        self.rail
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| (i, (a.0 + 8.0, a.1 + r.y - off, a.2 - 16.0, ROW_H)))
            .filter(|(_, r)| r.1 + r.3 > a.1 && r.1 < a.1 + a.3)
            .collect()
    }

    /// The Mail accounts pill: after the folders, at least at the bottom.
    fn pill_rect(&self) -> R {
        let a = self.lay.rail;
        let off = self.rail_scroll.offset();
        let last = self.rail.rows.last().map(|r| r.y + ROW_H).unwrap_or(HEAD_H);
        let y = (a.1 + last + 16.0 - off).max(a.1 + a.3 - PILL_H - 12.0);
        (a.0 + 12.0, y, a.2 - 24.0, PILL_H)
    }

    pub fn paint_rail(&mut self, cv: &mut lite_ui::Canvas, hits: &mut Vec<(R, Hit)>) {
        let a = self.lay.rail;
        let vis = self.rail_visible();
        for &(i, r) in &vis {
            let top = r.1.max(a.1);
            let bottom = (r.1 + r.3).min(a.1 + a.3);
            if bottom > top {
                hits.push(((r.0, top, r.2, bottom - top), Hit::Folder(i as u16)));
            }
        }
        let pill = self.pill_rect();
        if pill.1 + pill.3 <= a.1 + a.3 {
            hits.push((pill, Hit::Manage));
        }
        if !cv.visible(a.0, a.1, a.2, a.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let radius = th.num("style.control_radius").min(8.0);
        let sub = match self.current() {
            Some(acc) => acc.email.clone(),
            None => t("plugin.mail.rail.sub").to_string(),
        };
        let active = if self.query.is_empty() { Some(self.folder.clone()) } else { None };
        let stacked = self.lay.stacked;
        let off = self.rail_scroll.offset();
        let Mail { rail, text, fx, rail_scroll, .. } = self;
        clipped(cv, a, |cv| {
            text.draw_fit(cv, &sub, a.0 + 18.0, (a.1 + 22.0 - off + 12.0 * 0.36).round(), 12.0, Weight::Mono, muted, a.2 - 36.0);
            for &(i, r) in &vis {
                let row = &rail.rows[i];
                let on = active.as_deref() == Some(row.folder.as_str()) && !stacked;
                let hover = fx.get(Hit::Folder(i as u16));
                if on {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, th.color("control.row_selected"));
                } else {
                    widgets::highlight(cv, r, radius, 0.07, hover);
                }
                let cy = r.1 + r.3 / 2.0;
                lite_ui::icon::draw(cv, row.icon, r.0 + 18.0, cy, 16.0, if on { fg } else { muted });
                let mut right = r.0 + r.2 - 10.0;
                if row.count > 0 {
                    let s = row.count.to_string();
                    let weight = if row.starred { Weight::Mono } else { Weight::Medium };
                    let color = if row.starred { muted } else { fg };
                    right = text.draw_right(cv, &s, right, (cy + 11.5 * 0.36).round(), 11.5, weight, color) - 8.0;
                }
                let lx = r.0 + 36.0;
                let weight = if on || (row.count > 0 && !row.starred) { Weight::Medium } else { Weight::Regular };
                text.draw_fit(cv, &row.label, lx, (cy + 13.5 * 0.36).round(), 13.5, weight, fg, (right - lx).max(0.0));
            }
            if pill.1 + pill.3 <= a.1 + a.3 + 0.5 {
                let hover = fx.get(Hit::Manage);
                fill_rrect(cv, pill.0, pill.1, pill.2, pill.3, pill.3 / 2.0, th.color("control.search"));
                widgets::highlight(cv, pill, pill.3 / 2.0, 0.07, hover);
                let cy = pill.1 + pill.3 / 2.0;
                icons::user(cv, pill.0 + 18.0, cy, 15.0, muted);
                text.draw_fit(cv, t("plugin.mail.toolbar.accounts"), pill.0 + 34.0, (cy + 12.5 * 0.36).round(), 12.5, Weight::Medium, fg, pill.2 - 44.0);
            }
        });
        if rail_scroll.scrolls() {
            rail_scroll.paint_bar(cv, a);
        }
    }
}
