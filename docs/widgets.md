# Desktop widgets

Widgets are small live cards on the desktop, under the windows: the next alarm
and the running timers, a note, the open tasks. Each app draws its own; the
user places them, moves them, resizes them and removes them with lite-widgets.
The rules follow LiteAura's desktop widgets, so the ported plugins keep theirs.

## The pieces

| Piece | Role |
|---|---|
| `lite_core::widgets` | The grid, the stored layout, the manifests, the `Host` of an app's widget surfaces |
| `lite-widgets` | Starts the widget processes; edit mode (move, resize, remove, add) |
| `<app> --widgets` | One process per app with placed widgets: one bottom-layer surface per widget |
| `apps/<app>/data/widgets.json` | The widgets an app offers, installed as `share/lite/widgets/<app>.json` |

## The grid

Cells are 92 px with 14 px gaps, 14 px from the screen edges, below the bar.
Sizes are `<columns>x<rows>`; each widget allows a few (`2x1`, `2x2`, `4x2`...).
Widgets never overlap. On the netbook's 1024×600 screen the grid has 9 columns
and 5 rows.

## Managing them

- **Edit mode**: right-click the empty desktop, or run `lite-widgets edit`. The
  grid shows over everything; each widget is a card with its name and size.
  - Drag a card to move it. The spot shows tinted, red where it does not fit,
    and a drop that does not fit is refused.
  - The round handle at the bottom right resizes it, snapping to the sizes the
    widget allows.
  - The × removes it.
  - *Add widgets* lists every widget of the installed apps with its sizes; a
    click places it in the first free spot at its default size, a click on a
    size at that one. Typing searches the names, the apps, the descriptions and
    everyday words, in the interface's language and in English; Esc clears the
    search, then closes the list.
  - *Done* or Esc leaves.
- Every change is saved at once and the apps concerned are told to `reload`.

## The layout

`~/.config/lite/widgets.json`:

```json
{ "items": [{ "id": "w18d…", "app": "lite-clock", "widget": "alarms", "x": 0, "y": 0, "w": 2, "h": 2, "config": {} }] }
```

`x`, `y`, `w`, `h` are cells; `config` is the widget's own settings (the chosen
note, say). Anything malformed is dropped when read.

## Manifests

An app's `data/widgets.json` is LiteAura's `widgets.json` plus `app` and the
names in every language. `scripts/port-plugin.py` writes it from the plugin's
`web/widgets.json` and catalogs (`plugin.<name>.widget.<id>.name`,
`.description`):

```json
{ "app": "lite-clock", "widgets": [{ "id": "alarms", "sizes": ["2x1", "2x2", "4x2"], "default": "2x2",
  "name": "Alarms & timers", "description": "…", "names": { "it": "Sveglie e timer" }, "descriptions": { "it": "…" } }] }
```

`scripts/package.sh` installs it as `<prefix>/share/lite/widgets/<app>.json`.
lite-widgets reads `$LITE_WIDGETS_DIR`, `$XDG_DATA_HOME/lite/widgets`, every
`$XDG_DATA_DIRS/lite/widgets` and its own prefix.

## Writing an app's widgets

`<app> --widgets` runs `app::run(&widgets::bus_name(app), …)` (for example
`lite-clock-widgets`) with no window and keeps a `widgets::Host`:

- `host.sync(cx, app)` at start and on `reload`: it creates, moves and removes
  the surfaces to match the layout. With no item left, the process quits.
- Paint: `widgets::paint_card(cv, w, h)` gives the card's rectangle; the content
  goes inside, laid out for the item's `w`×`h` cells.
- `refresh`: the app's data changed (the app sends it after each save).
- A click that opens the app: `widgets::open_app(app, Some("open <id>"))`, which
  starts the app when it is not running.

### The look

A widget is a small picture of its content, not a list on a grey card. The Music
widget is the reference:

- **The ground is the content.** A picture where there is one (the cover, the photo,
  the frame, the article's picture, the map), fading into a color taken from it
  (`lite_ui::backdrop`). Else the content's color: a note's, the list's, the next
  event's calendar, the hour of the day for alarms, the load for the monitor, or the
  app's (`lite_ui::widget::character`).
- **One large thing**, a title or a number; the details are small.
- **Actions are few round icons** at the bottom, progress a slim line or a ring.
- An empty widget says what to do and can be pressed.
- Texts keep 4.5:1 in every theme: the building blocks do it, so use `tint()`, `on()`
  and the backdrop's `tones` and never a color of your own.
- Pictures and layouts are made once per picture and size, off the UI thread. What moves
  (a progress line, a countdown) is marked alone with `cx.mark_area`, once a second and
  only while it moves.

`scripts/widget-shot.py` takes pictures of every widget at every size in a private
headless sway (`--theme`, `--scale`, `--lang`, `--empty`, `--desktop`, `--cost`), and
`scripts/widget-add-test.py` goes through the list of widgets by hand.

The process holds only the widget code and the data it shows, so it stays small;
the session starts it through `lite-widgets` (no argument), which quits at once.

## Messages

| To | Message | Meaning |
|---|---|---|
| `lite-widgets` | `edit`, `add`, `done` | open edit mode, open it with the list, leave it |
| `<app>-widgets` | `reload` | the layout changed |
| `<app>-widgets` | `refresh` | the app's data changed |
| `<app>` | `open <id>`, `refresh` | open an item; data changed in a widget |
