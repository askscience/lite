# lite-ui

A UI library for Wayland clients drawn on the CPU. It has no Lite-specific code:
a new program can use it without lite-core.

## Modules

| Module | What it gives |
|---|---|
| `app` | the runtime: layer surfaces and ordinary windows, input, message socket, loop |
| `canvas` | `Canvas`, fills, rounded rectangles, circles, shadows, fast blends, `clipped` (draw inside a rectangle only, for scrolled content), `round_corners`, `round_corners_at` (on a part of a card) |
| `text` | `Text`: fonts, glyph cache, measuring, ellipsis, drawing; `draw_fit`, `draw_right`, `draw_center`, `cut`; `wrap` (word wrap into reusable ranges); the `Metrics` trait |
| `icons` | hand-drawn vector icons (gear, wifi, speaker, power, moon, chevrons, backspace, history, ...); `IconFn`, the shape every icon-taking control accepts |
| `image` | SVG and PNG icon loading at a given size |
| `widgets` | card, `card_shell` (shadow and edge only), `window` (a whole surface drawn as a rounded card), highlight, switch, slider, separator, icon tile, `segmented`, `swatch`, `checkerboard`; re-exports `button`, `icon_button`, `Button`, `ButtonKind` |
| `button` | `Button` (label, icon, four kinds, text size, disabled), `button`, `icon_button`, `tool_button`, `round_button` |
| `field` | form controls: `TextField` (one line), `checkbox`, `round_check`, `text_box`, `Spin` and `spin` (a number spinner) |
| `textarea` | `TextArea`: a multi-line editor (wrapping, selection, undo, clipboard events), bare or framed like a field |
| `tabs` | `tabs::paint`: a tab strip with icons and labels |
| `menu` | `select_button` and `Menu`, its drop-down list (also an action menu with icons) |
| `datepicker` | `DatePicker`, a month calendar, and `Date`, a small calendar date |
| `data` | chips (`chip`, `chip_width`, `flow`), list rows (`row_hover`, `nav_row`, `selected_fill`) |
| `editorial` | `eyebrow`, `hairline`, `two_lines` |
| `feedback` | `Toast`, `Snack`, `progress`, `badge`, `Empty` (empty state) |
| `overlay` | `veil` (dims a window under a dialog), `popover` (places a popup next to its control) |
| `dialog` | `Confirm`; `place`, `frame`, `body`, `buttons` for any modal dialog |
| `clipboard` | `Clipboard`: copy and paste through wlr-data-control on a second connection |
| `picker` | `ColorPicker`: saturation and brightness square, hue and opacity bars, keeping the hue on greys |
| `scroll` | `Scroll`: gliding scroll, scrollbar, `reveal` to bring rows into view |
| `compact` | narrow windows: `is_compact`, `Compact`, `COMPACT_MAX` (700 px); `Toolbar`, a bar of `Action`s that drop their labels and fold into a "More" menu |
| `panes` | `PaneStack`: panes side by side while wide, one at a time (sliding) when narrow; `back_button`, `edge` |
| `back` | `BackStack`: one order for Escape, newest layer first |
| `i18n` | translations in LiteAura's catalog format: `t`, `tf`, `tp`, `tn` ([porting.md](porting.md#translations)) |
| `theme` | the theme engine: keys, JSON files, references, watching ([theming.md](theming.md)) |
| `anim` | `Anim` (a value moving over time with easing), `Fades` (hover fades) |
| `keys` | `Keymap`, `Key`: keyboard through the XKB keymap (kbvm), key codes |
| `surface` | `Surface`: wl_shm buffers, damage, frame callbacks |
| `color` | `rgba`, `mix`, `fade`, `over`, HSV (`to_hsv`, `from_hsv`) |
| `geom` | `R` = `(x, y, w, h)`, `inside`, `overlaps`, `inflate`, `union` |

It re-exports `resvg`, `tiny_skia`, `wayland_client`, `wayland_protocols` and
`wayland_protocols_wlr`, so apps use the same versions.

## The app runtime

