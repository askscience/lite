//! The message list (LiteAura's `mail-list`): one row per message, or per
//! conversation with Conversations on: the unread dot, the sender (bold
//! while unread) with the conversation's size, the time, the subject, a line
//! of preview, and the star and attachment marks. Rows are laid out in a
//! fixed height, so the list of a large folder costs nothing to lay out;
//! only the rows on screen are drawn. Pages of 60 load as the list nears its
//! end. While stacked (compact) the list has a bar with Back and the folder.

use chrono::Utc;
use lite_mail_core::cache::{self, Filter};
use lite_ui::canvas::{clipped, fill_circle, fill_rect, fill_rrect};
use lite_ui::color::fade;
use lite_ui::{data, editorial, i18n, panes, theme, Canvas, Weight, R};

use crate::model::{self};
use crate::{icons, t, Hit, Mail, Pane};

pub const ROW_H: f32 = 76.0;
const PAD_X: f32 = 16.0;
const BAR_MID: f32 = crate::BAR / 2.0;

#[derive(Default)]
pub struct ListLay {
    pub height: f32,
    /// The empty state's text height (0 with rows).
    pub empty_h: f32,
}

impl Mail {
    pub fn layout_list(&mut self) {
        let b = self.lay.list_body;
        let mut l = ListLay { height: self.rows.len() as f32 * ROW_H, empty_h: 0.0 };
        if self.rows.is_empty() {
            let (_, body) = self.empty_texts();
            l.empty_h = self.empty.layout(&self.text, &body, (b.2 - 32.0).max(40.0));
            l.height = l.empty_h + 80.0;
        }
        self.list_scroll.layout(l.height + if self.rows.is_empty() { 0.0 } else { 8.0 }, b.3);
        self.list = l;
    }

    /// The empty list's title and text (LiteAura's empty states).
    fn empty_texts(&self) -> (String, String) {
        let folder = model::folder_label(&self.folder);
        if self.account.is_none() {
            return (t("plugin.mail.bar.noAccount").to_string(), t("plugin.mail.toast.addAccountFirst").to_string());
        }
        if !self.query.is_empty() {
            return (t("plugin.mail.empty.noMessages").to_string(), i18n::tf("plugin.mail.empty.noSearchResults", &[("query", &self.query)]));
        }
        let body = match self.filter {
            Filter::Unread => t("plugin.mail.empty.noUnread").to_string(),
            Filter::Flagged => t("plugin.mail.empty.noStarred").to_string(),
            Filter::All => i18n::tf("plugin.mail.empty.nothingIn", &[("folder", &folder)]),
        };
        (t("plugin.mail.empty.noMessages").to_string(), body)
    }

    /// The rows on screen: (index, rectangle).
    fn list_visible(&self) -> Vec<(usize, R)> {
        let b = self.lay.list_body;
        let off = self.list_scroll.offset();
        let first = (off / ROW_H).floor().max(0.0) as usize;
        let mut out = Vec::new();
        for i in first..self.rows.len() {
            let y = b.1 + i as f32 * ROW_H - off;
            if y > b.1 + b.3 {
                break;
            }
            out.push((i, (b.0, y, b.2, ROW_H)));
        }
        out
    }

    /// Scrolls the list so row `i` shows.
    pub fn reveal_row(&mut self, i: usize) {
        let y = i as f32 * ROW_H;
        self.list_scroll.reveal(y, y + ROW_H);
    }

    /// The title of the list: the folder, or the search.
    fn list_title(&self) -> String {
        if self.folder == cache::STARRED {
            t("plugin.mail.folder.starred").to_string()
        } else {
            model::folder_label(&self.folder)
        }
    }

