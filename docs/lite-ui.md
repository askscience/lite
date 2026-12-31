# lite-ui

A UI library for Wayland clients drawn on the CPU. It has no Lite-specific code:
a new program can use it without lite-core.

## Modules

| Module | What it gives |
|---|---|
| `app` | the runtime: layer surfaces and ordinary windows, input, message socket, loop |
| `canvas` | `Canvas`, fills, rounded rectangles, circles, `soft_shadow` (a smooth drop shadow computed per device pixel: no rings at any scale, nothing under a see-through body) and `shadow` (the same, sized as stacked rings), fast blends, `clipped` (draw inside a rectangle only, for scrolled content; it skips its closure when the damaged area misses the rectangle, so build hit zones from the layout, never inside it; a rectangle as wide as the canvas is painted straight into it, without a layer), `round_corners`, `round_corners_at` (on a part of a card) |
| `text` | `Text`: fonts, glyph cache, measuring, ellipsis, drawing; `draw_fit`, `draw_right`, `draw_center`, `cut`; `wrap` (word wrap into reusable ranges); the `Metrics` trait |
| `icon` | icons by name from the icon library (LiteAura's catalog and sets): `draw`, `pixmap`, `exists`, `preview`, `generation`; set, theme override and base resolution, accent tint, memory and disk caches ([icons.md](icons.md)) |
| `icons` | `IconFn`, the shape every icon-taking control accepts, and the catalog names controls use most as `IconFn`s (`icons::trash` draws `ui/trash`); `logout` and `detach`, still drawn with paths |
| `image` | SVG and PNG icon files (other programs' icons) at a given size; `cover_file`, a picture file cut to a size (on a thread); `svg` and `svg_size` for a picture of a document; `halved`, a large picture made small with every pixel counted; `blend_scaled`, a small one that grows or moves between the pixels |
| `widgets` | card, `card_shell` (shadow and edge only), `card_shadow` (the shadow alone), `card_edge_inside` (the edge inside a card whose shadow the compositor draws), `compositor_shadow` (the card's shadow as SwayFX parameters), `window` (a whole surface drawn as a rounded card), highlight, switch, slider, separator, icon tile, `segmented`, `swatch`, `checkerboard`; re-exports `button`, `icon_button`, `Button`, `ButtonKind` |
| `button` | `Button` (label, icon, four kinds, text size, disabled), `button`; `IconButton`, every button that is only an icon (size, shape, color, face, active, selected, disabled), with `tool_button` and `round_button` as short forms; `icon_button` (the hover alone, for an icon the app draws) |
| `field` | form controls: `label` (the caption over a control), `frame` (the box of a field), `TextField` (one line, `secret` for passwords; `paint_labelled` with its caption), `checkbox`, `round_check`, `text_box`, `Spin` and `spin` (a number spinner), `search_bar` (a search pill with a clear button; `search_ground` paints the pill alone, for a `TextArea` inside), `ToggleRow` (a switch with its label and hint), `hint` and `hint_height` (the wrapped help or error line under a control, `field({ hint })`) |
| `textarea` | `TextArea`: a multi-line editor (wrapping, selection, undo, clipboard events), bare or framed like a field |
| `code` | `CodeView`: a code editor (line numbers, syntax spans and marks from the app's `Decor`, selection, smart indent, comment, bracket match, undo, wrap) built for 5 MB texts on the netbook; `viewer` for text only shown (no cursor line); `Buffer`, text kept in chunks of lines |
| `tabs` | the strip of an app's pages: `tabs::paint` (equal cells in a given rectangle); [`top`](#the-top) places the one of a window; `OpenPages`, the same strip for the pages a person opened (a mark, a name, a cross, a + after them: a browser, an editor, a terminal) |
| `chrome` | a window's controls (LiteAura's `.tile-header-controls`): Close and Full screen at the left of the header, `INSET` (where the app's own header starts), `rect`, `hit`, `paint`; the window menu the top bar shows (`MenuEntry`, `from_actions`, `from_tabs`, `from_menu`, `numbered`, `pick`, the `app-menu` messages) and its strings in 26 languages ([Window controls](#window-controls)) |
| `menu` | `Select` (the closed control, `lead` room for an icon: its label cut before the chevron, open, hovered, disabled, small) and `Menu`, its drop-down list with the check on the chosen item (also an action menu with icons); `ContextMenu`, a right-click menu with a heading, separators, check marks, disabled rows and submenus; `Menu::open_choices` and `paint_choices` give every item an icon |
| `assistant` | `Assistant`, the assistant's look everywhere: a field of dots with a wave through it, calm at rest and full at work, its states (`Voice`) and its `Gestures` (tap, double tap, long press with LiteAura's timings) ([assistant](#assistant)) |
| `tone` | the tone of the window in use, for the dock, the launcher and the menus of the bar: `Follower`, `ask`, `parse`; the runtime answers for every app ([Tone](#tone)) |
| `datepicker` | `DatePicker`, a month calendar (Monday first, or any `first_weekday`), and `Date`, a small calendar date |
| `chipstrip` | `ChipStrip`: a row of chips that never wraps; wider than its row it scrolls sideways (wheel, drag past `SLOP` (8 px; a row that fits never drags, so a wobbly click is still a click), `reveal`) and `paint_fades` fades the edge with more (LiteAura's `.music-chips--scroll`); chips act on release unless the row was dragged |
| `pinned` | tags, categories and topics (`Pinned`): one button that opens a menu with all of them (a card, a sheet in a narrow window; grouped, with a search), each with a pin; the pinned ones and the one in use in a single line of chips; `Pins`, the file they are kept in, and `tool`, the MCP tool that lists and changes them. See [Tags](#pinned) |
| `data` | chips (`chip`, `chip_width`, `one_line` with a "+N" for the rest, `flow`, for dialogs and sheets only), list rows (`row_ground`, `row_hover`, `selected_fill`), sidebar entries (`nav_row`, `nav_icon` when folded to icons, `nav_ground`), `avatar` (a round photo or initials on a color from the name; `avatar_photo` makes the round photo once), `KeyValue` (label and value rows) |
| `editorial` | `eyebrow`, `hairline`, `two_lines`, `large_title` (a view's big title with its meta beside it) |
| `chat` | the assistant's controls (LiteAura's chat cards): `bubble` (the user's message), `pending` (spinner and status line), `fold_head`/`fold_body` (the Thinking fold), `StepsHead`/`steps_head` (the slim line for everything the assistant did: icon or spinner, summary, error sign, chevron), `StepRow`/`step_row` and `StepDetails` (its opened list: a row per step, ×N, the fields or the error of an opened one), `ResultRow`/`result_row` (something made, changed or removed: one row with a strip in its app's color, that opens it), `PictureRow`/`picture_row` (a result with a picture: the cover behind its title and the round button), `picture_button`, `AskSpec`/`AskView` (approval, question, plan and choice cards: text, code, steps, option rows or chips, a field, buttons, the outcome once answered; `plain` leaves the card out: a question is part of the talk), `stopped_mark`, `gauge` (the context window ring) |
| `feedback` | `Toast` (`show_for` for a longer one, `hide` ends it early), `Snack`, `progress`, `badge`, `Empty` (empty state; `paint_in` lays it out in a pane), `spinner` (a turning arc while something loads) |
| `strip` | controls for a narrow strip worked by one finger on black, like the Touch Bar: `Key` (icon, name, on, the main one), `app`, `slider` and `along`, the `Ink` with the theme's accent ([touchbar.md](touchbar.md)) |
| `panel` | a small screen with no compositor on it: `Panel` (a DRM card, showing what `hosted` painted), `Touches` (a digitizer), `KeyWatch` (one key, such as Fn), `Keys` (a keyboard of a few keys, `uinput`) |
| `chart` | live figures: `Series` (a ring buffer of samples), `sparkline` (line and area history with a crosshair), `tip` (its readout), `meter` (a level bar), `bars` (bar histories and per-core bars), `tone` (normal, warm, hot) |
| `overlay` | `veil` (dims a window under a dialog), `popover` (places a popup next to its control), `Modal` (a titled card over the window, normal or wide, with a close button and a body that may scroll), `Sheet` (LiteAura `sheet`: a card rising from the bottom edge of a narrow window, full width, up to 82% of its height, a grip, no title; a press outside closes it) |
| `card` | `card`, `panel`, `Section` and `section` (a titled group), `divider`, `Disclosure` (a header that opens and closes its content) |
| `backdrop` | a picture as the ground of a card, fading into a color taken from it: `Backdrops`, `Fade`, `Tones`, `dominant`, `cover` |
| `recents` | the content of the Recent widgets: the first file's page large, the others as rows |
| `widget` | the content of a desktop widget card: its color (`Hue`, `character`, `tint`, `ground`), `body`, `head`, `count`, `ring`, `line`, `hill`, `empty_layout`/`empty`, `row` (with `Art`), `stat`, `tiles_layout`/`tile`, `action` and the smaller `disc`, `meter`, `fit_rows`, `initials` |
| `edges` | the sides and corners of a window that resize it: `at` (which one is at a point), run by the runtime for every window ([Windows](#windows)) |
| `dialog` | `Confirm`; `Prompt` (a message and a text field); `Form` (labelled text, password, switch and choice fields); `place`, `frame`, `body`, `buttons` for any modal dialog |
| `filechooser` | `FileChooser`: open one or more files, save under a name (overwrite question), choose a folder, drawn inside the app's window; places, recent locations, drives, crumbs, a virtualized list, type filters, new folder, hidden files; a sheet under 700 px. `model`: the listing order, filters, crumbs, selection and save checks without a display; `folder_icon`, `file_icon` (shared with Files) |
| `thumbs` | `Thumbs`: small pictures of files made on one worker thread and kept (24 MB): pictures cut or fitted, turned by their EXIF orientation, a PDF's first page (`pdftoppm`, when installed), a text file's first lines; `dimensions`, `contain` |
| `attachments` | files that go with a message: `paint` draws a tile or a card with a remove button, `flow` lays them out in rows |
| `autocomplete` | `Autocomplete`: the suggestions list under a text field (a combobox: Mail's recipients); the owner looks up and hands over `Suggestion`s (title, second line, avatar initials) |
| `clipboard` | `Clipboard`: copy and paste through wlr-data-control on a second connection |
| `dnd` | files dragged from and to other programs (`wl_data_device`): `App::takes_drops`, `drag_over`, `dropped`; `Cx::drag_files` starts a drag |
| `qr` | a QR code from its modules (any encoder's matrix): `pixmap` makes it once, whole pixels per module with the quiet zone, `paint` lays it on the canvas (LiteAura: the `remote-qr` images) |
| `picker` | `ColorPicker`: saturation and brightness square, hue and opacity bars, keeping the hue on greys |
| `richtext` | a read-only rich text view: `Doc` of `Block`s (paragraphs of styled `Span`s with bold, italic, monospace and links; headings, list items, quotes, code blocks, rules, pictures), `layout` into lines for a width, `paint` (only the lines in the damaged area; pictures through a callback, a placeholder until they come), `hit` (links, pictures), `image_box`, `plain_lines` |
| `screenmap` | `ScreenMap`: the screens of a desk drawn small, to drag into the places they stand in (Settings > Devices); `attach`, `tidy`, `resized`: screens touch and never overlap |
| `scroll` | `Scroll`: gliding scroll, scrollbar, `reveal` to bring rows into view, `jump` (no glide: a view that opens scrolled), `pane` (what scrolls, see [Scrolling](#scrolling)) |
| `slide` | how a scrolled page moves the pixels it has; `fixed` for what an app paints over it |
| `compact` | narrow windows: `is_compact`, `Compact`, `COMPACT_MAX` (700 px); `Toolbar`, a bar of `Action`s that drop their labels and fold into a "More" menu |
| `panes` | `PaneStack`: panes side by side while wide, one at a time (sliding) when narrow; `back_button`, `edge` |
| `pages` | `PageView`: a document's pages in one scrolling column at a zoom (fit width, fit page, zoom about a point, page and screen coordinates, `reveal`, binary-searched visible pages); `blit`, `blit_scaled`, `fill_cut` (pixels cut to a view without a layer) |
| `ruler` | `Ruler`: a page's rulers (centimetres or inches, thinning out with the zoom) with `Marks`: margins, indents, tab stops; `hit`, `moved`, `off` for the drag |
| `pagestrip` | `PageStrip`: page thumbnails with labels down a side bar or across the top, the active page, visible range, drag to reorder |
| `formatbar` | `FormatBar`: a formatting row (LiteAura's `.word-format`, `.calc-format`): tools, value boxes and color tools in groups on one line; whole groups fold into a panel under More when narrow |
| `sidecolumn` | `SideColumn`: the column of sections at the side of a window: it scrolls by itself (wheel, touchpad, keyboard), is cut to its place, and brings the chosen entry into view when it or the window's height changes. Every fixed column of entries goes through it: a window can always be shorter than its list |
| `swatches` | `Swatches`: the color palette popup of a formatting row, with an automatic or empty choice and a custom color; `dot`: one round color of a row in the page, placed with `data::flow` |
| `emoji` | `pieces`, `next`, `prev`: a text split into what the eye takes for one character; the colour pictures of the system's emoji font |
| `glyphs` | `GlyphCache`: glyphs of a document's own fonts, their coverage kept at quarter-pixel places (3 MB, LRU by generation) |
| `gpu` | thousands of moving dots drawn by the graphics card, on a transparent surface right above the app's: `Layer::new(&surface)`, `ready`, `draw(List)`; `Paper` is what dots are laid on, a `List` for the card or a `Canvas`, with a `Pen` of one color and a rounded clip. The card is reached through the small program `lite-gl` ([gl/README.md](../gl/README.md)): without it, or when it fails, `Layer::new` is `None` or `draw` says `Broken`, and the app paints the same dots on its canvas (lite-thread) |
| `grid` | `Grid`: a virtualized cell grid (Calc): sizes by `Axis`, headers, frozen panes, zoom, selection, edges to drag, `leftward` (columns from right to left), `plain` (no grid lines); the app paints the cells that show |
| `plot` | charts of a table's numbers (Calc): columns, bars, lines, areas, pie, ring, scatter, radar, mixed kinds, two axes, with a tidy axis and a legend |
| `boxtext` | styled text in a box (Impress): `layout` at any zoom with the same line breaks, bullets, shrinking to the box, letters set apart; `Editor`, the text being typed in it |
| `richbox` | text of many looks in a box (decks of other programs): paragraphs with spans of their own size, weight and color, bullets, indents, spacing, columns, tabs; `layout`, `paint`, `shrink`, `Laid` for the `boxtext` editor |
| `objects` | objects on a canvas (Impress): `handles`, moving and resizing with snapping, the frame and its guides; `turned` and `paint_turned` for an object at an angle |
| `mapview` | `MapView`: the viewport of a map in Web Mercator (centre, zoom, bearing, drag, zoom about a point, fit a box, glide) over one `Picture` a little larger than the view: moving it copies pixels, `wants` says when to draw the next (on a worker) and for which `Camera`; `to_screen`, `to_geo` |
| `column` | `Column`: a scrolling column of controls described top to bottom (a side panel, a settings page; `begin_page` keeps the margins and the width of a page): `title`, `group`, `heading`, `pairs`, `meter`, `para`, `row`, `buttons`, `segment`, `toggle`, `slider` (with `slider_at`), `select`, `card`, `stats`, `empty`, `progress`, `spinner`, `field` (the app paints it), with `hit`, `rect_of`, `reveal` from the same rectangles |
| `imageview` | `ImageView`: a picture fitted to its view, zoomed about a point (wheel, keys, double click toggles fit and actual size), panned, never past its edges; `paint_scaled` samples only the damaged part (nearest while moving, bilinear at rest) |
| `tip` | `Tip`: a small card with a title and a text beside what it is about (a note on a cell, what a field takes): placed right, left, under or over it with room, wider for a long text, ends in dots when there is none |
| `dial` | `Dial`: a rotary number control (drag, wheel, Shift for fine steps, double click resets); `paint` draws knob, arc, value and label |
| `timeline`, `stepgrid`, `pianoroll` | music editing: `Scale`, ruler, lane grid and playhead, and the same in seconds with clips for video; rows of steps; notes on rows of any tuning |
| `marquee` | `Marquee`: the rectangle drawn on empty ground to select what it touches; `picked` adds with Shift or Ctrl, `pull` scrolls at the edges |
| `pianokeys` | `PianoKeys`: a piano to play with the mouse, a finger or the computer's keys (`note_of`, by place and not by letter) |
| `fader` | a vertical fader in dB, and `Meter`: a level bar with peak hold and a clip light that says when it moved |
| `media` | pictures of a page: `Card` (a picture with its title on it, in two lines for a headline: square, 16:9, 16:10, 2:3, or round with the title under it; progress, a play button under the pointer), `artwork`, `grid` and `grid_x`, `card_height_for`, `art_progress`, `art_badge`, `heading`, shelves (`shelf_parts`, `shelf_head`, `shelf_columns`), the older `hero` banner and `progress_line` |
| `tint`, `head`, `top`, `playerbar`, `parts` | the look of an app: a page's tones, its head (`head::stage`: the picture behind centered texts, as on a start page), the top of its window, the bar of what plays, tiles and rows ([The look of an app](#the-look-of-an-app)) |
| `video` | video on subsurfaces ([video.md](video.md)): `VideoView` (a desynchronised picture subsurface scaled by `wp_viewporter`, and an overlay subsurface painted with a `Canvas` only when it changes, both without input), `FrameTarget` (`Send`: a decoder thread fills shared-memory XRGB8888 buffers and presents them, skipping frames the compositor has not asked for), `fit` (a picture's place in a box, keeping its shape); `crop` shows a part of the picture, `present_areas` redraws only what a frame changed, `asked` says whether the compositor wants one (not for a hidden surface) |
| `idle` | `Idle`: whether there was no input for a while (`ext-idle-notify-v1`), for what may rest when nobody looks |
| `waveform` | a sound's waveform from peak buckets (`columns`, `paint`, `paint_columns`: one 2 px bar per 3 px column, progress and selection colors, `columns_for`), `meter` (a level bar, green to amber to red) and `level_of` (a block's peak on a -50..0 dB scale): the Recorder's live view and player |
| `hitmap` | `scan` and `print`: an app's `hit_at` sampled on a grid into one box per target, printed as `<app> hit <target> x y w h` (the `debug hits` message that `scripts/click-test.py` and `scripts/check-hits.py` read) |
| `back` | `BackStack`: one order for Escape, newest layer first |
| `lock` | the session lock (`ext-session-lock-v1`): an app whose `locks_session` is true locks as it starts, gets one surface per output (`Cx::lock_surfaces`, outputs plugged in later too) and hears `session_lock`; only `Cx::unlock_session` ends it ([lock.md](lock.md)) |
| `hudmenu` | the menus of the top bar (LiteAura's `hudMenuShared.js`): a menu says what it holds as a list of `Part`s (`Figure`: one large value or name with its unit, the line under it, round buttons or a switch; `Heading` with small buttons; `Slide`: icon or mute button, track, readout; `Row`: icon, title, sub line, value, lock, chosen with a check, busy, buttons that come on hover; `Note`, `Link`, `Own` for what the app paints), and a `Sheet` lays it out, scrolls it under its figure, tells what was pressed (`hit`, `along` a slider) and which areas changed (`show` returns `Fresh`), and paints it; the single pieces for popups with a layout of their own (`popup`, `card` (a small card over the desktop: a notification), `shadow` (the soft shadow under one, `shadow_of` under several that stand together; `Cx::soft_shadow` gives it to a dialog's window), `label`, `row`, `note`, `icon_button`); `place` (under a bar button, kept on screen), `covers` (with its shadow) |
| `notification` | notification cards (LiteAura's `notifications.js` and `notificationCenter.js`): `Banner` (icon, app, time, title, body, action buttons, close; critical with the accent edge) and `Row` (a history row with unread dot and remove button), each with `layout` then `paint`, so hit tests use the same rects |
| `layout` | settings rows (LiteAura's `controlGroup`/`controlCard`) on cards: a `Row` (title, optional description, control size) is `place`d in a column at its `Pos` in the card (`Pos::of(i, n)`), the control beside the text or under it when there is no room (a title is never cut for its control); `paint_row` draws it with hover and a found highlight; `heading` (the title at the top of a card: the rows under it are `Pos::titled`), `section` (the title of a part made of cards), `group_card`, `Tiles` (cards around content whose height is known only once it is drawn) |
| `preview` | the card that shows a file without opening it: `over` (over a window, or filling a narrow one), `place` (head with icon, name, line and buttons; body; foot), `paint` ([preview and transport](#preview-and-transport)) |
| `transport` | the control bar of something that plays: play, time, seek bar, length, sound button, volume; `paint_wave`, the same as a waveform |
| `markdown` | `parse`: Markdown as a `richtext` document |
| `fontsample` | `FontFile`: a font file read by itself (family, style, glyphs) and lines set in it |
| `i18n` | translations in LiteAura's catalog format: `t`, `tf`, `tp`, `tn` ([porting.md](porting.md#translations)); `load_str` for catalogs a library carries in the binary (the file chooser's); `language_file`, `chosen_language`, `system_language`, `code_of` (the language Settings chose, `~/.config/lite/language`) |
| `theme` | the theme engine: keys, JSON files, references, watching ([theming.md](theming.md)) |
| `glass` | frosted glass behind the bar, dock, menus, panels and windows: `fill`, `card`, `fill_window` (a window body), `body`, `mode`; the compositor's blur (SwayFX commands, `ext-background-effect-v1` regions) or a blurred wallpaper copy cached on disk, with the windows' places followed through sway IPC ([theming.md](theming.md#glass)) |
| `anim` | `Anim` (a value moving over time with easing), `Fades` (hover fades) |
| `motion` | what opens, closes or changes moves by itself, from the finished picture ([Animations](#animations)): `level`, `chosen` |
| `keypad` | the parts of an on-screen keyboard (LiteAura's `keyboard.css`): `cap` (a key: letter, function, bare, ink), `Rows` (keys of a row by weight, on whole pixels), `slot` (the suggestion strip), `Variants` (the accents over a held key: `open`, `slide`, `chosen`) |
| `typing` | typing into other programs on a second connection: `Typer` (`text`, `backspace`, `enter` through zwp_virtual_keyboard_v1, with a keymap made for the characters asked for), and `field()`: the focused text field as its program describes it (text around the caret, private or not) through zwp_input_method_v2 |
| `access` | what is on a surface as a tree of roles and names ([The keyboard](#the-keyboard)): `add`, `Info`, `Role`, `Tree` |
| `nav` | the keyboard going from control to control on that tree, `Targets` for the hit lists of apps |
| `keys` | `Keymap`, `Key`: keyboard through the XKB keymap (kbvm), key codes (`code::F1` to `code::F12` and `code::INSERT` among them), `Keymap::ctrl`/`shift` |
| `sprites` | pictures the compositor moves, scales and fades over or under a surface, with nothing repainted: `Stage::new(&surface)`, `Picture` (wl_shm, painted once), `Sprite` (`show`, `place`, `fade`, `above`, `below`); what is set takes effect with the surface's next frame, all at once. `Stage::moves` is false where the compositor cannot (no subsurfaces, wp_viewporter or wp_alpha_modifier): paint at rest there (lite-overview) |
| `surface` | `Surface`: wl_shm buffers, damage, frame callbacks |
| `hosted` | `Hosted`: lite-ui drawing into a buffer another toolkit shows (lite-browser's Qt window): device-pixel RGBA, paints only the damaged area; `turn` wraps one event of the host's loop; `frame_tile` and `round_top_corners` give the host the window card and shadow ([Drawing for another toolkit](#drawing-for-another-toolkit)) |
| `color` | `rgba`, `mix`, `fade`, `over`, HSV (`to_hsv`, `from_hsv`) |
| `geom` | `R` = `(x, y, w, h)`, `inside`, `overlaps`, `contains`, `inflate`, `union` |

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
    fn key_place(&mut self, cx: &mut Cx<Self>, place: u32, down: bool) -> bool { false } // a key by its place, down and up; true takes it
    fn key_repeat(&self) -> bool { false }                           // true: held keys repeat (sway's rate)
    fn focus(&mut self, cx: &mut Cx<Self>, id: Id, on: bool) {}      // keyboard focus came or went
    fn targets(&self, id: Id, out: &mut nav::Targets) {}             // the app's hit list, for the keyboard (see The keyboard)
    fn own_key(&self, id: Id, k: &Key) -> bool { false }             // a key the app wants for its text while Tab moves around
    fn close_requested(&mut self, cx: &mut Cx<Self>, id: Id) { .. }  // a window's close key or button
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {}
    fn tick(&mut self, cx: &mut Cx<Self>) {}
    fn animating(&self, id: Id) -> bool { false }
    fn keeps_awake(&self) -> Option<Id> { None }                     // a film plays in this window: no idle lock, screens on
    fn wake_in(&self) -> Option<Duration> { None }
    fn fds(&self) -> Vec<BorrowedFd<'_>> { Vec::new() }
    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {}
    fn uses_theme(&self) -> bool { true }                            // false: no theme watch
    fn theme_changed(&mut self, cx: &mut Cx<Self>) { cx.mark_all() } // drop cached drawings here
    fn window_menu(&self, id: Id) -> Vec<MenuEntry> { Vec::new() }  // the top bar's app menu
    fn window_menu_run(&mut self, cx: &mut Cx<Self>, id: Id, action: u32) {}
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

### Hit lists and partial paints

Most apps rebuild their list of clickable areas (`hits`) while they paint. The
runtime paints only the damaged areas, one `paint` call each (a hover fade in
the body and a progress tick in the player are two calls in one frame), so a
`paint` call may stand for a small part of the surface. The rule:

- An opaque card over the page: `cv.cover(Some(inside of the card))` while the page is
  painted makes `cv.visible(..)` false for what lies wholly under it (Files' quick look).
- Push the hits of a part before skipping it with `cv.visible(..)`, or, when its
  areas are only known while drawing, put back the last paint's areas there with
  `geom::keep_hits(hits, &prev_hits, region)` (keep the last list in a
  `prev_hits` field: swap the two at the start of `paint`, no allocation).
- `canvas::clipped` skips its closure when the damaged area misses its rectangle:
  set a flag inside the closure and call `keep_hits` when it did not run.

Breaking it loses clicks that look random: Music's section tabs found nothing
after a repaint of the body only (the bar returned before pushing its tabs), so
a press there started a window move and the click was gone (6 to 20 of 20 slow
clicks lost in `scripts/click-test.py`, 0 after the fix). `scripts/check-hits.py`
lists the places where a paint skips a part after (or before) pushing hits, for
review.

### Scrolling

A page that scrolls by a few rows shows almost the same picture. lite-ui moves the
pixels that are there and has the app paint only the strip that came in and what stays
in place over the page (the top, the scrollbar). Three calls:

```rust
// paint, always, also when another area is painted; the same view as below:
self.scroll.pane(cv, self.lay.body);
// tick, always (at rest it does nothing), and after `scroll.by`:
cx.mark_scroll(id, self.lay.body, &self.scroll);
// what the page shows changed: as before
cx.mark_area(id, self.lay.body);
```

`view` is what the app cuts the page with (`canvas::clipped`), over a ground that does
not move with something else: a flat page, or a head that scrolls with it. `Top`,
`PlayerBar`, the scrollbar, the window's own buttons and every menu or dialog tell of
themselves; what an app paints over the page by itself needs
`slide::fixed(cv, r, solid)` (solid: the page does not show through it, so it is not painted
again; tell a foot that fades in as two, the fade and the solid rest); a tone that stays under a list is `head::still_tone`, and
a `SideColumn` does all of it with `side.mark(cx, id)`. What cannot be moved is painted
whole, without a word: a menu over the page, the keyboard's ring, glass over the wallpaper copy, more
than 70% of the view at once.

At a scale with a fraction only some steps are whole device pixels: `Scroll::offset` goes
by 2 at 1.5 and by 4 at 1.25 and 1.75, so that the pixels can be moved there as well (and
text never lands between two rows of the screen). Lay a page out from `offset()`, never
from a position of your own.

`PageView`, `Grid` and `PageStrip` have `mark_scrolled`, `TextArea` and `CodeView` have
`mark`, which also repaints what was edited: call them after an event and with every tick.

Two panes of a narrow window often have the same rectangle, and an app may mark both: a
view that two scrolls want at two places in one frame is painted whole, and a scroll at
rest whose view shows another one gets one paint and is not heard again until it moves or
shows. The app comes to rest whatever it marks.

A step paints a strip of the page only: an app that asks for the pictures it misses while it
paints asks for those of the whole view, not of the strip.

Check an app with `LITE_UI_CHECK_SCROLL=/some/folder`: every frame must be "the same".
Anything else is something painted over the page that did not say so, or a
change nobody marked.

### Cx

| Method | Does |
|---|---|
| `create(LayerSpec) -> Id` | a new layer surface |
| `open_window(WindowSpec) -> Id` | a new ordinary window ([Windows](#windows)) |
| `begin_move(id)` | move a window with the pointer (from a press on its header); the window manager gets the move only once the pointer has moved 4 px with the button held, so a click on the header stays a click |
| `set_title(id, title)`, `is_window(id)`, `size(id)` | |
| `set_window_controls(id, Some(center_y))` | Close and Full screen at the left of the window's header, centred on `center_y` ([Window controls](#window-controls)); `None` hides them |
| `window_margin(id)` | the shadow around the window's card as it is now (0 tiled or in full screen): added to the place of a `VideoView`, which counts from the surface's corner |
| `is_fullscreen(id)`, `set_fullscreen(id, on)` | the window's full screen state (xdg `set_fullscreen`/`unset_fullscreen`; the state comes back in the configure) |
| `destroy(id)`, `exists(id)` | |
| `win(id)` | the `Win` (its `Surface` and layer object), e.g. to change margins |
| `mark(id)` | repaint the whole surface |
| `mark_all()` | repaint every surface |
| `any_shown()` | whether any surface is on screen |
| `mark_area(id, r)` | repaint only `r` |
| `mark_scroll(id, view, &scroll)` | `view` scrolled: move its pixels, paint what came in ([Scrolling](#scrolling)) |
| `alpha_manager()` | `wp_alpha_modifier_v1`, for fades done by the compositor |
| `pointer()` | which surface the pointer is on, and where |
| `modifiers()` | Ctrl and Shift held now `(ctrl, shift)`, for Ctrl+click and Shift+click (a pointer event carries no modifiers) |
| `alt()` | Alt held now, the same way (Alt+click) |
| `keyboard_focus()` | which surface has the keyboard |
| `set_keyboard(id, mode)` | how a layer surface takes the keyboard, changed at once (see below) |
| `set_input_region(id, r)` | the part of a layer surface that takes the pointer (`None`: all of it); a docked card leaves its shadow to what is under it |
| `create_kept(spec)`, `keep(id, spec)` | a layer surface that stays: when its output is turned off or unplugged it is made again on another, with the same id ([Outputs](#outputs)) |
| `cover_outputs(spec)`, `covers()` | one surface on every output, also on one that comes later (the wallpaper) |
| `screen_size()` | the screen in logical pixels, right at fractional scales |
| `quit()` | leave the loop |

### LayerSpec

`LayerSpec::background(ns)`, `LayerSpec::bar(height)` and
`LayerSpec::overlay(ns, top)` cover the usual cases; the fields (layer, anchor,
size, exclusive zone, margins, keyboard) can be set directly for anything else.

Keyboard: sway 1.10 and 1.11 take the keyboard away from an on-demand surface
each time any layer surface changes state, so one never keeps the keyboard when
it maps (fixed in sway's main branch). A panel that should take the keyboard
when it opens is exclusive, the way the full-screen panels are; a docked one that
must let the keyboard go when the user clicks a window switches to on demand
with `set_keyboard` (the docked chat does, on sway's focus events).

### Outputs

The user turns screens on and off, plugs them in and changes their scale while the
apps run ([session.md](session.md#screens)). Windows follow by themselves. A layer
surface goes with its output: `App::closed` tells it, also on sway 1.10 and 1.11,
which say nothing (the runtime remembers which output each surface entered). What
belongs to the desktop asks to be kept (`create_kept`): the runtime makes it again,
at once or as soon as there is an output, and calls `App::reopened`, where the app
sets again what it had changed on the surface since (margins, a blur region).
`App::screen_changed` says that the screen has another size or scale, for an app that
places things by the screen.

### Windows

`Cx::open_window(WindowSpec { app_id, title, size, min_size })` opens an ordinary
window that the window manager places, moves and closes. It is drawn as the
theme's card: rounded corners, shadow and edge come from the runtime, and the app
never sees them. Its canvas, pointer positions, `configured` sizes and
`mark_area` rectangles all start at the card's corner, so a window app paints a
plain `w`×`h` area.

- The shadow is inside the window geometry but outside the input region: sway
  1.10 clips a floating window to its geometry, so a shadow left outside it was
  cut square and only the part under the rounded corners showed (the "square
  corner"). The runtime takes the shadow margin off every size sway gives and
  adds it to `min_size`; clicks on the shadow reach what is under it. In full
  screen the card has no shadow and no rounded corners.
- Under SwayFX started by lite-session (`LITE_COMPOSITOR=swayfx`,
  `glass::compositor_frames`) a window has no shadow margin
  (`app::window_frame` is 0): the window geometry, the surface and the input
  region are the card, and SwayFX draws the shadow and clips the corners
  (`corner_radius`, `shadows` in sway-swayfx.conf, values from
  `widgets::compositor_shadow` and `style.radius`). SwayFX blurs and dims the
  whole geometry, so a shadow drawn by the window would show as a dark blurred
  box. The runtime still rounds the corners at the same radius, and draws the
  card's light edge 1 px inside the card (`widgets::card_edge_inside`, only
  where the damage touches the border). The choice does not follow
  `style.blur`, so a theme change never resizes a window.
- Only the damaged part of the card is painted, into a buffer kept between
  frames; the corners are rounded only where the damage touches them.
- The close key or button calls `App::close_requested`, which by default closes
  the window and ends the app when no window is left.
- Window controls: see below. Every window app shows them.
- A window has no title bar: a press on the app's header calls `cx.begin_move`.
  The move starts when the pointer has moved 4 px (`MOVE_SLOP`) with the button
  held: an immediate `xdg_toplevel.move` made sway take the press's release, so
  a click that found no button under it (a stale hit list, a near miss) also
  ate the next hover and left the window "moved" by nothing.
- Every side and corner resizes the window with the plain mouse, with the cursor
  that says so (`edges`): 10 px deep, 7 of them outside the card in the shadow
  margin, or 6 px inside where the compositor draws the shadow; a corner reaches
  16 px along both sides. The window controls keep their clicks, a drag begun in
  the app goes on over the edges, and an axis where `min_size` leaves no choice, a
  full screen window and a tile have none. No app does anything for it.
- A resize paints at most once per frame the compositor asks for, into buffers with
  some room to spare: they are made again when a window outgrows them, not at every
  pixel.
- A tile (sway says so in the configure) has no shadow and no margin: its card fills
  the place it was given, square like the tiles beside it. The pointer passes through
  the outer 4 px of each side (`edges::PASS`) to what drags the gap beside it.
- `Cx::resize_cursor` shows the column or row resize cursor over a splitter.
- The user can make a window as small as its `min_size`; `configured` gives every
  new size. A window at or under
  700 px wide follows LiteAura's narrow rules: compact toolbars
  ([compact](#compact)) and one pane at a time ([panes](#panes)).

Lite's sway config floats windows whose app id starts with `lite-` and gives them
no border ([session.md](session.md)).

### Window controls

LiteAura merges a window's title bar into the app's header and puts the window
buttons at its left (`.tile-header` and `.tile-header-controls`). Lite does the
same once, in the runtime: after `open_window` the app calls
`cx.set_window_controls(id, Some(HEADER / 2.0))` and starts its own header at
`chrome::inset(width)` (98 px, 86 in a window up to 640 px wide; [`top`](#the-top) does it).
The runtime paints Close and Full screen over the app's paint, follows the pointer over them and runs them:

- Close calls `App::close_requested` (the app's normal close path: unsaved work
  questions stay the app's).
- Full screen asks sway with `xdg_toplevel.set_fullscreen`; the button shows the
  state sway gives back in the configure (compress icon, accent), and Super+F
  or the top bar's menu change it the same way.

They stay on narrow and phone sizes (icon-only already); Focus mode has no
counterpart in Lite, so there is no third button.

The top bar shows the focused window's menus ([apps.md](apps.md#lite-bar),
[messages.md](messages.md#window-menus)). The runtime sends what
`App::window_menu` returns, looks again after input and messages, and runs a
chosen row with `App::window_menu_run`; an app whose menus change by themselves (a
thread finished) calls `cx.menu_changed()`. An app lists what its bars already
have and gives each row its `Spot`: the menu (`Title::File`, `Edit`, `Insert`,
`Format`, `View`, `Go`, `Playback`, `Tools`, `App` for the name's menu, or
`Spot::own(name)`), `.sub(name)` for a submenu, `.keys("Ctrl+N")`, `.line()`:

```rust
fn menu_list(&self) -> Vec<(Hit, MenuEntry)> {
    let mut v = chrome::from_tabs(&self.tabs(), self.tab, |i| Hit::Tab(i as u8));
    v.extend(chrome::from_actions(&self.actions()));   // the toolbar's Actions
    chrome::arrange(v, |h| match h {
        Hit::New => Spot::new(Title::File).keys("Ctrl+N"),
        Hit::Delete => Spot::new(Title::Edit).line(),
        _ => Spot::new(Title::View),
    })
}
fn window_menu(&self, _id: Id) -> Vec<MenuEntry> { chrome::numbered(self.menu_list()) }
fn window_menu_run(&mut self, cx: &mut Cx<Self>, _id: Id, n: u32) {
    if let Some(hit) = chrome::pick(self.menu_list(), n) { self.press(cx, hit) }
}
```

`chrome::from_menu` turns an app's own More menu (`ContextMenu` entries) into
rows that keep their ids. Rows without a spot go under Sections and Tools. The rows
of a menu stand in the order of the list.

### Command line and messages

```rust
if app::command_line("my-app", &["reload"]) {   // false: a command was sent, exit
    app::run("my-app", init);
}
app::send("other-app", "reload");               // false: not running
```

A message is at most 8 KB (room for a sentence: `lite-chat ask <text>`).

### Drag and drop

An app that answers `true` from `takes_drops` gets the files dragged over its
windows; the others never bind the device, so a drag costs them nothing.

```rust
fn takes_drops(&self) -> bool { true }
/// Whether letting go at `at` does something; `None`: the drag left.
fn drag_over(&mut self, cx: &mut Cx<Self>, id: Id, at: Option<(f32, f32)>, picture: bool) -> bool { .. }
/// `Dropped::Files(paths)`, or `Dropped::Picture(bytes)` for one with no file.
fn dropped(&mut self, cx: &mut Cx<Self>, id: Id, at: (f32, f32), what: Dropped) { .. }
```

`cx.drag_files(id, paths)`, called while the button is held, starts a drag (Files
does once the pointer leaves its window). `ui/examples/drag.rs` is a window to
drag a file out of, `typebot.rs` types a line with real key codes, both for tests
in a headless sway.

## The keyboard

Tab and Shift+Tab (or F6 and Shift+F6) go from control to control, Enter and
Space press, the arrows move inside a list, a grid, a menu, a strip of tabs and
on a slider, Home and End go to the ends, the menu key (or Shift+F10) opens
what the right button opens, Esc stays the app's. A ring shows the place, from
the first Tab until the mouse is pressed.

Apps get this without code. Once the keyboard is used, the runtime asks the
canvas of each full paint what is on it (`access`), and turns the keys into the
pointer events a press there makes (`nav`): Enter does what a click does. Until
then nothing is gathered and nothing runs; a painted control costs one test of a
flag.

Rules for the place: reading order, a list, a grid or a strip is one stop (at
its chosen entry) and the arrows move in it, the buttons in a row come after
that row. An open dialog or menu holds the keyboard, and gives it back to where
it was. What is reached is scrolled into view; a page scrolls on before the
keyboard leaves it. A field takes the typing when it is reached.

What an app has to do:

- draw with lite-ui's controls, `widgets::highlight` and `data`'s grounds, also
  while they are at rest (strength 0): what can be lit can be reached;
- call `Scroll::paint_bar` for every part that scrolls, also when all fits;
- `targets(&self, id, out)`: hand over the hit list the app keeps
  (`out.hits(&self.hits)`, `out.hits_in(view, role, &hits)` for areas that
  scroll in `view`, `out.one(r, role)`). What is known already, what is under a
  dialog and whole pages are left out. `out.area(r, name)` is a part with keys
  of its own (a map, a sheet's cells);
- `own_key(&self, id, k)`: keep a key while the keyboard is in a text or a
  canvas (Tab indents in the editor, a terminal takes every key). On a control
  the keys always move, and F6 leads there.

### The tree of roles and names

`access::Tree` is the list of what is on a surface, in painting order: `Node
{ role, info, rect, seen, parent }`. The roles are those of AT-SPI and ARIA:
holders (`Dialog`, `Menu`, `Scroll`, `Group`) and controls (`Button`, `Switch`,
`Choice`, `MenuItem`, `Row`, `Select`, `Slider`, `Field`, `Text`, `Spin`,
`Item`, `Area`). `Info` holds the name, the icon's name, `on`, `disabled`, and
`value` and `max` where there is one. A control that paints itself says so with
`access::add(cv, r, || Info::button("Play"))`; one without a name gets the text
painted inside it, then its icon. `Tree::order` is the reading order,
`Tree::modal` the dialog or menu everything else waits for, `Tree::press_at`
the point to press. A layer painted on a canvas of its own keeps telling with
`Canvas::part_of`.

The tree is meant for a screen reader too: it can be asked for at any time (the
roles map one to one to AT-SPI's, the actions are the same presses), so the
bridge needs no word from the apps.

`LITE_UI_TRACE_INPUT=1` prints the tree with the keyboard's place marked `>`.

A dialog takes the texts under it out of the tree: they name nothing it holds. A switch with
no name takes the first line at its left; several switches in a row (days, steps) need names
of their own: `access::add(cv, r, || Info::new(Role::Switch, &name))` before painting them.

With `LITE_UI_TRACE=FILE` the message `trace tree` on the app's socket writes the tree as a
line of JSON, with every text and icon painted: place (a text's from the top of its capitals
to its baseline), size, weight, color, and the part of it that is in view.

## Touch screens

`touch.rs` turns the first finger into the pointer events apps already handle:
a tap is a left click, a finger held still and lifted a right click; moving up
or down scrolls (and coasts), moving sideways, holding before moving or starting
in the header drags. On what goes up and down itself (`dial`, `fader`, `mapview`:
they say so with `touch::grabs` when painted) moving up or down drags at once. There
is no pinch yet. After a finger the mouse goes on from where it was. With `LITE_UI_TRACE` set, tests can
send `touch down X Y`, `touch move X Y` and `touch up` to the app's socket.

Where things move by whole steps (a menu's rows, a knob) `wheel::steps` counts them: a
click of the wheel is one, the small moves of a touchpad or a finger add up to one. An app
that takes `Pointer::Scroll` by its sign alone goes far too fast under a touchpad.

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

`canvas::blend_pixmap_px` lays a premultiplied pixmap on the canvas (thumbnails,
cached sheets, and every window's inside, which the runtime paints apart and
then copies into the buffer under its rounded corners). It works out the
visible part once and copies runs of opaque pixels whole, so the copy is close
to a `memcpy` for a window's opaque inside. It was 35 % of a Files scroll
frame; with the row copy a list scroll frame went from 9.6 to 4.2 ms on a
throttled laptop (800 MHz), and every app's window paint gains the same.

### HiDPI: logical and device pixels

Every size an app sees is in logical pixels: the canvas's `width()`/`height()`,
`clip()`, pointer positions, layer and window sizes. The runtime draws each
surface at the scale the compositor prefers for it, so on a scale 2 output a
1024 x 600 surface has a 2048 x 1200 buffer and nothing is enlarged by the
compositor:

- With `wp_fractional_scale_v1` and `wp_viewporter` (sway 1.10 and later) a
  surface takes any scale (1.25, 1.5, 2) and shows its buffer at its logical
  size through a viewport. Otherwise the buffer scale is an integer
  (`wl_surface.preferred_buffer_scale`, rounded up). A surface starts at the
  output's scale (read with one round trip at start), so the first frame is
  already at the right resolution. `LITE_UI_SCALE` forces a scale (tests).
- `Canvas::scale()` is the device pixels per logical pixel; `cv.dev(v)` a
  logical coordinate in device pixels. Shapes, text, icons (`icon::draw`),
  dots, card frames and the window card are drawn at the device resolution.
  Rectangles on whole logical pixels snap to device pixels the same way, so
  shapes that touch still touch at fractional scales.
- `blend_pixmap_px(cv, pm, ...)` treats `pm` as one pixel per logical pixel:
  at scale 2 it is laid as 2 x 2 blocks (filtered at fractional scales). A
  picture that should stay sharp is made at the device size and laid with
  `cv.draw_device_pixmap(x, y, pm, paint)` (logical position) or
  `canvas::blend_device(cv, pm, sx, sy, w, h, dx, dy)` (device position).
  `canvas::paint_scale()` tells code that prepares pictures outside a canvas
  (covers, app icons) the scale of the surface being painted;
  `widgets::icon_tile`, `media::artwork` and `lite_core::theme::app_icon`
  use the device size when the picture has it. A cache of such pictures takes
  its limit from `canvas::picture_budget(floor)`: never less than what the
  window can show, or the pictures on show flicker.
- Code that writes `cv.data_mut()` itself works in device pixels:
  `origin()`, `raw_width()` and `raw_height()` are device pixels.
- `Canvas::scaled(pm, ox, oy, w, h, scale)` makes a canvas for a layer at the
  device resolution (`Canvas::new` is scale 1).

At scale 1 (the netbook) every path is the one it was: no extra work.

### Window bodies

The runtime fills a window's card with `palette.panel` before the app paints
it, at `Theme::window_opacity()`: `style.window_opacity` where the compositor
blurs what is behind windows (`glass::compositor_blur()`, see
[theming.md](theming.md#glass)), else 1. So a translucent
`palette.panel` in a theme never lets the desktop show through a window
sharp. With the blurred wallpaper copy (`style.blur` `on` without a blurring
compositor) the runtime lays the window's slice of that copy under the body
instead, once it knows where the window is (`glass::window_base`); apps paint
their body with `glass::fill_window(cv, color)`, which keeps that base.
`Canvas::fill` lays a translucent color over what is there (on a cleared area
that is the same as replacing it), so an app's `cv.fill(panel)` keeps the
opaque base. Filling the base costs what clearing the area did.

To repaint less, mark only what changed:

```rust
cx.mark_area(id, lite_ui::geom::inflate(button_rect, 2.0));
```

## The look of an app

Every app is built from the same parts, in the same places:

- the **top** of the window: Close, Full screen, the strip of its pages, and at the right
  search, the page's actions, More, Settings, the key button for a new one ([`top`](#the-top));
- a **head** on the page: a picture melting into the page's tone, or that tone alone, with
  the title and the page's actions, the main one first ([`head`](#the-head));
- under it what the page has: a side column at the left, rows without lines, picture cards,
  tiles; a player bar at the bottom ([The parts of a page](#the-parts-of-a-page));
- all of it in **tones** made from one hue ([Tones](#tones)).

`ui/examples/controls.rs` shows all of them in two pages (`cargo run -p lite-ui --example
controls -- PICTURE.png...`, or from the test build, `lite-test-bin/examples/controls`): the
place to look at when a part is changed, and to copy from when an app is written.

An app needs four steps:

```rust
// 1. The tones: where what is shown changes (never while painting).
cx.set_tint(id, Some(Tint::new(262.0, 0.07)));     // the app's own hue
cx.set_tint(id, self.backs.tint(0));               // or that of the picture in the head
cx.set_tint(id, Some(Tint::of_color(calendar)));   // or of a color the user chose
                                                   // or never: a sober app keeps the theme's

// 2. Layout: the top and the head, in `configured` and when their content changes.
let fill = self.fill();                            // what the top has, see below
self.top.layout(&self.text, w, &fill);
self.head.layout(&self.text, w, &self.content());
cx.set_window_controls(id, Some(top::CY));

// 3. Painting: the head, the page, then the top over them.
let y = -self.scroll.offset();
let made = self.backs.head(0, &cover, &self.head.spec(cv.scale()), || Box::new(move || decode(&file)));
self.head.paint(cv, &mut self.text, y, made.as_deref(), |i| fx.get(Hit::Head(i)));
// ... rows, cards from y + self.head.h on ...
let scrolled = top::scrolled(self.scroll.offset());
self.top.paint(cv, &mut self.text, &fill, Some(Mini { picture, title }), scrolled, |k| fx.get(k), fx.get(Hit::More));
self.top.paint_menu(cv, &mut self.text, &fill, |i| fx.get(Hit::MoreRow(i)));

// 4. The picture arrives from its thread (App::fds: self.backs.fd()).
if self.backs.take() { cx.set_tint(id, self.backs.tint(0)); cx.mark(id); }
```

Nothing else has to know the tones: controls, menus, dialogs, the window's own ground and
buttons read `theme::current()`, which while a window is painted is the theme in that
window's tones. Read colors there too (`theme::current().color("palette.muted")`), never
`theme::base()`, and never keep a color between paints.

### Tones

`tint::Tint` is a hue (degrees, OKLCH) and a chroma, at most 0.05. `Tint::new`,
`Tint::of_picture` (the hue most of its colored pixels are near; looks at 4,096 of them, so call
it where the picture is decoded, or take `Backdrops::tint`), `Tint::of_color`.

| Key it gives | What it is for |
|---|---|
| `palette.panel` | the page |
| `palette.tone` | its second tone: the top of a head, the bar of a scrolled page, menus, dialogs, tiles that must stand out, the player bar |
| `palette.text`, `palette.muted` | text; both readable on the page and on the tone |
| `palette.accent`, `palette.on_accent` | what is chosen or on, and the eyebrow line; the ink on it |
| `palette.key`, `palette.on_key` | the key button and the main pill: white in the dark, a deep shade in the light |
| `palette.soft`, `palette.soft2` | fills of what can be pressed: at rest, and chosen or stronger. Not made from the hue: a veil over whatever is under them |

- The user decides how much of it shows (`style.content_color`: `full`, `soft`, `grey`; Settings
  > Appearance > Color from the content). `grey` is not a third tint, see [Plain greys](#plain-greys).
- What a theme or the user sets (an accent, a page color) stays theirs in every page.
- Text in the accent on a row or a tile: `Theme::accent_ink()`, the accent made as strong as
  it needs to be read there. On a fill of your own: `color::readable(ink, ground, 4.5)`.
- Something with a color of its own on a page (an event, a tag): `tint::wash(color)` gives
  the translucent fill and the solid strip.
- Toning a theme takes about as long as reading one; the last six are kept, so switching
  between two pages costs nothing. `set_tint` with the tint it has does nothing.

Letters: `Weight::Light` for large figures (30 px and up), `Regular`, `Medium` for row titles,
pills, tabs and chips, `Bold` for titles, eyebrows, card titles. `Text::draw_spaced` with
`text::TITLE_SPACING`, `HEADING_SPACING`, `FIGURE_SPACING`; `text::baseline(top, line height,
size)` is where a browser puts a line, for a box taken from the design.

### Tone

What lies beside the window in use (the dock, the launcher, the menus of the bar) can stand in its tone. An app
does nothing for it: `cx.set_tint` is all, and the runtime tells who asks, on the app's
socket ([messages.md](messages.md#the-tone-of-a-window)). The side that asks keeps a
`tone::Follower`:

```rust
let mut tone = Follower::new("lite-dock");              // its own name: where the answers go
if tone.focus(app_id_of_the_focused_window) { repaint() }  // another window has the focus
if tone.message(msg) { repaint() }                       // App::message
cx.set_tint(id, tone.tint());                            // or theme::wear(tone.tint())
```

A program that looks at the focus before its first `App::tick` has no socket for the answer yet:
it calls `tone.again()` in that tick.

There is one message when the focus changes, one answer, and another one only when the tint
changes; at rest there is none. `tone::ask(app, me)` asks once, for a window without the
focus. A sober app, one that does not answer and every other program give `None`, the theme's
own tone.

### Plain greys

`style.content_color` `grey` is the light choice, for a slow machine and for who wants no
colors: page #1e1e1e and tone #2a2a2a, or #f2f2f2 and #e4e4e4 in a light theme, with the accent
of the theme. An app does nothing for it. The parts leave out what costs instead of drawing it
in grey: `set_tint` is ignored, no color is taken from a picture, the head shows its picture as
a rounded square of 200 px (150, over the texts, in a narrow window), the page's top and the
empty page have no gradient, a graph is a line without its area, `Backdrops` cuts the picture
of a card instead of fading it, the compositor blurs nothing (`style.blur` is ignored), the shadows of
the key button and of the bar's menus are small, and those menus and the launcher are flat fills
that ask no window for its tone. A part of an app that draws a gradient, a glow or a blur of its own
asks `tint::grey()` and fills the area with one color.

### The top

`top::Top<K>` with a `Fill`: what the app has, not where it goes. `K` is the app's hit key.

| Field of `Fill` | |
|---|---|
| `pages`, `page` | key, name, icon (catalog name) of each page, and the open one. One page: no strip. In a narrow window (640 px) only the open page keeps its name, and so does a wide one with no room |
| `back` | Back, right after the strip, while there is somewhere to go back to |
| `search`, `searching` | the search button; while the search is open, a field in its place: paint `field::search_bar` in `top.field` |
| `actions` | `compact::Action::named(key, "ui/refresh", name)`, `.active(on)`, `.disabled(..)`; `.in_menu()` for what is always under More. What does not fit goes there by itself |
| `settings` | always the last icon |
| `new` | the key button that makes something new: key, icon, name |

`top.hits()` gives every rectangle and its key (`None`: More); `rect_of(k)` the place of one, to
open something under it; `toggle_menu`, `menu_action`, `paint_menu` and `top.bar.menu_rows()`
for More. `paint` gets `bar: true` once `top::scrolled(offset)` (210 px), or always on a page
with no head: the top then stands on the page's tone, with `Mini` (a 32 px picture and a title)
where the window is not narrow. There is no separator under it. It changes in one step: when
`scrolled` changes, mark `top.area()`.

The top floats, so a page with no head starts at `top::H` (54 px).

### The head

`head::Head`, laid out from a `Content`:

| `Kind` | The picture | The texts |
|---|---|---|
| `Right` | at the left, going over to the page towards the right and down | from 47% of the width: an album, an article, a book |
| `Full` | over the whole width | lower left: what is on stage |
| `Face` | a portrait at the right edge | lower left: a person |
| `Plain` | none: the page's tone going over to the page | lower left |

`eyebrow`, `title` (`title_size` 0: 40 px, 34 up to 960 px wide), `figure` (a large light
figure and its unit, instead of the title), `sub`, `extra` (room for something of the app's
between the texts and the actions, at `head.extra`), `actions` (`HeadAction::Key` first, or
`Pill` where the icon alone does not say it; then `Round`), `min_height`. `head.texts()` is
where the texts begin, for something of the app's over them (the icon of an app). The head is as tall as
its texts need, at least 330 px (280 up to 960 px wide). `head.actions` has the rectangles, from the
head's top.

- Beside a side column set `head.x` to where the page begins, before `layout`; everything it
  gives and paints is from there on.
- The picture is made once for each content, size and theme by `Backdrops::head`, on its own
  thread: give it a loader that decodes, not a decoded picture. A picture about as wide as
  the window is enough. Until it is there the head shows the tone.
- The texts can be read on any picture (4.5:1 for the line under the title, 3:1 for the title
  and the eyebrow) and the picture stays what it is: first the ink of the two small lines goes
  towards the text's color as far as it needs, then only what is still missing is veiled with
  the page's color, near the text. The picture above the texts is not touched. Do not draw
  texts of your own over the picture.
- `paint_chart` has a live graph as its ground (a monitor): a new value marks `head.rect(y)`
  and nothing else. `head::tone_down` is the plain ground alone.

### The parts of a page

| Part | Where |
|---|---|
| Margins of a page, 34 px or 20 when narrow | `parts::page_pad(w)` |
| Title of a section, 19 px bold | `media::heading`, `media::shelf_head` with its arrows |
| Rows without lines | a rectangle `ROW_PAD` wider than the texts on both sides, `ROW_ONE` or `ROW_TWO` tall; `data::row_ground(cv, r, chosen, hover)`, `parts::row_text`, `row_note` (a time at the right), `row_figure`, `letter` (a badge for what has no picture) |
| Head of a list's columns | `parts::column_heads` |
| Picture cards | `media::Card { art, icon, title, sub, shape, progress, play, .. }.paint(cv, text, r)` with `r` as tall as `media::card_height_for(w, shape)`; `Shape::{Square, Wide, Tall, Round}`; the play button is at `media::play_rect(r)`. `below: true` puts the titles under the picture (a page of a document has words there itself): `art_height(w, shape) + theme::line(CARD_TEXT_H)` tall. `media::grid(w, CARD_MIN or CARD_MIN_NARROW, GAP)` for the columns |
| Player bar, 76 px at the bottom | `playerbar::PlayerBar::place`, `paint` with a `Playing`; while it plays mark `progress_areas()` only |
| Side column at the left, 250 px | `parts::side_ground`, rows from `SIDE_TOP`; `data::nav_row`; `sidecolumn` when it folds |
| Details at the right | `parts::details_w(w)`: `None` when there is no room |
| Tiles | `parts::tile`, `tile_title` (`TILE_X`, `TILE_Y`, `TILE_TITLED`, `TILE_GAP`); `card::card` is the same ground |
| Event cards | `parts::event`, `EVENT_H`; on a time grid `parts::event_block`, as small as its time |
| Title of a page with no head | `parts::PageTitle`: large, a muted word after it, round buttons at the end of its line; under it `head::tone_down` for the page's tone |
| Figures | `parts::ring` (figure and name inside; `ring_toned` when it is nearly full), `meter_row`, `pairs` (names and values, a row each), `pairs_line` (side by side), `chart::cores` (standing meters), `chart::area` (a graph that fills a rectangle, coming out of nothing at its left if asked) |
| Key button, 54 and 42 px | `IconButton::new(icon).key()` in a rectangle of `button::KEY` or `KEY_SMALL`; one per page |
| Round soft button, 42 px | `IconButton::new(icon).soft()`, `button::ROUND` |
| Icon button, 34 px | `IconButton::new(icon)`, `button::ICON` |
| Pills, 40 px | `Button::new(label, ButtonKind::{Primary, Secondary, Danger})`, `.named("ui/book")` for an icon |
| Chips | `data::chip` |
| Empty page | `feedback::Empty`, its button at `Empty::action` |

An app that has not been ported follows the new look of the controls by itself; it only lacks
the head, the top and the tones.

## Controls

Every control draws with the theme's keys (`control.*`, `palette.*`; see
[theming.md](theming.md)), takes its hover as a number from 0 to 1, and returns or
exposes the rectangles the app hit-tests. Words come from the app: no control
holds a string of its own. Icons are passed as `icons::IconFn` (or a closure),
so an app hands its own icons the same way as lite-ui's. Every icon comes from
the icon library by its LiteAura name ([icons.md](icons.md)):

```rust
icon::draw(cv, "ui/trash", cx, cy, 18.0, muted);       // any catalog name, in the ink of its list
icon::draw_own(cv, "ui/folder", cx, cy, 40.0, muted);   // the thing itself: a coloured one keeps its colors
icons::trash(cv, cx, cy, 18.0, muted);                 // the same, as an IconFn
```

### button

```rust
use lite_ui::button::{self, Button, ButtonKind};
button::button(cv, &mut text, r, "Save", ButtonKind::Primary, hover);       // plain, 14 px
let stop = Button::new("Stop", ButtonKind::Primary).icon(icons::stop).size(13.5);
let w = stop.width(&text);                                                  // label + icon + padding
stop.paint(cv, &mut text, (x, y, w, 36.0), hover);
Button::new("Reset", ButtonKind::Secondary).disabled(true).paint(cv, &mut text, r, 0.0);
```

A button that is only an icon is an `IconButton`, painted in its rectangle:

```rust
use lite_ui::button::IconButton;
IconButton::new("ui/trash").color(muted).paint(cv, r, hover);               // by catalog name
IconButton::draw(icons::brush).corner(8.0).selected(on).paint(cv, r, hover); // by function
IconButton::new("ui/undo").disabled(!can_undo).paint(cv, r, hover);
IconButton::new("ui/plus").key().paint(cv, r, hover);                       // the page's main action, r KEY or KEY_SMALL
IconButton::new("ui/heart").soft().active(on).paint(cv, r, hover);          // another action, r ROUND
IconButton::play(playing).paint(cv, r, hover);                              // play or pause on the key button
IconButton::new("ui/stop").fill(danger).color(ink).paint(cv, r, hover);
IconButton::new("ui/chevron-left").over_picture().paint(cv, r, hover);
```

| Option | What it does |
|---|---|
| `size(px)` | the icon: else 60% of the button, 42% on a face |
| `color(c)` | the icon at rest: else the text color, or the face's own |
| `corner(radius)` | the whole rectangle with rounded corners, else a disc |
| `key()`, `soft()`, `accent()`, `fill(c)`, `over_picture()` | the face under it: the key button (`control.button`, with a shadow that reaches `KEY_REACH`), a soft disc, the accent, a color, a dark see-through disc with a white icon |
| `active(on)` | the icon in the accent: what it turns on is on |
| `selected(on)` | the same on a wash of the accent: the chosen tool of a row |
| `disabled(on)` | `palette.faint`, no hover |
| `strength(s)` | the hover, 0.10 at rest: more over a dark picture |

`tool_button(cv, cx, cy, size, icon, color, hover)` and
`round_button(cv, cx, cy, size, icon, hover)` (the key button of "add") are the
same control placed by its center. `icon_button` paints only the hover, for an
icon that is not in the catalog. In a desktop widget the round actions are
`widget::action` and `widget::disc`.

`ButtonKind`: `Primary` (the key button's colors), `Secondary` (soft fill), `Ghost` (no fill
until hovered), `Danger` (red). All are pills, `PILL_H` (40 px) tall where there is room. `Button::width` measures
with any `text::Metrics`, so layout code is tested without fonts.

### field

`TextField` is the one-line field. Next to it:

```rust
field::label(cv, &mut text, x, y, w, "Title");                  // LABEL_H tall, then LABEL_GAP to the control
field::checkbox(cv, (x, y, 18.0, 18.0), done, hover);           // square
field::round_check(cv, cx, cy, 22.0, done, None, 1.5, hover);    // a task's ring
field::text_box(cv, r, done, None, 1.5, ink, hover);             // text-colored, over the wallpaper

let mut min = Spin::new(30, 59, true);                           // value, max, wrap round
min.step(1);                                                     // a click on spin_parts(r).up, or the wheel
min.key(&key);                                                   // Up, Down, digits, Backspace
field::spin(cv, &mut text, r, two_digits(min.value), focused, [h_up, h_value, h_down]);
```

A search field (LiteAura `searchBar`): a pill with a magnifier, the clear button
once it holds text. Hit-test with `search_parts` before painting. Everything stays
inside the pill: a placeholder too long for it ends in an ellipsis, typed text is
clipped, so no `clipped` wrapper is needed on narrow windows.

```rust
let parts = field::search_bar(cv, &mut text, r, &search, "Search contacts", hover, clear_hover);
if let Some(c) = parts.clear { hits.push((c, Hit::Clear)) }        // r is SEARCH_H tall
search.click(&text, field::search_parts(r, !search.is_empty()).field, x, 13.5);

let mut row = ToggleRow::new("Birthday reminders", "A notification on the day");
let h = row.layout(&text, w);                                       // TOGGLE_ROW_H without a hint
row.paint(cv, &mut text, (x, y, w, h), on_t, hover);                // on_t 0..=1 (the switch's slide)

// The help line under a control (LiteAura field({ hint })): wrapped, muted,
// or in the danger color for an error. Returns the height it took.
y += CONTROL_H;
y += field::hint(cv, &mut text, x, y, w, "About 64 pages", false, &mut lines);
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
notes.mark(cx, id);                                    // with every tick too: what changed, and its scroll
notes.paint(cv, &mut text, "Notes");
```

`TaStyle` sets the text size, weight, line height, padding, `single_line` (a
borderless one-line field that scrolls sideways) and `framed`.

### code

The text area of an editor (LiteAura's Editor surface, `view.js`). The text is
a `Buffer` of chunks of lines (about 4 KB each; where a chunk's lines start is
worked out the first time one is asked for), so opening 5 MB is one pass, an
edit touches one chunk and no edit copies the text. A
frame paints only the rows in the damaged area: typing repaints one row. The
app colours the text through `Decor`, asked for the rows on screen only, and
owns the clipboard and the focus.

```rust
let mut v = CodeView::new(14.0);                      // text size; line height 1.55x
v.comment = Some(Comment::Line("//"));                // Ctrl+/ and the context menu
v.set_wrap(true, &text);                              // off by itself for a big text
v.set_rect(r, &text);
v.set_text(&content, &text);                          // a clean, saved state
match v.key(key, &text) {
    CodeEvent::Changed => if let Some(line) = v.take_edit() { highlight.invalidate(line) },
    CodeEvent::Copy(s) | CodeEvent::Cut(s) => clip.set(s),
    CodeEvent::Paste => paste_into(&mut v),            // v.insert(&text_from_clipboard, &text)
    _ => {}
}
v.mark(cx, id);                                       // with every tick too: what changed, and its scroll
v.paint(cv, &mut text, &mut deco, &styles);           // deco: impl Decor (spans, marks, line_bg)
```

`select`, `go_to_line`, `replace_range` (one undo step), `indent`, `outdent`,
`toggle_comment`, `undo`, `redo`, `is_clean`/`mark_saved`, `revision`,
`visible_lines`; `press`/`drag`/`release` for the mouse (double and triple
click select a word and a line; a click in the gutter selects lines). Theme
keys `code.*` (current line, selection, matches, flash, bracket). Word wrap is
off for a text over 4,000 lines or 250 KB, as in LiteAura. A reveal asked for
before the view has a size waits for `set_rect`; a view that gets shorter
keeps the cursor on screen.

`code::syntax` (the languages: `detect` by name, `sniff` by content) and
`code::highlight` (`Highlight`, a line's spans on demand; `Deco`, a ready
`Decor`; `styles`) color a text with tints mixed from the theme's palette. A view that is
only read (the preview of Files) never gets `key`.

### tabs

The pages of a window go in its [top](#the-top). A strip elsewhere on a page:

```rust
let tabs = [Tab { label: "Alarms", icon: my::alarm }, Tab { label: "Timers", icon: my::timer }];
let labels = tabs::labels_shown(&text, r, &tabs, compact::is_compact(w)); // at layout
tabs::paint(cv, &mut text, r, &tabs, selected, labels, |i| fx.get(i));
let hit = tabs::rect(r, tabs.len(), i);
```

`OpenPages` is the same strip for what a person opened (the pages of a browser, the
files of an editor, the shells of a terminal): a mark before each name (an icon, a
picture, a letter, or `Mark::Unsaved`, the dot of a file with changes), a cross on the
chosen one and on the one under the pointer, a + after the last. The names shrink to
fit; in a narrow window only the chosen one has its name.

```rust
strip.layout(&text, chrome::inset(w), end, top::CY, &names, active, w <= chrome::NARROW);
match strip.hit(x, y) { Some(StripHit::Tab(i)) => activate(i), Some(StripHit::Close(i)) => close(i), Some(StripHit::Add) => new_tab(), None => {} }
strip.paint(cv, &mut text, &names, |i| if dirty(i) { Mark::Unsaved } else { Mark::Icon("ui/doc") }, |h| fx.get(h));
```

### menu

```rust
Select::new(&label).open(open).paint(cv, &mut text, r, hover);    // .disabled(..), .small()
Select::new(&date).icon(icons::calendar).paint(cv, &mut text, r, hover); // opens something else
let m = Menu::open(&text, &names, Some(chosen), r, (w, h));   // under r, or over it
m.row_rect(i);                                                 // hit areas; m.scroll(dy) for long lists
m.paint(cv, &mut text, |i| fx.get(i));                         // a check on the chosen item
```

`Select` cuts the label and draws its chevron (16 px, 13 in the small one): an
app passes the whole label and adds nothing.

An action menu has an icon before each label and colors its rows (danger,
faint): `Menu::open_with_icons(&text, &labels, anchor, (w, h))`, then
`m.paint_actions(cv, &mut text, hover, |i| color(i), |cv, text, i, x, y, fg| icon(cv, x, y, 16.0, fg))`.

A right-click menu (LiteAura's `contextMenu`) takes entries, places itself like
a popover next to its anchor and opens a submenu on hover:

```rust
let entries = vec![
    Entry::Heading("Assistant".into()),
    Entry::Item(Item::new(NEW, t("lite.dock.ai.new_chat"), "ui/plus")),
    Entry::Item(Item::new(THINK, t("lite.dock.ai.thinking"), "ui/brain").checked(on).disabled(!supported)),
    Entry::Separator,
    Entry::Submenu(Item::new(VOICE, t("lite.dock.ai.voice"), "ui/mic"), vec![/* entries */]),
];
let mut m = ContextMenu::open(&text, entries, anchor, (w, h));
if m.pointer(&text, x, y) { /* hover or submenu changed: repaint m.area() */ }
match m.click(&text, x, y) { Click::Item(id) => run(id), Click::Inside => {}, Click::Outside => close() }
m.paint(cv, &mut text);
```

`Item::keys` is the shortcut, drawn at the right. `m.key(&text, &key)` moves with the
arrows (Right opens a submenu, Left closes it) and answers `Nav::Item(id)`,
`Moved`, `Before` and `After` (Left and Right where there is no submenu: a menu bar
goes to the menu beside), `Close` or `None`; `m.first()` marks the first row. A menu
taller than the room scrolls (`m.scroll(x, y, dy)`).

Headings show in small capitals; a checked item shows a check mark, a disabled
one is faint and does not click. lite-dock shows it on its own full-screen
overlay surface, since the dock's surface is too small to hold it.

A menu about something that can be seen starts with `Entry::Picture(Picture { title,
picture, close })`: its picture 118 px high with the title on it and a close button
(`close.id` is what a click returns). Open the menu at once, make the picture on a thread
at `picture_size()` in device pixels with corners of `ContextMenu::picture_radius()`, and
give it with `set_picture`, which returns the area to repaint. Before it comes, and for a
smaller one (an icon), there is a plain ground.

### assistant

The assistant's one look, the same everywhere: 27 columns by 10 rows of dots with a wave
through them, fading out to the right so they melt into what they lie on. There is no
ground, border or text, and nothing to choose.

```rust
let mut face = Assistant::new();
face.set_state(Voice::Processing, now_ms());   // disabled, warming, idle, listening, ...
face.set_asks(true);                           // it waits for an answer
face.set_hover(true);                          // under the pointer
if face.tick(now) { cx.mark_area(id, rect); }  // only while it shows; else face.expire(now)
face.paint(cv, r, radius, face.ink(accent));   // at the left of r, as high as r; the ground first
// App::wake_in: face.deadline(), or face.hidden_deadline() while nobody sees it
```

- `level()` is where the wave goes: 0.16 at rest, 0.6 under the pointer or while it asks, 1
  while it listens, thinks or speaks.
- At rest it takes 10 steps a second, 6 on a machine with two cores or fewer; 25 while
  livelier. With reduced motion `tick` is true only when the state changes. Off or warming
  up it is faint and still.
- In plain greys (`tint::grey()`) it is one still picture at rest and moves only when
  `level()` is higher; it is 150 px wide and ends there without fading.
- It is `reach()` wide for a height of 62 px, and scales with the height. Mark that part only,
  and keep a copy of the ground under it if the ground costs something (lite-dock does).
- After each step call `ui.pace(true)` and take no other while `ui.frame_pending()`: on a
  screen that is off no frame is ever shown, so nothing runs.
- `sync_theme()` reads reduced motion and the grey choice again (call it from `theme_changed`).

`Gestures` is LiteAura's sphere input: `press(now)` on the primary button,
`release(now)` and `poll(now)` give a `Gesture` (`Tap` 500 ms after a release
with no second tap, `DoubleTap` by any of LiteAura's three paths including the
late one within 300 ms, `LongPressStart` after 400 ms held, `LongPressEnd`);
`deadline()` is when to poll next (for `wake_in`).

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
    Action::icon(Hit::Month, my::grid, "Month").in_menu(),          // only in the More menu (a view switch narrow)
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
if bar.scroll_menu(dy) { cx.mark(id) }                          // the wheel over a long menu (nine rows show)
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

### pages and pagestrip

The canvas and the rail of a paged document (LiteAura's PDF window, drawn there
by pdf.js). `PageView` holds no pixels: it places the pages (sizes in points,
rotation applied by the app), scrolls (gliding up and down, sideways when wider
than the view) and maps points; the app draws each visible page in `paint`'s
closure, from whatever pictures it has. `PageStrip` lays out thumbnails the
same way and says which are visible, so only those are rendered.

```rust
let mut view = PageView::default();
view.set_pages(sizes);                    // (w, h) in points, per page
view.set_view(area);                      // on resize
view.set_zoom(view.fit_width(), None);    // or fit_page(i), or 1.5 about the pointer: Some((x, y))
view.scroll_by(0.0, dy); view.go_to(page, y_in_page); view.reveal(page, [x0, y0, x1, y1]);
view.visible(); view.current();           // what to render; the page being read
view.at(x, y);                            // Some((page, px, py)) in page points
view.rect_to_screen(page, [x0, y0, x1, y1]);
view.paint(cv, |cv, i, r| match picture(i) {
    Some(pm) if pm.width() as f32 == r.2 => pages::blit(cv, pm.as_ref(), r.0, r.1, area),
    Some(pm) => pages::blit_scaled(cv, pm.as_ref(), r, area),   // a thumbnail standing in
    None => {}                                                 // the paper is drawn already
});
view.paint_bar(cv);

let mut strip = PageStrip::new(96.0);     // the thumbnail box (width down a side, height across)
strip.set_pages(sizes, labels);
strip.set_view(rail, horizontal);
strip.visible(); strip.at(x, y); strip.slot(i); strip.reveal(i); strip.active = page;
strip.begin_drag(i); strip.drag_to(x, y); strip.end_drag();   // Some((from, to))
strip.paint(cv, &mut text, |i| fx.get(Hit::Thumb(i)), |cv, i, r| draw_thumbnail(cv, i, r));
```

`blit` copies a pixmap at whole pixels, `blit_scaled` stretches one
(bilinear) and `fill_cut` fills a rectangle, each cut to a clip rectangle
without allocating a layer, so a page repaints in the time of one copy.

### preview and transport

The card Files previews with, and the bar of what plays in it. Both only place
and paint: the app keeps the state and the hits.

```rust
let (r, how) = preview::over((w, h), header);      // Over, or Full in a narrow window
let p = preview::place(r, how, buttons, has_foot);
preview::paint(cv, &mut text, &p, "ui/video", &name, "1920 × 1080 · 3:12");
for (r, b) in p.actions.iter().zip(buttons) { IconButton::new(b.icon).paint(cv, *r, hover(b)) }
let bar = transport::place(&text, p.foot, duration, has_sound);
transport::paint(cv, &mut text, &bar, &Transport { playing, position, duration, muted, volume }, |part| fx.get(part));
if inside(bar.seek, x, y) { seek(duration * transport::frac(bar.seek, x) as f64) }
```

In a narrow bar the volume slider goes first (under 420 px), then the length.

### imageview and dial

The Photos viewer's stage and the photo editor's controls (LiteAura's viewer
and `dial.js`). `ImageView` holds no pixels: it knows the picture's full size
and the view, and paints whatever decode the app has of it (a thumbnail first,
a screen-sized decode at fit, a finer one when zoomed), sampling only the
damaged part straight into the canvas.

```rust
let mut iv = ImageView::default();
iv.set_source(4000, 3000);                    // the picture's own pixels
iv.layout(stage);                             // on resize: fitted again
if iv.wheel(dy, x, y) { cx.mark_area(id, stage) }
iv.zoom_at(iv.zoom() * 2.0, x, y); iv.toggle(x, y); iv.pan(dx, dy);
iv.paint(cv, pm.as_ref(), if moving { Quality::Fast } else { Quality::Best });
let want = iv.wanted_scale();                 // decode again when the held one is coarser
imageview::paint_scaled(cv, pm.as_ref(), dest, clip, Quality::Best);  // any pixmap into a rect

let mut d = Dial::new(-100.0, 100.0, 1.0, 0.0);   // min, max, step, rest
d.press(y); if d.drag(y, shift) { preview(d.value()) } if d.release() { commit(d.value()) }
d.wheel(dy, shift); d.reset();
dial::paint(cv, &mut text, r, &d, "Brightness", "+30", hover);   // r is dial::W x dial::H
```

`dial::paint_sized` draws the same knob at another size (a mixer strip, a
device panel); `dial::paint` is that at the default size.
`dial::paint_colored` takes a color of its own in place of the accent, to tell
families of knobs apart (Studio's effects).

### timeline, stepgrid, pianoroll, pianokeys and fader

Music editing, first used by lite-studio. All of them are geometry plus a
paint function that draws only what the damaged area shows; the app keeps the
state and does the edits.

- `timeline`: `Scale` (beats to pixels and back, zoom around a point, snap),
  the ruler with bars, start marker and song end, grid lines behind a lane,
  the playhead (a 1 px line: repaint its strip only). Video editing
  (lite-capture) uses the same module in seconds: `Seconds` (seconds to pixels
  and back, zoom, fit), `timecode`, `snap_to`, `seconds_ruler`, `seconds_grid`,
  `clip` with its `ClipLook` and `edge_at` for trimming, and what a clip shows:
  `film` (a strip of thumbnails), `sound` (a waveform), `key_mark`.
- `stepgrid`: `StepGrid`, rows of cells with a level each, accents every four
  steps, the column that sounds; `at` gives row and step.
- `pianoroll`: `PianoRoll`, rows of notes for any tuning (the app says which
  degrees are black and their names), at any place between the steps, `at` tells a note's body from its right
  edge, the key column.
- `pianokeys`: `PianoKeys::fit` lays out as many octaves as the width holds,
  `at` gives the key under a point and how hard it was struck, `paint` takes
  what sounds, what is in the scale and what is written on a key. The
  computer's keys play it through `App::key_place`: `note_of` turns a place
  into semitones, `Cx::key_at` gives the letter to write there. Take a key only
  while the piano is open and Ctrl, Alt and Super are up; its release always
  comes, also when the window loses the keyboard.
- `fader`: a vertical fader on a dB scale (`place`/`gain` convert), and
  `Meter` (fast attack, slow fall, peak hold, clip light). `Meter::moved` says
  whether it needs a repaint and `meter_rect` where, so a level never repaints
  its strip.

### formatbar and swatches

A formatting row keeps every tool at any width: the groups that do not fit move,
from the end, into a small panel under a More button. Icons are bare: groups are told
apart by the room between them, the active tool by a soft pill.

```rust
let items = [Item::select(Tool::Style, "Heading 1", 110.0), Item::tool(Tool::Bold, icons::bold).group().active(true),
             Item::swatch(Tool::Ink, icons::ink, Some(red))];   // built anew: labels and states are the app's
bar.layout(&items, row);
bar.paint(cv, &mut text, &items, |k| fx.get(Hit::Tool(k)), more_hover);
bar.at(x, y);                                // Some(Tool) in the row or the open panel
if bar.on_more(x, y) { bar.open_panel(&items, win); }        // returns what to repaint
let mut pal = Swatches::open(bar.rect_of(Tool::Ink).unwrap(), win, "Automatic", "Custom color…", Some([200, 0, 0]));
pal.at(x, y);                                // Pick::Auto, Pick::Color(rgb) or Pick::Custom
```

`Swatches::with` takes a palette of its own (a theme's colors).

### grid

Places a table of any size without laying it out: an `Axis` holds where rows or
columns start and finds one by binary search. The app paints the cells through a
closure, called only for those in the damaged area.

```rust
let mut g = Grid::new();
(g.rows, g.cols) = (Axis::new(n, |r| height(r)), Axis::new(m, |c| width(c)));
g.frozen = (1, 0);
g.layout(area);                              // on resize
g.paint(cv, &mut text, &Colors::current(), selection, active, |cv, text, r, c, rect| draw_cell(...), |cv, text| draw_charts(...));
g.at(x, y);                                  // a cell, a header, an edge to drag, the corner
g.mark_scrolled(cx, id, false);              // tick, and after scroll_by (true: it went sideways)
g.reveal(r, c); g.scroll_by(dx, dy); g.shown(block);    // the part of a block on screen: what to repaint
```

`leftward` puts the first column on the right, `plain` leaves out the lines, `bare` the
headers; `heads()` is the room the headers take. Letters in a document's own color go
through `color::readable(c, ground)`, which lightens dark ones on a dark theme.

### boxtext and objects

The canvas of a slide. A `boxtext::Layout` is worked out in the page's units, so
lines break at the same word on the stage, in a thumbnail, full screen and in
the PDF; `at_scale` fixes the shrink factor. `objects` is geometry only: the app
keeps its objects and says how many units one pixel is (`reach`).

```rust
let l = boxtext::layout(s, &style, w, h, &text);
boxtext::paint(cv, &mut text, s, &l, &style, x, y, zoom);
match editor.key(k, &l, &style, &text) { Event::Changed => ..., Event::Copy(s) => ..., _ => {} }
let (r, guides) = objects::moved(start, dx, dy, (640.0, 360.0), &others, 6.0 / zoom);
objects::paint(cv, on_screen(r), is_line); objects::paint_guides(cv, page, zoom, &guides);
```

### plot

`plot::paint(cv, &mut text, rect, &Plot { .. }, ground, ink, scale, &number, empty)` draws a
chart of `Series`; `number` writes the axis values in the user's language and
`empty` is the text shown without data. For live histories see `chart`.

What a `Plot` can say beyond `kind`, `categories` and `series` (all have a plain default):

| Field | |
|---|---|
| `stacked` | the numbers of a category on top of each other |
| `kinds` | what each series is, where a chart mixes columns, lines and areas |
| `up`, `second` | the axis of the numbers and the one at the other side (`Axis`: title, ends), and the series that go by the second |
| `across`, `along` | the title of the axis of the categories; the ends of a scatter chart's horizontal one |
| `says`, `mute` | values or percentages by the parts, and the series without them; labels that would overlap are left out |
| `xs`, `joined` | a scatter chart's horizontal numbers, and the series with a line through their points |
| `flip` | the categories run from the far end |
| `colors`, `legend` | own colors of the series, a pie's slices; whether the names show |

### glyphs

`GlyphCache::draw` puts one glyph of a document font at a fractional place; its
outline is asked for (`FnOnce`) only the first time. Word paints its pages with
it: a repaint costs one copy per glyph.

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

The grid starts on Monday; `p.first_weekday = 6` (0 Monday to 6 Sunday) starts it
on Sunday, and `weekdays` are then given in that order.

`Date { year, month, day }` has `new`, `add_days`, `add_months`, `weekday`
(Monday 0), `first_of_month`, `to_days` and `from_days`, so lite-ui needs no date
library; an app converts from its own type in two lines.

### pinned

**The rule for tags, categories, keywords and filters:** they are pinned by the
user, never proposed in bulk.

- All of them live behind one small button (`Pinned`), beside the search. The
  menu holds what there is, grouped, with a search field when there are many.
- Nothing is pinned at the start, and the app does not suggest or pin by
  itself. With nothing pinned and no filter in use there is no row at all.
- What the user pins shows as one line of chips, in the user's order. It
  scrolls sideways, it never wraps. The filter in use always shows there, with a
  cross that removes it, pinned or not.
- At most one line of chips on a page. Chips wrap (`data::flow`) only in a
  dialog or a sheet. A record's own tags stay on one line too, with "+N" for the
  rest (`data::one_line`).
- The sections of an app (Home, Library, Radio) and the views of a list are
  navigation, not tags: up to about five of them can stay on screen.
- Where the app searches, the user can save a text as a tag (`own`).

```rust
tags: Pinned::new(APP, true),                                 // true: a search text can be saved

// layout
self.tags.set_active(vec![Tag::new("genre:jazz", "Jazz", "ui/music")]);   // what is in use
self.tags.button = button_r;                                  // beside the search
self.tags.place(&self.text, (x, y, w, self.tags.row_h()));    // 0 high with no chip
self.tags.know(&groups);                                      // optional: pins of others hide

// pointer and keys, before the app's own (pointer: where it is, for the wheel)
let took = self.tags.pointer(&self.text, ev, Some(self.pointer), (w, h));    // key(k) -> Option<Took>
if let Some(r) = took.mark { cx.mark_area(id, r) }
match took.event {
    Some(TagEvent::Open) => self.tags.open(&self.text, (w, h), None, groups, &query),
    Some(TagEvent::Apply(tag)) => ..,                         // tag.id, or tag.text() for a saved text
    Some(TagEvent::Clear(tag)) => ..,
    Some(TagEvent::Changed) => self.layout(),                 // the row may have come or gone
    Some(TagEvent::Extra(id, tag)) => ..,                     // an action of `extras` (rename a group)
    None => {}
}
if took.used { return }

// tick, animating, wake_in: tags.tick(..) (what to repaint), tags.animating(), tags.wake_in()
// paint: tags.paint_button(cv), tags.paint_row(cv, &mut text), tags.paint_menu(cv, &mut text) last
```

A drag moves a chip in the row, a right click or a long press opens its menu
(unpin). In the menu Up and Down move, Enter applies, Tab goes to the pin and
back, Alt+Up and Alt+Down move a pinned tag, typing searches, Escape closes.

The pins are in `~/.config/lite/pins/<app>.json` (`id`, `label`, `icon`, in the
row's order); widgets read them with `Pins::load`. The MCP server of an app
offers `pinned::tool` (list, pin, unpin, move) and tells the window with the
message `pins`, which calls `Pinned::reload`.

### data

```rust
let widths = labels.iter().map(|l| data::chip_width(&text, l, false, false));
let bottom = data::flow(widths, x, y, max_w, data::CHIP_H, 6.0, &mut rects);    // wraps in rows: dialogs and sheets only
data::chip(cv, &mut text, rects[i], labels[i], None, i == chosen, hover, None);  // Some(h): remove cross
data::row_ground(cv, row, selected, hover);                                       // a list row's selection or hover
let fg = data::nav_row(cv, &mut text, row, "Today", "3", Tone::Neutral, active, hover);
my::icon(cv, row.0 + data::NAV_ICON_X, row.1 + row.3 / 2.0, 16.0, fg);
let ink = data::nav_icon(cv, row, active, hover);                                // the sidebar folded to icons, NAV_ICON px
```

An avatar is a round photo, or initials on a color worked out from the name
(`control.avatar_saturation`, `control.avatar_brightness`). Make the round photo
once, at the size it is shown, and keep it: `avatar` then only copies pixels.

```rust
let photo = data::avatar_photo(&rgba, w, h, 36);                    // Option<Pixmap>, keep it
data::avatar(cv, &mut text, cx, cy, 36.0, &name, &data::initials(&name), photo.as_ref());

// Label and value rows (keyValue): keys in small capitals, values wrapped,
// room at the right for a control (a copy button).
let h = kv.layout(&text, [("mobile", "+39 333 1234567"), ("work", "0471 123456")], w, 36.0);
kv.paint(cv, &mut text, x, y, w, |i| fx.get(Hit::Row(i)), |_| fg);
let (bx, by) = kv.trail_center(i, x, y, w);                          // where the copy button goes
```

### editorial

```rust
editorial::eyebrow(cv, &mut text, x, y, "OVERDUE", Some(danger));
editorial::two_lines(cv, &mut text, x, row.1, row.3, &title, &subtitle, fg, max_w);
editorial::hairline(cv, row.0, row.1 + row.3 - 0.5, row.2);
let end = editorial::large_title(cv, &mut text, x, baseline, w, "December", "2026"); // LARGE_TITLE_H tall
```

### media

```rust
let (cols, card_w) = media::grid(area.2, media::CARD_MIN, media::GAP);   // a grid of cards
let x = media::grid_x(area.0, area.2, cols, media::GAP, i);              // where card i begins
let h = media::card_height_for(card_w, Shape::Square);
Card { art: cover.as_deref(), icon: "ui/music", title: &title, sub: &artist, current: playing, play: Some(hp), hover, ..Card::default() }.paint(cv, &mut text, r);
let parts = media::shelf_parts(head, can_prev, can_next);          // a row that pages with arrows
media::shelf_head(cv, &mut text, head, "Recently played", &parts, (can_prev, can_next), [hp, hn]);
let hp = media::hero_parts(&text, r, &["Listen", "Mix"], 5);       // r is media::hero_height(w) tall
media::hero(cv, &mut text, r, &hp, art, "ui/music", &item, &["Listen", "Mix"], shown, |i| fx(i));
media::progress_line(cv, line, 0.4);                               // a 3 px progress line
```

The title is on the picture, over a shade of its own hue as strong as white text needs
there. `Shape::Round` makes circular art with the title under it (artists, stations),
`Shape::Wide` 16:9 and `Shape::Tall` 2:3 pictures (`card_height_for`, `art_rect_for` and
`hero_parts_for` take the shape; `art_progress` and `art_badge` draw on the
picture). The caller decodes the
artwork off its thread, at `art_rect` size, and keeps the hit zones from the
`*_parts` functions.

### feedback

```rust
toast.show(message, false);              // feedback::Toast, gone after TOAST_TIME
toast.show_for(message, true, Duration::from_secs(8)); // a sentence to read and act on
cx.mark_area(id, toast.place(&text, w, h));
toast.paint(cv, &mut text);              // in tick: if toast.expire(now) { mark its rect }

let s = Snack::layout(&text, (w, h), &message, Some("Undo"));      // a message with an action
s.paint(cv, &mut text, Some("Undo"), hover, |cv, x, y| my::undo(cv, x, y, 15.0, accent));

feedback::progress(cv, bar, 0.4, paused);
feedback::badge(cv, &mut text, right, cy, "12", Tone::Danger);

let h = empty.layout(&text, body, w);    // feedback::Empty keeps its line breaks
empty.paint(cv, &mut text, (0.0, y, w, h), my::alarm, title, body);
empty.paint_in(cv, &mut text, pane, "ui/doc", title, body);        // alone in a pane: laid out and centered

// While loading: mark the spinner's square on every tick (animating = true).
feedback::spinner(cv, cx, cy, 22.0, feedback::spinner_angle(started.elapsed()), muted);
// A grid or a shelf still loading: quiet blocks where the cards will be, over `alpha`.
feedback::loading_cards(cv, area, card_side);
feedback::skeleton(cv, r, 6.0);
```

The blocks stand still; on a machine with a GPU compositor a light passes over
them, and only their own area is painted.

### chart

A history keeps its samples in a `Series` (pushed once per reading, never
reallocated); painting builds one path of at most `slots` points, so a repaint
after a reading costs the chart's rectangle and nothing else.

```rust
let mut cpu = Series::new(chart::SLOTS);           // 90 samples
cpu.push(usage);                                   // or cpu.assign(history)
let max = chart::scale_max(cpu.iter(), true, 0.0); // 100 for a percentage, else a round ceiling
chart::sparkline(cv, r, &cpu, max, chart::SLOTS, cross); // cross: Some(sample) under the pointer
if let Some(i) = chart::nearest(r, chart::SLOTS, cpu.len(), x) { /* the sample under x */ }
let tip = chart::tip_rect(&text, r, x, &label);    // then chart::tip(cv, &mut text, tip, &label)

let t = chart::tone(pct, 75.0, 90.0);              // Tone::Normal, Warn, Hot
chart::meter(cv, (x, y, w, chart::METER_H), pct / 100.0, t);
chart::bars(cv, r, cpu.iter().map(|v| Some(v / 100.0)), 24, 3.0, 0.04, fill, track);
```

Colors: `control.chart_line`, `control.chart_area`, `control.chart_base`,
`control.meter_track`, `control.meter_fill`, and `control.warn` and
`palette.danger` for the warm and hot tones.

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

`Modal` (LiteAura's `modal`) is the card a bigger editor sits in: placed from the
content's height, the body scrolls when it does not fit (paint it inside
`canvas::clipped` then, with the `Scroll`'s bar).

```rust
let m = Modal::place((w, h), true, content_h);                 // 560 px wide (430 not wide), the window less 24 px when narrow
let body_w = Modal::body_width(w, true);                       // to lay the content out before placing
m.paint(cv, &mut text, (w, h), "Edit event", close_hover);     // veil, card, title, close button
hits.push((m.close, Hit::Close)); hits.push((m.card, Hit::Card)); // m.body: where the content goes
```

`card` mirrors `card.js`: surfaces and groups inside a view.

```rust
card::card(cv, r);                                              // a raised surface
card::panel(cv, r);                                             // a flat, bordered one
let s = card::Section { eyebrow: "SYNC", title: "Accounts", subtitle: "" };
let top = card::section(cv, &mut text, x, y, w, &s);            // section_height(&s) tall; the content goes from top
card::divider(cv, x, y, w);
let mut d = card::Disclosure::new(false);
let r = d.head(x, y, w);                                        // d.toggle() on a press in r
d.paint_head(cv, &mut text, r, "Advanced", hover);
```

`Prompt` (promptDialog) asks for one line; `Form` (formDialog) for labelled
fields. Both take the keys while open and answer with a `DialogEvent`.

```rust
let mut p = Prompt::new("Group name".into(), "Friends", "Save", "Cancel");
p.layout(&text, w, h);                                        // p.field_r, p.ok_r, p.cancel_r
match p.key(key) { DialogEvent::Submit => save(p.value()), DialogEvent::Cancel => close(), _ => {} }

let mut f = Form::new("Add an account", "Connect", "Cancel")
    .text("Server address", "https://", "The address book URL")
    .password("Password", "Stored encrypted")
    .toggle("Upload the contacts on this device", "", false);
f.layout(&text, w, h);
f.paint(cv, &mut text, (0.0, 0.0, w, h), |part| fx.get(Hit::Form(part)));
for (r, part) in f.parts() { hits.push((r, Hit::Form(part))) }
match f.press(&text, x, y) { DialogEvent::Submit => connect(f.value(0), f.value(1), f.is_on(2)), _ => {} }
// f.busy blocks it while the work runs; f.error shows a message over the buttons
```

### filechooser

A file chooser drawn inside the app's own window (LiteAura's `filePicker.js`):
a card over a veil, or a sheet filling the window under 700 px (the places
move into a menu then). It lists with `std::fs` (folders first, natural
case-insensitive order, hidden names with Ctrl+H) and paints only the visible
rows. Pictures and PDFs have a thumbnail in their row, and when a file is to be
opened the selected one is shown large with its size (or a text file's first
lines): at the side of the list, or above the buttons in a sheet. `animating`
stays true while thumbnails are made, so the app ticks it. Its strings are built in for the 26 languages (`ui/i18n/filechooser`,
keys `files.picker*`, LiteAura's where they exist).

```rust
use lite_ui::filechooser::{Event, FileChooser, Filter, Options};

let opts = Options::save("Contacts.vcf")                       // or Options::open(multiple), Options::folder()
    .title("Export vCard")                                     // else "Open a file", "Save as", "Choose a folder"
    .filter(Filter::new("vCard", &["vcf", "vcard"]))           // "All files" comes after; Filter::images()
    .start(home.join("Documents"))                             // else the last folder chosen in, else home
    .dates(|secs| local_date(secs));                           // the date column (lite-ui has no time zones)
let mut fc = FileChooser::open(opts);
fc.layout(&text, w, h);                                         // and on every resize
fc.paint(cv, &mut text);                                        // last, over the app's content
let ev = fc.pointer(&text, ev, cx.modifiers());                 // also fc.key(k), fc.paste(s), fc.tick()
match ev {
    Event::Chosen(paths) => { /* open them, or write paths[0] */ }
    Event::Cancel => { /* drop it, cx.mark(id) */ }
    Event::Repaint(Some(r)) => cx.mark_area(id, r),
    Event::Repaint(None) => cx.mark(id),
    Event::None => {}
}
// fc.animating() keeps the frames coming while hovers fade and the list glides
```

Saving, the field starts with the name's stem selected (typing replaces it and
keeps the extension); a name without the type's extension gets it; a name that
is a folder opens it; an existing file asks "{name} already exists. Replace
it?" first. Choosing adds the folder to the recent locations
(`$XDG_DATA_HOME/lite/filechooser.json`, eight kept). Keys: Up and Down (Shift
extends with `multiple`), Page Up and Down, Enter opens a folder or chooses,
Backspace or Alt+Up goes up (Backspace edits the name when saving), Ctrl+A,
Ctrl+H, typing a name's first letters goes to it, Escape cancels (a question
first). `cargo run -p lite-ui --example filechooser -- open|multi|save|folder [DIR]`
shows it alone.

### widget

The content of a desktop widget, inside the card lite-core's `widgets::paint_card`
draws. Lay out once (data or size changed), paint on every frame.

```rust
widget::character(Hue::Teal);                                 // once, or before each card
let card = lw::paint_card(cv, w, h);
let b = widget::body(card);                                   // 14 px x 16 px padding
let top = widget::head(cv, &mut text, b, Some(my::calendar), &label, "3", hover_head);
let e = widget::empty_layout(&text, (b.0, top, b.2, b.1 + b.3 - top), Some(open_label)); // keep it
widget::empty(cv, &mut text, &e, my::calendar, msg, Some(open_label), hover_button);
widget::row(cv, &mut text, r, Some(Art::Dot(color)), title, "Tomorrow 10:00", 0.0, hover);
let n = widget::fit_rows(rows.iter().map(|_| widget::ROW_H), widget::ROW_GAP, room);
widget::ring(cv, cx, cy, 30.0, 6.0, 0.4, widget::tint(), track);
widget::line(cv, (b.0, y, b.2, 4.0), 0.4, widget::tint(), track);
```

**Color.** A card has the color of what it shows: `Hue::Teal` and its sisters for an
app, `Hue::Of(r, g, b)` (or `Color::into`) for a note's, a list's or a calendar's.
The ground is a deep shade of it in a dark theme and a pale one in a light theme, mixed
with the theme's panel until `palette.muted` reaches 4.5:1 on it, and it softens
towards the panel downwards. `tint()` is the same color as text, readable on that
ground; `on(color)` is what to draw on a plate of a color. A test measures every hue.

**One large thing.** `count` (a number and what it counts), `stat`, a `ring` with its
number, a title over a picture. The rest is `row`s and small text. Main actions are
`action` (56 px) and `disc`/`round`, never a button with words. `hill` draws a history
as the card's ground. An empty state says what to do at the bottom left with the icon on
a plate above it, and has a round button when there is something to open.

### backdrop

A picture as the ground of a card, as in the Music, Photos, Videos, Feeds, Reader and
Screenshot widgets. `Backdrops` belongs to the process: it makes each picture on a
worker once per picture, size and theme, and keeps the finished one for each card.
Painting only copies it.

```rust
let fade = Fade::Right { picture: 250.0, text: 170.0 };       // logical px in the card
let load = || Box::new(move |w, h| decode_cover(&path, w, h)) as Load; // on the worker
let (tones, there) = self.backdrops.paint(cv, id as u64, card, radius, fade, Some((&key, load)), plain);
text.draw(cv, title, x, y, 18.0, Weight::Medium, tones.text);
```

- `Fade::Right` and `Fade::Down` go over to the picture's dominant color, made deep (or
  pale) by `Tones::of`; `Fade::Under { text }` keeps the picture whole with a veil only
  under the text; `Fade::None` has no text on it.
- Under the text the veil is as strong as the picture needs: every pixel there reaches
  4.5:1 against `tones.muted`. Write in `tones`, not in the theme's colors.
- Without a picture the ground is a gradient in `plain`.
- Poll `fd()` and call `take()`: true means that cards have to be painted. While another
  size is being made the old one is shown, stretched. `forget(slot)` when a card goes,
  `bytes()` for what is kept (4 bytes per device pixel of each card).
- There is no blur here, on any machine.
- `cover(pm, w, h)` cuts a picture to a size, `cover_at` with the part to keep.

### recents

What the Recent widgets of Word, Calc, Impress, PDF and the editor share:
`Recents::layout` once, `paint`, `hit` (`Hit::Card`, `New`, `File(n)`). The app draws the
first file's page in `recents.page` (`sheet` is the paper).

### richtext

A rich text view for text that LiteAura shows as browser HTML (a Feeds article,
a mail). lite-ui reads no HTML nor Markdown: the app builds the `Doc` (Feeds
converts its sanitized HTML in `apps/feeds/src/article.rs`), lite-ui lays it out
and paints it.

```rust
let mut doc = Doc::default();
let l = doc.link("https://example.org");
doc.push(Block::para(vec![Span::plain("Read "), Span::new("this", Style { link: Some(l), ..Style::default() })]));
let lay = richtext::layout(&doc, 16.0, column_w, &text);     // again only when the width changes
richtext::paint(cv, &mut text, &lay, (x, y - scroll), &Colors::current(), |cv, i, r| draw_picture(cv, i, r));
match richtext::hit(&lay, px - x, py - y + scroll) { Some(Hit::Link(i)) => open(&doc.links[i as usize]), _ => {} }
for (i, r) in lay.images() { /* the picture boxes: fetch the ones near the view */ }
```

A picture block carries its size when the app knows it (16:9 until then) and is
scaled down to the column, at most 32 times the base size high.
Code blocks are one rounded band (each line is cut from a taller band, so the
translucent tint never overlaps).

Book pages (lite-reader) use the styled form: `Block::Text(Para)` is a
paragraph of `Run`s, each with a `Style`, a `Look` (superscript, subscript,
underline, small) and its character offset in the
chapter's text (`NO_OFF` for text that is not counted, such as list
markers). A `Para` carries its `Align` (`Start`, `Center`, `End`, `Justify`),
first line indent, left and right margins, space above and below, quote
depth, a marker and a size. `layout_with(&doc, &Opts { base, width, lead,
family, image_max_h, center_images }, &metrics)` lays it out with a line
height factor and a `Family` (`Sans`, `Serif`, `Mono`; serif text uses the
`Weight::Serif*` faces); justified lines spread their spaces (at most one and
a half times the size, the last line of a paragraph stays ragged).

| Call | Does |
|---|---|
| `lay.pages(page_h)` | the page tops: lines are never cut, a heading goes over with the line after it |
| `lay.line_of(off)` | the line holding a character offset |
| `lay.offset_at(x, y, m)` | the offset under a point (selection, taps) |
| `lay.range_rects(a, b, m)`, `range_rects_in(a, b, lines, m)` | the boxes covering a range (selection, highlights, search hits), the second only over the lines shown |
| `paint_marks(cv, m, &lay, origin, &[(a, b, color)])` | paints those boxes under the text |
| `image_box_in(w, h, room, max_h)` | a picture's size in a column |

### autocomplete

Suggestions under a text field as the user types (LiteAura `autocomplete.js`).
The owner does the lookup (debounced, off the UI thread when slow) and hands the
matches over; the list opens under the field, inside the window, above any
dialog. Down and Up move, Enter or Tab picks, Escape closes only the list.

```rust
ac.set(matches.iter().map(|m| Suggestion::new(&m.name, &m.email)).collect());
ac.place(&text, field_rect, (w, h));
match ac.key(&key) {
    AcKey::Pick(i) => use_it(i),
    AcKey::Moved | AcKey::Closed => repaint(ac.area()),
    AcKey::Ignored => field.key(key),
}
if let Some(i) = ac.press(x, y) { use_it(i) }    // pointer(x, y) for hover, scroll(dy)
ac.paint(cv, &mut text);                          // last, over everything
```

`TextField::cursor()` and `set_cursor(at)` (in chars) let the owner replace the
address being typed (the text after the last comma) and put the cursor after it.

### clipboard

```rust
let mut clip = Clipboard::connect();                 // None without wlr-data-control
clip.set(text);                                       // copy
if let Some(t) = clip.request() { paste(t) }          // our own text comes at once
// poll clip.fd() and clip.paste_fd() in App::fds; on paste_fd: clip.paste_ready()
```

## No copies in apps

A control is drawn in one place, here. When an app needs a look this library
does not have, the option or the control is added to the module and the app calls
it; the paint list and the hits stay with the app. `scripts/check-controls.py`
lists the functions in `apps/` that look like a control of their own (a `select`,
an icon centered on a highlight, the border of a field, a selection fill, an
empty state); `--check` makes it exit with 1. A place that draws the app's own
content goes in the script's `REVIEWED` with the reason.

## LiteAura component -> lite-ui module

The control modules follow LiteAura's shared web UI (`web/ui/components/*.js`), so
a ported plugin finds a component where its file name says. Missing pieces are
added to the matching module when an app needs them, never drawn inside one app.

| LiteAura component | lite-ui |
|---|---|
| `autocomplete.js` | `autocomplete`: `Autocomplete`, `Suggestion` |
| `button.js` | `button`: `button`/`Button` (button), `IconButton` with `tool_button` and `round_button` (iconButton, toolButton); controlButton: window chrome comes from the runtime; menuButton: not yet |
| `card.js` | `card`: `card`, `panel`, `Section`/`section` (section), `divider`, `Disclosure` (disclosure); `widgets::card` for a plain surface; stack, row: not needed (layout is code) |
| `choice.js` | `widgets::segmented`, `widgets::swatch`; with icons: `tabs` |
| `composites.js` | not yet (LiteAura artifacts) |
| `data.js` | `data`: `chip`, list rows (`row_hover`, `nav_row`), `avatar` (avatar), `KeyValue` (keyValue); stat: not yet |
| `dial.js` | `dial`: `Dial` (a rotary knob); a stepped number is `field::Spin` |
| `dialog.js` | `dialog`: `Confirm` (confirmDialog), `Prompt` (promptDialog), `Form` (formDialog); `place`/`frame`/`body`/`buttons` for other dialogs |
| `editorial.js` | `editorial`: `eyebrow`, `hairline` (hairlineList), `two_lines` (hairlineRow), `large_title` (largeTitle); metaLine: not yet |
| `element.js` | not needed (a DOM helper) |
| `feedback.js` | `feedback`: `Toast` (toast), `Snack`, `progress`, `Empty` (emptyState), `badge`, `spinner` (spinner), `skeleton` and `loading_cards` (skeleton) |
| `field.js` | `field`: `TextField` (field, input), `checkbox`, `Spin` (number and time inputs); `textarea::TextArea` (textarea); `menu::Select` (selectControl, select); `widgets::switch` (toggle); `widgets::slider` (slider); `datepicker` (date inputs); `ToggleRow` (toggleRow); `search_bar` (searchBar) |
| `glow.js` | not yet (costly on the CPU) |
| `layout.js` | `toolbar` (with `compact` and `fold`): `compact::Toolbar`; controlGroup, controlCard: `layout` (settings rows: `Row`, `place`, `paint_row`, `heading`, `group_card`); controlGrid: not yet |
| `levelMeter.js` | `chart`: `meter` (the level bar), `bars` (a bar per sample); the history graphs plugins draw themselves (Monitor's sparklines): `Series`, `sparkline`, `tip` |
| `media.js` | not yet |
| `menu.js` | `menu`: `Menu` (menuSurface, menuItem) |
| article and mail bodies (HTML in the browser) | `richtext`: `Doc`, `layout`, `paint`, `hit` (the app converts its HTML or Markdown to a `Doc`) |
| `../filePicker.js` | `filechooser`: `FileChooser` (pickPaths, pickFolder, pickFilesFromShell; acceptMatcher as `Filter`), and the save mode LiteAura gets from the browser's download; `folder_icon`/`file_icon` (folderIconFor, entryIcon) |
| `../contextMenu.js` | `menu`: `ContextMenu`, `Entry`, `Item`, `Picture` (headings, separators, checked, disabled, submenus) |
| `../sphere.js` | `assistant`: `Gestures`; its look is Lite's own (`Assistant`), in place of the sphere and of `../voiceDots.js` |
| `notifications.js` | not in lite-ui (desktop notifications belong to the shell) |
| `overlay.js` | `overlay`: `veil` (under modal), `Modal` (modal); `dialog` for small dialogs; `popover` (popover.js); sheet, floating, tooltip: not yet |
| `panes.js` | `panes::PaneStack` (paneStack) |
| plugin `pdf/web` pages and rail (pdf.js, no shared component) | `pages`: `PageView`; `pagestrip`: `PageStrip` |
| plugin `photos/web` viewer stage (no shared component) | `imageview`: `ImageView` |
| plugin `word/web`, `calc/web` format rows and swatches (no shared component) | `formatbar`: `FormatBar`; `swatches`: `Swatches` |
| plugin `calc/web` grid and `chart.js` (no shared component) | `grid`: `Grid`; `plot` |
| plugin `impress/web` stage text and `elements.js` (no shared component) | `boxtext`: `layout`, `Editor`; `objects`; `richbox` for other programs' decks |
| `resize.js` | not yet |
| `tabs.js` | `tabs` (tabStrip; tab: `OpenPages`) |
| `timeline.js`, `timeScale.js` | `timeline`: `Scale` (beats), `Seconds` (seconds and timecodes), the rulers, grids, clips and playhead |
| `waveform.js` | `waveform`; `timeline::sound` inside a clip |
| `levelMeter.js` | `fader::Meter` on a strip; `waveform::meter` in a side column |
| `widget.js` | `widget`: `head` (widgetHead), `empty` (widgetEmpty), `row` (widgetRow), `stat` (widgetStat), `tile`/`tiles_layout` (widgetTiles), `action` (widgetAction), `meter` (widgetMeter), `fit_rows` (fitRows); the card and the surfaces: lite-core `widgets` |
| `widgetRecent.js` | `recents::Recents` |
| plugin `editor/web/view.js` (no shared component) | `code`: `CodeView`, `Buffer`, `Decor` |
| `../compact.js` | `compact`: `is_compact`, `Compact` (compactToolbar's width rule), `Toolbar` (compactToolbar: icon-only actions, the More menu) |
| `../icon.js` | `icon`: `draw` and `pixmap` (icon, setIcon), the set, theme and base resolution with `ALIASES`, `tint_svg` (tintSvg, `SHADE_FLOOR`/`SHADE_CEIL`), `exists`/`path` (loadIconSvg); `icons` for the common names as `IconFn`s. Id scoping is not needed: nothing is inlined |
| `../iconset-loader.js` | `icon`: `SETS` (iconsetOptions), `set_dir` (the dark Infinity), `Index` (index.json: names and tint palettes), the theme keys `icons.set` and `icons.tint` (setIconset, setTint); `preview` for set pickers |
| `../backStack.js` | `back::BackStack` (pushBack, removeBack, popBack) |
| `../hudMenuShared.js` | `hudmenu`: `popup` (the popup), `Part::Figure` (menuHero), `Part::Heading` (menuLabel), `Part::Row` (menuRow), `Part::Slide` (menuSlider), `Part::Note` (menuNote), `place` (anchoring under the chip) |

## Text

`Text::new()` reads nothing from disk until the first character. Each face
(Regular, Medium, Italic, MediumItalic, Mono, MonoBold, Math, and Serif,
SerifBold, SerifItalic, SerifBoldItalic from Noto Serif or DejaVu Serif) is mapped from its font
file the first time that weight is used; characters missing from a face come from
DejaVu Sans. Math is DejaVu Sans itself (the same mapping as the fallback), which
has the math signs, super- and subscripts and Greek letters. Glyphs are rasterized once per (weight, char, size) and kept.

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
| `piece(s, size, weight)` | what the eye takes for one character (below) |

### Characters as people see them

One picture may be written with many characters: a family is five, a flag two, a
hand with its skin tone two. `emoji::pieces(s)` splits a text into what the eye
takes for one character, `emoji::next(s, at)` and `emoji::prev(s, at)` step over
one. Everything in the library that moves a cursor, deletes, cuts, wraps or asks
where a click fell works on pieces, and an app that measures a text bit by bit must
too: `for (at, p) in emoji::pieces(s) { x += text.piece(p, size, weight); }`, never
a sum over `chars()`. No font is needed for this.

### Emoji and other scripts

- A colour picture comes from the system's emoji font (Noto Color Emoji, bitmaps or
  COLR), opened by the first emoji measured or drawn. The pictures are kept at the
  size they are drawn, 2 MB at most. Older signs (`☀`, `❤`, `→`) stay in the text's
  face and colour unless the text asks for a picture (U+FE0F). Without the font the
  text faces draw what they have.
- A character that neither its face nor DejaVu has is looked for in the system's
  other fonts (`fonts.rs`): the font folders are listed once and the likeliest files
  looked into until one has it. No fontconfig, no list of names to keep. In a font
  shared by Chinese, Japanese and Korean, the locale picks the shapes.
- A text without either pays one look at its bytes.
- Chinese and Japanese wrap between any two ideographs, with commas and closing
  brackets kept on their line.
- Arabic, Hebrew and Indic scripts are drawn letter by letter, from left to right:
  shaping and direction are still to come.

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

Glyphs are drawn at the canvas's device resolution, each on a whole device
pixel, the baseline on a pixel edge. Two things keep small text crisp on a
1024 x 600 screen at scale 1:

- **x-height snapping.** Below 28 device pixels, each glyph's vertical scale
  is nudged (a few percent at most) so that the x-height is a whole number of
  pixels: the tops of `n`, `m`, `e` fall on a pixel edge instead of smearing
  over two rows. Widths are not touched, so layout does not change. This is
  what light hinting does, without a hinter.
- **Contrast curve.** Coverage goes through a curve picked by the text's
  lightness and size (one of eight 256-byte tables, made once): light text on
  a dark ground is lifted towards what linear-light blending gives (plain sRGB
  blending makes it thin and grey at the edges), dark text only a little, and
  text under 15 px a little more (stem darkening). The glyph cache stores the
  raw coverage, so its size does not change.

`style.text_antialias` (`grayscale`, `rgb`, `bgr`) picks the smoothing:
grayscale by default; `rgb`/`bgr` draw with the LCD's subpixels (rendered
three times as wide, FreeType's default LCD filter), for LCD panels in that
order. Subpixel glyphs take three bytes per pixel in the cache, only when on.
`LITE_UI_TEXT_PLAIN=1` turns the snapping and the curve off, to compare
(`cargo run --release --example textshot -p lite-ui -- out.png [scale]` draws
samples).

### Text size

`style.text_scale` (0.8 to 1.6, Settings > Appearance) is the user's text size, live in
every app. Callers pass the size of the design and `Text` applies the user's:

- `theme::text_size(size)` is what gets drawn. Up to 15 px text grows by the whole
  factor; above that it grows less (a third of it from 32 px up), as a title is
  already easy to read and would push out what stands around it.
- Larger text grows from the middle of its lowercase letters, not up from the
  baseline: it stays centred in a button or a row laid out for the normal size.
- `theme::line(h)` is the height of a line that is `h` tall at the normal size. Every
  place that steps wrapped lines by hand uses it, in the layout and in the paint.
  At 1 or less it returns `h`.
- `theme::unscaled()` is a guard for what has sizes and a zoom of its own: a sheet's
  cells, a slide, a printed page. `grid` and `boxtext` use it.
- A new size calls `App::configured` again for every surface on screen: an app lays
  out as after a resize. A worker thread that measures text sets the size for itself
  with `theme::set_text_scale`.

A box as wide as its text comes from `Text::width`, never from a number: that is all
a layout needs to hold at every size.

Fonts are looked up in `LITE_UI_FONT_DIR`, then the Roboto folders of Alpine,
Debian and Arch; DejaVu is the fallback and the source of the monospace faces, and
the rest of the system's fonts come after it. The emoji font is the package
`emoji-font` of `packaging/packages.toml`: recommended, never shipped.

## Animations

Apps write no code for the usual motions. While a surface is painted, its
controls tell the `motion` module what they are, and the surface compares that
with the paint before. What is new, gone or changed since a press or a key
moves:

| What | Motion | Time |
|---|---|---|
| menu, popover, select | fades in from the side of its button, over `style.motion_distance` | normal; closing: fast |
| dialog | rises a little while the veil fades in | normal; closing: fast |
| sheet | slides from its edge | normal; closing: fast |
| toast, snack | from its edge, with nobody asking | normal; closing: fast |
| another page (a tab, an entry of a sidebar) | the old picture fades into the new, only where they differ | 0.8 of normal |
| another theme | the same over the whole window | 1.3 of normal |
| switch, segments, tabs, progress | the knob, the pill or the bar goes to its new place | fast to normal |
| button, chip | a pressed layer, 1 px smaller, at once | none in, fast out |
| window | fades in, by the compositor (`wp_alpha_modifier`) | normal |

With a GPU compositor and a machine that is not slow (`motion::level()` is
`Rich`) menus and dialogs also grow from .985, the rows of a list shown for the
first time follow each other, meters glide and loading blocks shimmer.

How it works: the app paints the finished picture once, as without motion. The
frames of the motion blend the pixels that were on screen into it and move the
layer by whole pixels; no text is painted again and the last frame is the
finished picture itself. Click targets, focus and the access tree are in their
final state from the first frame. A motion that is cut short starts the next
from the pixels on screen. Scrolling or dragging ends it.

The time each frame took is measured. When frames come late a large motion is
cut to its layer and then dropped, and allowed again when there is room; small
ones (a menu) always move. At rest nothing runs and the copied pixels are gone.

`style.reduced_motion` (Settings, Appearance) and `style.animation_speed` 0 turn
all of it off, at once.

- An app that draws its own navigation list calls `motion::chosen(cv, row)` for
  the entry that is chosen; `data::nav_ground`, `tabs` and `segment` do it.
- `anim::FAST`, `NORMAL` and `SLOW` are the theme's `style.motion_fast`,
  `style.motion_normal` and `style.motion_slow`; use them and not numbers.
- `scripts/motion-test.py` prints the frames, times and CPU of each motion in a
  private sway, and makes a strip of its frames.

For a motion of the app's own:

```rust
let mut a = Anim::new(0.0);
a.to(1.0, anim::NORMAL, Ease::OutCubic);   // start moving
a.value();                                  // where it is now (by the clock)
a.running();                                // still moving?
```

Values follow the clock, not frames: a slow frame skips ahead instead of slowing
the animation. Return `true` from `animating` while one runs and the runtime
paces frames by the compositor's frame callbacks.

The clock is the frame's: when a frame callback came back, `anim::now()` (and
so `value()`, `running()` and new motions) is the time the compositor gave the
callback, that is when the previous frame was shown, not the moment the client
got round to painting. Each frame of a motion then moves by one refresh even
when the client wakes late. Input and messages see the real time; the clock
never goes back.

A layer surface drawn as a card with the windows' frame (the docked chat) paints
through `app::paint_window(cv, size, buf, |cv| ...)`, which adds the corners,
shadow and edge around the app's plain area.

Pointer and keyboard devices that appear after the app started (a mouse plugged
in, a virtual pointer) are bound when the seat announces them, and released when
they go away.

`Fades<K>` keeps a hover fade per key: `hover(Some(k))` starts fading `k` in and
the previous one out, `get(k)` gives 0..1, `running()` lists the keys still
moving (to mark their areas).

## Surface without the runtime

A client with its own loop creates
`Surface::new(wl_surface)`, calls `resize`, `invalidate(r)` and
`draw(&shm, &qh, animating, |cv| paint(cv))`, and routes lite-ui's Wayland events
with `lite_ui::delegate_ui!(State);`.

## Drawing for another toolkit

An app whose window belongs to another toolkit (lite-browser: Qt owns the
window because Qt WebEngine draws the pages) still draws its own controls
with lite-ui. `hosted::Hosted` is the buffer: `resize(w, h, scale)` (logical
size and scale; true when the buffer changed), then `paint(r, |cv| ...)` draws
the logical rectangle `r` through a `Canvas` in logical units and returns the
device rectangle to show, or None when nothing was in it. The pixels are
premultiplied RGBA (`data`, `stride`, `device_size`): Qt shows them as a
`QImage::Format_RGBA8888_Premultiplied` with no copy. `hosted::turn(f)` runs
one event of the host's loop as one animation turn (what `app::run` does per
dispatch), so fades and scrolls advance the same way.

Where the compositor draws no window frame (`app::window_frame()` is not 0)
the host draws the same card and shadow as lite-ui windows:
`hosted::frame_tile(scale)` is the smallest card with its shadow, to stretch
in nine pieces (corner pieces `frame_corner()` logical pixels square, a 2 px
middle), `frame_radius()` the theme's corner radius, and
`round_top_corners(cv, card_w, &tile)` rounds the two top corners of a part
that is the top of the card (a toolbar) and lays the tile's shadow under them,
so the host shows the part opaque. `hosted::fill_body(cv, color)` fills a
part's whole body over an opaque panel-colored base, as the runtime does
under a window's own paint, and `app::fit_window(want, screen)` gives the
outer size a window gets on an output (clear of the top bar), so a host's
window opens and shrinks like lite-ui's.

## Environment

| Variable | Effect |
|---|---|
| `LITE_UI_FONT_DIR` | a folder searched first for the Roboto files |
| `LITE_UI_TRACE=1` | prints the area, time, scale and the gap since the previous frame of every frame on stderr |
| `LITE_UI_CHECK_SCROLL=1` | paints every scrolled frame whole as well and prints whether it is the same; with a folder instead of 1 it keeps the pictures that differ |
| `LITE_UI_TRACE_INPUT=1` | prints every wl_pointer event, what the runtime handed the app, each window's card size and shadow margin, and the clicks apps report as acted (`app::trace_input`), on stderr; for `scripts/click-test.py` |
| `LITE_UI_MOTION` | `off`, `simple` or `rich`: how much motion, whatever the machine |
| `LITE_UI_SCALE` | draws every surface at this scale (1, 1.5, 2) whatever the compositor prefers |
| `LITE_UI_TEXT_PLAIN=1` | text without x-height snapping and contrast curve (to compare) |
| `LITE_UI_SWIZZLE=1` | converts buffers to BGRA even when RGBA upload is possible |
| `LITE_UI_CPU_FADE=1` | panels fade on the CPU even when the compositor could do it |
| `LITE_LANG` | the interface language for `i18n` (else `LC_ALL`, `LC_MESSAGES`, `LANG`) |
| `LITE_I18N_DIR` | a folder of catalogs (`<app>/<code>.json`) searched instead of the installed ones |
| `LITE_ICONS_DIR` | the icon library to use before the installed ones ([icons.md](icons.md)) |
| `XDG_CACHE_HOME` | where the icon disk cache goes (`lite/icons/`; else `~/.cache/lite/icons`) |
