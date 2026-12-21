# lite-audio

Sound for Lite's apps, in Rust from the file to the card. Used by Music's
player (`lite-music --player`) and, through it, by Feeds' podcasts. Any app
can use the engine directly (`lite_audio::Engine`).

| Module | What it does |
|---|---|
| `decode` | symphonia 0.5: MP3, FLAC, Ogg Vorbis, AAC (ADTS, MP4/M4A), ALAC, WAV, into 16-bit stereo |
| `sink` | where the sound goes: ALSA through the kernel interface, a sound server's player through a pipe, a null or WAV sink |
| `stream`, `http` | HTTP and HTTPS sources (rustls): radio (Icecast, Shoutcast, M3U and PLS playlists) and podcasts, a bounded buffer, in-stream titles, reconnects |
| `player` | the engine: a decoding thread, gapless changes, seek, pause, volume, events on a pipe |
| `resample` | linear resampling, only when the card refuses the track's rate |
| `tone` | test signals written as WAV files |

## Choosing the output: why no libasound

The netbook runs one static musl binary per app (`x86_64-unknown-linux-musl`,
`target-cpu=bonnell`). alsa-lib (and so the `alsa` and `cpal` crates) cannot
be linked statically in a useful way: it loads its configuration and plugins
(`dmix`, `plug`, the PipeWire and Pulse plugins) with `dlopen`, and a static
musl binary cannot `dlopen`. The options were:

| Option | Verdict |
|---|---|
| Link alsa-lib dynamically | Breaks the static build: every Lite binary would need the system's musl or glibc libasound |
| `dlopen` libasound at run time | Not possible from a static musl binary |
| PipeWire or Pulse protocol over their socket | The Lite session runs no sound server; a lot of protocol for a fallback |
| **ALSA's kernel interface** (`/dev/snd/pcmC*D*p` and its ioctls) | **Chosen**: no library, under 500 lines, the same calls alsa-lib's `hw` plugin makes |

`sink::alsa` opens the PCM device, negotiates the hardware parameters with
ranges (16 or 32-bit, stereo, the track's rate when the card takes it, a
buffer of about 500 ms in four periods: the CPU wakes about eight times a
second), writes with
`SNDRV_PCM_IOCTL_WRITEI_FRAMES`, pauses with the hardware pause when the card
has one, and reads the delay for the position heard. What it gives up is what
alsa-lib adds on top: no `dmix` (one program has the card at a time) and no
`plug` conversions (the engine converts and resamples itself). The structures
follow `include/uapi/sound/asound.h` for 64-bit Linux, and the tests check
their sizes.

Opening `/dev/snd` needs the user in the `audio` group (docs/install.md).
When a sound server owns the card (a desktop with PipeWire, like the
development laptop), `open` fails with `Busy`; the engine then uses the pipe
sink: `pw-cat`, `pacat` or `aplay` reading raw PCM on stdin.

`LITE_AUDIO` (or `sink = ...` in `~/.config/lite/audio.conf`) picks the sink:

| Value | Sink |
|---|---|
| `auto` (default) | a sound server's socket in `$XDG_RUNTIME_DIR` picks `pipe`, else `alsa` on the first card, else `pipe` |
| `alsa`, `alsa:hw:1,0` | the kernel interface, first card or the one named |
| `pipe`, `pipe:<command>` | a player reading stdin |
| `null` | nothing heard, played at the real pace (tests) |
| `file:<path>`, `file-fast:<path>` | a WAV file, at the real pace or as fast as decoded (tests) |

## The microphone

`lite_audio::capture` records through the same kernel interface
(`SNDRV_PCM_IOCTL_READI_FRAMES` on `pcmC<card>D<dev>c`), in the card's own
format (16 or 32 bits, its smallest channel count, the asked rate or the
nearest it offers), and converts to mono 16-bit at the asked rate (averaging
when it lowers the rate). lite-voice asks for 16 kHz. `LITE_AUDIO_IN` (or
`source = ...` in `~/.config/lite/audio.conf`) picks the source:

| Value | Source |
|---|---|
| `auto` (default) | a sound server's recorder when one runs, else `alsa` on the first card with a capture device, else a recorder |
| `alsa`, `alsa:hw:1,0` | the kernel interface, first capture device or the one named |
| `pipe`, `pipe:<command>` | a recorder writing raw mono s16 on stdout: `pw-record`, `parec` or `arecord` by default |
| `null` | silence at the real pace (tests) |
| `file:<path>`, `file-fast:<path>` | any file the decoder reads, at the real pace or as fast as decoded (tests) |

## The engine

- One thread decodes and writes to the sink; opening a file or connecting to
  a stream happens on a short-lived thread, so a slow server never blocks the
  controls.
- **Gapless**: the next item is opened 15 s before the current one ends and
  its frames follow in the same sink when both have the same rate.
- **Position** is the frames written minus the sink's delay: never ahead of
  the sound.
- **Pause** uses the sink's pause; after 30 s paused the device is released
  and resuming opens it again at the position heard.
- **Volume** is applied while converting to 16 bits, heard after the sink's
  buffer (about 0.5 s).
- **Events** (`Started`, `Ended`, `Title`, `Error`, ...) wake the owner through
  a pipe a `poll` loop waits on; nothing is sent while nothing changes.
- **Streams** keep a 512 KB ring buffer (about 30 s of a 128 kbit/s station),
  take the ICY titles out, follow M3U and PLS playlists and reconnect (a live
  stream from now, a file with a `Range` from where it stopped).

## Numbers

Laptop (i9-9980HK), 20 s of playback, CPU of the whole process as a share of
one core (`examples/cpu.rs`; with `alsa:` and volume 0 the whole path runs and
only zeros reach the card):

| | MP3 320 kbit/s | FLAC 44.1/16 | Ogg Vorbis | AAC (M4A) |
|---|---|---|---|---|
| glibc build, ALSA `hw` | 0.32 % | 0.18 % | 0.60 % | 0.51 % |
| musl `target-cpu=bonnell` build, ALSA `hw` | 0.56 % | 0.34 % | | |

`perf stat` counts about 11.6 million instructions per second of MP3 at IPC
2.06. The Atom N2600 runs about 0.6 to 0.8 instructions per cycle at 1.6 GHz,
so the netbook should spend 1 to 3 % of a core on an MP3 (FLAC less), the
decoder on its own thread at normal priority. The static musl probe is
437 KB and plays through the kernel interface with no library.

## Not done

- Opus: symphonia 0.5 has no Opus decoder (an `.opus` file or stream reports
  an error).
- HLS (`.m3u8`) radio streams.
- Mixing: with the kernel interface only one program plays at a time.
- Resampling is linear (it only runs when the card refuses the rate).

## Trying it

```sh
cargo run -p lite-audio --example probe -- hw:1,3 44100  # negotiates, writes 1 s of zeros
cargo run --release -p lite-audio --example cpu -- FILE alsa: 20 0   # CPU, silent
LITE_AUDIO=null cargo test -p lite-audio
```
