# Porting happywalk from LiteAura

By hand: the plugin is all host and interface, so `scripts/port-plugin.py` finds no
core in it. It made the desktop entry, the icon, the widget manifest and the
catalogs; do not run it again here (it would add an empty core crate). The game's
sources are refreshed with `scripts/sync-game.py happywalk`, which keeps the files
edited here. How it works: [docs/games.md](../../docs/games.md).

| LiteAura | Lite |
|---|---|
| `game/` (Bevy) | `game/`, copied by `scripts/sync-game.py happywalk` |
| `src/brain.rs`, `POST /api/happywalk/brain` | `src/brain.rs` on `lite_ai::ask` |
| `src/routes.rs`, `plugin.rs`, `main.rs` | not needed: no server |
| `web/notebook.js`, `wardrobe.js`, `controls.js`, `index.html` | `src/panels.rs` |
| `web/minimap.js` | `src/map.rs` |
| `web/sound.js` | `src/sound.rs` on lite-audio |
| `web/host.js`: bridge, context, storage | `src/glue.rs`, `src/save.rs` |
| `web/host.js`: dictation (Vosk in the page) | lite-voice's daemon, `src/bus.rs` |
| `web/host.js`: clips (`MediaRecorder`) | `src/clip.rs`: lite-capture on the game's window |
| `web/widget.js`, `widget.css` | `src/widget.rs` |
| `web/i18n/*.json` | `i18n/`, plus the panels' words (`lite.happywalk.*`), which were in the JavaScript in two languages |

MCP server: none, the plugin has no agent tools.