Implement `App` and call `app::run`:

```rust
pub trait App {
    fn paint(&mut self, id: Id, cv: &mut Canvas);                    // required
    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {}
    fn closed(&mut self, cx: &mut Cx<Self>, id: Id) {}
    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {}
    fn key(&mut self, cx: &mut Cx<Self>, key: Key) {}
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {}
    fn tick(&mut self, cx: &mut Cx<Self>) {}
    fn animating(&self, id: Id) -> bool { false }
    fn wake_in(&self) -> Option<Duration> { None }
    fn fds(&self) -> Vec<BorrowedFd<'_>> { Vec::new() }
    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {}
    fn uses_theme(&self) -> bool { true }                            // false: no theme watch
    fn theme_changed(&mut self, cx: &mut Cx<Self>) { cx.mark_all() } // drop cached drawings here
}

app::run("my-app", |cx: &mut Cx<MyApp>| {
    let bar = cx.create(LayerSpec::bar(30));
    MyApp { /* ... */ }
});
```

`run` connects to the compositor, binds the globals, opens the message socket
`$XDG_RUNTIME_DIR/lite/my-app.sock`, builds the app and loops:

1. `tick`: the app advances its animations and marks what changed.
2. Painting: each surface with damage is painted, only inside the damaged area.
3. Waiting: on the Wayland socket, the message socket and the app's `fds`, until
   an event, the app's `wake_in`, or the next frame while something animates.
4. Dispatching: pointer and keys to `pointer` and `key`, datagrams to `message`,
   readable descriptors to `fd_ready`.

Nothing runs while nothing happens: an idle app sleeps in `poll` and uses no CPU.

### Cx

