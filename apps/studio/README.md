# lite-studio

A music studio: patterns on steps or on a piano roll, 27 instruments, modular patches, songs on
a timeline or as loops, a mixer, a master, audio and MIDI in and out, and AI songs written by whoever the user
chooses. A real-time engine in Rust plays what the export is rendered with.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-studio                 # the window
lite-studio open <id>       # that project
lite-studio play | stop     # the project from its start, silence
lite-studio --widgets       # the desktop widget process
lite-studio --mcp           # the MCP server
```

## Use

The window opens on a new, empty project (`open <id>` opens a saved one). The five views in the top's strip, then the project's title, the browser (search), the
commands (more of them under More) and the button for a new project. The player is at the
foot: play, loop, metronome, time, tempo, the audio load, and what is under the pointer.
Narrow, the body, the detail panel (its button is in the player) and the browser are one
pane stack.

- **Arranger**: tracks with mute, solo, meter and lines. A track's "+" opens
  its devices with the knobs that can take a line lit: the one clicked gets it
  (Esc leaves). A line's eye hides that line, the track's eye all of them or
  brings them back; a dot says some are hidden. Hidden lines go on playing,
  and stay hidden in the saved project. A double click on empty
  space adds a clip with the track's instrument, on the bar. Clips move (Ctrl
  copies), stretch from both ends, split (the scissors or C, Alt+click, menu,
  Ctrl+E; a thin line shows where, Shift leaves the grid), duplicate (Ctrl+D).
  Several at once: drag a rectangle from an empty place, or Shift+click; the group
  moves, copies, cuts, pastes and deletes as one.
  Audio clips have gain, offset and fades, and their track's effects and sends
  are under Devices.
- **Recording**: a track's R asks from what: the keyboard, the microphone, or
  the microphone heard through the track's effects (for headphones). An armed
  keyboard plays the track's instrument at once; any MIDI keyboard works, also
  plugged in later. The record button (R) starts after one bar of the
  metronome (Playback menu, "Count in one bar") or, while playing, right there; R
  again or Space ends it. What was played becomes a clip, over what was there;
  round a loop the turns add up. Notes keep the time they were played at; Q
  puts them on the grid. The microphone writes a WAV in
  `~/Music/Studio/Recorded`, count-in included (the clip starts after it), and
  the clip is placed counting the card's delay both ways.
- **Launcher**: a grid of loops that start and stop together, whole scenes at
  once. Its state is `launcher.json`. A split view shows both.
- **DJ** (while the launcher is shown): per track a filter, echo, reverb, gate,
  low cut and crossfader side, and pads held for beat repeat, reverse and
  freeze; on the master a filter, tape stop, riser and crossfader; two effects
  on one XY pad; Drop brings everything back on the next bar. What launches
  wait for is chosen here. These are played, not saved in the project.
- **Editor**: notes on a grid from 1/4 to 1/64, triplets included, chosen beside the
  number of steps. Clicks, drags, lengths, arrows and Q follow it; notes already
  written stay where they are. Melodies have a row for each pitch, in seven tunings;
  a drum kit one for each of its 16 pads, a drum alone in its clip a single one. A clip
  with several drums has a step grid with a row for each (drag paints). Euclidean
  fills, swing. Each pad has its own knobs, effects, level and pan under Devices. A
  rectangle dragged from an empty place selects notes, Alt+drag draws one, the arrows
  move the selected ones (Shift: an octave). Copy and Paste of the right-click menu also
  work between clips and instruments: copy the notes of one, paste them in another.
- **Devices**: every parameter of the voice, its effects, the pattern bus and
  macros. Note effects (arpeggiator, chords, scale, strum, note echo...) are added
  under the sound's effects: the arpeggiator's steps and a chord's own notes are drawn
  with the mouse, by velocity, pitch, length or chance; the line under them turns steps
  on and off, the last one ties them. "Turn note effects into notes" in the right-click
  menu writes what they play. A knob changes the sound of the whole track: the same edit is made
  in its other clips (`core/src/share.rs`), what is written in them stays. The
  right button on a clip, "Edit only this clip", takes it out: a broken link
  on the clip and "Only this clip" beside the knobs say so, and a click there
  gives it the track's sound back. The launcher's tracks work the same way.
  Every kind of effect, and every part of an instrument, has its color,
  wherever its knobs are. Knobs turn by dragging, Shift for fine, double click to reset,
  Ctrl+wheel. A knob with a line is tinted in its track's colour.
  **Modulators** come after the track's effects: an LFO, a row of steps to
  draw, an envelope that starts with each note, a follower that hears the track
  or another one. A new one waits for its knobs: press the ones it should move,
  press one again to take it back, Esc when done; the link on its card starts
  over. Each gets a knob for how far, either way. They push a knob round where
  it stands, or where its line has it. A follower moves effects and the mixer's
  knobs, not instruments.
- **Note effects** (`core/src/notefx.rs`) change a voice's notes before the
  instrument, in a row, in any order: transpose, velocity, gate, ratchet,
  probability, humanize; an **arpeggiator** (seven modes, 1/1 to 1/64 with dots
  and triplets, a row of up to 32 steps, latch), **chords** (ready shapes or
  eight notes of one's own), **strum**, **scale**, **echo** (also on Euclidean
  divisions) and **shape** (length, delay, velocity, a range of keys,
  quantize). They work on keys played by hand too: a held chord arpeggiates,
  on the song's beat while it plays.
- **Plug-ins**: CLAP and VST3 ones made for Linux, from the usual folders
  (`~/.clap`, `~/.vst3`, `/usr/lib/clap`, `/usr/lib/vst3`, their `local` and
  `lib64` siblings, `CLAP_PATH`, `VST3_PATH`). Instruments and effects are in
  the browser after Studio's own; "Plug-ins…" in a track's or the master's
  menu of effects goes there. They have Studio's knobs, twelve at a time with
  arrows for the others, so lines, modulators, macros, undo and presets work
  on them as on everything else; their own window is not shown. One that is
  not on this computer keeps its place and its values and lets the sound
  through; one that stops working is told of, and the music goes on.
- **Mixer**: inserts, sends, faders in dB, reverb and delay returns, the
  master with its loudness target. **Groups** are tracks without clips that
  others go into: "Put in a new group" with the right button on a track, or the
  arrow list of its strip. "Send to" sends a track to a group and leaves it
  where it goes too, with a knob for how much; the right button on that knob
  takes it before the fader or removes it. A group has inserts, sends, lines,
  mute and solo like any track, and can go into another one; a way that would
  close a circle is not offered. A **compressor** can listen to another track
  (a sidechain), also to a muted one: "Listens to" in its knobs; a **gate**
  too.
- **Equalizer**: a low cut, a low shelf, two bands, a high shelf and a high
  cut, as knobs and as a curve: drag a dot to move its band, double-click it to
  put it back. Behind the curve is the spectrum of the track, or of the whole
  mix on the master, while it plays (`core/src/scope.rs`); with no curve on
  screen nothing is computed for it.
- **Convolution**: the reverb of a recorded place. Four are built in (room,
  hall, cathedral, plate); the folder on its card takes any sound file as the
  space. It adds no delay (`core/src/dsp/convolve.rs`). The **de-esser** turns
  down only the top of a voice, and only while it hisses.
- **SynthMe** and **WaveMe** make the sound of a track, on a page each
  (`src/maker.rs`, drawn by `src/curves.rs`). Both edit the instrument the
  track plays: it is recorded, automated, saved and rendered like any other.
  On top are the track, the sound (its name opens the list, the arrows try the
  next one, "edited" when it was changed), A and B to compare two versions,
  save, a variation by chance, and what comes out as a wave and a spectrum.
  Below is a low keyboard, also under the computer's keys.
  - **SynthMe**: two oscillators, the mix, the filter, the envelopes, LFOs,
    what moves what, and the effects. The curves are the engine's own and are
    dragged: the filter by its dot, an envelope by its three. A grip dropped on
    a knob makes the LFO or the envelope move it; an arc around the knob shows
    how far. The sounds are on the left, with stars for the favourites.
  - **WaveMe**: modules with their knobs and curves, orange cables for sound
    and blue ones for control. A cable goes from a port to another, or to an
    empty place, which offers the modules that fit; a double click adds one,
    Del removes the selected one. Zoom, fit, put in order, and a small map when
    the patch is larger than the page. Up to eight macros, the same as under
    Devices. "Voices" says how many notes sound together. Six patches are ready
    (`grid::ready`).
- **Browser**: projects, audio and MIDI files under `~/Music`, patterns,
  instruments, effects, presets.
- **In**: WAV, AIFF, FLAC, MP3, OGG, Opus and M4A become a clip of audio, a
  MIDI file becomes tracks with their notes, instruments, drums and pedal. From
  the browser, or dropped on the arranger; a file from outside `~/Music` is
  copied to `~/Music/Studio/Imported`. A MIDI note keeps its own time and
  length, off the grid too; into an empty project the file brings its tempo.
- **Sound at the project's tempo**: "Follow the tempo" on an audio clip's page
  makes it longer or shorter without changing its pitch, so that its beats fall
  on the project's, also after the tempo changes. "Its tempo" is the one found
  in the file, to correct when it is wrong (half, double). "Pitch" plays it
  higher or lower at the same speed. Attacks stay sharp: a phase vocoder that
  leaves the sound round each one as it is (`core/src/stretch.rs`,
  `core/src/onset.rs`). The stretched copy is made once, on every core, and
  kept in memory.
- **Sampler**: an instrument made of a sound file. The keys play it higher and
  lower, or, cut in slices, one slice each: at its attacks, in equal parts, or
  by hand (double-click the sound to cut it there or to take a cut away, drag a
  cut to move it, press a slice to hear it). "Cut into slices" in an audio
  clip's right-click menu turns the clip into notes that play its slices where
  they were: at another tempo every hit stays whole, and the notes can be moved.
  What was called "Sampler", the player of SoundFont banks, is now "SoundFont";
  projects that use it do not change.
- **Out**: the export button asks for the format: WAV, FLAC, MP3, Ogg Vorbis,
  Opus or MIDI, into `~/Music/Studio`. Ctrl+Shift+E uses the last one. FLAC, WAV and
  MIDI are written in Rust; MP3, Ogg and Opus are shown when ffmpeg is there.

A project with a name saves itself 3 seconds after the last edit. Undo
(Ctrl+Z) and redo (Ctrl+Shift+Z) keep 100 steps, the assistant's changes among
them.

Keys: Space play and stop, Enter back to the start, L loop, C cut, Z fit the zoom, R record, Q notes on
the grid, M and S mute
and solo the selected clip's track (arranger), Delete or Backspace delete, Ctrl+S save, Ctrl+Z
undo, Ctrl+Shift+Z or Ctrl+Y redo, Ctrl+A select all, Ctrl+C, Ctrl+X and Ctrl+V copy, cut and
paste clips or notes, Ctrl+E split at the playhead, Ctrl+Shift+E export, Ctrl+D
duplicate, Ctrl+N new project, Ctrl+O open, Ctrl+F search the browser, Esc close or go back.

The middle button held moves the view.

Touch: a tap clicks, a finger held still and lifted is the right click, a swipe up or down
scrolls, and a sideways move (or holding, then moving) drags
([lite-ui](../../docs/lite-ui.md#touch-screens)).

### AI songs

The browser's AI song page: style, words, title, length. Who writes them is
chosen in Settings, Assistant, Music ([docs/ai.md](../../docs/ai.md#music));
until then the page is one line and a button to choose. A song that costs
money is confirmed first, with the service's name and the price.

Each song is written by a process of its own (`lite-studio --song-job ID`), so
closing the window does not lose it. The song is saved in `Music/Generated/`
as WAV and lands on a new track of its project, open or not, with the style,
words and service kept in the clip (`audio.made`); a notification says so.
After a restart a song the service still knows is taken up again, without
asking or paying twice; ElevenLabs, Google and MiniMax answer only on the
connection that asked, so theirs is lost with the computer. Stopping a song
tells the service where it can be told; it may be charged anyway.

`tests/song.rs` runs the process against a fake server.

### Widget

"Studio" (`data/widgets.json`), 2x2 and 4x2: the last export, playable in place, and the latest
projects.

### Different from LiteAura

- `grid` voices play their notes; LiteAura plays only their rhythm.
- SynthMe's mix and detune knobs change the sound.
- The piano roll names the octave that sounds.
- The wheel scrolls; Ctrl+wheel turns a knob.
- AI songs are written by whoever the user chooses, not only by a local
  model ([below](#ai-songs)).
- All clips of a track start their noise and oscillators alike, so copies
  sound the same (LiteAura counts the clips).
- SoundFonts follow every tuning (LiteAura rounds to the nearest key).

## Files and settings

- `~/.local/share/lite/studio/studio.db`: LiteAura's tables (patterns,
  projects, presets).
- `~/.local/share/lite/studio/launcher.json`: the launcher.
- `~/.local/share/lite/studio/soundfonts/*.sf2`: SoundFonts for `sfkit`.
- `~/.local/share/lite/studio/songs/*.json`: AI songs under way (0600, no key).
- `~/.cache/lite/studio/plugins`: what was found in the plug-in files; only new and changed files are opened again.
- `~/Music/Studio/*`: exports, `Imported/` in it: files brought in from outside `~/Music`, `Recorded/`: the microphone. `~/Music/Generated/*.wav`: AI songs.

## Messages

`show`, `open <id>`, `play`, `stop`; from the MCP server `track <id>`, `changed <id>` and
`refresh`; from a song's process `song`; `provider` when the service for songs changes.

## MCP

`lite-studio --mcp` serves LiteAura's 20 tools ([docs/mcp.md](../../docs/mcp.md#lite-studio));
they render and measure, and never play.

## Needs

The package depends on the fonts (Roboto, DejaVu) and `lite-icons`; `alsa-utils` is recommended. The engine is in the
binary, except what runs plug-ins: `/usr/lib/lite/lite-studio-host-glibc` and `-musl`, in the same package.

## Build

```sh
cargo build --release -p lite-studio
cargo test -p lite-studio -p lite-studio-core -p lite-studio-host
scripts/package.sh lite-studio
```

### The engine

LiteAura renders on its server and the browser mixes the finished stems. Here
`lite-studio-core` plays live, and an export is made of the same parts:

| Part | What it is |
|---|---|
| `engine::PatternPlayer`, `clip::ClipPlayer` | a pattern or a file, rendered in blocks of 64 frames counted from the clip's own start |
| `strip` | insert chains, faders, returns, the master |
| `mix` | the export: those parts from start to end (in passes when memory is short) |
| `live` | the same parts driven by commands: play, seek, loop, swap a clip, turn a knob |
| `stem` | clips and tracks rendered ahead, their files, the threads that render them |
| `ahead` | how much is rendered ahead, from what playback costs |
| `sound`, `midi` | the files read and written |
| `notefx` | the note effects that see more than one note: over a pattern's notes when a clip is built, block by block for keys played by hand |
| `dj` | the live effects of the launcher and its master |
| `plug` | CLAP and VST3 plug-ins ([below](#plug-ins)) |
| `rt::Player` | the threads around `live` and what the window sees |

`tests/live.rs` compares the two: same project, same samples, difference 0.

Threads:

- `studio-audio` (real-time priority when allowed): renders chunks into a
  `lite_audio` sink. It never allocates, frees or locks; a test counts its
  allocations. Commands arrive on a lock-free ring, what it is done with
  leaves on another. With nothing to play it closes the device after 3 s and
  parks: no CPU.
- `studio-build` (nice 4): builds clips and mixers away from it. A knob is one
  message; a changed note rebuilds only its clip, which fades in over 10 ms
  at the same place in the music. A clip that comes too late is built again
  with more time.
- `studio-ahead` (one to four, all but the first at idle priority): render
  ahead.
- `studio-work` (nice 15): files, loudness measures, exports.

The window reads position, peaks and load from atomics; it cannot make the
audio wait.

#### Which track goes where

`core/src/route.rs` works out from `out`, `to` and the effects' `side` the
order the strips run in, each after all that feeds it. The live mixer and the
export take it from there (`strip::Bay`), so they sound the same; with nothing
routed the order is the project's own. A send's level moves with one message; a
new way builds the mixer again. Groups, and tracks that listen to others, are
never recorded whole ahead: their clips are.

#### Rendering ahead

A song is always played at full quality. When it asks for more than the
machine can synthesize live, parts of it are played from recordings made just
before:

- A **clip** renders from its own start and nothing outside it changes it, so
  its recording is what synthesis would give, to the last bit; its gain, its
  track's fader and sends stay live. Copies of a clip share one recording. A
  **track** with heavy inserts is recorded whole, up to its fader.
- `ahead::Gauge` decides. Every part has an estimated cost (a table, then what
  it took); the audio thread's load corrects the estimates. A song that would
  ask for more than 55% of a core has its dearest clips recorded until the
  rest fits in 45%; below 38% nothing more is. The machine's class (`lite-hw`)
  only gives the guess before the first measure, so a slow machine with a
  small song renders nothing ahead, and a fast one with a huge song, or one
  slowed by heat, does.
- Playback starts once rendering will stay ahead of it, and uses a recording
  while its end is still being made. One that would run dry goes back to live
  synthesis.
- An edited clip plays live if there is time for that; otherwise the old
  version goes on until the new one is far enough. After a second without
  changes it is recorded again; nothing else is.
- Recordings are files mapped into memory (32-bit float, 0.35 MB a second),
  in `~/.cache/lite/studio/stems`, named by what they were made from: opening
  a project again finds them, exports and loudness measures use them. They
  take at most a quarter of the free disk or 2 GB; the ones used longest ago
  go first.

`tests/ahead.rs` plays from recordings, live, and going from one to the other
in the middle, and compares with the export: difference 0. It also slows the
engine down on purpose, at the start and while it plays.

#### Plug-ins

A plug-in never runs inside Studio: one that crashes would take the music and
the unsaved work with it. Each has a process of `lite-studio-host` (`host/`),
which plays a block of 64 frames when Studio passes it the turn, through shared
memory; a turn there and back costs 6 to 11 µs. Everything else (loading,
values as text, state) goes through a socket, as lines of JSON.

- **Two builds.** A plug-in needs the distribution's C library, Studio brings
  its own musl. So the host alone is built twice, for glibc and for musl, and
  the package has both: `core/src/plug.rs` starts the right one.
- **Kept warm.** A chain is made again at almost every edit; its plug-ins are
  kept for 20 s and taken again, back to how they started.
- **Instruments are shared.** The clips of a track that play the same plug-in
  use two processes in turn: the end of one clip rings under the start of the
  next. The values of a clip are sent when it takes its seat. Rendering ahead
  and exports have processes of their own, and wait for them as long as it takes.
- **Late ones are waited for.** The effects that need time to look ahead say so,
  and every other path to the same point is delayed as much (`strip::Waits`):
  in the export nothing moves, live everything comes that much later. Not for
  instruments, and not for what a sidechain hears.
- **Values.** A CLAP one has its own ranges; a VST3 one goes from 0 to 1, or by
  whole steps. The plug-in writes them, with their unit.
- **The same plug-in in both formats** is listed once, as CLAP.

`host/examples` has the plug-ins of the tests: one that turns the sound, one
that is late, two that crash, an instrument, and a VST3. With real ones in the
folders, `cargo test -p lite-studio-host -- --ignored --nocapture` plays every
one of them and prints what it costs.

#### Speed

The DJ effects for 16 tracks take 0.1% of a core at rest and 7.8% with all of
them on (i3-4130; not measured on the netbook).

The instruments and effects work in blocks, four samples at a time (`dsp::simd`,
SSE2, which every x86-64 processor has), with their own sine, exponential and
tangent. They are within -65 dB of LiteAura's, sample by sample. The bar shows
the load, the share of real time the engine takes: orange from 60%, red from
85%.

### Measured

Stretching 266 s of stereo on the 4-core test server: 0.37 s to find the attacks, 0.5 s at 80 %, 0.8 s at 125 %.

Netbook (Atom N2600, 1 GB), static `bonnell` build, sound to a sink that keeps
real time, `core/tests/data/song.json` (five tracks, a pad with 5 oscillators a
note, reverb, delay), full quality, in the window at 1024x600:

| | before | now |
|---|---|---|
| audio load, playing | 193% | 33 to 57% (at 600 to 850 MHz) |
| late chunks in 15 s | 1378 of 2585 | 0 |
| the same all live, without recordings (`studio-bench`) | 188% of a core | 97% |
| start after Play, first time / again | | 0.9 s / 0.04 s |
| interface, playing | | 8 to 14% of a core, 5 to 8 ms a frame |
| resident | | 76 to 81 MB, 36 to 40 of them its own |
| stopped | | 0 |
| export (18 s of music) | | 7 s |

Fifteen tracks with reverb, distortion or chorus and a compressor on each (62 s
of music): nothing late, 50 to 57% load, 8 MB of its own memory for the engine;
the first start takes 72 s, later ones 0.2 s. Some parts, in percent of a core,
before and now: pad 114 and 42, strings 98 and 30, lead 44 and 20, reverb 26 and
7, distortion 31 and 5. The Atom lowers its clock while this plays, so
the load shown is of a processor that is not trying. The system there does not
grant real time priority; nothing was late without it.

Laptop (i9-9980HK), before this: the same song took 50 to 65% of a core at its
lowest clock.

See [docs/apps.md](../../docs/apps.md#lite-studio). Ported from LiteAura's `studio`
plugin: see PORTING.md. Licensed under GPL-3.0, like LiteAura.
