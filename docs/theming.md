# Theming

Every color, size and switch of the Lite look is a **theme key**, read from JSON
files that the apps watch while they run. Change a file (by hand or with
[lite-theme](apps.md#lite-theme)) and every app repaints at once; nothing restarts.

## Files

| File | What it is |
|---|---|
| `~/.config/lite/theme.json` | Your theme: the theme it starts from (`"extends"`) and the keys you changed. lite-theme writes it. |
| `~/.config/lite/themes/<id>.json` | Themes you saved (lite-theme "save as"). |
| `/usr/local/share/lite/themes/<id>.json`, `/usr/share/lite/themes/<id>.json` | Themes installed for everyone. |
| built in | `night` (the default), `light`, `plain` (no shadows, no animations, smaller corners): `core/themes/*.json`. |

A theme is looked up by id in that order. `$XDG_CONFIG_HOME` replaces `~/.config`
when set.

## Writing a theme

```json
// Lines starting with // are comments.
{
  "name": "Sunset",
  "extends": "night",
  "palette": { "accent": "#ff9a5c", "background": "#1a1416" },
  "style": { "radius": 12, "shadows": true },
  "dock": { "radius": 14, "dot_focused": "@accent" },
  "chat.user_bubble": "@accent/30%"
}
```

- **`extends`** names the theme to start from; only the keys written here change.
  Chains of up to 8 themes work. Without `extends`, a file starts from `night`.
- **Keys** are written nested (`"dock": {"radius": 14}`) or flat
  (`"dock.radius": 14`).
- **Colors:** `#rgb`, `#rrggbb`, `#rrggbbaa`; a reference to a palette color
  (`@accent`) or to any key (`@dock.dot`); either one with an opacity after a
  slash: `#000000/35%`, `@text/8%`, `@veil/0.1`. A reference follows its target:
  change `palette.accent` and everything written `@accent` follows.
- **Numbers** are kept inside the range of their key; **switches** are `true` or
  `false`; a **choice** is one of its words (`"icons": {"set": "infinity"}`).
- **Mistakes never break anything:** an unknown key, a bad color or a reference
  loop keeps the default for that key and writes one line on the app's stderr
  (`lite-ui theme: dock.radius: not a number; using the default`).

## How it works

- lite-ui holds the theme engine (`lite_ui::theme`): the schema of keys (each
  with a kind and a default), the files, the resolving of references, and an
  inotify watch on `~/.config/lite` and `~/.config/lite/themes`.
- lite-ui registers its own keys (`palette`, `style`, `control`); lite-core adds
  the shell's (`bar`, `dock`, `launcher`, `panel`, `power`, `chat`) and the built-in
  themes with `lite_core::theme::init()`, which every Lite app calls first. Another
  app adds its own keys with `lite_ui::theme::register` and they show up in
  lite-theme by themselves (named after the key).
- Code reads a key with `theme::current().color("dock.dot")` (or `num`, `flag`);
  the shell apps use the shortcuts `lite_core::theme::c` and `n`. The resolved
  theme is a flat table, so a lookup costs a hash, not a parse.
- When a file changes, an app with something on screen reads the theme again and
  repaints only if the look really changed; an app with nothing on screen only
  notes that the files changed and reads them when it shows again. An app that
  does not draw with the theme (lite-background) does not watch at all. On the
  netbook a change costs about 19 ms of CPU for the whole desktop.
- `style.text_scale` scales every text and `style.animation_speed` every
  animation (0 turns them off) with no code in the apps.

What is not themed: the wallpapers (`core/src/wallpaper.rs`), the login screen
(`/etc/greetd/gtkgreet.css`, plain CSS), fonts (Roboto and DejaVu, looked up in
`LITE_UI_FONT_DIR` first), and windows of other programs (sway's `client.*`,
`gaps` and `default_border`).

## Glass

The bar, the dock, menus, panels and windows can be frosted glass: what is
behind them shows through, blurred. lite-ui's `glass` module paints their
bodies (`ui/src/glass.rs`); what it draws depends on the machine and on
`style.blur`:

| | Compositor blurs (SwayFX, or `ext-background-effect-v1`) | No blur in the compositor (sway, the netbook) |
|---|---|---|
| `auto` (default) | glass: real blur | off: the theme's colors as they are |
| `on` | glass: real blur | bar, dock, menus, panels and window bodies copy a blurred wallpaper |
| `off` | off | off |

- **Real blur.** Each surface paints its own color at its kind's opacity
  (`glass.bar`, `glass.dock`, `glass.panel`, `glass.menu`; window bodies at
  `style.window_opacity`) over `glass.tint`, and the compositor blurs what is
  behind. Under SwayFX ([session.md](session.md#compositor)) the blur follows
  layer namespaces and app ids (`/etc/lite/sway-swayfx.conf`); lite-bar sends
  `style.blur_radius` and `style.blur_passes` (SwayFX's `blur_radius` and
  `blur_passes`) and turns blur off for `style.blur` off. SwayFX also draws
  the windows' corners and shadows (Lite windows keep no shadow margin there):
  lite-bar sends `style.radius` as `corner_radius` and the card's shadow
  (`style.shadows`, `style.shadow_strength`) as `shadow_blur_radius` 8,
  `shadow_offset 0 3` and a black `shadow_color` at the alpha the client
  shadow has at the card's edge (`#00000040` at strength 1, measured to match
  at scale 2). On a compositor with
  `ext-background-effect-v1` the bar and the dock ask for their exact areas
  (rounded corners as small steps) and the panels for their whole surface.
- **The wallpaper copy** (no GPU compositor, `style.blur` on). The wallpaper
  is painted once at a quarter of the screen size, blurred as much as SwayFX
  would and written to `~/.cache/lite/glass/frost-v1-w<wallpaper>-<w>x<h>-r<radius>-p<passes>.rgba`
  (about 150 KB at 1024x600); the first app that needs it makes it, the others
  read it. Each glass area then bakes its slice once (enlarged, tint and body
  laid over, corners rounded) and copies it on every repaint, as cheaply as a
  plain fill. It is made again when the wallpaper (Settings), the screen size
  or the blur keys change. The copy shows the wallpaper, not the windows: a
  panel over a window looks frosted over the desktop.
- **Windows over the wallpaper copy.** A window body is see-through only when
  what is behind it is blurred: with the wallpaper copy, lite-ui lays the
  window's slice of it under the body (`palette.panel` at
  `style.window_opacity`, over `glass.tint`). It learns where its windows are
  from sway: one IPC connection subscribed to window and key binding events,
  opened only in this mode. sway sends no event when a floating window is
  dragged or placed with `move position`, so the places are asked again (one
  `get_tree`) when the pointer comes back after a drag, when it enters a
  window, on a new size and after a key binding that moves, resizes or floats.
  The window repaints only then: nothing runs while it stays still. While its
  place is unknown (the first frame, a move sway did not report) the body is
  opaque. Window apps paint their body with `glass::fill_window`, which keeps
  the base lite-ui laid.
- Apps paint glass with `glass::fill(cv, Kind, rect, radius, color)` or
  `glass::card` (with the card's shadow and edge), after telling it where the
  surface sits on the screen (`glass::set_origin`; lite-core's panel host does
  it for the panels).

## All keys

The names are the ones lite-theme shows in English; it also shows them in
Italian.

### Colors (palette)

| Key | Kind | Default | What it is |
|---|---|---|---|
| `palette.background` | color | `#141720` | Background |
| `palette.panel` | color | `#1a1d27` | Panels |
| `palette.field` | color | `#1e222d` | Text fields |
| `palette.text` | color | `#eef2f7` | Text |
| `palette.muted` | color | `#adb5be` | Secondary text |
| `palette.faint` | color | `#969dac` | Faint text |
| `palette.accent` | color | `#6fa8ff` | Accent |
| `palette.on_accent` | color | `#0c1222` | Text on accent |
| `palette.danger` | color | `#f06060` | Danger |
| `palette.shade` | color | `#000000` | Shade |
| `palette.veil` | color | `#ffffff` | Light veil |
| `palette.tone` | color | `#242a38` | Second tone of the page: the top of a head, menus, dialogs, the bar of a scrolled page |
| `palette.soft` | color | `@veil/7%` | Soft fill of what can be pressed |
| `palette.soft2` | color | `@veil/12%` | Stronger soft fill: chosen rows, tracks |
| `palette.key` | color | `#ffffff` | The main button of a page and main pills |
| `palette.on_key` | color | `#16181f` | Icon and text on it |

### Style

| Key | Kind | Default | What it is |
|---|---|---|---|
| `style.radius` | number 0.0 to 28.0, step 1.0 | `18` | Panel corners |
| `style.control_radius` | number 0.0 to 20.0, step 1.0 | `11` | Control corners |
| `style.text_scale` | number 0.8 to 1.6, step 0.05 | `1` | Text size (Settings > Display) |
| `style.animation_speed` | number 0.0 to 3.0, step 0.25 | `1` | Animation length |
| `style.motion_fast` | number 0 to 400, step 10 | `110` | Milliseconds of what closes and of small answers (a press, a hover) |
| `style.motion_normal` | number 0 to 600, step 10 | `180` | Milliseconds of what opens, and of a page change |
| `style.motion_slow` | number 0 to 800, step 10 | `260` | Milliseconds of large moves (a panel folding) |
| `style.motion_distance` | number 0 to 32, step 1 | `8` | How far a menu travels as it opens, in pixels |
| `style.motion_curve` | one of `smooth`, `spring` | `smooth` | How moves arrive: gently, or a little past their place and back |
| `style.reduced_motion` | switch | `false` | Reduced motion (Settings, Appearance): nothing moves or fades, everything is there at once, and moving decorations hold still (the AI button's dots show one still frame per state, its asks ring does not breathe); `style.animation_speed` 0 does the same |
| `style.content_color` | one of `full`, `soft`, `grey` | `full` | Color from the content (Settings, Appearance): how much of the hue of what a page shows its ground and controls take ([Tones](lite-ui.md#tones)). `grey`: plain greys with this theme's accent, and no gradient, faded picture or blur anywhere: the light choice for a slow machine. A palette key set here or by the user is never replaced |
| `style.shadows` | switch | `true` | Shadows |
| `style.shadow_strength` | number 0.0 to 3.0, step 0.25 | `1` | Shadow strength |
| `style.edge` | color | `@veil/10%` | Panel edge |
| `style.window_opacity` | number 0.5 to 1.0, step 0.05 | `1` | Window opacity over the blur; without compositor blur window bodies are always opaque (the runtime paints `palette.panel` under every window, so a translucent panel color never shows the desktop) |
| `style.text_antialias` | one of `grayscale`, `rgb`, `bgr` | `grayscale` | Text smoothing: grayscale suits every screen; `rgb`/`bgr` use an LCD's subpixels in that order |

### Glass (lite-ui)

| Key | Kind | Default | What it is |
|---|---|---|---|
| `style.blur` | one of `auto`, `on`, `off` | `auto` | Background blur: on where the compositor blurs (`auto`), also as a blurred wallpaper copy elsewhere (`on`), or never |
| `style.blur_radius` | number 1 to 10, step 1 | `5` | Blur radius (SwayFX's `blur_radius`) |
| `style.blur_passes` | number 1 to 6, step 1 | `2` | Blur passes (SwayFX's `blur_passes`) |
| `glass.tint` | color | `@shade/0%` | Glass tint: laid over the blur, under the body |
| `glass.bar` | number 0.2 to 1.0, step 0.05 | `0.6` | Bar opacity over the blur |
| `glass.dock` | number 0.2 to 1.0, step 0.05 | `0.6` | Dock opacity over the blur |
| `glass.panel` | number 0.2 to 1.0, step 0.05 | `0.75` | Panel opacity over the blur (quick panel, power menu, settings, theme editor cards) |
| `glass.menu` | number 0.2 to 1.0, step 0.05 | `0.8` | Menu opacity over the blur (the bar's and the dock's menus, the quick panel's popups) |

Window bodies use `style.window_opacity`, where the compositor blurs or over
the wallpaper copy; elsewhere they are opaque.
lite-theme lists them under Style and Glass.

### Controls (lite-ui)

| Key | Kind | Default | What it is |
|---|---|---|---|
| `control.hover` | color | `@veil` | Highlight |
| `control.switch_off` | color | `@soft2` | Switch off |
| `control.switch_on` | color | `@accent` | Switch on |
| `control.knob` | color | `#ffffff` | Knob |
| `control.knob_shadow` | color | `@shade/38%` | The knob's shadow |
| `control.slider_track` | color | `@soft2` | Slider track |
| `control.slider_fill` | color | `@accent` | Slider fill |
| `control.slider_inactive` | color | `@accent/55%` | Slider inactive |
| `control.separator` | color | `@veil/14%` | Separator |
| `control.field` | color | `@soft` | Field |
| `control.field_border` | color | `@veil/0%` | Field border |
| `control.field_focus` | color | `@accent` | Focused field border |
| `control.cursor` | color | `@accent` | Text cursor |
| `control.selection` | color | `@accent/35%` | Selection |
| `control.button` | color | `@key` | Button |
| `control.button_hover` | color | `@key/88%` | Button hover |
| `control.button_text` | color | `@on_key` | Button text |
| `control.button_secondary` | color | `@soft2` | Secondary button |
| `control.segment` | color | `@soft` | Segment |
| `control.segment_selected` | color | `@accent` | Selected segment |
| `control.scrollbar` | color | `@veil/20%` | Scrollbar |
| `control.backdrop` | color | `@shade/38%` | Dialog backdrop |
| `control.button_danger` | color | `#d93a40` | Danger button |
| `control.button_danger_text` | color | `#ffffff` | Text on the danger button |
| `control.chip` | color | `@soft` | Chip |
| `control.chip_text` | color | `@on_accent` | Text of a chosen chip |
| `control.accent_soft` | color | `@accent/22%` | Soft accent fill (a round button that is on) |
| `control.round_hover` | color | `@veil/18%` | Round soft button under the pointer |
| `control.key_shadow` | color | `@shade/25%` | Shadow of the main button |
| `control.menu` | color | `@tone` | Ground of menus and notices |
| `control.chip_active` | color | `@accent` | Chosen chip |
| `control.row_selected` | color | `@soft2` | Selected row |
| `control.badge_danger` | color | `@danger/20%` | Danger badge |
| `control.check_ring` | color | `@text/35%` | Check ring |
| `control.pane_shadow` | color | `@shade/22%` | Pane shadow |
| `control.search` | color | `@soft` | Search field |
| `control.search_hover` | color | `@veil/10%` | Search field under the pointer |
| `control.group` | color | `@soft` | A settings group card (`lite_ui::layout`) |
| `control.avatar_text` | color | `#ffffff` | Avatar initials |
| `control.avatar_saturation` | number 0.0 to 1.0, step 0.05 | `0.42` | Avatar color saturation |
| `control.avatar_brightness` | number 0.2 to 1.0, step 0.05 | `0.62` | Avatar color brightness |
| `control.chart_line` | color | `@accent` | Chart line |
| `control.chart_area` | color | `@accent/22%` | Chart area |
| `control.chart_base` | color | `@text/9%` | Chart baseline |
| `control.meter_track` | color | `@soft2` | Meter track |
| `control.meter_fill` | color | `@accent` | Meter fill |
| `control.warn` | color | `#d98a1c` | Warning (a warm figure, between normal and the danger color) |

### Icons (lite-ui)

| Key | Kind | Default | What it is |
|---|---|---|---|
| `icons.set` | one of `slot-beauty`, `infinity`, `frostedglass` | `slot-beauty` | Icon set: the monochrome base catalog, Infinity (coloured, light and dark artwork) or FrostedGlass (glass tiles) |
| `icons.tint` | switch | `false` | Accent-tinted icons: the coloured artwork follows `palette.accent` |

lite-settings sets them under Appearance; [icons.md](icons.md) explains the
sets, the resolution and the tint. A theme can also ship its own glyphs in
`<theme dir>/<theme id>/icons/<name>.svg`.

### Bar (lite-bar)

| Key | Kind | Default | What it is |
|---|---|---|---|
| `bar.background` | color | `#0c0e14/82%` | Background |
| `bar.border` | color | `@veil/6%` | Border |
| `bar.text` | color | `@text` | Clock |
| `bar.date` | color | `@muted` | Date |
| `bar.icon` | color | `@text` | Icons |
| `bar.icon_off` | color | `@text/28%` | Icons off (Wi-Fi without a link) |
| `bar.battery_low` | color | `#f0645a` | Battery low |
| `bar.hover` | number 0.0 to 0.4, step 0.02 | `0.10` | Highlight |
| `bar.open` | number 0.0 to 0.4, step 0.02 | `0.16` | Open panel |

### Dock (lite-dock)

| Key | Kind | Default | What it is |
|---|---|---|---|
| `dock.background` | color | `@background/92%` | Background |
| `dock.edge` | color | `@veil/10%` | Edge |
| `dock.radius` | number 0.0 to 30.0, step 1.0 | `20` | Corners |
| `dock.separator` | color | `@veil/14%` | Separator |
| `dock.dot` | color | `@text/70%` | Running dot |
| `dock.dot_focused` | color | `@accent` | Focused dot |
| `dock.hover` | number 0.0 to 0.4, step 0.02 | `0.08` | Highlight |
| `dock.lift` | number 0.0 to 10.0, step 1.0 | `3` | Icon lift |
| `dock.hide_delay` | number 0.0 to 3.0, step 0.1 | `0.7` | Hide delay |

### AI button (lite-ui `orb`)

The round button at the start of lite-dock and its preview in lite-settings
(LiteAura's sphere and voice bar: `orb_style`, `orb_color`, `orb_border`,
`orb_radius`, `orb_effect`, `orb_react`). lite-settings sets the first ones under
Appearance, Assistant.

| Key | Kind | Default | What it is |
|---|---|---|---|
| `orb.style` | one of `accent`, `bar`, `dark`, `light`, `aurora` | `aurora` | Plate: the accent color, the dock's own panel color, dark glass, light glass, or dark glass with two accent glows |
| `orb.color` | one of `accent`, `palette` | `accent` | Accent plate color: the theme accent, or all accents together (a gradient) |
| `orb.border` | one of `none`, `hairline`, `palette` | `palette` | Border: none, a thin line, or a ring of all accents |
| `orb.radius` | number 0 to 50, step 1 | `50` | Roundness in percent of the button's size (50 is a circle) |
| `orb.effect` | one of `glyph`, `eq`, `ripple`, `firefly` | `glyph` | What the dots draw: a scope, thinking dots and tool glyphs; an equaliser; ripples; fireflies |
| `orb.react` | one of `voice`, `tools`, `both` | `both` | What moves the dots: the voice only, tool steps only, or both |
| `orb.second` | color | `#be82ff` | The second accent of the palette gradient and the aurora |
| `orb.accent_ink`, `orb.accent_line` | color | `@on_accent`, `@on_accent/38%` | Dots and hairline on the accent plate |
| `orb.bar_plate`, `orb.bar_line`, `orb.bar_ink` | color | `@panel`, `@veil/10%`, `@text` | The dock-colored plate |
| `orb.dark_plate`, `orb.dark_line`, `orb.dark_ink` | color | `#101115/88%`, `#ffffff/12%`, `#f2f2f0` | The dark plate |
| `orb.light_plate`, `orb.light_line`, `orb.light_ink` | color | `#ffffff/94%`, `#000000/10%`, `#0b0b0c` | The light plate |
| `orb.aurora_plate`, `orb.aurora_glow`, `orb.aurora_glow2`, `orb.aurora_line`, `orb.aurora_ink` | color | `#0e0f14/90%`, `@accent/38%`, `@orb.second/34%`, `#ffffff/10%`, `@accent` | The aurora plate, its two glows, hairline and dots |
| `orb.muted` | color | `@muted` | Dots while the assistant is off or warming up (at 45% opacity) |
| `orb.error` | color | `@danger` | Dots after an error (two seconds) |
| `orb.ring` | color | `@accent/70%` | The ring that breathes while the assistant waits for an answer |

lite-theme lists the color keys without translated names (it shows the key in
words).

### Launcher (lite-launcher)

| Key | Kind | Default | What it is |
|---|---|---|---|
| `launcher.backdrop` | color | `#090b11/86%` | Backdrop |
| `launcher.search` | color | `@veil/9%` | Search field |
| `launcher.search_icon` | color | `#c8cdd8/90%` | Search icon |
| `launcher.placeholder` | color | `@faint` | Placeholder |
| `launcher.label` | color | `@text` | App names |
| `launcher.selected` | number 0.0 to 0.4, step 0.02 | `0.14` | Selected app |

### Overview (lite-overview)

| Key | Kind | Default | What it is |
|---|---|---|---|
| `overview.backdrop` | color | `#080a10/50%` | Over the blurred wallpaper (a dark one gets less) |
| `overview.desk` | color | `#ffffff/7%` | The place of a new workspace |
| `overview.tile` | color | `@panel` | The plate of an app's icon, and a window without a picture |
| `overview.faded` | color | `#080a10/60%` | Over a sharp wallpaper (a dark one gets less) |

Its text is `lock.text` and `lock.dim`: like the lock screen it is dark in every theme.

### Lock screen (lite-lock)

| Key | Kind | Default | What it is |
|---|---|---|---|
| `lock.shade` | color | `#080a10/42%` | Over the blurred wallpaper |
| `lock.text` | color | `#ffffff` | Clock and name |
| `lock.dim` | color | `#ffffff/72%` | Date, status |
| `lock.card` | color | `#0c0e14/40%` | The field and the music card |
| `lock.error` | color | `#ff9a90` | Wrong password |

### Panels (lite-quick, lite-power, lite-settings, lite-theme)

| Key | Kind | Default | What it is |
|---|---|---|---|
| `panel.card` | color | `@panel` | Panel |
| `panel.backdrop` | color | `@shade/18%` | Backdrop |
| `panel.settings_backdrop` | color | `@shade/35%` | Settings backdrop |
| `panel.tile` | color | `@veil/5%` | Tiles |
| `panel.separator` | color | `@veil/8%` | Separator |
| `panel.icon_on` | color | `@accent/18%` | Icon on |
| `panel.icon_off` | color | `@veil/6%` | Icon off |
| `panel.title` | color | `@text` | Titles |
| `panel.label` | color | `@text` | Labels |
| `panel.section` | color | `@muted` | Sections |
| `panel.hover` | number 0.0 to 0.4, step 0.02 | `0.08` | Highlight |
| `panel.button` | color | `@veil/7%` | Round buttons |
| `panel.ring_hover` | color | `@veil/40%` | Hover ring |
| `panel.pinned` | color | `@accent/22%` | Pinned app |
| `panel.check` | color | `#ffffff` | Check mark |

### Power menu (lite-power)

| Key | Kind | Default | What it is |
|---|---|---|---|
| `power.poweroff` | color | `#ff8076` | Shut down |

### Chat (lite-chat)

| Key | Kind | Default | What it is |
|---|---|---|---|
| `chat.background` | color | `@background` | Background |
| `chat.header_line` | color | `@veil/6%` | Header line |
| `chat.text` | color | `@text` | Text |
| `chat.user_bubble` | color | `@accent` | Your messages |
| `chat.user_text` | color | `@on_accent` | Your message text |
| `chat.assistant_bubble` | color | `@veil/4.5%` | Replies |
| `chat.error_bubble` | color | `#aa3c3c/30%` | Errors |
| `chat.error_text` | color | `#ffc8c4` | Error text |
| `chat.code_text` | color | `#bedcff` | Code |
| `chat.code_background` | color | `@shade/32%` | Code background |
| `chat.inline_code` | color | `@veil/9%` | Inline code |
| `chat.quote_bar` | color | `@accent/45%` | Quote bar |
| `chat.rule` | color | `@veil/18%` | Rules |
| `chat.table_header` | color | `@veil/6%` | Table header |
| `chat.table_line` | color | `@veil/16%` | Table lines |
| `chat.link` | color | `@accent` | Links |
| `chat.link_underline` | color | `@accent/55%` | Link underline |
| `chat.button_hover` | color | `@veil/10%` | Button hover |
| `chat.copy_button` | color | `#282c38` | Copy button |
| `chat.send_off` | color | `@veil/12%` | Send disabled |
| `chat.chip` | color | `@veil/7%` | Model chips |
| `chat.chip_hover` | color | `@veil/16%` | Model chip hover |
| `chat.toast` | color | `#343a4a` | Notices |
| `chat.toast_text` | color | `@text` | Notice text |
| `chat.card` | color | `@soft` | Tool and ask cards |
| `chat.card_edge` | color | `@veil/10%` | Card edges, field rules |
| `chat.card_label` | color | `@muted` | Card labels (app, field names) |
| `chat.code` | color | `@shade/22%` | The call shown on an approval card |
| `chat.ok` | color | `#3fb96e` | The outcome check of an answered card |
| `chat.spinner_track` | color | `@veil/14%` | The working spinner's track |
| `chat.gauge_track` | color | `@veil/16%` | The context gauge's track |
| `chat.gauge_fill` | color | `@accent` | The context gauge (near the summary it turns `control.warn`, near the limit `palette.danger`) |

The last nine are lite-ui's (`ui/src/theme.rs`, for the controls of
`lite_ui::chat`); the others are the shell's.
