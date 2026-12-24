# lite-store

Store: find, install, update and remove apps, every app the distribution
packages and Lite's own, through the system's package service. Lite's
counterpart of LiteAura's Plugins window (see PORTING.md). The full
description, with backends, AppStream paths, the repository helper, the polkit
agent and what each distribution needs, is [docs/store.md](../../docs/store.md).

## Parts

- `src/main.rs`: the window (pages, tabs, input, messages, command line).
- `src/view.rs`: painting: the top with the strip of pages, the heads (today's
  app, an app's page, Updates), notices, shelves, lists, search, the
  screenshot viewer.
- `src/worker.rs`: the thread that owns the backend and the index: search,
  details, operations with progress and cancel, adding Lite's repository,
  fetching Lite's catalogue.
- `src/images.rs`: icons and screenshots, fetched and decoded on a thread,
  cached on disk (1000 px wide at most, 60 MB) and in memory (8 MB).
- `src/mcp.rs`: `lite-store --mcp`.
- `core/` (`lite-store-core`): the D-Bus client, the PackageKit, apk-polkit-rs
  and per-user backends, the AppStream readers (XML, DEP-11), the on-disk
  index, Lite's repository, hardware fit, and the test doubles
  (`lite-store-mock`).
- `data/`: the desktop entry, the icon, `libexec/lite-store-repo` with its
  polkit action `org.lite.store.policy`, and the repository keys (links to
  `packaging/`).

## Narrow windows

The top is lite-ui's: what does not fit goes into More, the search field opens
over it, the content is one column and an app's facts go under its description;
Back (and Escape) walks back through the pages of each tab.

## Command line and messages

```sh
lite-store                 # the window
lite-store search WORDS    # the window, searching
lite-store app PKG|ID      # the window, on one app
lite-store updates         # the window, on Updates
lite-store installed       # the window, on Installed
lite-store --mcp           # the MCP server
```

A running window takes the same as messages (`search <q>`, `app <id>`,
`updates`, `installed`) and `reload` (the MCP server changed something).

## MCP server

`lite-store --mcp` serves `store_search`, `store_app` and `store_updates`
(read only) and `store_install`, `store_update`, `store_remove`, which change
the system: lite-chat asks the user before each, and polkit asks the password.

## Tests

```sh
cargo test -p lite-store-core     # backends on a private bus, AppStream, index, user installs, the repository helper, Lite's catalogue
cargo test --release -p lite-store-core --test large -- --nocapture   # a Debian-sized catalogue: build, load, search times
```

Nothing touches the real system: the backends are tested against fake
services on a private bus. `cargo run -p lite-store-core --bin lite-store-mock`
runs the same fakes by hand; docs/store.md shows how to run the window against
them in a headless sway.

## Files

`~/.cache/lite/store/`: `index-<lang>.bin` and `details-<lang>.bin` (the
catalogue index), `catalog/` (Lite's catalogue), `media/` (screenshots and
remote icons). Pins go to `~/.config/lite/settings.json`. The per-user backend
installs into `~/.local/share/lite/apps/` and `~/.local/share/applications/`.
