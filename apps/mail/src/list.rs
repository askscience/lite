//! The message list (LiteAura's `mail-list`): one row per message, or per
//! conversation with Conversations on: the unread dot, the sender (bold
//! while unread) with the conversation's size, the time, the subject, a line
//! of preview, and the star and attachment marks. Rows are laid out in a
//! fixed height, so the list of a large folder costs nothing to lay out;
//! only the rows on screen are drawn. Pages of 60 load as the list nears its
//! end. The folder's name and how many there are stand over them.

use chrono::Utc;
use lite_mail_core::cache::{self, Filter};
use lite_ui::canvas::{clipped, fill_circle, fill_rrect};
use lite_ui::color::fade;
use lite_ui::parts::{self, PageTitle, ROW_PAD, SMALL};
use lite_ui::text::baseline;
use lite_ui::{data, head, i18n, icon, theme, top, Canvas, Weight, R};

use crate::model::{self};
use crate::{t, Hit, Mail};

pub const ROW_H: f32 = 78.0;
const AVATAR: f32 = 40.0;
/// Under this width a row of a board has no picture of the sender.
const SLIM: f32 = 340.0;
/// The lines of a row, from its top: their middles.
const LINES: [f32; 3] = [20.0, 40.0, 59.0];

#[derive(Default)]
pub struct ListLay {
    pub height: f32,
    title: PageTitle,
}

impl Mail {
    pub fn layout_list(&mut self) {
        let a = self.lay.list;
        if self.board {
            // The widget has the name and the number.
            let height = self.rows.len() as f32 * ROW_H;
            self.lay.list_body = a;
            self.list_scroll.layout(height, a.3);
            self.list = ListLay { height, ..ListLay::default() };
            return;
        }
        let pad = parts::page_pad(a.2);
        let mut l = ListLay { height: self.rows.len() as f32 * ROW_H, ..ListLay::default() };
        // The folder, or the search.
        let size = if !self.lay.stacked && self.open.is_some() { 26.0 } else { parts::title_size(a.2) };
        let count = if self.total > 0 && self.query.is_empty() { model::messages_label(self.total) } else { String::new() };
        l.title.layout(&self.text, (a.0 + pad, top::H + 14.0, (a.2 - 2.0 * pad).max(40.0)), size, &self.list_title(), &count, 0);
        let y = (top::H + 14.0 + l.title.h + 14.0).round();
        self.lay.list_body = (a.0, y, a.2, (a.1 + a.3 - y).max(0.0));
        self.list_scroll.layout(l.height + if self.rows.is_empty() { 0.0 } else { 12.0 }, self.lay.list_body.3);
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
        let inset = if self.board { 0.0 } else { parts::page_pad(b.2) - ROW_PAD };
        let mut out = Vec::new();
        for i in first..self.rows.len() {
            let y = b.1 + i as f32 * ROW_H - off;
            if y > b.1 + b.3 {
                break;
            }
            out.push((i, (b.0 + inset, y, b.2 - 2.0 * inset, ROW_H)));
        }
        out
    }

    /// Scrolls the list so row `i` shows.
    pub fn reveal_row(&mut self, i: usize) {
        let y = i as f32 * ROW_H;
        self.list_scroll.reveal(y, y + ROW_H);
    }

    /// The title of the list: the folder, or the search.
    pub fn list_title(&self) -> String {
        if !self.query.is_empty() {
            self.query.clone()
        } else if self.folder == cache::STARRED {
            t("plugin.mail.folder.starred").to_string()
        } else {
            model::folder_label(&self.folder)
        }
    }

