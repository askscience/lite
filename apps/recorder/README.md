# lite-recorder

Recorder: voice memos with a live waveform, a player, trimming, export and searchable
transcripts. The FLAC file is written while recording, so a crash loses at most the last
second.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-recorder                 # the window
lite-recorder record          # the window, recording at once (the widget's button)
lite-recorder stop | pause    # stop and save, pause or resume
lite-recorder arm [TITLE]     # ready to record with that title, waiting for the user
lite-recorder open <id>       # that recording in the player
lite-recorder --widgets       # the desktop widget process
lite-recorder --mcp           # the MCP server
```

## Use

Keys: Space records from the recorder page, or plays and pauses a recording; Ctrl+F searches;
Delete removes the selected recording (asking first); Esc goes back.

Touch: a tap clicks, a finger held still and lifted is the right click, a swipe up or down
scrolls, and a sideways move (or holding, then moving) drags
([lite-ui](../../docs/lite-ui.md#touch-screens)).

### Recording

The microphone is lite-audio's capture, the one the voice bar uses
(`LITE_AUDIO_IN`, else `source =` in `~/.config/lite/audio.conf`, else the
sound server's pipe or ALSA directly), mono at 24 kHz. A thread of its own
(`src/rec.rs`) reads it and writes **FLAC** while recording
(`lite-recorder-core::flac`, the pure Rust `flacenc`: no codec library, no
ffmpeg): one frame per 4096 samples, the file synced at least once a second,
so a crash loses at most the last second. The header written first says
"length unknown"; stopping writes the real one, and a file a crash left
without it is repaired at the next start (its samples are counted and the
header written). Voice takes about 30 KB a second.

The live view shows the last 8 seconds as a waveform (`lite_ui::waveform`,
peak buckets 20 a second, the same `{rate, min, max}` int8 peaks LiteAura
stores) and a level meter on a dB scale. While recording the window repaints
10 times a second, only the live area.

### The window

The recordings are the column on the left (search over titles and transcripts,
newest first, a red dot on a recording in progress); the page beside it is the
recorder (its clock as the head, the red button, the live waveform) or the open
recording: a head with its title and Play, 10 seconds back and forward, Trim,
Transcribe and Export, then the waveform and the transcript. Rename, Tags and
Delete are under More, a new recording is the button at the right of the top.
Narrow, the column and the page are one pane stack. A right click on a row:
open, rename, transcribe, delete.

- **Player**: lite-audio's player engine; the waveform seeks (click or drag),
  back and forward 10 s, Space plays and pauses; transcript words and
  segments jump there.
- **Trim**: two handles over the waveform; Keep writes the part kept as FLAC
  (without ffmpeg) and keeps the transcript words inside it.
- **Export**: FLAC and WAV without ffmpeg; WebM, Ogg, MP3 and M4A through
  ffmpeg when it is installed.
- **Transcribe**: the desktop's Whisper server (`whisper.rs`), 16 kHz PCM
  from the decoder; on its own thread with progress in the row. New
  recordings are transcribed when `auto_transcribe` is on.

### Widget

"Record" (`data/widgets.json`): 1x1 the big red button (stop while
recording); 2x2 the button and, under it, the time while recording or the
last memo; 4x2 the button with the state and the time, or "Last recording",
its title, date and length. The button sends `record` or `stop` to the
window (starting it); the last memo opens in the player. The live state is
`$XDG_RUNTIME_DIR/lite/recorder.live` (`state elapsed at_ms title`), written
by the window on changes; the widget's time moves once a second only while
recording.

## Files and settings

- `~/.local/share/lite/recorder/recorder.db`: LiteAura's tables (recordings,
  transcripts, search index, settings).
- `~/Recordings/` (the `folder` setting): the FLAC files; exports go to
  `~/Music` (`export_folder`).

Transcripts come from a Whisper server over plain HTTP at `WHISPER_URL` (default
`http://127.0.0.1:7789`), which Lite does not ship. The microphone is `LITE_AUDIO_IN`, else
`source =` in `~/.config/lite/audio.conf`. `$XDG_RUNTIME_DIR/lite/recorder.live` holds the live
state for the widget.

## Messages

`show`, `record`, `stop`, `pause`, `arm [TITLE]`, `open <id>`, `refresh`.

## MCP

`lite-recorder --mcp` serves LiteAura's agent tools with the same names,
parameters and results: `recorder_list`, `recorder_search`, `recorder_get`
(read only), `recorder_transcribe`, `recorder_rename`, `recorder_trim`
(destructive), `recorder_export`, `recorder_delete` (destructive),
`recorder_settings`, and `recorder_record`, which only opens the window ready
to record (`arm`): the user presses the button.

## Needs

A microphone through the sound server or ALSA. `ffmpeg` (recommended) only for exporting WebM,
Ogg, MP3 and M4A. A Whisper server for transcripts.

## Build

```sh
cargo build --release -p lite-recorder
cargo test -p lite-recorder -p lite-recorder-core
scripts/package.sh lite-recorder
```

### Measured

Laptop (i9-9980HK), release build, private headless sway at 1024x600,
recording a WAV through `LITE_AUDIO_IN=file:`: 18.8 MB resident while
recording, about 4% of one core (22 ticks in 5 s); idle after stopping 0
ticks in 10 s, 20 MB resident. The netbook is not measured yet.

See [docs/apps.md](../../docs/apps.md#lite-recorder). Ported from LiteAura's `recorder`
plugin: see PORTING.md. Licensed under GPL-3.0, like LiteAura.
