# lite-oorbit

Oorbit: a tiny planet whose society grows from the stone age to space, in real time. LiteAura's
game, native ([docs/games.md](../../docs/games.md)): a small Rust program and the Godot engine it
starts.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-oorbit [show]               # the game
lite-oorbit --widgets            # the desktop widget (Play)
lite-oorbit --import [SHINY_DB]  # take the planet over from LiteAura
```

## Use

Drag to turn the planet; the wheel, a touchpad pinch or two fingers zoom. A click selects a
cell or opens a villager's card, a double click flies over the cell. F11 is full screen. The
planet advances only while the game asks, so a closed game costs nothing.

## Files and settings

`~/.local/share/lite/oorbit/`: `planet.json`, `prefs.json` and the engine's cache in `engine/`.
`LITE_OORBIT_ENGINE`, `LITE_OORBIT_ARGS` and `OORBIT_QUERY` are in
[docs/games.md](../../docs/games.md#measuring-and-tests).

## Messages

`show` brings the window forward.

## Needs

A graphics card with GL 3.3, and the engine in `lib/lite/oorbit/` (part of the package).

## Build

```sh
cargo build --release -p lite-oorbit
cargo test -p lite-oorbit
packaging/games/build.sh glibc OUT oorbit   # packages: in debian:13 (musl: alpine)
```

Running it from the tree and `scripts/games-test.py`: [docs/games.md](../../docs/games.md#measuring-and-tests).

### Parts

| Part | What |
|---|---|
| `game/` | the Godot project, LiteAura's (`scripts/sync-game.py oorbit`) |
| `src/link.rs` | starts the engine and answers it over a socket |
| `src/routes.rs`, `src/store.rs` | the planet, with LiteAura's rules (`crates/oorbit-sim`) |
| `src/laura.rs` | the chronicler, written by the assistant's model |
| `src/import.rs` | taking the planet over from LiteAura |
| `src/widget.rs` | the desktop widget |

See [docs/apps.md](../../docs/apps.md#lite-happywalk-and-lite-oorbit). Ported from LiteAura's `oorbit`
plugin: see PORTING.md. Licensed under GPL-3.0, like LiteAura.
