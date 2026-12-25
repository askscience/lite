# lite-happywalk

Happy Walk: a detective story in a procedural voxel city. Clients come to the office with small
absurd crimes, the suspects are in their shops and homes, and you question them in a chat where
your own AI plays each person. LiteAura's game, native ([docs/games.md](../../docs/games.md)).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-happywalk [show]          # the game (a second start brings it forward)
lite-happywalk --widgets       # the desktop widget (Play)
lite-happywalk --import [FILE] # take the game over from LiteAura
```

## Use

Keys: arrows or WASD to walk, Shift to run, H waves, B the bike, M the car, P photo mode,
C records the game (needs lite-capture), F11 full screen, F3 timings. A click or a tap on the
ground walks there; on a touch screen there is also a joystick. Drag the top edge to move the
window.

## Files and settings

`~/.local/share/lite/happywalk/save.json`. The model is the one of Settings › Assistant.
Environment switches for measuring are in [docs/games.md](../../docs/games.md#measuring-and-tests).

## Messages

`show` brings the window forward.

## Needs

A graphics card with Vulkan (or GL ES 3). Optional: `lite-voice` (dictation) and
`lite-capture` (recording).

## Build

It has its own Cargo workspace: build and test from this folder.

```sh
cargo build --release
cargo test
../../packaging/games/build.sh glibc OUT happywalk   # packages: in debian:13 (musl: alpine)
```

`scripts/games-test.py` plays it in a headless sway.

### Parts

| Part | What |
|---|---|
| `game/` | the Bevy game, LiteAura's (`scripts/sync-game.py happywalk`) |
| `src/panels.rs`, `src/map.rs` | the notebook, the chat, the wardrobe, the map: lite-ui |
| `src/glue.rs` | their pictures in the game's window; pointer, keys, touch |
| `src/brain.rs`, `src/bus.rs` | the model that plays the people; dictation |
| `src/sound.rs` | the sounds, synthesised |
| `src/clip.rs`, `src/help.rs` | recording with lite-capture; what to do without a graphics card (`games/`) |
| `src/save.rs` | what is kept, and taking it over from LiteAura |
| `src/widget.rs` | the desktop widget |

See [docs/apps.md](../../docs/apps.md#lite-happywalk-and-lite-oorbit). Ported from LiteAura's `happywalk`
plugin: see PORTING.md. Licensed under GPL-3.0, like LiteAura.
