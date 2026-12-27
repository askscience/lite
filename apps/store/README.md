# lite-store

Store: find, install, update and remove apps, every app the distribution packages and Lite's
own, through the system's package service. Lite's counterpart of LiteAura's Plugins window.
Backends, AppStream paths, the repository helper, the polkit agent and what each distribution
needs: [docs/store.md](../../docs/store.md).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-store                   # the window
lite-store search WORDS      # the window, searching
lite-store app PKG|ID        # the window, on one app
lite-store updates           # the window, on Updates
lite-store installed         # the window, on Installed
lite-store --check-updates   # no window: announce waiting updates (run by lite-notifications)
lite-store --mcp             # the MCP server
```

## Use

Explore, Installed and Updates (Update all, Check for updates) are tabs; progress shows with
Cancel. An app's page has Install, Update, Open, Remove, Keep in the dock, screenshots and the
description.

Typing anywhere searches; Ctrl+F focuses the search; Esc and Backspace go back; arrows and
Page Up and Down scroll. In the screenshot viewer Left and Right change picture, Esc closes.

Touch: a tap clicks, a finger held still and lifted is the right click, a swipe up or down
scrolls, and a sideways move (or holding, then moving) drags
([lite-ui](../../docs/lite-ui.md#touch-screens)).

### Narrow windows

The top is lite-ui's: what does not fit goes into More, the search field opens
over it, the content is one column and an app's facts go under its description;
Back (and Escape) walks back through the pages of each tab.

## Files and settings

`~/.cache/lite/store/`: `index-<lang>.bin` and `details-<lang>.bin` (the
catalogue index), `catalog/` (Lite's catalogue), `media2/` (screenshots and
remote icons). Pins go to `~/.config/lite/settings.json`. The per-user backend
installs into `~/.local/share/lite/apps/` and `~/.local/share/applications/`.

## Messages

A running window takes `search <q>`, `app <id>`, `updates`, `installed`, `show` (reads again
what is installed), `pins` (the pinned categories changed) and `reload` (the MCP server changed
something).

## MCP

`lite-store --mcp` serves `store_search`, `store_app` and `store_updates` (read only),
`store_install`, `store_update` and `store_remove`, which change the system (lite-chat asks the
user before each, and polkit asks the password), and `store_pins`.

## Needs

At run time: PackageKit (apk-polkit-rs on Alpine), polkit with an agent (`lite-polkit-agent`)
and the distribution's AppStream catalogue; all are recommended by the package
([packages.toml](../../packaging/packages.toml)). Without a package service, only Lite's apps
can be installed, for this user.

## Build

```sh
cargo build --release -p lite-store
cargo test -p lite-store -p lite-store-core
scripts/package.sh lite-store
```

Nothing in the tests touches the real system: the backends are tested against fake services on
a private bus. `cargo test --release -p lite-store-core --test large -- --nocapture` times a
Debian-sized catalogue; `cargo run -p lite-store-core --bin lite-store-mock` runs the fakes by
hand (docs/store.md shows how to run the window against them in a headless sway).

### Parts

- `src/main.rs`: the window (pages, tabs, input, messages, command line).
- `src/view.rs`: painting: the top with the strip of pages, the heads (today's
  app, an app's page, Updates), notices, shelves, lists, search, the
  screenshot viewer.
- `src/worker.rs`: the thread that owns the backend and the index: search,
  details, operations with progress and cancel, adding Lite's repository,
  fetching Lite's catalogue.
- `src/images.rs`: icons and screenshots, fetched and decoded on a thread,
  cached on disk as sent, with a 1280 px copy of the large ones (120 MB), and in memory
  (8 MB), four fetched at a time, asked again when the network fails;
  `src/resample.rs`: the filter that makes them the size they are drawn.
- `src/mcp.rs`: `lite-store --mcp`.
- `core/` (`lite-store-core`): the D-Bus client, the PackageKit, apk-polkit-rs
  and per-user backends, the AppStream readers (XML, DEP-11), the on-disk
  index, the pictures a distribution's server has moved, Lite's repository, hardware fit, and the test doubles
  (`lite-store-mock`).
- `data/`: the desktop entry, the icon, `libexec/lite-store-repo` with its
  polkit action `org.lite.store.policy`, and the repository keys (links to
  `packaging/`).

See [docs/apps.md](../../docs/apps.md#lite-store). Ported from LiteAura's `store`
plugin: see PORTING.md. Licensed under GPL-3.0, like LiteAura.
