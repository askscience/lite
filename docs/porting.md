# Porting LiteAura plugins

LiteAura's plugins have a Rust core and an HTML, CSS and JavaScript interface
served by the LiteAura host. A Lite app is one Rust program: the core runs in it
and the interface is drawn with lite-ui. `scripts/port-plugin.py` does the
mechanical part; the interface is written by hand.

```sh
scripts/port-plugin.py ~/shiny/plugins/calculator --test
```

The plugin folder is only read, never changed.

## What the script does

For plugin `<name>`:

1. **Core.** Every module of the plugin's `src/` that does not use the LiteAura
   host (`shiny_plugin_sdk`, `axum`, `sqlx`, `tokio`, `async_trait`), and whose
   own `crate::` modules are core too, is copied to `apps/<name>/core/src/`. They
   become the crate `lite-<name>-core`, with only the dependencies they use, and
   keep their tests. The host modules (routes, plugin glue, agent tools, `main`)
   stay behind.
2. **Translations.** `web/i18n/*.json` are copied as they are to
   `apps/<name>/i18n/` (see [Translations](#translations)).
3. **App files.** `data/lite-<name>.desktop`, with the name and summary in every
   language found in the catalogs, and `data/lite-<name>.svg`, the plugin's icon.
   The first time only: `Cargo.toml`, `README.md` and a `src/main.rs` that opens an
   empty window.
4. **PORTING.md.** What is left to port by hand: the host modules, the HTTP routes
   the old interface called, the database tables, the agent tools, how many
   translation keys the old interface used.
5. **Workspace.** `apps/<name>` and `apps/<name>/core` join `Cargo.toml`;
   `scripts/package.sh` finds every app under `apps/` by itself.

Running it again refreshes the core, the catalogs, the icon and `PORTING.md`. A
core file edited in Lite since the last run is kept (the script says so) unless
`--force-core` is given; it records what it copied in `apps/<name>/.port.json`.
The app's own code is never overwritten. `--test` runs the core's tests.

## What is left by hand

- **The interface**, with lite-ui: a window ([lite-ui.md](lite-ui.md#windows)),
  its layout, hit areas, hover fades, keyboard, partial repaints.
- **What the routes did**: the old interface asked the host over HTTP
  (`/api/<name>/...`); the app calls the core directly. Data kept in the host's
  SQLite tables moves to files under `~/.local/share/lite/<name>/`
  (`lite_core::paths::data_dir`, `write_atomic`).
- **Agent tools** are not ported: Lite has no agent host yet.
- **Host-bound modules.** Modules built on the host's async runtime or database
  (routes, Files' file system code, Music's library) stay in LiteAura; their work
  is rewritten in the app without async.

## lite-compat

`compat/` is a small crate with the parts of LiteAura's SDK that have no host
behind them: `errors::AppError`, `util`, the `db::Value` type and, with the
`office` feature, the ODF readers and writers (`odt`, `ods`, `odp`, `odp_spec`).
The script rewrites `shiny_plugin_sdk::errors::...` and the like to `lite_compat::`
and turns on the features a core needs (`http` for `reqwest` errors). It keeps
LiteAura's license (GPL-3.0-only), since it is LiteAura's code.

## Dependencies

- New crates get the versions in LiteAura's `Cargo.lock` (the ones it is tested
  with); crates Lite already uses keep theirs.
- LiteAura's `[patch.crates-io]` forks are copied for the crates Lite now uses.
- LiteAura's own library crates a core uses (`shiny-dsp`) are copied to
  `crates/<crate>`; one that needs the host keeps the modules using it behind.
- Files a core embeds with `include_str!`/`include_bytes!` are copied to
  `core/assets/` and the macro points there.
- Test-only crates (`tempfile`) go to `[dev-dependencies]`.

## Result on LiteAura 0.6.2

Run over all 34 plugins in a scratch workspace: 27 have a core, 101 modules in
all, and every core builds and passes its own tests (407 tests). The other 7
(Browser, Happy Walk, Hello, Installer, Oorbit, Screenshot, Traveler) are all
host or interface.

| Plugin | Core modules | Plugin | Core modules |
|---|---|---|---|
| calc | 5 | music | 4 |
| calculator | 1 | notes | 1 |
| calendar | 3 | pdf | 7 |
| capture | 13 | photos | 3 |
| clock | 2 | reader | 3 |
| contacts | 8 | recorder | 4 |
| editor | 1 | scanprint | 2 |
| feeds | 4 | studio | 9 |
| files | 1 | tasks | 2 |
| impress | 1 | terminal | 2 |
| keyboard | 3 | updates | 8 |
| mail | 1 | videos | 2 |
| monitor | 5 | word | 4 |
| | | youtube | 2 |

## Translations

Lite reads LiteAura's catalogs with the same method (`lite_ui::i18n`): flat JSON
objects in `<code>.json`, dotted keys (`plugin.calculator.display.error`), `{name}`
placeholders, plural forms as `<key>.one`, `.few`, `.many`, `.other`. English is
the reference and the fallback.

```rust
i18n::load("lite-calculator", include_str!("../i18n/en.json"));
i18n::t("plugin.calculator.toolbar.history");              // "Cronologia" in Italian
i18n::tf("plugin.files.moved", &[("name", "a.txt")]);
i18n::tp("plugin.files.count", 3, &[]);                     // the plural form for 3
```

- English is built into the binary; the other languages are installed in
  `<prefix>/share/lite/i18n/<app>/<code>.json` and only the active one is read.
- The language is `LITE_LANG`, else the POSIX locale (`LC_ALL`, `LC_MESSAGES`,
  `LANG`).
- A lookup is a hash probe returning a `&'static str`: no allocation.
- Plural categories follow CLDR for the 26 languages LiteAura ships.
- `i18n::tn(prefix, name)` looks up `<prefix>.<name>` without allocating (for keys
  built from a table, like theme sections); it returns `""` when there is no message.
- The shell apps use the same method, with keys `lite.<app>.*`.

### Filling catalogs

`scripts/i18n-fill.py apps/<app>/i18n` adds, for each language, the keys whose
English text LiteAura already translates (core `web/i18n` first, then plugins), plus
weekday and month names from the glibc locales. It never changes an existing
message; `--check` only prints the coverage. Keys LiteAura does not have are
translated by hand.

## LiteAura's web UI and lite-ui

LiteAura's shared interface (`web/ui`) has about 200 exports; lite-ui draws the
same kinds of controls in Rust. What exists and what is missing today:

| LiteAura (`web/ui`) | lite-ui |
|---|---|
| `button`, `controlButton`, `toolButton`, `iconButton` | `widgets::button`, `widgets::icon_button` |
| `toggle`, `toggleRow` | `widgets::switch` |
| `slider` | `widgets::slider` |
| `segmented` | `widgets::segmented` |
| `field`, `input` | `field::TextField` (one line) |
| `card`, `panel`, window chrome | `widgets::card`, windows from the runtime |
| `swatches`, color controls | `widgets::swatch`, `picker::ColorPicker` |
| scrolling lists | `scroll::Scroll` with `canvas::clipped` |
| `icon` (SVG icon sets) | `icons` (drawn) and `image` (SVG and PNG files) |
| appearance, theme loader, accent | `theme` (JSON themes) |
| motion, `transition`, hover | `anim::Anim`, `anim::Fades` |
| i18n (`web/js/i18n.js`) | `i18n` |
| `checkbox`, `chip`, `badge`, `avatar` | missing |
| `textarea`, `searchBar`, `autocomplete` | missing |
| `select`, `menu*`, `popover`, `tooltip` | missing |
| `dialog`, `modal`, `confirmDialog`, `sheet` | missing |
| `list`, `listItem`, `hairlineList`, `keyValue`, `section` | missing (apps draw rows) |
| `emptyState`, `toast`, `notify` | missing (apps draw their own) |
| `tabStrip`, `paneStack`, `backStack` | missing |
| `spinner`, `progress`, `skeleton` | missing |
| `dial`, `waveform`, `levelMeter`, `timeline` | missing (media apps) |
| `glow` | missing (costly on the CPU; a precomputed gradient would do) |

Missing controls are added to lite-ui as modules when a ported app needs them,
not drawn inside one app.

## Ported so far

| App | Core | Notes |
|---|---|---|
| [lite-calculator](../apps/calculator) | `eval` (8 tests) | history in `history.json`, settings in `settings.json`; agent tools not ported |
