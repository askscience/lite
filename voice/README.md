# lite-voice

Lite's voice: speech to text and text to speech, offline on every machine
from the netbook up, remote when a service is set up. One static musl
binary, the same on every distribution: Vosk and eSpeak NG are linked
into it, nothing is loaded from the system.

| Direction | Offline | Remote |
|---|---|---|
| speech to text | **Vosk** (Kaldi), one model per language, downloaded on demand | OpenAI-compatible `POST /audio/transcriptions` |
| text to speech | **eSpeak NG**, every Lite language, always there | OpenAI-compatible `POST /audio/speech` |

Which engine runs depends on the machine's tier (`lite-hw`) and the
settings; the tier matrix and the plan for Piper, Whisper and GPU engines
are in [docs/voice.md](../docs/voice.md).

## Modules

| Module | What it does |
|---|---|
| `plan` | engine order by tier and settings |
| `engine` | `Voice`: listen once, transcribe a file, speak; the model kept loaded and freed when idle |
| `vosk`, `espeak` | the C APIs, linked statically (`offline` feature); `offline` has stand-ins without it |
| `remote` | the OpenAI-compatible requests, on a saved setup of Settings › Assistant |
| `models` | Vosk models: download, SHA-256 check, unzip, remove |
| `lang` | Lite's 26 languages, their models (URL, size, SHA-256) and eSpeak NG voices |
| `vad` | energy voice activity detection and endpointing |
| `text` | Markdown made speakable, cut into sentences |
| `config` | `~/.config/lite/voice.json` |
| `client` | the daemon's messages, for other apps (`listen`, `speak`, `stop`, `status`, `download`, `remove`, `reload`, `Reply`) |
| `status` | what Settings › Voice shows (computed by the daemon, read from its file by the page) |

Features: `engine` (default) builds the engines and the daemon; an app
that only talks to the daemon (the chat, Settings) uses
`default-features = false` and gets `client`, `config`, `lang`, `paths` and
`status`'s types: no audio, HTTP or engine code in its binary. `offline`
adds Vosk and eSpeak NG (below).

Recording and playback are lite-audio's (`capture`, `sink`): the kernel's
ALSA interface, a sound server's recorder or player through a pipe, or a
file.

## The command

```sh
lite-voice listen --once [--source SPEC]   # listen once, print the words
lite-voice transcribe FILE [--stats]       # the words in a sound file (time, peak RSS)
lite-voice say TEXT [--out SPEC]           # speak
lite-voice tier [--json]                   # this machine and the engines it gets
lite-voice models                          # languages, models, what is downloaded
lite-voice download LANG [small|large]     # download a model
lite-voice remove LANG [small|large]
```

`SPEC` is a lite-audio source or sink: `auto`, `alsa:hw:0,0`, `pipe`,
`pipe:COMMAND`, `file:PATH`, `file-fast:PATH`, `null` (also `LITE_AUDIO_IN`
and `LITE_AUDIO`). Tests never use the real microphone or speakers:

```sh
lite-voice listen --once --source file:/var/tmp/voicetest/k1.wav
lite-voice say "Buongiorno" --out file-fast:/tmp/say.wav
```

## The daemon

`lite-voice --daemon` listens on `$XDG_RUNTIME_DIR/lite/lite-voice.sock`;
`lite_voice::client` starts it on the first request. Requests and answers
are in [docs/messages.md](../docs/messages.md#lite-voice). One job at a
time; speaking gives way to listening. Idle it holds no model and no
device; the model is freed after 60 s on a minimal machine (5 minutes on
mid, 10 on strong) and the daemon leaves after 3 minutes (10) without a
request. `$XDG_RUNTIME_DIR/lite/voice.json` says what it does.

## Building the offline engines

Vosk is C++ (vosk-api, Kaldi, OpenFst) on OpenBLAS and CLAPACK; eSpeak NG
is C. A static musl binary cannot `dlopen`, so they are compiled once on
Alpine (musl) into static archives and linked in:

```sh
# On a laptop: an Alpine root with the compilers (once), then the build (~25 min on 16 threads).
R=~/.cache/lite-voice/alpine   # an alpine-minirootfs, see docs/packaging.md
unshare --user --map-root-user --map-auto --mount --fork sh -c \
  "/usr/sbin/chroot $R /sbin/apk add build-base cmake autoconf automake libtool linux-headers bash perl python3 curl zstd tar coreutils"
cp voice/native/build.sh $R/build.sh
unshare --user --map-root-user --map-auto --mount --pid --fork --mount-proc=$R/proc \
  /usr/sbin/chroot $R sh /build.sh /work /out
# The result: $R/out (lib/, include/, share/espeak-ng-data, VERSION) and
# $R/lite-voice-native-1-x86_64-musl.tar.zst with its .sha256.
mkdir -p ~/.cache/lite-voice-native && cp -r $R/out ~/.cache/lite-voice-native/1-x86_64-musl

cargo build --release --target x86_64-unknown-linux-musl -p lite-voice --features offline
```

`build.rs` links `lib/liblitevoice.a` (every engine object in one archive),
`libstdc++.a` and `libgcc.a` from `LITE_VOICE_NATIVE`, else
`~/.cache/lite-voice-native/1-<arch>-musl`. Without the `offline` feature
the binary builds anywhere and uses remote engines only (`lite-voice tier`
says so). In CI the `voice-native` job builds the archive once per
`NATIVE_VERSION` and keeps it as a release asset ([docs/packaging.md](../docs/packaging.md)).

What `build.sh` pins and how:

| Source | Version | Built |
|---|---|---|
| vosk-api | v0.3.50 | its six C++ files, `-O3 -march=bonnell` |
| Kaldi (alphacep, `vosk` branch) | bc5baf1 | `online2` and `rnnlm` and what they need, static, `-O3 -march=bonnell`, no CUDA |
| OpenFst (alphacep) | 18e94e6 | static, far, ngram and lookahead FSTs |
| OpenBLAS | 0.3.30 | BLAS only, one thread, `DYNAMIC_ARCH` for Core 2, Atom, Nehalem, Sandy Bridge, Haswell, Zen, Skylake-X, Cooper Lake |
| CLAPACK (alphacep) | 3.2.1 | LAPACK in C (f2c), calling OpenBLAS |
| eSpeak NG | 1.52.0 | static, Klatt on, no MBROLA, sonic, pcaudio or speech-player; data for Lite's 26 languages |

The objects target the Atom N2600 (SSSE3, no SSE4.1): every x86-64 CPU
runs them. OpenBLAS picks its kernels at run time, so a laptop with AVX2
still gets its fast matrix code.

## Files

| Path | What |
|---|---|
| `~/.config/lite/voice.json` | settings (Settings › Voice writes it): engines, language, model size, remote setups (by id), speed, pitch, wait, unload time, when the chat reads replies aloud |
| `~/.local/share/lite/voice/vosk/<model>/` | downloaded models (`LITE_VOICE_DIR` moves the folder) |
| `<prefix>/share/lite/voice/espeak-ng-data/` | eSpeak NG's data (`LITE_VOICE_ESPEAK_DATA` overrides) |
| `$XDG_RUNTIME_DIR/lite/lite-voice.sock`, `voice.json`, `voice-status.json` | the daemon's socket, its state, the status for Settings |

## Not done

- Preload on the AI button's press (the request exists; the dock does not
  send it yet).
- Wake word, conversation mode, barge-in.
- Piper, Whisper and GPU engines: designed in [docs/voice.md](../docs/voice.md).
