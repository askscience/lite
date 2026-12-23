# The games: Happy Walk and Oorbit

LiteAura's two games, which its web view shows as WebAssembly, run natively in
Lite: **lite-happywalk** is a Bevy program, **lite-oorbit** is a small Rust
program and the Godot engine it starts. Both need a graphics card. Each is its
own package, marked for the `gpu` tier in the store
([store.md](store.md#hardware-tiers)) and not part of `lite-desktop`.

| | lite-happywalk | lite-oorbit |
|---|---|---|
| LiteAura's plugin | `plugins/happywalk` (Bevy 0.20, WebGL2) | `plugins/oorbit` (Godot 4.7.2, WebGL2) |
| Here | one program, Vulkan (GL when there is none) | `lite-oorbit` (Rust) and the engine in `lib/lite/oorbit/`, GL |
| What was the page | drawn with lite-ui in the game's window | in the game already (GDScript) |
| What was the server | threads of the program | `lite-oorbit`, over a Unix socket |
| Sound | made on the spot, through lite-audio | Godot's, through PulseAudio or ALSA |
| AI | plays the people of a case | Laura's chronicle |
| Kept in | `~/.local/share/lite/happywalk/save.json` | `~/.local/share/lite/oorbit/planet.json`, `prefs.json` |
| Agent tools | none, as in LiteAura | none, as in LiteAura |

```sh
lite-happywalk [show]               # the window; a second start brings it forward
lite-happywalk --widgets            # the desktop widget (Play)
lite-happywalk --import [FILE]      # LiteAura's game, from its local storage
lite-oorbit [show]
lite-oorbit --widgets
lite-oorbit --import [SHINY_DB]     # LiteAura's planet, from its database
```

## Why they are not static

Every other Lite program is one static musl binary. A game draws through the
card's Vulkan or GL driver, a shared library of the system, and a static
program cannot open one. So the games link the C library and are built once for
each C library, not for each distribution: one glibc build (on Debian 13) for the deb and the
rpm, one musl build for the apk. Everything else is opened by name at run time
(Vulkan, EGL, xkbcommon, and for Godot fontconfig and the sound libraries) or
built in; only `libwayland-client` is linked. See
[packaging.md](packaging.md#games).

Godot's Linux template is made for glibc 2.28 and later and works on Debian
and Fedora as it comes. Alpine 3.24 has no Godot 4 (4.7.2 is in edge/testing
only), so `packaging/games/godot-musl.sh` builds the template there, with only
the modules Oorbit uses.

## The sources and LiteAura

The games' own code stays LiteAura's. `scripts/sync-game.py happywalk|oorbit`
copies `plugins/<name>/game` to `apps/<name>/game` and keeps the SHA-256 of what it
copied in `apps/<name>/.port.json`: a file edited in Lite is never overwritten,
and one that LiteAura changed too is named, to be merged by hand
(`--accept FILE` when done). The rules of Oorbit's planet are LiteAura's crate
`oorbit-sim`, copied by `crates/sync.py`. The edited files are few:

| Game | Edited in Lite | Why |
|---|---|---|
| Happy Walk | `Cargo.toml`, `src/lib.rs`, `src/bridge.rs`, `src/hud.rs`, `src/mystery.rs`, `src/traffic.rs`, `src/nav.rs`, `src/city.rs`, `src/player.rs`, `src/rooms.rs` | native features; the window comes from the caller and the threads are counted; the bridge calls Rust instead of JavaScript; no notice of its own about clips; nothing is published more often than it is read; the character goes round hedges, benches and people on its way (LiteAura's walks into them and stays), and a door behind a hedge opens from the pavement |
| Oorbit | `host.gd` (rewritten), `main.gd`, `ui.gd`, `planet_view.gd`, `pixel.gdshader`, `project.godot`, `export_presets.cfg`, two strings; `window.gd`, `palette_lut.gdshader` and two icons new | the socket instead of the page; choices kept by `lite-oorbit`; the window's own controls; a Linux export; the pace on small cards ([below](#oorbit)) |

## Happy Walk

`apps/happywalk` has its own Cargo workspace and `Cargo.lock`, so Bevy's few
hundred crates stay out of Lite's; `scripts/package.sh` builds it from its
folder.

- `panels.rs` draws what LiteAura's page drew: the map and how the character
  gets about, the notebook, the chat, the wardrobe, a joystick once the screen
  is touched, and the window's Close and Full screen. lite-ui paints each part
  in a buffer ([`lite_ui::hosted`](lite-ui.md)), and `glue.rs` shows it as a
  picture over the game. A part is painted and uploaded only when it changed.
- `brain.rs` asks the model of Settings › Assistant ([ai.md](ai.md),
  `lite_ai::ask`), on a thread for each question. With the assistant off or
  unreachable the chat says that nobody answers, as in LiteAura.
- The microphone button shows when lite-voice is installed, and dictates one
  message through its daemon ([voice.md](voice.md)).
- `sound.rs` is LiteAura's WebAudio synthesis as a small mixer: steps, horns,
  sirens, birds. Turned off, the sound card is closed.
- Keys: arrows or WASD, Shift to run, H waves, B the bike, M the car, P photo
  mode, F11 full screen, F3 timings. Drag the top edge to move the window.
- C records the game: it starts lite-capture on the game's window and stops it
  (`clip.rs`, `lite-capture record window lite-happywalk`). LiteAura kept the last
  seconds with the browser's recorder. Without lite-capture the game says what
  is missing and opens its page in the store.
- Bevy would take every core. The game asks for few threads (`threads()` in
  `game/src/lib.rs`): its work for a frame is short, and spread over sixteen
  threads it mostly wakes them.
- The words of the panels are in the 26 languages; the cases, the notes and the
  bubbles are the game's own, in Italian and English as in LiteAura.

LiteAura's notes ask for one directional light only, because in WebGL2 a second
one, even dark, breaks the sun's shadows. **Natively it does not**: with a
second light added the picture is the same (Vulkan, RADV). The game keeps its one light,
since its code is shared with LiteAura.

## Oorbit

`lite-oorbit` holds the planet: it starts the engine, listens on a socket in the
private runtime folder and answers the routes LiteAura's window called
(`routes.rs`), one line of JSON each. The engine cannot outlive it, and it ends
with the engine. The planet advances only when the game asks, so a closed game
costs nothing. The engine picks the stronger card by itself on a laptop with two
(`DRI_PRIME=0` keeps it on the other).

- On screen the game runs at 30 frames a second, as LiteAura's; on another
  workspace at one, with no refreshes.
- Its look needs, for every point of the picture, the nearest two of the era's
  colours. `palette_lut.gdshader` works that out once for each era, as a table of 64
  steps a side with up to three candidates each; `pixel.gdshader` looks there and
  searches the whole palette only where a cell needs more. The picture is the
  same to the last pixel, for less than half the work.
- The pace is kept by measure, not by the card's name (`_keep_pace` in `main.gd`):
  when in two seconds more than 15% of the frames are late and the drawing of
  the planet is what takes the time, the planet is drawn at a step less of
  resolution, down to four; after a while without late frames it goes one step
  back up. A card that keeps the pace never sees it.
- The refresh every five seconds is read on a thread and shown over two
  frames, and only the patches of the planet that changed are built again.
- Laura writes on a thread, with the assistant's model; the game shows the
  previous text meanwhile. With the assistant off the Chronicle stays as it is.
- The interface is in Italian and English, as in LiteAura; the widget in the 26
  languages. LiteAura's temporary test tools (skipping time) are hidden.

## Without a graphics card

A game that cannot use the card does not end in silence: both show a small
window (`games/`, the crate `lite-games`) that says what is missing and how to fix it on
this distribution, with the command to copy, Try again and Close.

| What is found | What it offers |
|---|---|
| no graphics card | nothing to install; on a virtual machine, a virtual card |
| a card without its kernel driver | the package with its firmware, then a restart |
| a card this user may not open | the group to join, then a new login |
| the drivers of Vulkan and GL missing | the Mesa (or vendor's) packages |
| everything drawn by the processor | the same packages, and Play anyway |

It reads `/sys`, `/dev/dri` and `/etc/os-release`, and runs and changes nothing.
`lite-oorbit` knows from its engine (it ends before it connects, or names a
software renderer). Bevy panics when it finds no card: until the first frame
lite-happywalk turns such a panic into `lite-happywalk --graphics-help`, the same
window (`help.rs`).

## Saves and LiteAura

The planet and the entries of Happy Walk are the JSON LiteAura keeps, under the
same keys. At the **first start**, with nothing kept in Lite, each game looks once
for LiteAura's (`~/.local/share/shiny/shiny.db`; the local storage of LiteAura's
shell) and takes a copy; `--import` does it again on request and keeps what was
there as `planet.json.old` or `save.json.old`. LiteAura's files are opened read
only, and as immutable files when LiteAura is not running, so SQLite creates
nothing beside them (`lite_compat::db::Db::open_read_only`). From then on the two
go their own ways.

## Measuring and tests

| Variable | Effect |
|---|---|
| `LITE_HAPPYWALK_LOG=1` | the card, then every 3 s the frame rate, the slowest frame, the panels painted, what is drawn and where the character is; the case and who is spoken to when they change, and where the notebook's buttons are |
| `LITE_HAPPYWALK_THREADS=1,2,3` | other thread counts for Happy Walk, `0` for Bevy's own |
| `LITE_HAPPYWALK_SEED=N` | the town of that seed |
| `LITE_HAPPYWALK_TEST=daytime:0.8:0,place:20:-14:1.5,siren:car_fire` | the calls LiteAura's page offers its tests |
| `WGPU_ADAPTER_NAME=Intel` | another card for Happy Walk |
| `LITE_OORBIT_ENGINE=DIR` | the folder with `oorbit` (the engine) and `oorbit.pck` |
| `LITE_OORBIT_ARGS="--audio-driver Dummy"` | more arguments for the engine |
| `OORBIT_QUERY="stats&look=whale"` | LiteAura's preview switches: `stats`, `hour`, `season`, `fest`, `lapse`, `look`, `person`, `dev` |
| `LITE_AUDIO=null` | Happy Walk without sound ([audio/README.md](../audio/README.md)) |

To run Oorbit from the tree: pack the data with
`packaging/games/pack-oorbit.sh DIR/oorbit.pck`, put Godot's template beside it as
`DIR/oorbit` (`packaging/games/fetch-godot.py template DIR/oorbit`), and start
`LITE_OORBIT_ENGINE=DIR lite-oorbit`. For tests use a private headless sway and
a private `HOME`: the games write their saves.

`scripts/games-test.py` plays both in a headless sway of its own: the messages
without a driver, the character's keys, a recording with C, one case from the
client to the verdict against a model server of its own, the panels at text size
1.4. By default the processor draws, a few frames a second, so check.yml runs it at
every change of the games and keeps the pictures (artifact `games-shots`).
`measure --hardware --card intel|amd` is how the numbers below are taken: 20 seconds
each, with the card.

## Numbers

The packages were installed and run with the card in Debian 13, Fedora 45 and Alpine
3.24 root file systems. On the development laptop (i915 UHD 630 and Radeon Pro 5500M, Mesa 25.0),
release builds in a headless sway, 60 Hz output:

| Happy Walk, a street by day (about 100 meshes, 300,000 triangles) | Card | Frames a second | Processor |
|---|---|---|---|
| 3072x1920 (scale 2), full screen | Radeon Pro 5500M, Vulkan | 60 (the output's limit; slowest frame 16 to 20 ms) | 1.2 cores |
| 1280x800 | Radeon Pro 5500M, Vulkan | 60 | 0.8 core |
| 1280x800 | UHD 630, Vulkan | 45 to 54 | 0.65 core |
| on another workspace | | 0 | under 1% of a core |

Measured again on 2026-12-23 with the programs built on GitHub, same laptop on mains, headless
sway, `scripts/games-test.py --hardware measure`: Happy Walk 61 frames/s on both cards (107% of
a core with its own threads, 161 to 177% with Bevy's), Oorbit 30 on both (21 to 22% of a core).

| Oorbit, a planet of 198 people (about 115,000 triangles) | Card | Frames a second | Processor |
|---|---|---|---|
| 3072x1920 (scale 2), full screen | Radeon Pro 5500M, GL | 30 (its own limit) | 0.5 core |
| 1280x720 | Radeon Pro 5500M, GL | 30 | 0.7 core |
| 1280x720 | UHD 630, GL | 30 (95% of frames within 34 ms) | not measured since the change |
| on another workspace | | 1 | 4% of a core |

| | lite-happywalk | lite-oorbit |
|---|---|---|
| Package | 22 MB deb and rpm, 23 MB apk | 32 MB deb and rpm, 28 MB apk (the trimmed engine) |
| Installed | 66 MB | 82 MB; apk 68 MB |
| Memory while playing (PSS) | 300 MB | 225 MB on the Radeon, 390 MB on the Intel; `lite-oorbit` itself 5 MB |
| Desktop widget (PSS) | 22 MB (the program's relocations) | 6.5 MB |
