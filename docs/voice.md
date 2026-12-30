# Voice

Lite listens and speaks on every machine it runs on: the netbook is the
floor, a desktop with a graphics card the ceiling, and each machine gets
the best engines it can carry. The engine is [lite-voice](../voice/README.md)
(a library and a daemon), the machine's tier comes from
[lite-hw](../hw/README.md), recording and playback from
[lite-audio](../audio/README.md).

LiteAura's voice ([docs/core/voice.md] in LiteAura) is the model: the same
endpointing values, the same engines where the hardware allows, the same
OpenAI-compatible remote endpoints. What differs is the packaging: Lite has
no browser and no Python, and every Lite binary is static musl, so engines
are linked in (Vosk, eSpeak NG) or run as helpers downloaded for the
machine that can use them (Piper below, and the upper tiers).

## Tiers

`lite-hw` reads `/proc` and `/sys` once (no library, no root) and gives
one tier (`lite-voice tier` prints it):

| Tier | Typical machine | Rule |
|---|---|---|
| minimal | the netbook: Atom N2600, 2 cores, SSSE3, 1 GB, no GPU | less than 3 GiB of RAM, or two cores or fewer without AVX |
| mid | an ordinary laptop: 2 to 4 cores, SSE4.1 or AVX, 4 to 8 GB | between |
| strong | 4+ cores with AVX2, FMA and F16C (x86-64-v3) or NEON with dot product, 8+ GiB | |
| gpu | a strong or mid machine with a discrete AMD, NVIDIA or Intel card, its driver loaded, 4+ GiB of VRAM (NVIDIA with VRAM unknown counts), 8+ GiB of RAM | |

