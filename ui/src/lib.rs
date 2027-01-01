//! lite-ui: a small UI toolkit for Wayland clients drawn on the CPU.
//!
//! Made for machines without a usable GPU, where every pixel costs: nothing is drawn
//! twice and nothing is copied that did not change.
//!
//! - [`Canvas`]: a drawing target that can stand for any rectangle of a surface, so a
//!   frame repaints only what changed (calls outside it are skipped).
//! - [`Text`]: font loading, glyph cache, measuring and drawing (also cut to fit,
//!   aligned and word-wrapped with no allocation).
//! - [`icons`], [`widgets`]: vector icons and controls (cards, switches, sliders, tiles,
//!   buttons with icons, segmented choices, progress bars, color swatches).
//! - [`tint`]: the tones of a page from one hue, from a picture or from an app's own
//!   colour; every control takes them. [`head`]: the head of a page, its picture fading
//!   into them, and the bar it becomes. [`playerbar`]: the bar of what plays.
//! - [`button`]: buttons with a label and an icon, icon buttons.
//! - [`field`], [`textarea`], [`picker`], [`scroll`]: form controls (a one-line text
//!   field, check boxes, a number spinner), a multi-line editor, a color picker
//!   and scrolling.
//! - [`sidecolumn`]: the column of sections at the side of a window, scrolling by itself.
//! - [`tabs`], [`menu`], [`datepicker`]: a tab strip, a select with its drop-down
//!   menu, a month calendar.
//! - [`chart`]: live histories (a ring buffer of samples), sparklines, bars and
//!   meters.
//! - [`notification`]: a notification banner and a notification center row.
//! - [`data`], [`editorial`], [`feedback`]: chips and list rows; headings,
//!   hairlines and two-line rows; toasts, snackbars, progress bars, badges and
//!   empty states.
//! - [`pinned`]: tags and categories behind one button; the ones the user pins
//!   in a single line of chips.
//! - [`media`]: artwork cards, shelves and the hero banner of media homes.
//! - [`video`]: a video picture and its overlay on subsurfaces of a window
//!   (frames shown from a decoding thread, scaled by the compositor).
//! - [`sprites`]: pictures on subsurfaces that the compositor moves, scales and
//!   fades, so an animation paints nothing.
//! - [`mapview`]: the viewport of a map (Web Mercator, zoom, bearing) over a
//!   picture drawn elsewhere; [`column`]: a scrolling column of controls, the side
//!   panel of a window.
//! - [`fader`], [`timeline`], [`stepgrid`], [`pianoroll`], [`pianokeys`]: a music editor's
//!   controls: a mixer fader with its peak meter, a ruler in bars, a step
//!   sequencer, a piano roll.
//! - [`marquee`]: the rectangle drawn to select what it touches.
//! - [`overlay`], [`dialog`]: the veil and popover placement; dialogs and a
//!   confirmation.
//! - [`filechooser`]: open files, save as or choose a folder inside the app's
//!   window.
//! - [`ruler`]: a page's rulers with margins, indents and tab stops to drag.
//! - [`clipboard`]: copy and paste through wlr-data-control; [`dnd`]: files dragged
//!   from and to other programs.
//! - [`keypad`], [`typing`]: the keys of an on-screen keyboard; typing into other
//!   programs (virtual keyboard, input method).
//! - [`screenmap`]: the screens of a desk drawn small, to drag into place.
//! - [`idle`]: whether somebody is at the computer.
//! - [`lock`]: locking the session, one surface for each output; [`gate`]: the look
//!   the lock and login screens share.
//! - [`qr`]: a QR code drawn from its modules.
//! - [`compact`], [`panes`], [`back`]: narrow windows: toolbars whose actions
//!   drop their labels and fold into a "More" menu, panes shown one at a time
//!   with a sliding stack, and one order for Escape.
//!
//! The control modules follow LiteAura's shared web UI (`web/ui/components`): a
//! component of `feedback.js` is in [`feedback`], and so on.
//! - [`anim`]: time-based animations with easing, and hover fades. [`motion`]: what
//!   opens, closes or changes on a surface moves there by itself, for every app.
//! - [`Surface`]: a wl_shm surface with a persistent back buffer, damage tracking per
//!   buffer, zero-copy RGBA upload when the compositor takes it, frame callbacks
//!   for animations paced by the display, and fades done by the compositor
//!   (alpha-modifier) so a fading surface is not redrawn.
//! - [`Keymap`]: keys read through the XKB keymap (layouts, accents, Ctrl shortcuts).
//! - [`glass`]: frosted translucent bodies for the bar, dock, menus, panels and
//!   windows: the compositor's blur (SwayFX) or a cached blurred wallpaper copy.
//! - [`theme`]: every color, size and switch of the look, from JSON files that are
//!   watched and applied while the apps run.
//!
//! - [`app`]: a ready event loop for layer-shell apps: surfaces, input, frame pacing
//!   and a message socket. An app implements [`app::App`] and calls [`app::run`].
//!
//! A client with its own loop (an xdg window, say) implements `Dispatch` for the shell
//! it uses and hands wl_buffer, wl_shm and wl_callback events to lite-ui with
//! [`delegate_ui!`].

