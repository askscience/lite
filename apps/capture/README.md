# lite-capture

Capture: record the screen, one window or a region, with the microphone, the desktop sound and
the webcam in a bubble if wanted, under a live preview; stream it; and edit it, with any other
video, sound or picture, into a finished video.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-capture                          # the window
lite-capture record [screen|window|region]   # record at once (widget, keys)
lite-capture record window NAME       # one window, by its app id or title, no picker
lite-capture toggle                   # record, or stop when recording
lite-capture live                     # go live on the destinations turned on
lite-capture stop | pause             # stop and save, pause or resume
lite-capture marker [LABEL]           # mark this moment
lite-capture open                     # the window, also while recording
lite-capture edit [ID]                # the editor, on a project
lite-capture edit file PATH           # a new project with that file
lite-capture controls                 # the pill, for three seconds over a full screen
lite-capture --widgets                # the desktop widget process
lite-capture --mcp                    # the MCP server
```

## Use

A running copy takes the command; a recording started without the window (widget, keys) runs
with no window and the process quits once the file is saved. The session binds Ctrl+Print to
start or stop a recording; launching the app again while recording stops it.

Editor keys: Space play and pause; J, K, L play back, pause, play; Left and Right a frame (with
Shift 5 s); Home and End; Up and Down the previous and next edit; I and O the in and out marks,
Alt+X clears them; S split, Ctrl+K razor at the playhead; `,` insert and `.` overwrite the
selected media; Delete removes (with Shift, ripple); Ctrl+C and Ctrl+V copy and paste clips;
Ctrl+D a dissolve; Ctrl+Z undo. Tools: V select, C razor, B ripple, N roll, Y slip, U slide.

Touch: a tap clicks, a finger held still and lifted is the right click, a swipe up or down
scrolls, and a sideways move (or holding, then moving) drags
([lite-ui](../../docs/lite-ui.md#touch-screens)).

### The window

Three views, chosen in the top, with their actions at its right; while a recording runs the
top of the other two has its time, marker, pause and stop.

**Record** shows a live picture of the source, under it the round buttons (record, go
live, the folder; stop, marker and pause while recording), and beside it (under it in a
window narrower than 700 px) the choices: the source (screen, window, region;
a window or a region is asked at once, *Choose again* asks anew) and the
pointer; the webcam; microphone and desktop sound, each with its device and a
level meter; frames a second, quality (High, Balanced, Small files: x264 CRF
or VA-API QP 18, 22, 27) and the encoder found. Beside the buttons stands
what will be recorded, and while recording the time, the size, rate, encoder, CPU and
dropped frames. The choices are kept in
`~/.local/share/lite/capture/settings.json`.

**Editor**: see below.

**Library**: the newest recording as the head, with play, edit and delete; then the video
projects and the recordings, newest first, as pictures with name, length, size and date; a
click plays a recording in the default app or opens a
project, a right click offers the rest (edit, the folder, delete).

#### The preview, the meters and what they cost

One picture is asked for at a time, and only after the window's last one was
shown: a hidden window asks for nothing. The thread that makes it
(`src/look.rs`) sleeps in the compositor until something changes in the source
and shrinks only that. How often it does so (12 times a second at most) and how
many pixels it reads follow the time the last pictures took, so a slow CPU
spends about a twentieth of its time on it. Differences of two levels or less
are ignored, so that the preview seen in the preview comes to rest.

A meter (`core/src/meter.rs`) is one `parec` (ffmpeg without a sound server)
per input at 8 kHz. They stop two seconds after the window is hidden, when a
recording starts, and in the library.

#### The webcam bubble

`src/bubble.rs` shows it on an overlay layer, where it is dragged, and resized
by its corner; `core/src/bubble.rs` draws the same picture into the recording,
which leaves the overlay itself out of a region or a window. Square, rounded or
round, 96 to 560 px, mirrored, with a border in the theme's accent. The camera is
read with V4L2 (`core/src/v4l2.rs`, MJPEG or YUYV) by one thread both share and
closed when neither needs it. `LITE_CAPTURE_CAMERA=test` takes a drawn picture
instead of a device, `none` finds no camera.

#### Live streams

*Go live* streams to the destinations that are turned on (YouTube, Twitch, Kick,
Facebook or any RTMP server; none is set up beforehand), and records too when
*Also save a recording* is on. ffmpeg encodes once, at a constant bitrate that
suits the strictest platform, into a pipe (`tee` with the recording); the app
itself speaks RTMP and RTMPS (`core/src/rtmp.rs`) to every destination, each on a
thread with a queue of four seconds (`core/src/live.rs`): one that is slow skips to
a later key frame, one that fails tries again after 2 to 15 seconds, and neither
holds up the others or the recording. A stream sends every frame, also of a still
screen, and cannot be paused.

A stream key is sealed (`shiny-vault`) in
`~/.local/share/lite/capture/destinations.json` with the computer's key beside it
(`live.key`, both 0600). It is never on a command line, where every user could read
it, nor in a log, an error or the answer of a tool: only its last four characters
show in the window.

#### Recording

Record: the window leaves the screen; for a window or a region not
chosen yet a see-through overlay on the focused output asks for it (click a
window, from sway's tree; drag an area, free or in the shape 16:9, 9:16 or 1:1,
and take it with Enter, a double click or the button; Esc or a right click
cancels). The
whole screen is every output side by side (their places come from
xdg-output). While recording, a pill
shows the time with a marker, pause, stop and the window, always where the recording does not see
it: in a screen corner (or beside the area) outside a region or a window, and
moved when the recorded window moves. It goes on the focused output, in the
room the bars leave (never over the bar). A full-screen recording has no such
place: the pill shows only while paused (without a bar, for the first three
seconds too). The bar shows a red dot all along (a click stops, a right click
shows the pill), notifications wait in the center (`hold`, docs/messages.md), and
Ctrl+Print, launching lite-capture again (launcher, dock) or the widget stop
too. A recorded window is followed when it moves (sway's tree once a second; a new size is fitted into
the first one with bars). The sidecar keeps the markers and what happened (other
windows in front, the webcam moved), for the editor. When the file is saved the window comes back with
a toast, or `notify-send` announces it.

### The editor

A project is a JSON file in `Projects` beside the recordings: media, tracks, clips
(in and out points, speed, placement, effects, keyframes), transitions, graphics,
captions, markers, the style and the assistant's proposals. Fifty earlier versions are
kept, for undo. `core/src/editor` is LiteAura's (`project`, `edit`, `compose`,
`analyze`, `media`, `summary`, `render`, `export`), called directly by the window
(`src/editor`) and by the MCP server; both change a project under one lock.

- **Stage**: the picture as the export will render it. The preview is made in pieces
  (2 s of picture, 10 s of sound) by the export's own ffmpeg graph; a piece's name is
  the fingerprint of all that shapes it, so an edit renders only what it touched. A
  selected clip is moved and scaled on it.
- **Timeline** (`lite_ui::timeline` in seconds): video, camera, graphics, sound and
  caption tracks with thumbnails and waveforms; move, trim, razor, ripple, roll, slip and
  slide with snapping, linked picture and sound, transitions, in and out points,
  insert and overwrite, files dropped from Files.
- **Tools** (select, razor, ripple, roll, slip, slide, snap) stand beside the transport,
  under More in a narrow window; undo, import, caption and the assistant in the top, the
  export on its key button.
- **Panels**: Media; the inspector of what is selected (speed, volume, fades,
  placement, colour, LUT, blur, green screen, crop, rotation, stabilization, noise,
  keyframes); Text, where cutting words cuts the video; AI, with proposals, the
  style and requests that open the assistant.
- **Who listens and who speaks** is the user's choice: this computer to
  start with (`lite-voice`: Vosk, Piper, eSpeak NG), any setup saved in Settings
  › Assistant or a server's address (OpenAI's audio protocol), LiteAura's Whisper
  and Supertonic. The choice is in `~/.local/share/lite/capture/speech.json`; keys
  stay in the assistant's settings.
- **Graphics** are HTML pages with a virtual clock, drawn frame by frame by
  `lite-browser --render-graphic` (Qt WebEngine offscreen, no network, software GL):
  the one package that links Qt. Without it the editor works and says which graphics
  are left out.

#### What the editor costs

The preview's size and rate follow what the last pieces cost on this machine
(`core/src/editor/level.rs`: 320 px at 10 frames a second up to 1920 px at the
project's own), so it plays without a GPU; H.264 goes through VA-API where a render
node encodes, else x264 or OpenH264. Its programs run at low priority, prepare 30
seconds ahead of the playhead and end when the editor or the window closes. With
nothing playing and nothing to prepare the editor sleeps.

### Widget

"Recording" (`data/widgets.json`, 2x2 and 4x2): idle, the last video's
thumbnail (a tap plays it) with its length and the red record button;
recording, the state and the time with pause and stop, the 4x2 with a small
picture of it: the widget asks the app for it (`watch`) every two seconds, and
the app writes `$XDG_RUNTIME_DIR/lite/capture.jpg` only that long. It reads the live
file (`$XDG_RUNTIME_DIR/lite/capture.live`, JSON written by the app on state
changes) and moves its time once a second only while recording.

## Files and settings

- `~/Videos/Screen recordings`: recordings (MP4), with `Projects`, `Exports` and `Voices`.
- `~/.local/share/lite/capture/`: `settings.json` (the choices), `destinations.json` and
  `live.key` (stream keys, sealed), `speech.json` (who listens and speaks), `encoder.cache`.
- `$XDG_RUNTIME_DIR/lite/capture.live` and `capture.jpg`: the live state and the widget's
  picture.
- `LITE_CAPTURE_DIR`, `LITE_CAPTURE_ENCODER=x264` (skips the VA-API probe), `LITE_CAPTURE_MIC`,
  `LITE_CAPTURE_CAMERA`.

## Messages

The command line's words, sent to a running copy (`show`, `open`, `record`, `toggle`, `live`,
`stop`, `pause`, `marker`, `edit`, `controls`), plus `watch` (the widget), `ask`, `project ID`
(the MCP server) and `refresh`.

## MCP

`lite-capture --mcp` serves LiteAura's recording tools with the same names,
parameters and results: `capture_status` and `capture_recordings` (read
only), `capture_record_start` (only asks: the window opens a question and
the user confirms), `capture_live_start` (the same, for the user's destinations),
`capture_stop`, `capture_marker`, and the editor's (projects, media, operations,
proposals, graphics, style, voices, export): [docs/mcp.md](../../docs/mcp.md#lite-capture).

## Needs

ffmpeg (required); lite-browser for HTML graphics, lite-voice to transcribe and
speak on this computer; `pactl` for the sound server's device names, `notify-send`
and `xdg-open` optional. `LITE_CAPTURE_ENCODER=x264` skips the VA-API probe,
`LITE_CAPTURE_DIR` records elsewhere (tests).

## Build

```sh
cargo build --release -p lite-capture
cargo test -p lite-capture -p lite-capture-core
scripts/package.sh lite-capture
```

`cargo test -p lite-capture -p lite-capture-core`; `scripts/capture-test.py` drives
the window in a private headless sway with a drawn webcam and generated sound, and
streams to an ffmpeg listening on 127.0.0.1. `tests/editor.rs` makes a film through
the MCP server, with real ffmpeg and a stand-in for the speech service.

### How it records

The engine is LiteAura's (`lite-capture-core`), without its X11 part:

1. **wlr-screencopy** (`crates/shiny-wlcapture`) copies the layout into
   shared memory; one request stays in flight per output and the compositor
   answers only when something changed, with the damaged rectangles. An idle
   screen costs nothing, and the compositor draws the pointer into the copy.
2. Only the damaged rectangles are converted to **NV12** (`nv12.rs`: AVX2
   where the CPU has it, a bit-identical scalar path elsewhere, the Atom
   included), into one kept frame.
3. A frame is sent only when something changed, in a tiny **Matroska**
   stream with microsecond timestamps (`mkv.rs`), so the video has a variable
   frame rate and a still screen sends nothing. `vmsplice` hands the frame's
   pages to the pipe instead of copying them. The loop never waits for
   ffmpeg: while it still reads the last frame (it starts up, or falls
   behind) the damage piles up and goes with the next frame, and stop, pause
   and markers are heard on the next tick. Each segment opens with a frame
   grabbed before ffmpeg starts, at time 0, so the file lasts exactly the
   recorded time (`tests/clock.rs` checks it against a clock, static and
   moving screen, x264 and VA-API).
4. **ffmpeg** (a child process) encodes H.264: VA-API when a render node
   encodes (probed once, integrated GPU first, and the answer kept in
   `~/.local/share/lite/capture/encoder.cache` while ffmpeg and the render
   nodes stay the same: a recording starts in about 0.7 s, 2 s with the
   probes), else libx264 (`superfast`,
   `ultrafast` on a slow CPU, `zerolatency`), else OpenH264 (Fedora's
   ffmpeg-free has no libx264). Keyframes every 2 s by time.
5. Sound, when chosen, is ffmpeg's own input: `pulse` for the microphone and
   the desktop's sound where a sound server runs (PulseAudio or PipeWire's
   pulse server), else `alsa` for the microphone (`LITE_CAPTURE_MIC=alsa:hw:0`
   chooses the device). Both are stamped with the wall clock, the same clock
   as the frames. Each input is opened for a tenth of a second first; one
   that does not open is left out (and logged), so the picture is still
   recorded.
6. Pause closes the file segment and resume opens the next; stop joins them
   and writes `~/Videos/Screen recordings/Screen recording <date> <time>.mp4`
   with a mixed track first and each source after it, a hidden JSON sidecar
   (length, size, window, markers) and a JPEG thumbnail of the last frame.

#### Why ffmpeg

ffmpeg is packaged everywhere under one name (Debian and Alpine `ffmpeg`,
Fedora `ffmpeg-free`), finds the GPU encoder through VA-API and is already a
dependency of Videos. The alternatives: a static ffmpeg in the package would
add tens of MB and lose the distribution's VA-API drivers; wf-recorder links
the same ffmpeg libraries, records with a fixed frame rate (a still screen is
still encoded) and has no damage tracking or pause; a pure Rust encoder
(rav1e, openh264 built in) is far too slow for a netbook. The engine sends
only changed frames, so ffmpeg's cost follows what moves on screen.

### Slow machines

`lite_ui::machine::is_slow()` (few cores, low clock: the Atom) records at
15 frames a second with x264 `ultrafast` on all cores but one, and the
window says so above the list: recording is heavy there and other apps can
slow down. A whole 1024x600 frame converts on the scalar path; damage keeps
most frames far smaller.

See [docs/apps.md](../../docs/apps.md#lite-capture). Ported from LiteAura's `capture`
plugin: see PORTING.md. Licensed under GPL-3.0, like LiteAura.