    pub fn paint_list(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let l = self.lay.list;
        let b = self.lay.list_body;
        let bar = self.lay.list_bar;
        let stacked = self.lay.stacked;
        if stacked {
            hits.push(((bar.0 + 4.0, bar.1 + 7.0, 44.0, 32.0), Hit::Back(Pane::List)));
        }
        let vis = self.list_visible();
        for &(i, r) in &vis {
            let top = r.1.max(b.1);
            let bottom = (r.1 + r.3).min(b.1 + b.3);
            if bottom > top {
                hits.push(((r.0, top, r.2, bottom - top), Hit::Row(i as u32)));
            }
        }
        if !cv.visible(l.0, l.1, l.2, l.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        if stacked && cv.visible(bar.0, bar.1, bar.2, bar.3) {
            panes::back_button(cv, bar.0 + 26.0, bar.1 + BAR_MID, self.fx.get(Hit::Back(Pane::List)));
            let x = bar.0 + 52.0;
            let title = self.list_title();
            let mut right = bar.0 + bar.2 - 16.0;
            if self.total > 0 {
                right = self.text.draw_right(cv, &self.total.to_string(), right, (bar.1 + BAR_MID + 11.0 * 0.36).round(), 11.0, Weight::Mono, muted) - 10.0;
            }
            self.text.draw_fit(cv, &title, x, (bar.1 + BAR_MID + 15.0 * 0.36).round(), 15.0, Weight::Medium, fg, (right - x).max(0.0));
            editorial::hairline(cv, bar.0, bar.1 + bar.3 - 1.0, bar.2);
        }
        if !cv.visible(b.0, b.1, b.2, b.3) {
            return;
        }
        if self.rows.is_empty() {
            let (title, body) = self.empty_texts();
            let off = self.list_scroll.offset();
            let icon: lite_ui::icons::IconFn = if self.filter == Filter::Flagged { icons::star } else { icons::mail };
            let Mail { empty, text, list, .. } = self;
            clipped(cv, b, |cv| {
                let r = (b.0 + 16.0, b.1 + 40.0 - off, b.2 - 32.0, list.empty_h);
                empty.paint(cv, text, r, icon, &title, &body);
            });
            return;
        }
        let now = Utc::now();
        let sel = data::selected_fill();
        let line = th.color("control.separator");
        let selected = self.selected.clone();
        let threads = self.threads;
        let Mail { rows, text, fx, list_scroll, .. } = self;
        clipped(cv, b, |cv| {
            for &(i, r) in &vis {
                if !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let row = &rows[i];
                if selected.as_ref().is_some_and(|s| s.0 == row.folder && s.1 == row.id) {
                    fill_rect(cv, r.0, r.1, r.2, r.3, sel);
                } else {
                    lite_ui::widgets::highlight(cv, r, 0.0, 0.06, fx.get(Hit::Row(i as u32)));
                }
                fill_rect(cv, r.0, r.1 + r.3 - 1.0, r.2, 1.0, line);
                let unread = row.unread();
                let x = r.0 + PAD_X + 12.0;
                let right = r.0 + r.2 - PAD_X;
                // Line 1: the dot, the sender (and the conversation's size), the time.
                let y1 = r.1 + 22.0;
                if unread {
                    fill_circle(cv, r.0 + PAD_X + 2.5, y1, 3.5, accent);
                }
                let when = model::format_when(&row.date, now);
                let tx = text.draw_right(cv, &when, right, (y1 + 11.0 * 0.36).round(), 11.0, Weight::Mono, muted);
                let from = if row.from.trim().is_empty() { t("plugin.mail.list.unknownSender") } else { row.from.as_str() };
                let weight = if unread { Weight::Medium } else { Weight::Regular };
                let mut room = (tx - 10.0 - x).max(0.0);
                let count = if threads && row.thread_count > 1 { Some(row.thread_count.to_string()) } else { None };
                if let Some(c) = &count {
                    room -= text.width(c, 10.5, Weight::Mono) + 16.0;
                }
                let end = text.draw_fit(cv, from, x, (y1 + 14.0 * 0.36).round(), 14.0, weight, fg, room.max(0.0));
                if let Some(c) = &count {
                    let w = text.width(c, 10.5, Weight::Mono) + 10.0;
                    let bx = end + 6.0;
                    fill_rrect(cv, bx, y1 - 8.0, w, 16.0, 8.0, theme::current().color("control.search"));
                    text.draw_center(cv, c, bx + w / 2.0, (y1 + 10.5 * 0.36).round(), 10.5, Weight::Mono, muted);
                }
                // Line 2: the subject; the star and the attachment at the right.
                let y2 = r.1 + 42.0;
                let mut marks = right;
                if row.starred() {
                    icons::star(cv, marks - 6.0, y2, 13.0, accent);
                    marks -= 20.0;
                }
                if row.has_attachment {
                    lite_ui::icon::draw(cv, "ui/file", marks - 6.0, y2, 13.0, muted);
                    marks -= 20.0;
                }
                let subject = if row.subject.trim().is_empty() { t("plugin.mail.list.noSubject") } else { row.subject.as_str() };
                let color = if unread { fg } else { fade(fg, 0.85) };
                text.draw_fit(cv, subject, x, (y2 + 13.0 * 0.36).round(), 13.0, weight, color, (marks - 4.0 - x).max(0.0));
                // Line 3: the preview.
                if !row.snippet.is_empty() {
                    let y3 = r.1 + 60.0;
                    text.draw_fit(cv, &row.snippet, x, (y3 + 12.0 * 0.36).round(), 12.0, Weight::Regular, muted, (right - x).max(0.0));
                }
            }
        });
        if list_scroll.scrolls() {
            list_scroll.paint_bar(cv, b);
        }
    }
}
