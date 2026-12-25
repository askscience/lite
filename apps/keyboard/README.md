# lite-keyboard

The on-screen keyboard: 27 layouts, accents behind a long press, word suggestions in 26 languages, a row of desktop controls. It types into whatever has the keyboard focus, in any program, and never takes the focus itself.

Ported from LiteAura's `keyboard` plugin (see [PORTING.md](PORTING.md)) and the interface LiteAura keeps in its core: `web/js/keyboard.js`, `keyboardLayouts.js`, `keyboardSuggest.js` and `settings/keyboard.js`.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-keyboard            # show or hide it (Super+K, the launcher, the bar's button)
lite-keyboard open|close
lite-keyboard settings   # its settings window (also the gear key)
lite-keyboard forget     # forget the learned words
lite-keyboard --daemon   # what the session starts
```

## Use

### When it shows

**Show the on-screen keyboard** in its settings is on by itself on a machine with a touch screen and off elsewhere. On, the keyboard runs with the session, the bar has its button, and it opens when a text field takes the focus and closes when none has it (unless it was opened by hand). Off, it still opens from Super+K or the launcher, and leaves one minute after it is hidden.

Opening by itself needs a program that speaks text-input-v3 (GTK, Qt, Firefox, foot) and no other input method running (fcitx, IBus). Lite's own windows do not speak it yet: use the button or Super+K there.

### Typing

- A letter with accents types when it is let go; held 380 ms it opens them, sliding picks one, sliding far below picks none. The other keys type at once. Backspace repeats while held.
- The language key goes through the layouts in use (Settings): the interface language's and English at first.
- The windows make room: sway shrinks tiled ones (exclusive zone), floating ones are moved up, made shorter if needed, and put back (`src/lift.rs`).

### Suggestions

A strip with three words over the keys, when the layout's dictionary is installed; the best one is in the middle. Space puts it in when it is underlined (a clear slip), and Backspace right after takes that back for good.

| The field | Strip | Space corrects, words are learned |
|---|---|---|
| prose (the program says so) | yes | yes |
| password, address, number, terminal, hidden text | no | no |
| unknown (no text-input: Lite's own windows) | yes, from what was typed here | no: it may be a password |

In an unknown field the word is forgotten when the pointer leaves the keyboard or another window takes the focus, since the caret may have moved.

Dictionaries are downloaded (FrequencyWords, Leipzig Corpora: see the credits in the settings), 120 to 500 KB each: the interface language's once by itself, the others from the settings. Ranking runs on a thread of its own, so a slow machine types at full speed and the strip follows.

## Files and settings

| File | What |
|---|---|
| `~/.config/lite/keyboard.json` | settings and the layout in use |
| `~/.local/share/lite/keyboard/words/` | dictionaries (`$LITE_KEYBOARD_WORDS_DIR` for another folder) |
| `~/.local/share/lite/keyboard/learned/` | words learned, `word uses` lines, readable by the user only |

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-keyboard.sock`: `toggle`, `open`, `close`, `settings`, `forget`, `state`, `reload`. It tells lite-bar `keyboard 0|1|off`.

## Needs

A compositor with `zwp_virtual_keyboard_v1` and wlr-layer-shell (sway); `zwp_input_method_v2` to open with text fields; network access and CA certificates for the dictionaries. There is no MCP server: as in LiteAura, the assistant never sees the keyboard.

## Build

```sh
cargo build --release -p lite-keyboard
cargo test -p lite-keyboard
scripts/package.sh lite-keyboard
```

`lite_ui::typing` holds the virtual keyboard and the input method that reports the text field (never grabbing a key); the keys are `lite_ui::keypad`.

`core/`: `languages`, `prepare`, `store`, `suggest` (the plugin's), `layouts`, `typist` (what a key does to the word being typed), `learned`, `prefs`. `src/`: `main` (the surface and its keys), `keys` (where they are), `engine` (the words' thread), `lift`, `settings`.

`scripts/port-plugin.py` rewrites `core/src/lib.rs` and `core/Cargo.toml` when it runs again: put back the modules and the `blocking` feature of reqwest.

More tests:

```sh
cargo test -p lite-keyboard-core
cargo test --release -p lite-keyboard-core every_language -- --ignored --nocapture  # downloads all 26
cargo run -p lite-keyboard-core --example dictionary -- it apps/keyboard/core/words/it.txt /tmp/words
scripts/keyboard-test.py --words /tmp/words   # types into foot, GTK and lite-editor, headless
```

See [docs/apps.md](../../docs/apps.md#lite-keyboard). Licensed under GPL-3.0, like LiteAura.