| Method | Does |
|---|---|
| `create(LayerSpec) -> Id` | a new layer surface |
| `open_window(WindowSpec) -> Id` | a new ordinary window ([Windows](#windows)) |
| `begin_move(id)` | move a window with the pointer (from a press on its header) |
| `set_title(id, title)`, `is_window(id)`, `size(id)` | |
| `destroy(id)`, `exists(id)` | |
| `win(id)` | the `Win` (its `Surface` and layer object), e.g. to change margins |
| `mark(id)` | repaint the whole surface |
| `mark_all()` | repaint every surface |
| `any_shown()` | whether any surface is on screen |
| `mark_area(id, r)` | repaint only `r` |
| `alpha_manager()` | `wp_alpha_modifier_v1`, for fades done by the compositor |
| `pointer()` | which surface the pointer is on, and where |
| `quit()` | leave the loop |

### LayerSpec

`LayerSpec::background(ns)`, `LayerSpec::bar(height)` and
`LayerSpec::overlay(ns, top)` cover the usual cases; the fields (layer, anchor,
size, exclusive zone, margins, keyboard) can be set directly for anything else.

### Windows

`Cx::open_window(WindowSpec { app_id, title, size, min_size })` opens an ordinary
window that the window manager places, moves and closes. It is drawn as the
theme's card: rounded corners, shadow and edge come from the runtime, and the app
never sees them. Its canvas, pointer positions, `configured` sizes and
`mark_area` rectangles all start at the card's corner, so a window app paints a
plain `w`×`h` area.

- The shadow is outside the window geometry and outside the input region: sway
  sizes and tiles the card, clicks on the shadow reach what is under it.
- Only the damaged part of the card is painted, into a buffer kept between
  frames; the corners are rounded only where the damage touches them.
- The close key or button calls `App::close_requested`, which by default closes
  the window and ends the app when no window is left.
- A window has no title bar: a press on the app's header calls `cx.begin_move`.
- The user can make a window as small as its `min_size` (Super and the right
  button drag in sway); `configured` gives every new size. A window at or under
  700 px wide follows LiteAura's narrow rules: compact toolbars
  ([compact](#compact)) and one pane at a time ([panes](#panes)).

Lite's sway config floats windows whose app id starts with `lite-` and gives them
no border ([session.md](session.md)).

### Command line and messages

```rust
if app::command_line("my-app", &["reload"]) {   // false: a command was sent, exit
    app::run("my-app", init);
}
app::send("other-app", "reload");               // false: not running
```

## Drawing

Painting code uses surface coordinates and paints everything; the `Canvas` stands
for the damaged rectangle only, and calls that fall outside it return early. So
one `paint` function serves a full frame and a 20 x 20 px repaint.

```rust
fn paint(&mut self, _id: Id, cv: &mut Canvas) {
    widgets::card(cv, (16.0, 16.0, 300.0, 200.0), 16.0, rgba(26, 29, 39, 1.0));
    self.text.draw(cv, "Title", 32.0, 44.0, 16.0, Weight::Medium, rgba(232, 235, 242, 1.0));
    widgets::switch(cv, 260.0, 30.0, self.on.value());
}
```

Colors and sizes come from the theme: `theme::current().color("palette.accent")`,
`theme::current().num("style.radius")`. An app adds its own keys with
`theme::register` (see [theming.md](theming.md)).

To repaint less, mark only what changed:

```rust
cx.mark_area(id, lite_ui::geom::inflate(button_rect, 2.0));
```

## Controls

Every control draws with the theme's keys (`control.*`, `palette.*`; see
[theming.md](theming.md)), takes its hover as a number from 0 to 1, and returns or
exposes the rectangles the app hit-tests. Words come from the app: no control
holds a string of its own. Icons are passed as `icons::IconFn` (or a closure),
so an app hands its own icons the same way as lite-ui's.

### button

```rust
use lite_ui::button::{self, Button, ButtonKind};
button::button(cv, &mut text, r, "Save", ButtonKind::Primary, hover);       // plain, 14 px
let stop = Button::new("Stop", ButtonKind::Primary).icon(icons::stop).size(13.5);
let w = stop.width(&text);                                                  // label + icon + padding
stop.paint(cv, &mut text, (x, y, w, 36.0), hover);
Button::new("Reset", ButtonKind::Secondary).disabled(true).paint(cv, &mut text, r, 0.0);
button::tool_button(cv, cx, cy, 32.0, icons::close, muted, hover);          // round, icon at 60%
button::round_button(cv, cx, cy, 32.0, icons::plus, hover);                 // accent disc
```

`ButtonKind`: `Primary` (accent), `Secondary` (faint fill), `Ghost` (no fill
until hovered), `Danger` (ghost in the danger color). `Button::width` measures
with any `text::Metrics`, so layout code is tested without fonts.

### field

`TextField` is the one-line field. Next to it:

```rust
field::checkbox(cv, (x, y, 18.0, 18.0), done, hover);           // square
field::round_check(cv, cx, cy, 22.0, done, None, 1.5, hover);    // a task's ring
field::text_box(cv, r, done, None, 1.5, ink, hover);             // text-colored, over the wallpaper

let mut min = Spin::new(30, 59, true);                           // value, max, wrap round
min.step(1);                                                     // a click on spin_parts(r).up, or the wheel
min.key(&key);                                                   // Up, Down, digits, Backspace
field::spin(cv, &mut text, r, two_digits(min.value), focused, [h_up, h_value, h_down]);
```

### textarea

A multi-line editor: soft wrapping (only the edited line is measured again),
cursor, selection with mouse and Shift, word moves, undo and redo, damage
rectangles, scrolling. The app owns the clipboard: `key` answers
`TaEvent::Copy(text)`, `Cut(text)` and `Paste`.

```rust
let mut notes = TextArea::new(TaStyle::field(13.5));   // framed like a TextField, padding 10 x 8
notes.max_len = 10_000;
notes.ctrl_enter_submits = true;                       // Ctrl+Enter answers TaEvent::Submit
notes.set_text(&task.notes, &text);
notes.set_rect((x, y, w, notes.height(3)), &text);     // grows with its text, three lines at least
match notes.key(key, &text) {
    TaEvent::Changed | TaEvent::Cut(_) => save_later(),
    TaEvent::Submit => blur(),
    _ => {}
}
if let Some(r) = notes.take_damage() { cx.mark_area(id, r) }
notes.paint(cv, &mut text, "Notes");
```

`TaStyle` sets the text size, weight, line height, padding, `single_line` (a
borderless one-line field that scrolls sideways) and `framed`.

### tabs

```rust
let tabs = [Tab { label: "Alarms", icon: my::alarm }, Tab { label: "Timers", icon: my::timer }];
let labels = tabs::labels_shown(&text, r, &tabs, compact::is_compact(w)); // at layout
tabs::paint(cv, &mut text, r, &tabs, selected, labels, |i| fx.get(i));
let hit = tabs::rect(r, tabs.len(), i);
```

### menu

```rust
let (cx, cy) = menu::select_button(cv, &mut text, r, &label, hover, open);
icons::chevron_down(cv, cx, cy, 16.0, muted);
let m = Menu::open(&text, &names, Some(chosen), r, (w, h));   // under r, or over it
m.row_rect(i);                                                 // hit areas; m.scroll(dy) for long lists
m.paint(cv, &mut text, |i| fx.get(i), |cv, x, y| icons::check(cv, x, y, 16.0, accent));
```

An action menu has an icon before each label and colors its rows (danger,
faint): `Menu::open_with_icons(&text, &labels, anchor, (w, h))`, then
`m.paint_actions(cv, &mut text, hover, |i| color(i), |cv, text, i, x, y, fg| icon(cv, x, y, 16.0, fg))`.

### compact

LiteAura's rule for narrow windows: at or under `COMPACT_MAX` (700 px) a window
is compact. Its toolbars keep every command but take less room: an action with
an icon drops its label and shows a round icon, captions and status text step
back (the app asks `compact::is_compact(w)`), and the trailing actions that
still do not fit fold, from the end backwards, into one "More" (⋯) menu at the
end of the bar. Nothing is removed and no bar scrolls sideways. Put the primary
actions first and mark an action `keep()` to pin it. A bar that overflows while
wide folds the same way.

```rust
let mut bar: Toolbar<Hit> = Toolbar::new(Align::End);   // kept in the app: its lists are reused
(bar.gap, bar.icon_w, bar.icon_size) = (2.0, 32.0, 20.0);
let acts = [
    Action::icon(Hit::Pin, my::pin, "Pin").active(pinned),
    Action::button(Hit::Save, "Save", ButtonKind::Primary).with_icon(my::save).keep(),
    Action::icon(Hit::Delete, my::trash, "Delete").kind(ButtonKind::Danger),
];
bar.layout(&text, &acts, r, compact::is_compact(w));           // placed + folded + more
for (r, id) in bar.hits() { hits.push((r, id.unwrap_or(Hit::More))) }
bar.paint(cv, &mut text, &acts, |h| fx.get(h), fx.get(Hit::More));
// a press on More:
if let Some(r) = bar.toggle_menu(&text, &acts, (w, h)) { cx.mark_area(id, inflate(r, 14.0)) }
// over everything, and the rows' hits:
for (r, i) in bar.menu_rows() { hits.push((r, Hit::MoreRow(i as u8))) }
bar.paint_menu(cv, &mut text, &acts, |i| fx.get(Hit::MoreRow(i as u8)));
let chosen = bar.menu_action(&acts, i);                         // None when disabled
```

`paint_with` and `paint_menu_with` take a closure that may draw an icon itself
(a color swatch, a letter). `Compact::new(max)` follows the width and says when
the window switches. A tab strip with icons follows the same rule with
`tabs::labels_shown(&text, r, &tabs, compact)`: icons only when compact.

### panes

LiteAura's `paneStack`. A window with a rail or a list and a detail lays them out
side by side while wide (with its own code). Narrow (at or under 700 px, or
`max_width(px)`), they are a stack: the first pane is the floor and fills the
area; a pane opened with `show` slides in over it from the right (the theme's
`style.animation_speed`; none when animations are off) and has an icon-only
Back at the start of its header bar; Back and Escape pop it. While wide `show`
moves nothing but is remembered, so a window made narrow opens on the same pane.
A strip that is not a pane (a header, a row of sections) keeps its place above.

```rust
let mut nav = PaneStack::new(&[Pane::List, Pane::Note]);   // floor first
nav.resize(w);                       // in configured: true when the layout switched
nav.show(Pane::Note);                // a row was opened
nav.back();                          // its Back button, Escape: slides out
nav.close(Pane::Note);               // the note was deleted: it and the panes above
nav.reset();                         // back to the floor at once
nav.is_stacked(); nav.top(); nav.shows(p); nav.running();

// Layout: stacked, every pane fills the area at rest. Painting:
match nav.frame(area.2) {
    Frame::Still(p) => paint_pane(cv, p),
    Frame::Slide { under, over, dx } => {
        paint_pane(cv, under);
        panes::edge(cv, area, dx);                     // the moving pane's shade
        cv.shifted(dx, 0.0, |cv| { fill_bg(cv, area); paint_pane(cv, over) });
    }
}
panes::back_button(cv, cx, cy, fx.get(Hit::Back));    // stacked, in the top pane's bar
// tick: if nav.tick() { cx.mark_area(id, area) }; animating: nav.running()
// a press while nav.running(): nav.settle() and repaint
```

Only input for the top pane counts while stacked (hit areas come from what was
painted; scroll handlers check the top pane). `Canvas::shifted` paints a pane
laid out at rest where the slide has it, so a slide costs no new layout.

### back

```rust
back.push(Layer::Menu);              // opened
back.remove(Layer::Menu);            // closed by itself
match back.pop() {                   // on Escape: the newest layer first
    Some(Layer::Menu) => close_menu(),
    Some(Layer::Pane) => { nav.back(); }
    _ => close_window(),
}
```

An app that keeps its popups in its own state can follow the same order by
hand: menus and popups close first on Escape, then panes, then the window.

### datepicker

```rust
let mut p = DatePicker::open(&text, chosen, today, field, (w, h), vec!["Today".into(), "Clear".into()]);
p.title = format!("{} {}", month_names[p.month.month as usize - 1], p.month.year);
p.paint(cv, &mut text, &weekday_names, |part| fx.get(part), |cv, x, y, next| arrow(cv, x, y, next));
for (r, part) in p.parts() { /* Part::Prev, Next, Day(Date), Shortcut(i) */ }
```

`Date { year, month, day }` has `new`, `add_days`, `add_months`, `weekday`
(Monday 0), `first_of_month`, `to_days` and `from_days`, so lite-ui needs no date
library; an app converts from its own type in two lines.

### data

```rust
let widths = labels.iter().map(|l| data::chip_width(&text, l, false, false));
let bottom = data::flow(widths, x, y, max_w, data::CHIP_H, 6.0, &mut rects);    // wraps in rows
data::chip(cv, &mut text, rects[i], labels[i], None, i == chosen, hover, None);  // Some(h): remove cross
data::row_hover(cv, row, hover);
let fg = data::nav_row(cv, &mut text, row, "Today", "3", Tone::Neutral, active, hover);
my::icon(cv, row.0 + data::NAV_ICON_X, row.1 + row.3 / 2.0, 16.0, fg);
```

### editorial

```rust
editorial::eyebrow(cv, &mut text, x, y, "OVERDUE", Some(danger));
editorial::two_lines(cv, &mut text, x, row.1, row.3, &title, &subtitle, fg, max_w);
editorial::hairline(cv, row.0, row.1 + row.3 - 0.5, row.2);
```

### feedback

```rust
toast.show(message, false);              // feedback::Toast, gone after TOAST_TIME
cx.mark_area(id, toast.place(&text, w, h));
toast.paint(cv, &mut text);              // in tick: if toast.expire(now) { mark its rect }

let s = Snack::layout(&text, (w, h), &message, Some("Undo"));      // a message with an action
s.paint(cv, &mut text, Some("Undo"), hover, |cv, x, y| my::undo(cv, x, y, 15.0, accent));

feedback::progress(cv, bar, 0.4, paused);
feedback::badge(cv, &mut text, right, cy, "12", Tone::Danger);

let h = empty.layout(&text, body, w);    // feedback::Empty keeps its line breaks
empty.paint(cv, &mut text, (0.0, y, w, h), my::alarm, title, body);
```

### overlay and dialog

```rust
overlay::veil(cv, (0.0, 0.0, w, h));                         // dims the window
let r = overlay::popover(anchor, 260.0, 300.0, (w, h));      // under the anchor, or over it

let r = dialog::place((w, h), 400.0, 300.0);
let body = dialog::frame(cv, &mut text, (w, h), r, "New list"); // veil, card, title
for (b, label) in dialog::buttons(&text, r, &["Cancel", "Save"]).into_iter().zip(["Cancel", "Save"]) { /* ... */ }

let mut c = Confirm::new(question, "Delete", "Cancel", true); // danger
c.layout(&text, w, h);                                        // c.ok_r, c.cancel_r
c.paint(cv, &mut text, (0.0, 0.0, w, h), [hover_cancel, hover_ok]);
```

### clipboard

```rust
let mut clip = Clipboard::connect();                 // None without wlr-data-control
clip.set(text);                                       // copy
if let Some(t) = clip.request() { paste(t) }          // our own text comes at once
// poll clip.fd() and clip.paste_fd() in App::fds; on paste_fd: clip.paste_ready()
```

## LiteAura component -> lite-ui module

The control modules follow LiteAura's shared web UI (`web/ui/components/*.js`), so
a ported plugin finds a component where its file name says. Missing pieces are
added to the matching module when an app needs them, never drawn inside one app.

| LiteAura component | lite-ui |
|---|---|
| `autocomplete.js` | not yet |
| `button.js` | `button`: `button`/`Button` (button), `icon_button` and `tool_button` (iconButton, toolButton), `round_button`; controlButton: window chrome comes from the runtime; menuButton: not yet |
| `card.js` | `widgets::card`, `widgets::separator` (divider); panel, section, stack, row, disclosure: not yet |
| `choice.js` | `widgets::segmented`, `widgets::swatch`; with icons: `tabs` |
| `composites.js` | not yet (LiteAura artifacts) |
| `data.js` | `data`: `chip`, list rows (`row_hover`, `nav_row`); avatar: `widgets::icon_tile` (initials); stat, keyValue: not yet |
| `dial.js` | not yet (a rotary knob); a stepped number is `field::Spin` |
| `dialog.js` | `dialog`: `Confirm` (confirmDialog), `place`/`frame`/`body`/`buttons` (formDialog; promptDialog with a `TextField`) |
| `editorial.js` | `editorial`: `eyebrow`, `hairline` (hairlineList), `two_lines` (hairlineRow); metaLine, largeTitle: not yet |
| `element.js` | not needed (a DOM helper) |
| `feedback.js` | `feedback`: `Toast` (toast), `Snack`, `progress`, `Empty` (emptyState), `badge`; spinner, skeleton: not yet |
| `field.js` | `field`: `TextField` (field, input), `checkbox`, `Spin` (number and time inputs); `textarea::TextArea` (textarea); `menu` (selectControl, select); `widgets::switch` (toggle); `widgets::slider` (slider); `datepicker` (date inputs); toggleRow, searchBar: not yet |
| `glow.js` | not yet (costly on the CPU) |
| `layout.js` | `toolbar` (with `compact` and `fold`): `compact::Toolbar`; controlGrid, controlCard, controlGroup: not yet |
| `levelMeter.js` | not yet |
| `media.js` | not yet |
| `menu.js` | `menu`: `Menu` (menuSurface, menuItem) |
| `notifications.js` | not in lite-ui (desktop notifications belong to the shell) |
| `overlay.js` | `overlay`: `veil` (under modal); modal: `dialog`; `popover` (popover.js); sheet, floating, tooltip: not yet |
| `panes.js` | `panes::PaneStack` (paneStack) |
| `resize.js` | not yet |
| `tabs.js` | `tabs` (tabStrip, tab) |
| `timeline.js`, `timeScale.js` | not yet |
| `waveform.js` | not yet |
| `widget.js`, `widgetRecent.js` | lite-core `widgets` (the desktop widget host) |
| `../compact.js` | `compact`: `is_compact`, `Compact` (compactToolbar's width rule), `Toolbar` (compactToolbar: icon-only actions, the More menu) |
| `../backStack.js` | `back::BackStack` (pushBack, removeBack, popBack) |

## Text

`Text::new()` reads nothing from disk until the first character. Each face
(Regular, Medium, Italic, MediumItalic, Mono, MonoBold) is mapped from its font
file the first time that weight is used; characters missing from a face come from
DejaVu Sans. Glyphs are rasterized once per (weight, char, size) and kept.

| Call | Does |
|---|---|
| `draw(cv, s, x, baseline, size, weight, color) -> end_x` | draws one line |
| `width(s, size, weight)` | its width in pixels |
| `fit(s, size, weight, max)` | `s` cut with an ellipsis to fit `max` (a new `String`) |
| `draw_fit(cv, s, x, baseline, size, weight, color, max)` | draws `s` cut with an ellipsis, allocating nothing |
| `draw_right(..., right, ...)`, `draw_center(..., cx, ...)` | draws aligned on a right edge or a center |
| `cut(s, size, weight, max)` | where `fit` would cut (`None`: it fits) |
| `wrap(s, size, weight, max, &mut lines)` | word wrap into byte ranges, reusing `lines` |
| `advance(c, size, weight)` | one character |

`text::Metrics` (`adv`, `width`) is the measuring half of `Text`. Layout code
that takes `&impl Metrics` (`text::wrap`, `TextArea`, `Menu::open`,
`DatePicker::open`) is tested with a fixed width, without fonts.

```rust
let mut lines = Vec::new();                       // kept between layouts
text.wrap(body, 13.0, Weight::Regular, 280.0, &mut lines);
for &(a, b) in &lines {
    text.draw_center(cv, &body[a..b], cx, y, 13.0, Weight::Regular, muted);
    y += 19.0;
}
```

Fonts are looked up in `LITE_UI_FONT_DIR`, then the Roboto folders of Alpine,
Debian and Arch; DejaVu is the fallback and the source of the monospace faces.

## Animations

```rust
let mut a = Anim::new(0.0);
a.to(1.0, anim::NORMAL, Ease::OutCubic);   // start moving
a.value();                                  // where it is now (by the clock)
a.running();                                // still moving?
```

Values follow the clock, not frames: a slow frame skips ahead instead of slowing
the animation. Return `true` from `animating` while one runs and the runtime
paces frames by the compositor's frame callbacks.

`Fades<K>` keeps a hover fade per key: `hover(Some(k))` starts fading `k` in and
the previous one out, `get(k)` gives 0..1, `running()` lists the keys still
moving (to mark their areas).

## Surface without the runtime

lite-chat has its own loop (it can be an xdg-shell window). Such a client creates
`Surface::new(wl_surface)`, calls `resize`, `invalidate(r)` and
`draw(&shm, &qh, animating, |cv| paint(cv))`, and routes lite-ui's Wayland events
with `lite_ui::delegate_ui!(State);`.

## Environment

| Variable | Effect |
|---|---|
| `LITE_UI_FONT_DIR` | a folder searched first for the Roboto files |
| `LITE_UI_TRACE=1` | prints the area and time of every frame on stderr |
| `LITE_UI_SWIZZLE=1` | converts buffers to BGRA even when RGBA upload is possible |
| `LITE_UI_CPU_FADE=1` | panels fade on the CPU even when the compositor could do it |
| `LITE_LANG` | the interface language for `i18n` (else `LC_ALL`, `LC_MESSAGES`, `LANG`) |
| `LITE_I18N_DIR` | a folder of catalogs (`<app>/<code>.json`) searched instead of the installed ones |
