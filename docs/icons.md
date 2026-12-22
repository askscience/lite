# Icons

Lite draws its icons from LiteAura's icon library, with the same names, the same
sets and the same rules as LiteAura's `web/ui/icon.js` and `iconset-loader.js`.
An app asks for `ui/trash` or `apps/notes`; the active set, the theme and the
base catalog decide what is drawn.

## The library

`icons/` holds a copy of LiteAura's `web/ui/icons/` (the base catalog) and of
three of its sets (`web/ui/iconsets/`), made by `scripts/sync-icons.py`:

| Folder | Set | Look |
|---|---|---|
| `base/` | Slot-Beauty, the default | monochrome line icons in the text color |
| `infinity/`, `infinity-dark/` | Infinity | coloured folders, apps and file types; light and dark artwork |
| `frostedglass/` | FrostedGlass | frosted-glass app tiles, coloured folders and file types; one artwork for light and dark |

The base catalog keeps four namespaces: `ui/*` (actions, navigation, files,
the session), `hud/*` (Wi-Fi, volume and battery levels, the clock) and `apps/*`
(one identity glyph per app) and `artifacts/*` (Traveler's cards and map
categories), plus the `insights/weather-*` glyphs of the top bar's weather and
`insights/place-*` of Traveler's map. The rest of `insights/*` is not copied. `icons/base/INDEX.md` lists every name with
its picture; a name missing there does not exist.

Each folder has an `index.json`: the names it ships and, for every coloured
glyph, its tint palette (each color with a position from 0, the darkest paint,
to 1, the lightest). A set only ships what it draws differently: any other name
comes from the base catalog.

Run the script again to follow LiteAura (`--from DIR` for another checkout):

```sh
scripts/sync-icons.py
```

It starts each folder from empty, so names removed upstream go away here too,
and fails when an index lists a file that is not there.

## Resolution

`lite_ui::icon` resolves a name like this:

1. the active set (theme key `icons.set`), when its `index.json` lists the name;
   Infinity takes `infinity-dark` when the theme is dark (the luma of
   `palette.background` under one half);
2. the theme's own glyph, `<theme dir>/<theme id>/icons/<name>.svg`, where the
   theme dirs are `~/.config/lite/themes`, `/usr/local/share/lite/themes` and
   `/usr/share/lite/themes` (a theme ships only the glyphs it changes; without
   the folder nothing is looked up);
3. the base catalog;
4. the name's alias: the well-known folders (`ui/folder-music`, ...) fall back
   to `ui/folder`, as in `icon.js`.

The library itself is looked up in `LITE_ICONS_DIR`, `$XDG_DATA_HOME/lite/icons`
(`~/.local/share/lite/icons`), `lite/icons` in each of `$XDG_DATA_DIRS`, then
`<prefix>/share/lite/icons` next to the program, like the widget manifests. A
program run from the source tree finds `icons/` there. Without a library an app
draws no icons and says so once on stderr.

## Colors and the tint

- **Symbolic** glyphs are drawn in `currentColor`: they take the color the
  caller passes, so they follow the theme like text.
- **Coloured** artwork keeps its own paint (drawn at the caller color's
  opacity, for disabled states).
- **Mixed** glyphs (some Infinity and FrostedGlass ones) take the caller color
  where they say `currentColor` and keep the rest.

With `icons.tint` on (*Accent-tinted icons*), every color of a coloured glyph's
palette moves onto a ramp of `palette.accent`: the color at position `p` becomes
the accent shaded by `0.45 + 0.73 * p` (darker under 1, toward white over 1),
exactly LiteAura's `tintSvg` (`SHADE_FLOOR` 0.45, `SHADE_CEIL` 1.18). Symbolic
glyphs are not tinted: they already take any color.

## Settings

| Theme key | Values | Default |
|---|---|---|
| `icons.set` | `slot-beauty`, `infinity`, `frostedglass` | `slot-beauty` |
| `icons.tint` | switch | `false` |

lite-settings shows them under Appearance (each set with a few of its glyphs,
and the tint switch), and lite-theme lists them in its Icons page. Both write the
user's theme; every running app follows at once through the theme watch.

## Drawing

```rust
use lite_ui::{icon, icons};

icon::draw(cv, "ui/trash", cx, cy, 18.0, color);          // false: no such name
let logo = icon::pixmap("apps/notes", 48, color);          // Option<Rc<Pixmap>>, 48x48
icons::trash(cv, cx, cy, 18.0, color);                     // the same, as an IconFn
let ok = icon::exists("ui/folder-music");                  // resolves to a file
let gen = icon::generation();                              // moves when icons may look different
let thumb = icon::preview("infinity", "apps/notes", 22, color); // a set other than the active one
```

