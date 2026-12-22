# lite-oorbit

Oorbit: a tiny planet whose society grows from the stone age to space, in real
time.

LiteAura's game, native: see [docs/games.md](../../docs/games.md) and PORTING.md.
Needs a graphics card with GL 3.3.

```sh
lite-oorbit               # the game
lite-oorbit --widgets     # the desktop widget
lite-oorbit --import      # take the planet over from LiteAura
```

| Part | What |
|---|---|
| `game/` | the Godot project, LiteAura's (`scripts/sync-game.py oorbit`) |
| `src/link.rs` | starts the engine and answers it over a socket |
| `src/routes.rs`, `src/store.rs` | the planet, with LiteAura's rules (`crates/oorbit-sim`) |
| `src/laura.rs` | the chronicler, written by the assistant's model |
| `src/import.rs` | taking the planet over from LiteAura |
| `src/widget.rs` | the desktop widget |
