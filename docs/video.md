# Video playback

Lite plays video in [lite-videos](apps.md#lite-videos) with its own small
engine: an **ffmpeg child process decodes**, Lite shows the frames on a
**Wayland subsurface** and plays the sound through
[lite-audio](../audio/README.md). This page says why, how it works, what it
costs on each machine and how YouTube fits in.

## The choice

The engine has to run on the netbook (Atom N2600, no usable GPU decoding,
pixman compositing, 1024x600) and use the GPU where there is one (VA-API on
the Mac's Intel and AMD GPUs), on every distribution, from one build
([building.md](building.md): static musl binaries).

| Option | For | Against |
|---|---|---|
| libmpv in the process | best player there is; VA-API, subtitles, every format | a C library with a hundred dependencies: no static musl build; a `dlopen` of the system's libmpv from a static musl binary does not work (no dynamic loader in it); its render API wants OpenGL or its own software renderer, both a copy into our buffer |
| mpv as a child with `--wid` | zero code | `--wid` is X11 only; on Wayland mpv opens its own toplevel, which sway places as a separate window (no embedding, no Lite controls) |
| GStreamer | pipelines, VA-API | same dynamic-library problem as libmpv, bigger |
| dmabuf zero-copy (VA-API surfaces exported to `linux-dmabuf`) | no copy at all on GPU machines | needs libva in the process (dynamic again) and a GPU compositor; nothing for the netbook |
| **ffmpeg as a child, raw frames over a pipe** | ffmpeg is a runtime tool every distribution packages (Alpine, Debian, Fedora, Arch), already a dependency of Videos (thumbnails, ffprobe); all its formats and codecs; VA-API with one flag; the Lite binary stays static | one copy of each frame through a pipe; colour conversion on the CPU |

The last one is the lightest thing that works everywhere: the binary stays
static and distribution-agnostic, the only runtime dependency is the
`ffmpeg` package (declared by the lite-videos package on every distribution),
and nothing has to be linked against the system's C libraries.

dmabuf zero-copy stays the future step for GPU machines (it needs libva in
the process); the subsurface design below is already the one it would use.

## How it works

```
file / URL ──▶ ffmpeg ──stdout: bgr0 frames──▶ engine thread ──▶ wl_shm buffer ──▶ picture subsurface (wp_viewporter scales)
                  └──fd 3: s16le stereo PCM──▶ audio thread ──▶ lite_audio::sink (the clock)
window (lite-ui) ──▶ controls, subtitles, menus ──▶ overlay subsurface (painted only when they change)
```

- **ffmpeg** (`video/src/lib.rs`, the lite-video crate) decodes to `bgr0` (XRGB8888,
  what `wl_shm` shows with no conversion) at a size that fits the window in
  device pixels (never larger than the source, even sides), at a constant
  frame rate (above 30 fps on the minimal tier, 60 elsewhere, the rate is
  halved), and to 16-bit stereo PCM at the sound card's rate on fd 3. Speed
  changes go through `atempo` (chained outside 0.5 to 2). One child per
  playback; a seek or a speed change starts a new one at the new place.
- **VA-API**: with a render node in `/dev/dri` ffmpeg is started with
  `-hwaccel vaapi -hwaccel_device /dev/dri/renderD…`; when the hardware
  cannot decode the stream ffmpeg falls back to software by itself, and when
  the child fails at once the engine starts it again in software.
  `LITE_VIDEOS_HWDEC=0` turns hardware decoding off.
- **The picture** (`lite_ui::video`, a new lite-ui module): a desynchronised
  `wl_subsurface` of the window. The engine thread reads each frame straight
  into a free shared-memory buffer (no copy on our side), waits until the
  audio clock reaches its time, and commits it. `wp_viewporter` scales it to
  its place: free on a GPU compositor, one pass by pixman on the netbook,
  cheaper than scaling in ffmpeg and copying the result. A playing video
  never repaints the window.
- **Sync**: the audio clock is what the sound card has played (frames written
  minus the sink's delay); without sound the wall clock. A frame later than
  40 ms is dropped, so the picture keeps up with the sound on a slow machine.
  Frames the compositor has not asked for (the window hidden) are dropped too.
- **The overlay**: a second subsurface, a lite-ui `Surface` above the
  picture, with the full-screen bar, the subtitles and the player menus.
  It is painted only when they change and unmapped when empty.
- **The floating player** (`apps/videos/src/mini.rs`): the same picture subsurface at a
  corner of the window, over a card the window paints. The decoder is not started again;
  the page under it scrolls by moving its pixels (`slide::fixed`). The subsurface lies
  over whatever the window paints, so it is taken away while a menu or a dialog reaches
  the box; the sound goes on.
- **Pause** stops reading: ffmpeg blocks on its full pipes, the sink pauses,
  nothing runs. Zero CPU while paused.
- **Subtitles**: SRT and WebVTT beside the file (`film.srt`, `film.it.srt`,
  `film.eng.vtt`), text tracks inside the file (extracted with ffmpeg),
  YouTube captions and Discover captions (WebVTT over HTTPS); parsed in
  `lite-videos-core::subs`, drawn by lite-ui on the overlay.
- Every container and codec ffmpeg reads plays as it is: Matroska, AVI,
  HEVC, MPEG-4 Part 2, AC-3, DTS. LiteAura's conversion step (its browser
  engine could not play those) is gone.

## YouTube

LiteAura's YouTube plugin played in YouTube's embed player inside its
browser engine. Lite has no browser engine in Videos, so:

- Search, the home shelves, topics and "up next" use the same keyless code
  as LiteAura (`lite-videos-core::discover::youtube`, `youtube_suggest`).
- Playback goes through **yt-dlp** (`lite-videos-core::ytdlp`), which gives
  the stream URLs (video and audio, up to 480p on the minimal tier, 1080p
  elsewhere, H.264 first) and the captions; the engine plays them like a
  file, with the HTTP headers yt-dlp asks for.
- yt-dlp's licence is The Unlicense (public domain): it can be downloaded
  and run by Lite freely. It changes often (YouTube changes), so Lite never
  packages it: the app looks for `LITE_YTDLP`, then its own copy
  (`~/.local/share/lite/videos/bin/yt-dlp`), then the system's on `PATH`.
  The first YouTube video played downloads Lite's own copy (the player says
  so) from yt-dlp's latest GitHub release, checked against the release's `SHA2-256SUMS`: the zipapp when
  Python 3.9 or newer is there (3 MB), else the standalone build for glibc
  or musl. Settings › YouTube does it too, and updates it (`yt-dlp -U`).
- When yt-dlp fails or gives 360p only, it is asked once more with the
  system's Node.js (22 or newer) or QuickJS, after updating Lite's own copy
  if that is older than a day.
- YouTube refuses an address now and then (403), and an address grows old in
  a long pause: the player asks for new ones once and goes on from there.

## Measurements

CPU is in % of one core, for lite-videos and its ffmpeg together, sampled from
`/proc` over 20 to 30 s of playback. The frame counts come from the state
file (`frames.shown`, `frames.dropped`). The sound sink was `LITE_AUDIO=null`:
ffmpeg decodes the AAC track and the sink takes it at the real pace, so the
audio clock is the real one, but nothing goes to a sound card. The
compositor was a private headless sway (pixman). Release builds.

| Machine | Clip | Decode | CPU | Frames |
|---|---|---|---|---|
| netbook (Atom N2600, Alpine, bonnell build) | 854x480 H.264 30 fps, AAC | software | 110 to 125% (ffmpeg 90 to 105, lite-videos about 18) | real time: 8 dropped of 758, all in the first second |
| laptop (i9-9980HK) | 854x480 H.264 30 fps | software | 28 to 39% (ffmpeg about 22, lite-videos about 6) | 4 dropped of 758 |
| laptop | 854x480 H.264 30 fps | VA-API (Intel UHD 630) | about 40% | 10 dropped of 612 |

Other numbers:

- Paused: 0 CPU (netbook, 10 s).
- Memory on the netbook while playing: lite-videos 55 MB RSS, ffmpeg 97 MB.
- Time to the first frame on the netbook, starting `lite-videos FILE`
  (traced with `LITE_VIDEOS_TRACE=1`). Cold means the page cache was
  dropped first:

  | Start | Before | After |
  |---|---|---|
  | cold, new file | 11.6 s | 5.6 s |
  | warm, new file | 7.5 s | 1.4 s |
  | warm, file already in the library | 7.2 s | 0.9 s |

  Before, the file waited behind the home's network jobs (YouTube shelves,
  Discover) on the one worker thread. Now opening files and scanning run on
  threads of their own, a Discover video to play goes to the front of the
  queue, and the first scan of an empty library waits for the files given
  on the command line, so it cannot race their entries. What is left of a
  cold start: the window takes 1.2 s; `ffprobe` of the new file takes
  3.5 s, most of it reading ffmpeg's shared libraries from the disk; the
  player's own probe takes 0.3 s; ffmpeg's start to its first frame takes
  0.5 s.
- Laptop, 1080p H.264, 150 frames, decode only: 4.5 s user time in
  software, 0.18 s with VA-API. VA-API with the download and the `bgr0`
  conversion: 1.4 s, with 298 frames shown and 2 dropped in playback.

With VA-API, decoding costs almost nothing. What remains is the NV12 to
`bgr0` conversion on the CPU (`swscale`, about 25 ms a 1080p frame on one
core). The Mac's driver does not support `scale_vaapi`, so that conversion
cannot move to the GPU. At 480p the conversion and the download cost about
as much as decoding in software. dmabuf zero-copy is what would remove
that cost.

## Files

- `video/src/lib.rs` (lite-video): the ffmpeg child, the A/V clock, frame
  pacing. Videos and the preview of Files (`apps/files/src/look`) play with it.
  Two seconds after the last playback its thread sleeps until it is told
  something: no wake-ups.
- `apps/videos/src/player.rs`: the player page, its controls and menus.
- `ui/src/video.rs`: `VideoView` (the picture and overlay subsurfaces),
  `FrameTarget`, `fit`.
- `apps/videos/core/src/ytdlp.rs`, `subs.rs`.
