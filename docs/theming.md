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

## All keys

The names are the ones lite-theme shows in English; it also shows them in
Italian.

### Colors (palette)

| Key | Kind | Default | What it is |
|---|---|---|---|
| `palette.background` | color | `#141720` | Background |
| `palette.panel` | color | `#1a1d27` | Panels |
| `palette.field` | color | `#1e222d` | Text fields |
| `palette.text` | color | `#e8ebf2` | Text |
| `palette.muted` | color | `#a0a7b6` | Secondary text |
| `palette.faint` | color | `#969dac` | Faint text |
| `palette.accent` | color | `#6fa8ff` | Accent |
| `palette.on_accent` | color | `#0c1222` | Text on accent |
| `palette.danger` | color | `#f06060` | Danger |
| `palette.shade` | color | `#000000` | Shade |
| `palette.veil` | color | `#ffffff` | Light veil |

### Style

| Key | Kind | Default | What it is |
|---|---|---|---|
| `style.radius` | number 0.0 to 28.0, step 1.0 | `16` | Panel corners |
| `style.control_radius` | number 0.0 to 20.0, step 1.0 | `10` | Control corners |
| `style.text_scale` | number 0.85 to 1.25, step 0.05 | `1` | Text size |
| `style.animation_speed` | number 0.0 to 3.0, step 0.25 | `1` | Animation length |
| `style.reduced_motion` | switch | `false` | Reduced motion: moving decorations hold still (the AI button's dots show one still frame per state, its asks ring does not breathe); `style.animation_speed` 0 does the same |
| `style.shadows` | switch | `true` | Shadows |
| `style.shadow_strength` | number 0.0 to 3.0, step 0.25 | `1` | Shadow strength |
| `style.edge` | color | `@veil/10%` | Panel edge |

### Controls (lite-ui)

| Key | Kind | Default | What it is |
|---|---|---|---|
| `control.hover` | color | `@veil` | Highlight |
| `control.switch_off` | color | `@veil/16%` | Switch off |
| `control.switch_on` | color | `@accent` | Switch on |
| `control.knob` | color | `@text` | Knob |
| `control.slider_track` | color | `@veil/12%` | Slider track |
| `control.slider_fill` | color | `@accent` | Slider fill |
| `control.slider_inactive` | color | `@faint` | Slider inactive |
| `control.separator` | color | `@veil/14%` | Separator |
| `control.field` | color | `@field` | Field |
| `control.field_border` | color | `@veil/14%` | Field border |
| `control.field_focus` | color | `@accent` | Focused field border |
| `control.cursor` | color | `@accent` | Text cursor |
| `control.selection` | color | `@accent/35%` | Selection |
| `control.button` | color | `@accent` | Button |
| `control.button_hover` | color | `#8bbaff` | Button hover |
| `control.button_text` | color | `@on_accent` | Button text |
| `control.button_secondary` | color | `@veil/8%` | Secondary button |
| `control.segment` | color | `@veil/7%` | Segment |
| `control.segment_selected` | color | `@accent` | Selected segment |
| `control.scrollbar` | color | `@veil/22%` | Scrollbar |
| `control.backdrop` | color | `@shade/38%` | Dialog backdrop |
| `control.button_danger` | color | `@danger/14%` | Danger button |
| `control.chip_active` | color | `@accent/22%` | Chosen chip |
| `control.row_selected` | color | `@accent/18%` | Selected row |
| `control.badge_danger` | color | `@danger/20%` | Danger badge |
| `control.check_ring` | color | `@text/35%` | Check ring |
| `control.pane_shadow` | color | `@shade/22%` | Pane shadow |
| `control.search` | color | `@veil/8%` | Search field |
| `control.search_hover` | color | `@veil/12%` | Search field under the pointer |
| `control.avatar_text` | color | `#ffffff` | Avatar initials |
| `control.avatar_saturation` | number 0.0 to 1.0, step 0.05 | `0.42` | Avatar color saturation |
| `control.avatar_brightness` | number 0.2 to 1.0, step 0.05 | `0.62` | Avatar color brightness |
| `control.chart_line` | color | `@accent` | Chart line |
| `control.chart_area` | color | `@accent/16%` | Chart area |
| `control.chart_base` | color | `@text/9%` | Chart baseline |
| `control.meter_track` | color | `@text/10%` | Meter track |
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
| `dock.shadow` | color | `@shade/8%` | Shadow |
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
| `chat.user_bubble` | color | `#304e8c` | Your messages |
| `chat.user_text` | color | `@text` | Your message text |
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
| `chat.card` | color | `@veil/5%` | Tool and ask cards |
| `chat.card_edge` | color | `@veil/10%` | Card edges, field rules |
| `chat.card_label` | color | `@muted` | Card labels (app, field names) |
| `chat.card_error` | color | `@danger/12%` | A failed tool's card |
| `chat.code` | color | `@shade/22%` | The call shown on an approval card |
| `chat.ok` | color | `#3fb96e` | The outcome check of an answered card |
| `chat.spinner_track` | color | `@veil/14%` | The working spinner's track |
| `chat.gauge_track` | color | `@veil/16%` | The context gauge's track |
| `chat.gauge_fill` | color | `@accent` | The context gauge (near the summary it turns `control.warn`, near the limit `palette.danger`) |

The last nine are lite-ui's (`ui/src/theme.rs`, for the controls of
`lite_ui::chat`); the others are the shell's.
