# lite-voice

Lite's voice: speech to text and text to speech, offline on every machine
from the netbook up, remote when a service is set up. One static musl
binary, the same on every distribution: Vosk and eSpeak NG are linked
into it, nothing is loaded from the system.

| Direction | Offline | Remote |
|---|---|---|
| speech to text | **Vosk** (Kaldi), one model per language, downloaded on demand | OpenAI-compatible `POST /audio/transcriptions` |
| text to speech | **eSpeak NG**, every Lite language, always there; **Piper** voices on demand (the `lite-voice-piper` helper); **Qwen3-TTS** when chosen and downloaded | OpenAI-compatible `POST /audio/speech` |

Which engine runs depends on the machine's tier (`lite-hw`) and the
settings; the tier matrix and the plan for Piper, Whisper and GPU engines
are in [docs/voice.md](../docs/voice.md).

## Modules

| Module | What it does |
|---|---|
| `plan` | engine order by tier and settings |
| `engine` | `Voice`: listen once, transcribe a file, speak; the model kept loaded and freed when idle |
| `vosk`, `espeak` | the C APIs, linked statically (`offline` feature); `offline` has stand-ins without it; `espeak` also phonemizes for Piper |
| `whisper` | Faster Whisper: models pinned by SHA-256, download, the helper process, the words while one speaks |
| `piper`, `piper_voices` | Piper: voices pinned by SHA-256, download, phonemes to ids, the helper process |
| `qwen` | Qwen3-TTS: the `tts-server` process, its requests, the guards against speech that does not end |
| `remote` | the OpenAI-compatible requests, on a saved setup of Settings › Assistant |
| `models` | Vosk models: download, SHA-256 check, unzip, remove |
| `lang` | Lite's 26 languages, their models (URL, size, SHA-256) and eSpeak NG voices |
| `vad` | energy voice activity detection and endpointing |
| `wake` | a greeting and a name in what was heard, by how they sound |
| `wave` | the shape of a sound, for who draws it |
| `text` | Markdown made speakable, cut into sentences |
| `config` | `~/.config/lite/voice.json` |
| `client` | the daemon's messages, for other apps (`listen`, `hear`, `wake`, `speak`, `say`, `stop`, `status`, `download`, `remove`, `reload`, `Reply`) |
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
lite-voice listen --once --name Laura      # wait for "hey Laura", print the request
lite-voice transcribe FILE [--stats]       # the words in a sound file (time, peak RSS)
lite-voice transcribe FILE --words [--lang LANG]   # a ["word", start, end] a line, for Capture
lite-voice say TEXT [--out SPEC]           # speak
lite-voice tier [--json]                   # this machine and the engines it gets
lite-voice models                          # languages, models, what is downloaded
lite-voice download LANG [small|large]     # download a model
lite-voice remove LANG [small|large]
lite-voice voices [LANG]                   # Piper's voices and how they suit this machine
lite-voice download piper VOICE            # a Piper voice (the engine too the first time)
lite-voice remove piper VOICE
lite-voice download whisper tiny|small   # a model of Faster Whisper (the engine too the first time)
lite-voice remove whisper tiny|small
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
request, unless it waits for a name (`wake`): then it stays, with the microphone open. `$XDG_RUNTIME_DIR/lite/voice.json` says what it does.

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

## Building Piper's helper

`lite-voice-piper` is ONNX Runtime (CPU, standard operators) and
`native/piper/lite-voice-piper.c`, static musl, built in the same kind of
Alpine root (about 35 minutes on 16 threads, 1.1 GB of build tree; ONNX
Runtime's memory planner is patched, `native/piper/ort-planner.patch`):

```sh
unshare --user --map-root-user --map-auto --mount --fork sh -c \
  "/usr/sbin/chroot $R /sbin/apk add build-base cmake samurai python3 linux-headers patch curl zip"
mkdir -p $R/src && cp -r voice/native/piper.sh voice/native/piper $R/src/
unshare --user --map-root-user --map-auto --mount --pid --fork --mount-proc=$R/proc \
  /usr/sbin/chroot $R sh /src/piper.sh /work /out
# $R/out/lite-voice-piper, and $R/lite-voice-piper-<PIPER_VERSION>-x86_64-musl.zip with its .sha256:
# its size and SHA-256 are pinned in src/piper.rs (HELPER_ZIP_SIZE, HELPER_ZIP_SHA256).
```

The helper's own options, for measuring: `--times` (each step's time on
stderr), `--verbose` (ONNX Runtime's log), `--level all|extended|basic|none`,
`--no-prepack`, `--no-arena`; `--optimize MODEL.onnx OUT.ort` writes the
optimized graph lite-voice keeps beside each voice.

The voices' pins come from `python3 -I native/piper-voices.py` (writes
`src/piper_voices.rs`).

## Building Qwen3-TTS's engine

`tts-server` of qwentts.cpp for glibc and for musl, built by
`native/qwen-tts.sh` in a container, only on GitHub: a commit message with
`[build: qwen-tts]` on a work branch (`.github/workflows/check.yml`). The job
then tries each archive on Debian, Fedora and Alpine without a model
(`native/qwen-tts/check.sh`: the libraries it asks for, its errors, the
devices it finds) and leaves `qwen-tts-gnu` and `qwen-tts-musl` as artifacts.
To publish a new one, raise `QWEN_TTS_VERSION`, put names, sizes and SHA-256
in `ai/src/qwen_tts.rs`, and attach both archives and `LICENSE-qwen-tts.txt`
to the release `qwen-tts-<QWEN_TTS_VERSION>`: `publish.yml` checks them
against the pins and serves them at
`https://askscience.github.io/lite-packages/voice/`, beside Piper's helper.
The licences of what is inside are in the archive too (`engine/licenses/`).

## Files

| Path | What |
|---|---|
| `~/.config/lite/voice.json` | settings (Settings › Voice writes it): engines, language, model size, remote setups (by id), speed, pitch, wait, unload time, when the chat reads replies aloud |
| `~/.local/share/lite/voice/vosk/<model>/` | downloaded models (`LITE_VOICE_DIR` moves the folder) |
| `~/.local/share/lite/voice/piper/<voice>/` | downloaded Piper voices (`.onnx`, `.onnx.json`) and their graph optimized for this machine (`.ort`, `.ort-stamp`) |
| `~/.local/share/lite/voice/bin/lite-voice-piper-2/` | Piper's helper when no package installed it (`<prefix>/lib/lite/lite-voice-piper`, `LITE_VOICE_PIPER`) |
| `<prefix>/share/lite/voice/espeak-ng-data/` | eSpeak NG's data (`LITE_VOICE_ESPEAK_DATA` overrides) |
| `$XDG_RUNTIME_DIR/lite/lite-voice.sock`, `voice.json`, `voice-status.json` | the daemon's socket, its state, the status for Settings |

## Not done

- Preload on a press on the assistant's dots (the request exists; the dock does not
  send it yet).
- Wake word, conversation mode, barge-in.
- Whisper, and GPU engines of Lite's own: designed in [docs/voice.md](../docs/voice.md).