`draw` fits the glyph's viewBox into a square of side `size` centered on
(`cx`, `cy`). `lite_ui::icons` wraps the names controls use most as `IconFn`s
(buttons, toolbars, tabs and widget heads take an `IconFn`); `icons::NAMES`
lists them. A name with no wrapper is drawn with `icon::draw`, or an app wraps it
in its own `src/icons.rs`. Surfaces have no scale factor (one logical pixel is
one buffer pixel), so sizes are pixels.

Status glyphs come from `lite_core::status`: `wifi_icon(quality)`
(`hud/wifi-0` to `hud/wifi-4` by GNOME's thresholds, `hud/wifi-off`),
`volume_icon(level, muted)` and `battery_icon(percent, charging)`, with
LiteAura's buckets.

### App icons

A Lite app's desktop entry names its identity glyph, as LiteAura's
`pluginIcon.js` maps a plugin to `apps/<plugin>`:

```ini
Icon=lite-notes
X-Lite-Icon=apps/notes
```

lite-core's `apps` (the dock, the launcher, the pinned apps in lite-settings)
draws `X-Lite-Icon` from the library, so it follows the set; other programs, or
a library without the name, use the `Icon=` file. The shell apps use LiteAura's
core window glyphs: Settings `ui/settings`, the theme editor `ui/palette`, the
chat `ui/message-circle`. The widget editor shows each app's glyph next to its
widgets (`apps::library_icon`). `scripts/port-plugin.py` writes the key for a
ported plugin when the catalog has `apps/<plugin>`.

## Caches

- **Memory.** A glyph is rendered once per name, size and (for mixed glyphs)
  color. Symbolic glyphs are kept as coverage and colored while blending, so a
  hover fade through many colors renders nothing again. At most 512 glyphs are
  kept per app; past that the cache starts over. Drawing a kept glyph allocates
  nothing: a hash lookup and an integer blend.
- **Disk.** Every rendering is also written to `~/.cache/lite/icons/`
  (`$XDG_CACHE_HOME`) as a PNG named after a hash of the file's path, its
  modification time, the size, the color (mixed glyphs only), the tint ramp and
  a render version. The next start of any app reads the PNG instead of parsing
  the SVG; a changed file or another tint gives another name. The folder can be
  deleted at any time.
- **Theme changes.** When the set, the tint, the accent (with the tint on), the
  dark or light artwork or the theme's own icon folder change, the memory cache
  starts over and `icon::generation()` moves; the disk cache keeps every
  variant.

Measured with `cargo run --release -p lite-ui --example bench` (Core i7, one
thread; the Atom is about ten times slower):

| Ten glyphs | SVG, empty disk cache | from the disk cache | from memory |
|---|---|---|---|
| a Notes toolbar, line icons at 20 px | 0.57 ms | 0.16 ms | 0.007 ms |
| FrostedGlass app tiles at 36 px | 33.8 ms | 0.29 ms | 0.041 ms |

## Adding an icon

1. Pick a name in `icons/base/INDEX.md` first: LiteAura's plugins and Lite's
   apps use the same name for the same action (`ui/trash`, `ui/refresh`,
   `ui/history`...), so look at what the LiteAura plugin calls in its
   `web/*.js`.
2. A glyph the catalog lacks is added in LiteAura (its `web/ui/icons/README.md`
   says how: a mapping entry or an in-house SVG on a 24 x 24 grid in
   `currentColor`), then `scripts/sync-icons.py` brings it here.
3. A theme that wants its own look for a few names ships them in
   `<theme dir>/<theme id>/icons/<namespace>/<name>.svg`.

Two glyphs are still drawn with paths because the catalog has none:
`icons::logout` (the power menu's log out) and `icons::detach` (the chat's dock
and undock). Lite Notes keeps its own three-line `menu` glyph (the sidebar
toggle).

## Licences

The sets are GPL-3.0, like Lite: Slot-Beauty by L4ki
([L4ki/Slot-Plasma-Themes](https://github.com/L4ki/Slot-Plasma-Themes)),
Infinity by the Infinity and KDE authors
([rogts/infinity-icon-theme](https://github.com/rogts/infinity-icon-theme)),
FrostedGlass by slawomir ([store.kde.org/p/2383782](https://store.kde.org/p/2383782)).
LiteAura's in-house glyphs are GPL-3.0; `ui/brain` derives from
[Lucide](https://lucide.dev/icons/brain) (ISC). Each folder's `NOTICE.md` says
where it comes from and what LiteAura's converter changed; `icons/LICENSE` is
the GPL-3.0 text.