    pub fn paint_list(&mut self, cv: &mut Canvas, hits: &mut Vec<(R, Hit)>) {
        let l = self.lay.list;
        let b = self.lay.list_body;
        let vis = self.list_visible();
        for &(i, r) in &vis {
            let top = r.1.max(b.1);
            let bottom = (r.1 + r.3).min(b.1 + b.3);
            if bottom > top {
                hits.push(((r.0, top, r.2, bottom - top), Hit::Row(i as u32)));
            }
        }
        self.list_scroll.pane(cv, b);
        if !cv.visible(l.0, l.1, l.2, l.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.accent_ink());
        if !self.board {
            if self.lay.stacked || self.open.is_none() {
                head::still_tone(cv, (l.0, l.1, l.2, 280.0));
            }
            self.list.title.paint(cv, &mut self.text, 0.0);
        }
        if self.rows.is_empty() {
            let (title, body) = self.empty_texts();
            let icon = if !self.query.is_empty() {
                "ui/search"
            } else if self.filter == Filter::Flagged || self.folder == cache::STARRED {
                "ui/star"
            } else {
                "ui/mail"
            };
            self.empty.paint_in(cv, &mut self.text, b, icon, &title, &body);
            return;
        }
        let now = Utc::now();
        let selected = self.selected.clone();
        let threads = self.threads;
        let faces = !self.board || b.2 >= SLIM;
        let Mail { rows, text, fx, list_scroll, .. } = self;
        clipped(cv, b, |cv| {
            for &(i, r) in &vis {
                if !cv.visible(r.0, r.1, r.2, r.3) {
                    continue;
                }
                let row = &rows[i];
                let on = selected.as_ref().is_some_and(|s| s.0 == row.folder && s.1 == row.id);
                data::row_ground(cv, r, on, fx.get(Hit::Row(i as u32)));
                let unread = row.unread();
                let from = if row.from.trim().is_empty() { t("plugin.mail.list.unknownSender") } else { row.from.as_str() };
                let right = r.0 + r.2 - ROW_PAD;
                let [y1, y2, y3] = LINES.map(|y| r.1 + y);
                let at = |mid: f32, size: f32| baseline(mid - 10.0, 20.0, size);
                let mut x = r.0 + ROW_PAD;
                if faces {
                    data::avatar(cv, text, x + AVATAR / 2.0, r.1 + r.3 / 2.0, AVATAR, from, &data::initials(from), None);
                    x += AVATAR + 14.0;
                }
                // Line 1: the sender (and the conversation's size), the time, the dot.
                let mut end = right;
                if unread {
                    fill_circle(cv, right - 4.0, y1, 4.0, accent);
                    end -= 16.0;
                }
                let when = model::format_when(&row.date, now);
                let tx = text.draw_right(cv, &when, end, at(y1, SMALL), SMALL, Weight::Regular, muted);
                let weight = if unread { Weight::Bold } else { Weight::Medium };
                let mut room = (tx - 10.0 - x).max(0.0);
                let count = if threads && row.thread_count > 1 { Some(row.thread_count.to_string()) } else { None };
                if let Some(c) = &count {
                    room -= text.width(c, 11.0, Weight::Medium) + 18.0;
                }
                let end = text.draw_fit(cv, from, x, at(y1, 14.0), 14.0, weight, if on { accent } else { fg }, room.max(0.0));
                if let Some(c) = &count {
                    let w = text.width(c, 11.0, Weight::Medium) + 12.0;
                    let bx = end + 6.0;
                    fill_rrect(cv, bx, y1 - 8.0, w, 16.0, 8.0, theme::current().color("control.button_secondary"));
                    text.draw_center(cv, c, bx + w / 2.0, at(y1, 11.0), 11.0, Weight::Medium, muted);
                }
                // Line 2: the subject; the star and the attachment at the right.
                let mut marks = right;
                if row.starred() {
                    icon::draw(cv, "ui/star", marks - 7.0, y2, 14.0, accent);
                    marks -= 20.0;
                }
                if row.has_attachment {
                    icon::draw(cv, "ui/file", marks - 7.0, y2, 14.0, muted);
                    marks -= 20.0;
                }
                let subject = if row.subject.trim().is_empty() { t("plugin.mail.list.noSubject") } else { row.subject.as_str() };
                let (weight, color) = if unread { (Weight::Medium, fg) } else { (Weight::Regular, fade(fg, 0.85)) };
                text.draw_fit(cv, subject, x, at(y2, 13.5), 13.5, weight, color, (marks - 4.0 - x).max(0.0));
                // Line 3: the preview.
                if !row.snippet.is_empty() {
                    text.draw_fit(cv, &row.snippet, x, at(y3, SMALL), SMALL, Weight::Regular, muted, (right - x).max(0.0));
                }
            }
        });
        if list_scroll.scrolls() {
            list_scroll.paint_bar(cv, b);
        }
    }
}
