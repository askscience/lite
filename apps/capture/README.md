# lite-capture

Capture: record the screen, one window or a region, with the microphone and
the desktop sound if wanted.

Ported from LiteAura's `capture` plugin, its recording part: see PORTING.md.
LiteAura's live streaming, webcam bubble and AI video editor are not part of
this app.

```sh
lite-capture                          # the window
lite-capture record [screen|window|region]   # record at once (widget, keys)
lite-capture record window NAME       # one window, by its app id or title, no picker
lite-capture toggle                   # record, or stop when recording
lite-capture stop | pause             # stop and save, pause or resume
lite-capture marker [LABEL]           # mark this moment
lite-capture --widgets                # the desktop widget process
lite-capture --mcp                    # the MCP server
```

A running copy takes the command (`lite_core::bus`); a recording started
without the window (widget, keys) runs with no window and the process quits
once the file is saved.

## How it records

The engine is LiteAura's (`lite-capture-core`), without its X11 and webcam
parts:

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

### Why ffmpeg

ffmpeg is packaged everywhere under one name (Debian and Alpine `ffmpeg`,
Fedora `ffmpeg-free`), finds the GPU encoder through VA-API and is already a
dependency of Videos. The alternatives: a static ffmpeg in the package would
add tens of MB and lose the distribution's VA-API drivers; wf-recorder links
the same ffmpeg libraries, records with a fixed frame rate (a still screen is
still encoded) and has no damage tracking or pause; a pure Rust encoder
(rav1e, openh264 built in) is far too slow for a netbook. The engine sends
only changed frames, so ffmpeg's cost follows what moves on screen.

## The netbook

`lite_ui::machine::is_slow()` (few cores, low clock: the Atom) records at
15 frames a second with x264 `ultrafast` on all cores but one, and the
window says so above the list: recording is heavy there and other apps can
slow down. A whole 1024x600 frame converts on the scalar path; damage keeps
most frames far smaller.

## The window

Window controls on the left; in the top bar Record, the source (whole
screen, window, region), microphone, desktop sound (only with a sound
server), the pointer, quality (High, Balanced, Small files: x264 CRF or
VA-API QP 18, 22, 27) and the folder, folding into a menu when compact.
Below, the recordings, newest first: thumbnail, name, length, size, window,
date; a click plays it (`xdg-open`), a right click offers play, the folder
and delete. The choices are kept in
`~/.local/share/lite/capture/settings.json`.

Record: the window leaves the screen; for a window or a region a
see-through overlay on the focused output asks for it (click a window, from
sway's tree; drag an area, Enter takes it, Esc or a right click cancels). The
whole screen is every output side by side (their places come from
xdg-output). While recording, a pill
shows the time with pause and stop, always where the recording does not see
it: in a screen corner (or beside the area) outside a region or a window, and
moved when the recorded window moves. It goes on the focused output, in the
room the bars leave (never over the bar). A full-screen recording has no such
place: the pill shows only while paused (without a bar, for the first three
seconds too). The bar shows a red dot all along (a click stops), and
Ctrl+Print, launching lite-capture again (launcher, dock) or the widget stop
too. A recorded window is followed when it moves (sway's tree once a second; a new size is fitted into
the first one with bars). When the file is saved the window comes back with
a toast, or `notify-send` announces it.

## Widget

"Recording" (`data/widgets.json`, 2x2 and 4x2): idle, the last video's
thumbnail (a tap plays it) with its length and the red record button;
recording, the state and the time with pause and stop. It reads the live
file (`$XDG_RUNTIME_DIR/lite/capture.live`, JSON written by the app on state
changes) and moves its time once a second only while recording.

## MCP server

`lite-capture --mcp` serves LiteAura's recording tools with the same names,
parameters and results: `capture_status` and `capture_recordings` (read
only), `capture_record_start` (only asks: the window opens a question and
the user confirms), `capture_stop`, `capture_marker`. The live and editor
tools are not served.

## Runtime

ffmpeg (required); `pactl` for the sound server's device names, `notify-send`
and `xdg-open` optional. `LITE_CAPTURE_ENCODER=x264` skips the VA-API probe,
`LITE_CAPTURE_DIR` records elsewhere (tests).
