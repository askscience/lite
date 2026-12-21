//! The icons lite-mail draws: glyphs of the icon library by the names
//! LiteAura's Mail uses, as `IconFn`s (the shape lite-ui's toolbars take).

use lite_ui::tiny_skia::Color;
use lite_ui::Canvas;

pub use lite_ui::icons::{
    archive, check, close, download, file, forward, info, link, list, list_ordered, mail, message, more, pencil, plus, refresh,
    send, star, trash, upload, user,
};

macro_rules! named {
    ($($(#[$m:meta])* $f:ident => $name:literal),* $(,)?) => {
        $(
            $(#[$m])*
            pub fn $f(cv: &mut Canvas, x: f32, y: f32, s: f32, c: Color) {
                lite_ui::icon::draw(cv, $name, x, y, s, c);
            }
        )*
    };
}

named! {
    reply => "ui/reply",
    bold => "ui/bold",
    italic => "ui/italic",
    underline => "ui/underline",
    /// The quote of the format bar (LiteAura draws it with `ui/indent`).
    quote => "ui/indent",
    clear_format => "ui/clear-format",
    image => "ui/image",
}

/// The icon of a folder by its role or its usual name (LiteAura's `folderIconName`).
pub fn folder_icon(role: &str, name: &str) -> &'static str {
    match role {
        "starred" => return "ui/star",
        "sent" => return "ui/send",
        "drafts" => return "ui/file",
        "trash" => return "ui/trash",
        "archive" => return "ui/archive",
        "junk" => return "ui/warning",
        _ => {}
    }
    let n = name.to_lowercase();
    match n.as_str() {
        "inbox" => "ui/mail",
        "sent" | "sent mail" | "sent items" => "ui/send",
        "draft" | "drafts" | "bozze" => "ui/file",
        "trash" | "deleted" | "bin" | "cestino" => "ui/trash",
        "archive" => "ui/archive",
        "junk" | "spam" | "posta indesiderata" => "ui/warning",
        _ => "ui/folder",
    }
}
