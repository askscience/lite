# lite-happywalk

Happy Walk: a detective story in a procedural voxel city. Clients come to the
office with small absurd crimes, the suspects are in their shops and homes, and
you question them in a chat where your own AI plays each person.

LiteAura's game, native: see [docs/games.md](../../docs/games.md) and PORTING.md.
Needs a graphics card with Vulkan (or GL ES 3).

```sh
lite-happywalk               # the game
lite-happywalk --widgets     # the desktop widget
lite-happywalk --import      # take the game over from LiteAura
```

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

Its own Cargo workspace: build and test from this folder.