pub mod access;
pub mod all;
mod touch;
mod wheel;
mod trace;
pub mod anim;
pub mod app;
pub mod assistant;
pub mod attachments;
pub mod autocomplete;
mod awake;
pub mod back;
pub mod backdrop;
pub mod boxtext;
pub mod button;
pub mod canvas;
pub mod card;
pub mod chart;
pub mod chat;
pub mod chipstrip;
pub mod chrome;
pub mod clipboard;
pub mod code;
pub mod color;
pub mod column;
pub mod compact;
pub mod data;
pub mod datepicker;
pub mod dial;
pub mod dialog;
pub mod dnd;
pub mod edges;
pub mod editorial;
pub mod emoji;
pub mod feedback;
pub mod field;
pub mod fader;
pub mod filechooser;
mod written;
mod fonts;
pub mod fontsample;
pub mod formatbar;
pub mod gate;
pub mod geom;
pub mod glyphs;
pub mod gpu;
pub mod grid;
pub mod head;
pub mod hitmap;
pub mod hosted;
pub mod glass;
pub mod hudmenu;
pub mod icon;
pub mod icons;
pub mod i18n;
pub mod idle;
pub mod image;
pub mod imageview;
pub mod keypad;
pub mod keys;
pub mod layout;
pub mod lock;
pub mod machine;
pub mod mapview;
pub mod markdown;
pub mod marquee;
pub mod media;
pub mod menu;
pub mod motion;
pub mod nav;
pub mod notification;
pub mod objects;
mod outputs;
pub mod overlay;
pub mod pages;
pub mod pagestrip;
pub mod panel;
pub mod panes;
pub mod parts;
pub mod pianokeys;
pub mod pianoroll;
pub mod picker;
pub mod pinned;
pub mod playerbar;
pub mod plot;
pub mod preview;
pub mod qr;
pub mod richbox;
pub mod richtext;
pub mod ruler;
pub mod screenmap;
pub mod recents;
pub mod scene;
pub mod scroll;
pub mod slide;
pub mod stamp;
pub mod sidecolumn;
pub mod sprites;
pub mod stepgrid;
pub mod strip;
pub mod surface;
pub mod swatches;
pub mod tabs;
pub mod talk;
pub mod text;
pub mod textarea;
pub mod timeline;
pub mod tint;
pub mod tone;
pub mod theme;
pub mod loom;
pub mod thread;
pub mod top;
pub mod thumbs;
pub mod tip;
pub mod transport;
pub mod typing;
pub mod video;
pub mod waveform;
pub mod widgets;
pub mod widget;

pub use canvas::Canvas;
pub use color::rgba;
pub use theme::Theme;
pub use geom::{inside, overlaps, R};
pub use keys::{Key, Keymap};
pub use surface::Surface;
pub use text::{Text, Weight};
pub use tint::Tint;

pub use resvg;
pub use resvg::tiny_skia;
pub use wayland_client;
pub use wayland_protocols;
pub use wayland_protocols_wlr;

/// Routes the wl_shm, wl_shm_pool, wl_buffer and wl_callback events of lite-ui
/// surfaces of the client state `$state` to lite-ui.
#[macro_export]
macro_rules! delegate_ui {
    ($state:ty) => {
        $crate::wayland_client::delegate_dispatch!($state: [$crate::wayland_client::protocol::wl_shm::WlShm: ()] => $crate::surface::Ui);
        $crate::wayland_client::delegate_dispatch!($state: [$crate::wayland_client::protocol::wl_shm_pool::WlShmPool: $crate::surface::PoolData] => $crate::surface::Ui);
        $crate::wayland_client::delegate_dispatch!($state: [$crate::wayland_client::protocol::wl_buffer::WlBuffer: $crate::surface::BufFlag] => $crate::surface::Ui);
        $crate::wayland_client::delegate_dispatch!($state: [$crate::wayland_client::protocol::wl_callback::WlCallback: $crate::surface::FrameFlag] => $crate::surface::Ui);
        $crate::wayland_client::delegate_dispatch!($state: [$crate::surface::AlphaManager: ()] => $crate::surface::Ui);
        $crate::wayland_client::delegate_dispatch!($state: [$crate::surface::AlphaSurface: ()] => $crate::surface::Ui);
    };
}
