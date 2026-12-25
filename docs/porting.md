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
   language found in the catalogs and `X-Lite-Icon=apps/<name>` when the icon
   library has the plugin's glyph, and `data/lite-<name>.svg`, the plugin's icon.
   The first time only: `Cargo.toml`, `README.md` and a `src/main.rs` that opens an
   empty window.
4. **PORTING.md.** What is left to port by hand: the host modules, the HTTP routes
   the old interface called with, for each, the core functions its handler called
   (directly or through helpers), the database tables, the agent tools, how many
   translation keys the old interface used.
5. **MCP starting point** ([mcp.md](mcp.md)). `mcp/skill.md`, the plugin's skill
   text, refreshed on every run. The first time only: `mcp/instructions.md` (the
   skill's first paragraph, to be cut down by hand), `src/mcp.rs` registering
   every agent tool (with its aliases and LiteAura's doc fragment as a comment)
   on a "not ported yet" handler, the `--mcp` hook in `main.rs`, `lite-mcp` in
   `Cargo.toml` and a `tests/mcp.rs` that lists the tools. The desktop entry gets
   `X-Lite-MCP=--mcp`. PORTING.md lists the tools as a checklist, ticked when
   `src/mcp.rs` gives a tool a real handler, and the wiring (hook, dependency,
   desktop key, tests). A plugin with no agent tools (keyboard) gets none of it.
6. **Workspace.** `apps/<name>` and `apps/<name>/core` join `Cargo.toml`;
   `scripts/package.sh` finds every app under `apps/` by itself.

Running it again refreshes the core, the catalogs, the icon, `mcp/skill.md` and
`PORTING.md`. A
core file edited in Lite since the last run is kept (the script says so) unless
`--force-core` is given; it records what it copied in `apps/<name>/.port.json`.
The app's own code (`src/`, `mcp/instructions.md`, `tests/mcp.rs`) is never
overwritten. `--test` runs the core's tests.

### Databases, stand-ins and tests

- A plugin's store usually goes through the SDK's synchronous `Db`. lite-compat has
  the same `Db` (SQLite built in, with FTS5), so the store comes out as core with
  its SQL unchanged. The plugin's `migrations/*.sql` are copied to `core/migrations/`
  and listed in `lite_<name>_core::MIGRATIONS`; the app opens
  `~/.local/share/lite/<name>/<name>.db` with `Db::open_file` and runs
  `db.migrate(MIGRATIONS)`. The first scaffold already does both. Migrations run
  once each, recorded in `_lite_migrations`; one that fails (a full-text index on a
  SQLite without FTS5, say) is skipped and the others still run.
- A host module the core only calls for side effects with no result (the desktop
  search hooks `search::changed`, `search::gone`) becomes an empty stand-in in the
  core, so the module calling it is core too.
- Host modules that only feed side channels (`search`, `announcer`, `notify`,
  `hooks`, `index`) may also have functions returning a value; their stand-in
  returns the type's empty value (an empty list, `None`, `false`, zero), since the
  core only passes it back into the same module (`search::ids_where` handed to
  `search::gone`). The `where` clause of a generic function is kept.
- A one-file module that needs the host only in some functions is copied in part:
  those functions (and any calling them) are left out with their doc comments and
  the host `use` lines, as long as nothing left still names what those lines
  imported and no core module calls the dropped functions. Calendar's `reminders`
  comes over without `push_new` (the desktop notification), Monitor's `sampler`
  without `snapshot`. PORTING.md lists what was dropped.
- Tests are left out when deciding what is core. A test that needs the host is
  dropped from the copy and listed in PORTING.md; so is a helper module inside the
  tests that needs it (a mock server built on axum) together with the tests naming it.
- Running the script again removes core files an earlier run copied that are no
  longer core, unless they were edited by hand.
- `tokio` is a library a core may use (async files, processes, timers): the app
  runs such a function on a small runtime of its own. Only the server side of
  LiteAura (axum, tower, hyper, sqlx, the SDK's host) keeps a module out. When a
  core's tests use `#[tokio::test]`, its tokio dependency gets `macros` and `rt`.
- Dependencies in a plugin's `[target.'cfg(...)'.dependencies]` that hold on
  Linux (zbus for Files' removable drives) come along like the plain ones.
- Where LiteAura's code takes a user id, the app passes the const `USER` ("local").

## What is left by hand

- **The interface**, with lite-ui: a window ([lite-ui.md](lite-ui.md#windows)),
  its layout, hit areas, hover fades, keyboard, partial repaints.
- **What the routes did**: the old interface asked the host over HTTP
  (`/api/<name>/...`); the app calls the core directly. Data kept in the host's
  SQLite tables moves to files under `~/.local/share/lite/<name>/`
  (`lite_core::paths::data_dir`, `write_atomic`).
- **Agent tools** become the app's MCP server ([mcp.md](mcp.md)): each tool in
  `src/mcp.rs` with its LiteAura name, parameters and result JSON, on the core and
  the files the window uses; a real JSON Schema (LiteAura's tools only had prose);
  `read_only`, `destructive` (deletes, approval-gated tools) and `idempotent`
  hints; `refresh` to the window after a change. The skill becomes short
  `instructions` and one-sentence descriptions: the model reads them on every
  request that carries them.
- **Host-bound modules.** Modules built on the host's async runtime or database
  (routes, Files' file system code, Music's library) stay in LiteAura; their work
  is rewritten in the app without async.

## lite-compat

`compat/` is a small crate with the parts of LiteAura's SDK that have no host
behind them: `errors::AppError`, `util`, the `db::Value` type and, with the
`office` feature, the ODF readers and writers (`odt`, `ods`, `odp`, `odp_spec`).
The script rewrites `shiny_plugin_sdk::errors::...` and the like to `lite_compat::`
(`shiny_plugin_sdk::Slide` to `lite_compat::odp::Slide`) and turns on the
features a core needs (`http` for `reqwest` errors). It keeps
LiteAura's license, GPL-3.0-only, like all of Lite.

## Dependencies

- New crates get the versions in LiteAura's `Cargo.lock` (the ones it is tested
  with); crates Lite already uses keep theirs.
- LiteAura's `[patch.crates-io]` forks are copied for the crates Lite now uses.
- LiteAura's own library crates a core uses (`shiny-dsp`) are copied to
  `crates/<crate>`; one that needs the host keeps the modules using it behind.
- Files a core embeds with `include_str!`/`include_bytes!` are copied to
  `core/assets/` and the macro points there.
- Test-only crates (`tempfile`) go to `[dev-dependencies]`.

### LiteAura crates used directly

A LiteAura library crate that Lite uses without a plugin core around it (the
Tailscale assistant `tsassist`, behind `lite-tailscale`) is copied with the same
step on its own:

```sh
python3 crates/sync.py tsassist      # the first copy: crates/tsassist joins the workspace
python3 crates/sync.py               # refresh every crate copied before (crates/.sync.json)
```

It copies `~/shiny/crates/<name>` (`--liteaura DIR` for another checkout) to
`crates/<name>`, resolves workspace-inherited fields, adds the copy to the
workspace and gives the dependencies it brings LiteAura's versions. A file edited
in Lite since the last copy is kept and named; delete it to take LiteAura's
again. The copies are not edited in Lite: what Lite needs goes in the crate that
wraps them (`tailscale/`).

## Result on LiteAura 0.6.2

Run over all 34 plugins in a scratch workspace (`scripts/port-plugin.py` on each,
then `cargo test` on each core): 29 have a core, 164 modules in all, and every
core builds and passes its own tests (600 tests; Notes has one LiteAura test that
fails now and then on equal timestamps). The other 5 (Happy Walk, Hello, Oorbit,
Screenshot, Traveler) are all host or interface.

| Plugin | Core modules | Plugin | Core modules |
|---|---|---|---|
| browser | 2 | monitor | 6 |
| calc | 6 | music | 4 |
| calculator | 1 | notes | 3 |
| calendar | 8 | pdf | 7 |
| capture | 13 | photos | 10 |
| clock | 4 | reader | 12 |
| contacts | 12 | recorder | 8 |
| editor | 3 | scanprint | 6 |
| feeds | 4 | studio | 10 |
| files | 5 | tasks | 5 |
| impress | 1 | terminal | 2 |
| installer | 1 | updates | 8 |
| keyboard | 4 | videos | 4 |
| mail | 9 | word | 4 |
| | | youtube | 2 |

Module counts include stand-ins and modules copied in part.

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
same kinds of controls in Rust, in modules named after LiteAura's component files
(`feedback.js` -> `lite_ui::feedback`, `dialog.js` -> `lite_ui::dialog`, ...).
The full table, with what is not there yet, is in
[lite-ui.md](lite-ui.md#liteaura-component---lite-ui-module). Outside the
components:

| LiteAura (`web/ui`) | lite-ui |
|---|---|
| `icon.js`, `iconset-loader.js` (icon sets) | `icon` (the same library, names, sets and tint) and `icons` (`IconFn`s); `image` for other programs' files |
| appearance, theme loader, accent | `theme` (JSON themes) |
| motion, `transition`, hover | `anim::Anim`, `anim::Fades` |
| `popover.js` | `overlay::popover` |
| scrolling lists | `scroll::Scroll` with `canvas::clipped` |
| i18n (`web/js/i18n.js`) | `i18n` |
| `backStack.js`, `pullRefresh.js` | not yet |

Icons come from the icon library ([icons.md](icons.md)), never drawn in the app:
use the name the plugin's `web/*.js` passes to `icon()`, `toolButton()` or
`button({ icon })` for the same action (`icon::draw(cv, "ui/refresh", ...)`, or
`icons::refresh` where a control takes an `IconFn`). A glyph the catalog lacks
is added to LiteAura's library and synced (`scripts/sync-icons.py`).

Missing controls are added to lite-ui as modules when a ported app needs them,
not drawn inside one app.

## Ported so far

| App | Core | Notes |
|---|---|---|
| [lite-calculator](../apps/calculator) | `eval` (8 tests) | history in `history.json`, settings in `settings.json`; agent tools served over MCP |
| [lite-files](../apps/files) | `archive`, `bookmarks`, `fs_util`, `preview`, `volumes`, `actions`, `share` (Gokapi share links: tokio gate made std threads, routes made functions) | window (places, list and gallery, clipboard, Trash, archives, quick look, thumbnails in a worker, share links), share daemon, Recent widget; agent tools served over MCP |
| [lite-feeds](../apps/feeds) | `discover`, `extract`, `fetch`, `html`, `parse`, `service`, `store`, `suggest` | three panes (side, list, reader through `lite_ui::richtext`), refresh and pictures on worker threads, Headlines widget; agent tools served over MCP |
| [lite-mail](../apps/mail) | `attach`, `cache`, `compose`, `crypto`, `imap`, `mail`, `session`; `api`, `drafts`, `sync` by hand from the host; `markup`, `html` (from lite-feeds) | three panes (folders, list, reader through `lite_ui::richtext`), compose with light markup and `lite_ui::autocomplete` recipients from Contacts, IMAP IDLE on a worker runtime, Inbox widget; agent tools served over MCP (`mail_send` destructive) |
| [lite-editor](../apps/editor) | `edits`, `fsx` (made blocking: no tokio), `store` | tabs, code area (`lite_ui::code`), highlighting and Markdown preview in Rust, find and replace, 5 MB files, Recent files widget; agent tools served over MCP |
| [lite-pdf](../apps/pdf) | `ops`, `craft`, `stream_edit`, `store` (the tables became files) | continuous pages rendered by PdfCraft on worker threads (`lite_ui::pages`), thumbnail rail (`lite_ui::pagestrip`), bookmarks, find, selection, annotations, page organizing, Recent PDFs widget; agent tools served over MCP |
| [lite-word](../apps/word) | `engine`, `extras`, `find`, `templates`; .docx and .odt saving is new: `splice` and `odf` in the app | LiteAura's contentEditable page replaced by a WordCraft session laid out in real pages (`lite_ui::pages`, `glyphs`, `formatbar`), damage-only page painter, outline, comments, find and replace, design, Recent documents widget; files with a loss check, versions and recovery from `lite-office`; agent tools served over MCP |
| [lite-calc](../apps/calc) | `engine`, `numfmt`, `ods_io`, `store` (sniffing and import only), `workbook`, `xlsx`; new: `locale`, `rich`, `chart` and `ods_chart`, `rules` (conditional formats, allowed values), `more` and `extras` (more functions), `outside` (values of linked workbooks), `shared` (copies of a workbook share their cells); `splice` in the app writes edits into the original file | virtual grid (`lite_ui::grid`), charts (`lite_ui::plot`), formula references by clicking, filter, sort, freeze, tabs, Recent spreadsheets widget; agent tools served over MCP |
| [lite-impress](../apps/impress) | `model`, `odpx`, `package`, `pptx`; `foreign` new: decks of other programs open as they are, edits go into the original package, and .pptx and .odp convert into each other (`convert`, `timing` for animations) | one painter for stage, thumbnails, full screen, widget and PDF; text typed on the slide (`lite_ui::boxtext`), objects with handles (`lite_ui::objects`), Recent presentations widget; agent tools served over MCP |
| [lite-photos](../apps/photos) | `library`, `media`, `meta`, `ops`, `paths`, `places`, `store`, `thumbs` (made blocking: no tokio, `stream` dropped), `edit` (new: the editor recipe) | timeline, albums, places, trash, search, indexer thread with inotify, viewer (`lite_ui::imageview`), recipe editor (`lite_ui::dial`), thumbnails shared with Files, Photo frame widget; agent tools served over MCP |
| [lite-reader](../apps/reader) | `book`, `css`, `discover`, `epub_write`, `html`, `library` (plus blocking wrappers), `markdown`, `paths`, `reading`, `reflow`, `store` | library with covers decoded in a worker, chapters converted to `lite_ui::richtext` with the book's CSS and laid out into pages on a worker (current chapter and neighbours only), themes, contents, bookmarks, highlights and notes, search, footnotes, Reading widget; agent tools served over MCP |
| [lite-music](../apps/music) | `artwork`, `covers`, `discover`, `enrich`, `library` (plus a paced scan and blocking wrappers), `paths`, `radio_browser`, `radio_routes` (the stream title parser only), `state`, `store`, `tags` | home, library, radio, Discover and search pages (`lite_ui::media` cards, shelves and hero), covers decoded in a worker, indexer thread with inotify; playback moved from the browser's `<audio>` to a player process on the new `lite-audio` crate (ALSA through the kernel interface); Now playing widget; agent tools served over MCP |
| [lite-videos](../apps/videos) | `discover` (YouTube included), `library`, `media`, `paths`, `search`, `state`, `store`; `convert` dropped (ffmpeg plays every format); `subs` and `ytdlp` new | home, library, Discover, lists and search (`lite_ui::media` wide cards, shelves and hero), the player on an ffmpeg child with the picture on a subsurface (`lite_ui::video`, [video.md](video.md)), subtitles, YouTube through yt-dlp, Continue watching widget; agent tools served over MCP |
| [lite-terminal](../apps/terminal) | `integration`; `pty` rewritten on libc; Lite's own `term` (VT/xterm emulator on `vte`), `input`, `palette`, `panes`, `settings`, `exec` and `guard` (from `tool.rs`), `tools`, `widget` | tabs, splits, find in the scrollback, shell integration marks, palettes and font zoom, one process for every window, damaged-row repaint paced to the frame clock, Command widget; agent tools served over MCP (`terminal_exec` destructive) |
| [lite-browser](../apps/browser) | `bookmarks`, `downloads`, `fetch`, `history`, `import`, `news`, `preview`, `sessions`, `settings`, `sites`, `suggest`, `vault`, `widevine`, `zoom` (the host's `PluginCtx` replaced by a SQLite store, `host.rs`), `filter` (new: the shared filter crate as the request interceptor's state), `target` (from `routes.rs`) | Qt WebEngine pages in a Qt window whose chrome, start page, menus and panels are lite-ui buffers (`lite_ui::hosted`); no page pictures; built per distribution against its Qt; agent tools served over MCP (apps/browser/README.md) |
| [lite-keyboard](../apps/keyboard) | `languages`, `prepare`, `store` (downloads made blocking: no tokio), `suggest`; `layouts`, `typist` (the logic of `keyboard.js`), `learned`, `prefs` new | a layer surface that never takes the focus; keys and accents (`lite_ui::keypad`), typing and the field's kind through virtual-keyboard and input-method (`lite_ui::typing`), suggestions on a worker, floating windows lifted out of the way, settings window; no agent tools, so no MCP server |
| [lite-store](../apps/store) | none: LiteAura's Plugins window (`web/js/pluginsWindow.js`) redone by hand over distribution packages; `lite-store-core` is new (PackageKit and apk-polkit-rs over D-Bus, AppStream XML and DEP-11, on-disk index) | Explore, Installed and Updates, app pages with screenshots and release notes, Lite's apps first from the AppStream catalogue the release publishes, hardware tiers from lite-hw, the password through the new lite-polkit-agent; agent tools served over MCP ([store.md](store.md), `apps/store/PORTING.md`) |
| [lite-installer](../apps/installer) | the plugin's `client` replaced by `rpc` (pkexec and JSON lines, no socket daemon); `plan`, `probe`, `engine` from `shiny-installer-protocol` and `shiny-installer-helper`; `layout` from `timeline-model.js`; `wizard` and `sim` new | the steps as the top's strip, the disk before and after with draggable boundaries (`src/diskmap.rs`), Debian live image only; the AI and voice choices are Lite's own and are carried out at the first sign-in (`lite-settings first-ai`); no agent tools, so no MCP server |
| [lite-screenshot](../apps/screenshot) | `render` (the annotation rasteriser), `shapes`, `store` (the history table), `grab` (new: wlr-screencopy through `shiny-wlcapture`), `clipboard` (new: `wl-copy`) | history and editor in one pane stack, region and window picking on a frozen overlay, delay countdown, quick shots for the Print keys, Screenshot widget; agent tools served over MCP |
| [lite-recorder](../apps/recorder) | `files`, `media`, `ops` (made blocking: no tokio), `search`, `store`, `transcribe`, `transcript`, `whisper`; `flac` and `pcm` new (FLAC written while recording, decoding through lite-audio, trimming without ffmpeg) | list and recorder or player in one pane stack, microphone from lite-audio's capture on a thread (`src/rec.rs`), live waveform (`lite_ui::waveform`, new), player on lite-audio's engine, trim, export, transcripts, Record widget; agent tools served over MCP |
| [lite-studio](../apps/studio) | `audio`, `catalog`, `dsp`, `engine`, `fx`, `grid`, `mix`, `store`, `voices`, `wav`, `shiny-dsp`; `clip`, `strip`, `live`, `ring`, `rt`, `files`, `edit` new (the JavaScript playback and editing logic in Rust) | a real-time engine that shares its parts with the export, arranger, launcher, step grid, piano roll, devices, mixer, SynthMe, WaveMe, browser, widget, all 20 MCP tools; AI songs written by this computer, a server or a service of the user's choice |
| [lite-capture](../apps/capture) | `clock`, `devices` (ALSA fallback), `encoder` (OpenH264 added), `rtmp`, `flv`, `live` (new: the app streams itself, so no key is on a command line), `destinations`, `platforms`, `jpeg`, `library` (`Screen recordings` folder, thumbnails), `mkv`, `nv12`, `scale`, `session` (X11 dropped), `camera`, `v4l2`, `bubble`, `mask`, `meter`, `screen` (wlr-screencopy only) | live preview with source, webcam, sound meters and quality beside it, recordings list, webcam bubble on an overlay, see-through picker for a window or a region, a pill with time, marker, pause and stop while recording, Recording widget; a video editor (`editor`, detached from its HTTP routes: preview in pieces, export, analysis, services that listen and speak) on `timeline` in seconds; every tool served over MCP |
| [lite-traveler](../apps/traveler) | no core module in the plugin: `osm` (LiteAura's `shiny-osm`), `guide`, `gps` (its server's services), `store`, `cards` (tables and SDK types) moved by hand; `mvt`, `tiles`, `diary`, `plan` new | the map is OpenFreeMap's vector tiles drawn on the CPU by a worker (`lite_ui::mapview`, no WebGL), directions, turn-by-turn with gpsd and lite-voice, trips, cards, Trip widget; agent tools served over MCP (prose written by the caller, not a local model) |
| [lite-scanprint](../apps/scanprint) | `admin`, `discover`, `pages`, `sane`, `testpage` (no tokio), `shiny-print`; `mdns`, `direct` (IPP), `escl`, `raster`, `doc`, `printers`, `jobs`, `scan` new | driver-free printing and scanning with no system service, CUPS queues and SANE scanners where present; the print dialog every app opens through `lite_core::print`; Printer widget; MCP tools that only ask |
| [lite-happywalk](../apps/happywalk) | none: the game itself is copied (`scripts/sync-game.py`) | the Bevy game built natively, its page (map, notebook, chat, wardrobe, joystick) drawn with lite-ui in hosted buffers, the WebAudio synthesis on lite-audio, the people of a case played through `lite_ai::ask`, dictation through lite-voice, Play widget; no agent tools; clips not ported ([games.md](games.md)) |
| [lite-oorbit](../apps/oorbit) | none: the Godot project is copied (`scripts/sync-game.py`), the rules are `crates/oorbit-sim` | the native Godot engine asks `lite-oorbit` over a Unix socket with LiteAura's routes; the planet in `planet.json`, Laura through `lite_ai::ask`, Play widget; no agent tools ([games.md](games.md)) |

Not ported: `hello`. It is LiteAura's sample plugin (one demo tool that says
hello and a reference widget to copy), with nothing a user needs; in Lite the
starting points are the script's scaffold, `ui/examples/hello.rs` and
[widgets.md](widgets.md).
