# Porting oorbit from LiteAura

By hand: the plugin is all host and interface, so `scripts/port-plugin.py` finds no
core in it. It made the desktop entry, the icon, the widget manifest and the
catalogs; do not run it again here (it would add an empty core crate). The game's
sources are refreshed with `scripts/sync-game.py oorbit`, which keeps the files
edited here. How it works: [docs/games.md](../../docs/games.md).

| LiteAura | Lite |
|---|---|
| `game/` (Godot) | `game/`, copied by `scripts/sync-game.py oorbit` |
| `crates/oorbit-sim` | `crates/oorbit-sim`, copied by `crates/sync.py` |
| `src/routes.rs` (`/api/oorbit/*`) | `src/routes.rs`, the same names over a socket (`ping` left out: the socket itself tells) |
| `src/store.rs`, the table `oorbit_planets` | `src/store.rs`, `planet.json` with the same JSON |
| `src/laura.rs` | `src/laura.rs` on `lite_ai::ask` |
| `src/plugin.rs`, `main.rs`, `skills/oorbit.md` | not needed: no server, no agent tools |
| `web/index.html`: page bridge, local storage | `game/host.gd`, `src/link.rs`, `prefs.json` |
| the shell's window | `game/window.gd` |
| `web/widget.js`, `widget.css` | `src/widget.rs` |
| `scripts/export-web.sh` | `packaging/games/pack-oorbit.sh` |
| `blender/`, `scripts/synth-sounds.py`, `scripts/goldberg.py`, previews | stay in LiteAura, where the models and sounds are made |

MCP server: none, the plugin has no agent tools.