The GPU backend a helper would load: CUDA with NVIDIA's driver, ROCm on
AMD when `/opt/rocm` is there, Vulkan otherwise (Mesa's RADV, ANV, NVK).
An integrated GPU or an APU with a small carve-out does not make the GPU
tier. `LITE_HW_TIER=minimal|mid|strong|gpu` forces a tier (tests).

## The matrix

What runs where. **Done** is in this release; *next* is designed below.

| Tier | Speech to text | Model, disk | RAM while loaded | Text to speech | RAM |
|---|---|---|---|---|---|
| minimal | remote when set up, then **Vosk small** | 40-140 MB | about 250 MB, freed after 60 s | remote when set up, then **eSpeak NG**; **Piper** x_low or low only when chosen ("slow on this machine") | about 3 MB; Piper about 220 MB |
| mid | **Faster Whisper** once a model is downloaded, else **Vosk small**, then remote | 40-140 MB | about 250 MB, freed after 5 min | **Piper** x_low to medium once a voice is downloaded, else **eSpeak NG** | 3 MB; Piper 200-300 MB, freed after 5 min |
| strong | **Faster Whisper** once a model is downloaded, else **Vosk large** once downloaded (an `lgraph` model, or the full one), else small | 100 MB-2 GB; Whisper 72-461 MB | 1-6 GB; Whisper 170-520 MB | **Piper**, every quality, once downloaded, else **eSpeak NG** | Piper 200-400 MB |
| gpu | as strong; *next*: Whisper large-v3 turbo on the card | 1.6 GB | 2-3 GB of VRAM | as strong; **Qwen3-TTS** on the card when chosen; *next*: Supertonic, Kokoro | 1-4 GB of VRAM |

Remote engines (any tier) are OpenAI-compatible endpoints chosen among
the saved setups of Settings › Assistant: OpenAI, Groq, or a server on the
LAN (faster-whisper-server, Speaches, Kokoro-FastAPI). Above the netbook a
remote engine is a fallback for listening and only on request for
speaking: local first.

### Vosk models

From alphacephei.com, pinned by URL, size and SHA-256 in
`voice/src/lang.rs`, downloaded the first time a language listens (or from
Settings, or `lite-voice download LANG [small|large]`), into
`~/.local/share/lite/voice/vosk/`.

| Language | Small (minimal, mid) | Large (strong, gpu) |
|---|---|---|
| cs | small-cs-0.4-rhasspy, 44 MB | |
| de | small-de-0.15, 44 MB | de-0.21, 1.9 GB |
| el | | el-gr-0.7, 1.0 GB (strong only) |
| en | small-en-us-0.15, 39 MB | en-us-0.22-lgraph, 125 MB |
| es | small-es-0.42, 38 MB | es-0.42, 1.4 GB |
| fr | small-fr-0.22, 40 MB | fr-0.22, 1.4 GB |
| it | small-it-0.22, 47 MB | it-0.22, 1.2 GB |
| nl | small-nl-0.22, 39 MB | nl-spraakherkenning-0.6-lgraph, 101 MB |
| pl | small-pl-0.22, 51 MB | |
| pt | small-pt-0.3, 31 MB | pt-fb-v0.1.1-pruned, 1.1 GB |
| ru | small-ru-0.22, 44 MB | ru-0.42, 1.8 GB |
| sv | small-sv-rhasspy-0.15, 289 MB | |
| uk | small-uk-v3-small, 137 MB | uk-v3-lgraph, 325 MB |

bg, da, et, fi, ga, hr, hu, lt, lv, mt, ro, sk and sl have no Vosk model:
they listen with Faster Whisper (all but ga, Irish) or through a remote
engine, and without either Lite says what to download or set up. eSpeak NG speaks all
26.

### Faster Whisper

LiteAura's more exact ear, offered beside Vosk: OpenAI's Whisper models in the
form of faster-whisper, run by its engine, CTranslate2.

**Models.** The two LiteAura has, from Systran on Hugging Face (MIT) at a
pinned revision, each file pinned by size and SHA-256 in
`voice/src/whisper.rs`: Tiny (72 MB) and Small (461 MB), one for every
language. Whisper knows all of Lite's languages but Irish. Downloaded from
Settings › Voice (or `lite-voice download whisper tiny`) into
`~/.local/share/lite/voice/whisper/<model>/`. On the netbook Tiny is offered
as slow and Small is not; on a mid machine Small is offered as slow.

**The engine: a helper.** faster-whisper itself is Python, and CTranslate2
publishes no build for musl. `lite-voice-whisper` is CTranslate2 and oneDNN
linked statically with a page of C++ (`voice/native/whisper/`), built once on
Alpine by `voice/native/whisper.sh`: the same file on every distribution, for
the processor, choosing SSE4.1, AVX, AVX2 or AVX-512 code when it runs. It is
found installed by a package (`<prefix>/lib/lite/lite-voice-whisper`, or
`LITE_VOICE_WHISPER`), else downloaded with the first model from the package
site, pinned like Piper's, and goes with the last one. The zip is an asset of
the release `whisper-helper-<version>`. It ends after the tier's idle time.

**Words while one speaks.** Whisper hears a window of thirty seconds, not a
stream. While the microphone records, a thread has what was said so far
recognized again after each half second, one request at a time with a narrow
search: the panel shows the words, and a machine that takes more than a second
and a half for one stops asking. When the speech ends the whole of it is
recognized once more with a wide search (five beams), and those are the words
that count. A longer sound (a file) is cut at the quietest moment of each
window.

**What was not said.** On silence Whisper invents the credits of films. An
answer is dropped when the model itself holds the window for no speech and is
unsure of its words (openai/whisper's thresholds), or when it is one of the
known credits; a model that falls into repeating itself is asked again
without repetitions.

**Choice.** `stt`: `auto` listens with Faster Whisper above the netbook once a
model is downloaded, `whisper` asks for it on any tier, with Vosk and the
remote engine behind it. `whisper_model` names the model; empty: the best one
downloaded that runs well.

### Piper voices

Piper is the neural voice made for the Raspberry Pi: VITS models in ONNX
format, trained on eSpeak NG's phonemes. Lite offers it beside eSpeak NG,
never instead of it: eSpeak NG still speaks every language, is the
fallback for any sentence Piper fails on, and stays the default on the
netbook.

**Voices.** From the official source, rhasspy/piper-voices on Hugging
Face, at one pinned revision; each `.onnx` and `.onnx.json` pinned by size
and SHA-256 in `voice/src/piper_voices.rs` (written by
`voice/native/piper-voices.py`, which reads the Hugging Face API: the
model's hash is its Git LFS object id). Downloaded on demand into
`~/.local/share/lite/voice/piper/<voice>/`, checked while the bytes
arrive, moved into place only whole. Never in a package. 59 voices for 23
of the 26 languages (ga, hr and mt have none, lt's voices use their own
phonemizer and are left out), a few per language across the qualities:

| Quality | Sound | Model | Offered on |
|---|---|---|---|
| x_low | 16 kHz | about 20 MB | every tier (minimal: with "slow on this machine") |
| low | 16 kHz | about 60 MB | every tier (minimal: with the note) |
| medium | 22 kHz | about 60 MB | mid and up |
| high | 22 kHz | about 110 MB | strong and GPU |

Italian: `it_IT-riccardo-x_low`, `it_IT-paola-medium`,
`it_IT-serena-medium`, `it_IT-serena-high` (`lite-voice voices it` lists
any language's).

**The engine: why a helper.** Piper needs ONNX Runtime and eSpeak NG's
phonemes. The routes weighed:

- *The official piper binaries* (rhasspy/piper releases): glibc, with
  their own shared ONNX Runtime and a patched eSpeak NG. They do not start
  on musl (Alpine, the netbook) and the project is archived; its successor
  (piper1-gpl) is Python. Not distribution-agnostic.
- *ONNX Runtime linked into lite-voice*: one binary, but every machine
  would carry about 15 MB of runtime that most never use, and the
  runtime's memory would stay in the daemon.
- *A pure Rust ONNX engine* (tract): no C++, but slower than ONNX
  Runtime's MLAS kernels, and on the netbook Piper x_low is already at
  real time.
- **Chosen: `lite-voice-piper`**, ONNX Runtime 1.24.4 (CPU only, standard
  operators only: no contrib, ML, sparse or float8 kernels) linked
  statically with a page of C (`voice/native/piper/lite-voice-piper.c`),
  built once on Alpine by `voice/native/piper.sh`: a static musl binary,
  the same on every distribution, `-march=bonnell` with MLAS choosing
  SSE4.1, AVX, AVX2 or AVX-512 kernels at run time. Phonemes are
  lite-voice's job (it already links eSpeak NG), so the helper is only the
  model. It is found installed by a package (`<prefix>/lib/lite/lite-voice-piper`,
  or `LITE_VOICE_PIPER`), else downloaded with the first voice from
  `https://askscience.github.io/lite-packages/voice/lite-voice-piper-2-x86_64-musl.zip`,
  pinned by size and SHA-256 in `voice/src/piper.rs`, into
  `~/.local/share/lite/voice/bin/lite-voice-piper-2/`; it goes away with
  the last voice. A helper of an older version that is still on disk keeps
  speaking (slower to load) until lite-voice fetches the current one in
  the background, the first time a voice loads with it; the old one is
  then deleted. Other architectures: Piper only with a packaged helper.
  The zip is an asset of the private release `piper-helper-<version>`; the
  publish job checks it against the pin and puts it on the package site at
  every release, with ONNX Runtime's license files. After a rebuild: raise
  `PIPER_VERSION`, make that release, update the pins.

**Phonemes to ids** (`piper::ids`, piper-phonemize's rules): eSpeak NG's
`espeak_TextToPhonemes` in IPA mode, clause by clause; the punctuation that
ended each clause is read from the text it consumed (upstream eSpeak NG
has no `espeak_TextToPhonemesWithTerminator`, Piper's patch); the
phonemes decomposed (NFD), one code point each, through the voice's
`phoneme_id_map`; `^` and the pad first, the pad after every symbol, `$`
last; `.`, `?` and `!` end a sentence, `,`, `:` and `;` are kept with a
space after. Each sentence is one run of the model; the sound is scaled
like Piper's (the loudest sample at full scale) and followed by the
voice's `sentence_silence` (0.2 s).

**A load in about a second.** Loading a voice took 20 s on the netbook:
0.6 s to read the model, 2.3 s of graph optimization and 16.9 s in ONNX
Runtime's memory planner, which for every buffer it placed walked the
list of free buffers (thousands, with Piper's dynamic shapes) and parsed
each one's type from its text to compare element sizes.
`voice/native/piper/ort-planner.patch` gives each buffer a size
signature (element size, rank, dimensions) computed once and compared
first, and caches the element size per type: the same plan (the sound is
bit for bit the same), 16.9 s down to 0.15 s. The optimization is then
done once, right after the download (the last tenth of its progress):
`lite-voice-piper --optimize` writes the optimized graph in ONNX
Runtime's format beside the model (`<voice>.ort`, about as large as the
model, with `.ort-stamp` naming the helper and the CPU it was made for,
since at the "all" level the graph is fitted to the CPU). Later starts
load it with the optimizer off and the weights read in place from the
mapped file: 1.0 s on the netbook. A voice downloaded before this, or
whose `.ort` is stale (another helper or CPU) or fails to load, starts
from its `.onnx` (3 s) and is optimized again in the background at the
lowest priority.

**Light when unused.** Nothing of Piper is loaded until the first
sentence it speaks: then lite-voice starts the helper with the voice
(`--threads` every logical processor up to four: on the netbook's two
hyper-threaded cores four threads synthesize at 0.79 times real time,
two at 1.11; ONNX Runtime's memory arena on, since without it the
netbook saves 11 MB and loses 10 % of speed, and the laptop's musl
malloc made it ten times slower) and keeps it for the tier's idle time (60 s, 5 min,
10 min), then ends the process, which gives all its memory back. ONNX
Runtime's threads do not spin: waiting costs no CPU. `preload` starts it
ahead when Piper speaks first. Two voices never run together. Streaming
is the same as eSpeak NG's: synthesis runs a sentence ahead of playback,
so speech starts after the first sentence. A stop is seen between
sentences (a sentence in the model is not interrupted).

**Choice.** `tts`: `auto` speaks with Piper above the netbook once a voice
of the language is downloaded; `piper` asks for it on any tier; `espeak`
never uses it. `piper_voice` names the voice; empty, or a voice of another
language, means the best downloaded one the tier runs well.

## Listening once

1. The microphone opens at once (lite-audio's capture: the kernel's ALSA
   device in the Lite session, a sound server's recorder elsewhere) and
   records on its own thread at 16 kHz mono; the card's rate and channels
   are converted on the way.
2. Meanwhile the model loads (about 5 s on the netbook, under a second on a
   laptop) or, the first time, downloads with progress. Nothing said is
   lost: frames wait in a queue.
3. The endpointer (LiteAura's values): a 30 ms frame is speech above an RMS
   of 0.012 of full scale and above 2.5 times the room's noise floor;
   90 ms of speech starts the utterance with the 400 ms before it; 900 ms
   of silence ends it; nothing for the wait (8 s, 3 to 30 in the settings)
   ends with nothing; 30 s ends anyway.
4. Vosk hears the words as they come (partial words go out about three
   times a second); a remote engine gets the utterance as a WAV at the end.
   When the remote engine fails and a Vosk model is on disk, Vosk takes the
   same recording.

Before speech starts nothing is decoded: waiting costs only the RMS of each
frame.

## Waiting for its name

In the experimental session ([thread.md](thread.md)) the microphone waits for
"hey" and the assistant's name, the one the user gave it. It is on until
Settings › Voice, Wake word turns it off (`wake_word`).

1. A quiet room costs the loudness of each frame: 0.6% of a core on an i3-4130.
   Only what is above 200 Hz counts, since most of what a laptop's own microphone
   hears is its fan and its disk. The room's noise is remembered from one utterance
   to the next, and what goes on for 30 seconds is taken for the room.
2. When somebody speaks, the language's small Vosk model listens, whatever
   engine is chosen. It loads on the first word (about 170 MB) and leaves
   memory with the tier's rule. The first time it is downloaded (about 40 MB).
3. `wake.rs` looks for a greeting and the name in what it heard, by how they
   sound. When that is only alike ("ehi aula" for "ehi Laura"), the same sound
   is heard again with a grammar of two: the wake words, and what was heard.
4. What follows the name is the request, in the same breath or after a pause.
   With a better engine than the small model, that engine hears it again.

Until the name nothing is kept, written or sent, and no other engine or service
hears it. While the screen is locked nobody is heard. A Bluetooth headset's own
microphone is left alone when the computer has another, since opening it lowers
the sound of the music. Where there is no sound server (ALSA alone) the
microphone is held while it waits, and other programs cannot record.

Made with eSpeak NG's voices, 8 of 11 calls woke it and none of 13 other sentences
did. A name the language's model does not know is looked for in the English one; a
usual first name works best.

## The shape of a sound

`hear` and `say` are `listen` and `speak` that also send the sound itself: a point
for every 3.75 ms, the sample furthest from silence, as tall for a soft voice as
for a loud one. Those of an answer go out when they are heard, not when they are
made. The thread draws them.

### Qwen3-TTS

The more natural voice of LiteAura, on the same engine and models. It is
experimental, never chosen by `auto`, and offered on every machine: on the
netbook class a line says that it is too heavy.

**The engine** is `tts-server` of
[qwentts.cpp](https://github.com/ServeurpersoCom/qwentts.cpp) (MIT, GGML with
Vulkan). One that is there comes first: `LITE_QWEN_TTS`, LiteAura's build
(`build/qwentts.cpp/build/tts-server` in its folder), a compiled `tts-server`
on `PATH`. Where there is none, Lite's own build comes with the model, under
one button: qwentts.cpp publishes no binaries, so `voice/native/qwen-tts.sh`
makes them on GitHub from pinned commits, with LiteAura's shader patch, and
`lite_ai::qwen_tts` pins their size and SHA-256.

| Archive | For | Asks of the system |
|---|---|---|
| `lite-qwen-tts-1-x86_64-gnu.tar.gz` (21 MB) | glibc 2.28 or later: Debian, Fedora, Ubuntu, Arch | glibc, `libstdc++.so.6`, `libgcc_s.so.1` |
| `lite-qwen-tts-1-x86_64-musl.tar.gz` (24 MB) | any musl system: Alpine, Void | musl |

Both hold one library for each generation of x86 processors, from plain
x86-64 to AMX, and pick the best at start, and one for Vulkan, which needs the
system's `libvulkan.so.1` and driver: without them, or without a card, the
processor does the work. The musl one is not a static program, which could
open neither those libraries nor the card's driver; so the card works on
Alpine too. The archive is unpacked into `~/.local/share/lite/qwen-tts/engine/`,
tried with `--help` before it takes its place, and goes with the last model.
On another processor than x86-64 the page says that the engine has to be
built.

**The models** are Qwen's CustomVoice ones (Apache 2.0) as GGUF, from
`Serveurperso/Qwen3-TTS-GGUF` at a pinned revision, 0.6B (605 MB) and 1.7B
(1.2 GB), each with the same codec (255 MB). Settings › Voice downloads them
into `~/.local/share/lite/qwen-tts/` ([ai.md](ai.md#downloads)); LiteAura's
(`data/qwen-tts-models`, `QWEN_TTS_MODELS_DIR`) are used where they are, and
only Lite's own can be deleted.

**The process.** The first sentence starts it on a free loopback port (up to
two minutes to load), it stays while it is used and ends after 15 idle minutes
(or `unload_seconds`), with the daemon, or when the settings stop asking for
it: its RAM and VRAM are free then. Its last words are in
`$XDG_RUNTIME_DIR/lite/qwen-tts.log`.

**The words.** Seven of Lite's languages: en, de, fr, ru, pt, es, it. For the
others, without the engine or the model, or when it fails, the text is spoken
by Piper (above the netbook) or eSpeak NG, and it is not tried again for that
text. The model can miss its end of speech and go on, so every request has a
limit of frames made from its length, a sentence group that reaches it is made
again a sentence at a time, and three seconds of silence or more at the end
are cut. It has one speed.

## Speaking

The text is made speakable (Markdown marks, code blocks and addresses
dropped, links read by their words), cut into sentences of at most 280
characters, and synthesized one sentence ahead of playback, so the first
words play after the first sentence's synthesis (0.15 s on the netbook
with eSpeak NG). Playback goes through lite-audio's sink with levels for
the dots; `stop` ends it within 50 ms. A remote voice that fails for a
sentence falls back to eSpeak NG for it.

## Settings

`~/.config/lite/voice.json` (no secrets: remote engines name a saved setup
of `ai.json`):

| Key | Values |
|---|---|
| `stt` | `auto` (by tier), `whisper`, `vosk`, `remote`, `off` |
| `tts` | `auto`, `espeak`, `piper`, `qwen`, `remote`, `off` |
| `piper_voice` | a Piper voice (`it_IT-paola-medium`); empty: the best downloaded for the language |
| `qwen_model`, `qwen_voice` | `0.6b`, `1.7b` (empty: the first one downloaded); a speaker (empty: `vivian`) |
| `language` | empty: the interface language; else a code (`it`) |
| `whisper_model` | `tiny`, `small`; empty: the best one downloaded for this machine |
| `vosk_size` | `auto`, `small`, `large` |
| `remote_stt_profile`, `remote_stt_model` | a saved setup's id or `chat` (the chat's own endpoint); `whisper-1` |
| `remote_tts_profile`, `remote_tts_model`, `remote_tts_voice` | the same; `tts-1`, `alloy` |
| `rate`, `pitch` | 0.5-2.0; eSpeak NG's 0-99 |
| `silence_seconds` | the wait for speech, 3-30 |
| `wake_word` | wait for the assistant's name (experimental session): `true`, `false` |
| `unload_seconds` | when the model leaves memory (0: by tier) |
| `speak_replies` | when the chat reads its answers aloud: `voice` (after a spoken question), `always`, `never` |

Settings › Voice (`lite-settings voice`, apps/settings/src/voice.rs) writes
this file and sends `reload` to the daemon. What it shows of the machine
comes from the daemon (`status lite-settings`, answered with `voice status`
once `$XDG_RUNTIME_DIR/lite/voice-status.json` is written: the tier, whether
this lite-voice has its offline engines, the engines chosen, the saved
setups, every language's models on disk), so the page knows what the
installed binary can do. From top to bottom:

- the language (Automatic, or one of the 26 by its own name) and the
  machine's line (`mid · 2 cores/4 threads AVX · 3.8 GiB · ...`);
- speech recognition: the engine (Automatic, Faster Whisper, Vosk,
  OpenAI-compatible, Off) with what is in use (`Faster Whisper (Tiny) → Vosk
  (vosk-model-small-it-0.22)`), Faster Whisper's models and the
  language's models this machine suits (the large one on strong and GPU
  tiers) with download (progress, cancel) and delete icon buttons, the
  service (a saved setup of Settings › Assistant, or none) and its model,
  how long to wait for speech;
- speech output: the engine (Automatic, eSpeak NG, Piper where it can run, Qwen3-TTS,
  OpenAI-compatible, Off) with what is in use (`Piper (it_IT-paola-medium) → eSpeak NG`);
  with Piper chosen (or Automatic above the netbook) the language's Piper
  voices this machine runs: speaker and region, quality, download size
  (with the engine the first time) and RAM, the "slow on this machine"
  note on the netbook, download (progress, cancel) and delete icon
  buttons, a tap on a downloaded voice to speak with it (a check marks the
  one in use); with Qwen3-TTS chosen its model with download (the engine too when there is
  none; progress, pause, cancel) or delete, whether it is ready, running or not there, and its
  speaker; the service with its model and voice, the speed, and when
  the chat reads its replies.

Downloads and deletions run in the daemon (`download lite-settings it
small`, `download lite-settings piper it_IT-paola-medium`, `remove ...`);
the page only draws their progress.

## The chat and the dock

The gestures on the assistant's dots go to the chat as before (`listen single`,
`stop-listening`, `stop`, [apps.md](apps.md#the-assistants-dots)); the chat asks
the daemon (`listen lite-chat`) and tells the dock its phase as `ai state listening|warming|processing|speaking`,
and sends the words heard as the question. When the answer ends it is read
aloud (`speak lite-chat <text>`, Markdown made speakable by the daemon)
after a spoken question, or always, or never (`speak_replies`). An answer
that will not be heard opens the panel. A double tap while it speaks stops
it and listens again; Stop in the chat stops it too. The chat and Settings
link lite-voice without its `engine` feature: only the client, the
settings file and the status types, no audio, HTTP or engine code.

## Upper tiers (design)

Same rule as everything in Lite: built once, the same on every
distribution, nothing loaded until needed, nothing downloaded that the
machine cannot run.

### Strong CPU: Whisper and Piper

Both are done, each a helper of its own (above, `lite-voice-whisper` and
`lite-voice-piper`).

### GPU: a separate dynamically linked helper

- **Why separate.** CUDA, ROCm and Vulkan are loaded from the system's
  driver at run time, which a static musl binary cannot do. So
  `lite-voice-gpu` is dynamically linked, built once on an old glibc
  baseline (manylinux_2_28, glibc 2.28: Debian 10 and later, Fedora,
  Ubuntu 20.04 and later), and loads `libvulkan.so.1`, `libcuda.so.1`
  with its own cuBLAS, or ROCm's HIP libraries with `dlopen` when it
  starts. Its GGML backends are built as loadable modules
  (`GGML_BACKEND_DL`), so one download serves every vendor.
- **Only where it can run.** lite-hw's `best_gpu` and `gpu_backend`
  decide: no card, a card under 4 GiB, or a system without the GNU C
  library (Alpine: the helper cannot start; the page says why, like
  lite-ai's Ollama) means no offer.
- **Engines.** Whisper large-v3 turbo (whisper.cpp, q5_0 about 550 MB,
  about 1.6 GB of VRAM; streaming with LiteAura's LocalAgreement-2
  policy), and for speech Supertonic or Kokoro through ONNX Runtime's
  CUDA, ROCm or WebGPU provider, as LiteAura runs them; `tts-server` could
  comes that way already ([Qwen3-TTS](#qwen3-tts)).
- **Same protocol.** OpenAI-compatible endpoints on loopback, supervised
  by lite-voice (started on the first request, stopped after 15 idle
  minutes, VRAM freed). A GPU machine keeps Vosk and eSpeak NG as the
  fallback when the helper is down.

## Measured

See [performance.md](performance.md#voice-lite-voice).

## Done and next

Done:

- lite-hw: tiers (processor, memory, cards, VRAM, backend), shared.
- lite-audio: recording through the kernel's ALSA interface, a recorder
  pipe or a file, converted to 16 kHz mono.
- lite-voice: Vosk and eSpeak NG linked statically; remote engines on the
  saved setups; models on demand with SHA-256; endpointing; the plan by
  tier; the daemon and its messages; the command line.
- Piper: `lite-voice-piper` (ONNX Runtime, static musl), voices on demand
  with SHA-256, phonemes from the linked eSpeak NG, the helper started on
  the first sentence and stopped when idle; Settings › Voice's voices.

- Qwen3-TTS, its engine and models on demand.
- Faster Whisper: `lite-voice-whisper` (CTranslate2, static musl), its models on
  demand, words while one speaks.
- Settings › Voice; voice input and spoken replies in the chat; the dock's
  gestures and dots (through the chat).
- lite-ai's machine probe is lite-hw (`lite_ai::machine::slow`, `tier`,
  `gpu_backend`, `has_rdna1`).

Next:

1. Preload: the daemon has `preload`, but the dock sees a press only as a
   gesture once it is recognized (in `apps/dock/src/main.rs`, which calls
   `face.gestures.press`); a press hook there could send it. Listening does
   not need it: the model loads while the microphone already records.
2. Wake words in Lite's own session too.
3. Piper: stop inside a long sentence (end the helper), an
   operator-reduced ONNX Runtime build for a smaller helper, the planner
   patch offered to ONNX Runtime upstream.
4. `lite-voice-gpu` for machines with a card.
