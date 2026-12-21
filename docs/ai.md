# The assistant's models (lite-ai)

Settings › Assistant is LiteAura's Settings › Assistant (`assistant.js`,
`localModel.js`), drawn natively on the `lite-ai` library crate
([ai/](../ai/README.md)). The chat ([chat.md](chat.md)) reads the same
settings, so what Settings chooses is what the chat uses.

Every decision is in Rust, in `lite-ai`: profiles, providers, model lists,
context windows, the local servers' start and stop, the local model's
hardware probe. The page only draws and calls it, on a worker thread.

## The page

The same fields as LiteAura's, in the same order:

| Field | What it does |
|---|---|
| AI | On or off (LiteAura's "No slop"). Off: the chat is not ready and the page shows nothing else |
| Assistant name | Up to 32 characters; the chat and the AI button's menu use it |
| Saved setups | Save the current provider, endpoint, key and model under a name (suggested `model · host`), apply one, delete it. The chosen one shows its context window (Automatic, or 512 to 10,000,000 tokens, "about N pages"); a setup on this machine also shows its start and stop commands and the idle time after which Lite stops it |
| Model for summaries | Any model of any saved setup, or the chat's own |
| Thinking | Off, Low, Medium, High (the chat's brain button turns it off and back to the last level) |
| Provider | Ollama (local) or an OpenAI-compatible endpoint |
| Ollama | Its state (below), the model picker with delete |
| OpenAI-compatible | Base URL, API key (hidden), model; under them whether the endpoint answers and how many models it lists |
| Local model | The Strata card, where the hardware can run it (below) |

Text fields are saved when they lose the focus or on Enter. Selects open a
menu; deleting a setup or a model asks first. Under 700 px the cards' buttons
are icons only.

`lite-settings assistant` opens the page (the chat's settings button sends the
running Settings `assistant`). After each change Settings sends the chat
`reload`.

## Files

| Path | What |
|---|---|
| `~/.config/lite/ai.json` (0600) | everything above: `enabled`, `name`, `provider`, `ollama_model`, `openai_base_url`, `openai_api_key`, `openai_model`, `think_level`, `think_last`, `summary_profile`, `summary_model`, `ollama_url`, `idle_minutes`, `profiles` (LiteAura's profile shape: `id`, `name`, `provider`, `base_url`, `api_key`, `model`, `context_tokens`, `start_command`, `stop_command`). `LITE_AI_CONFIG` moves it |
| `~/.config/lite/chat.conf` | the chat's own state only (`detached`, `current`) |
| `~/.local/share/lite/ollama/` | the Ollama Lite downloaded (`dist/`), its models (`models/`) and log. `LITE_OLLAMA_DIR` moves it |

The first time `ai.json` is missing and an old `chat.conf` has a service, it
is imported once (provider OpenAI-compatible, the same base URL, key, model,
name and thinking), written with mode 0600; the key then leaves `chat.conf`.
The key is never printed: `Debug` of the settings shows `***`.

## Ollama

The same on every distribution, with no package manager and no init system:

- **An Ollama that answers** on `ollama_url` (default
  `http://127.0.0.1:11434`) is used as it is, whoever started it.
- **Otherwise Lite offers its own copy:** the official Linux tarball (pinned
  version and SHA-256 in `ai/src/ollama/install.rs`, about 1.8 GB) is
  downloaded, verified and unpacked into `~/.local/share/lite/ollama/dist`
  (only `bin/` and `lib/`; the CUDA libraries only when an NVIDIA driver is
  loaded). The page shows a progress bar and Cancel.
- **It runs supervised, as the user:** `lite-settings --ollama-daemon` starts
  `ollama serve` (loopback only, models in Lite's folder, `nice 5`, the child
  dies with it) and stops it after the idle time with no model loaded. Start
  and Stop on the page drive it; the chat starts it on demand before a request.
  A system Ollama is never stopped by Lite.
- **Where it cannot run** the page says why instead of offering a download:
  a slow machine (`lite_ui::machine::is_slow`, the netbook class), less than
  7 GB of RAM, a processor with no official build, or a system without the GNU
  C library (the official binaries need it; such a system installs Ollama from
  its distribution and Lite uses it).

Models are never pulled by Lite; the picker lists what Ollama has
(`/api/tags`) and Delete unloads the model first when it is loaded, then
removes it (`/api/delete`).

## Local servers started on demand

A saved setup whose endpoint is on this machine can have a start and a stop
command (LiteAura's `local_launch`). Before a request the chat asks `lite-ai`
(`launch::before_request`): a server that is down is started (its command, or
Lite's own Ollama, or the Strata engine) and waited for; a command with
`{model:a,b}` offers those models and is started again with another model when
asked. A local server that does not answer and has no start command gives a
clear error. After the idle time with no request, the chat stops what Lite
started (`launch::reap`). A remote service is none of this.

## The local model (Strata)

LiteAura's local model is Qwen4-35B on the Strata engine, built for RDNA1
Radeon cards (gfx1010/1011/1012). Lite shows the card only where it can
matter (such a card, or an engine or model already on the machine) and with
LiteAura's hardware reasons when it cannot run (VRAM, RAM, disk).

- **Adopted, not installed.** An engine and model LiteAura installed
  (`/usr/lib/liteaura-strata`, `~/.local/share/liteaura/strata/qwen4`, or
  `LITE_STRATA_DIR` and `LITE_STRATA_MODEL`) are used: Use it saves and
  applies the setup `Qwen4 · local (Strata)`, Start and Stop drive the server
  on port 8092 (`--prefill 512`), and the idle time stops it.
- **Not yet portable.** LiteAura installs the engine as a Debian package; Lite
  has no portable engine yet, so where none is found the card says so instead
  of offering a download. Lite never builds Strata.

## Voice, images and music (not in Lite yet)

LiteAura's Settings also has these sections; Lite has no such engines yet and
does not show them.

| LiteAura | Settings |
|---|---|
| Voice, speech to text | engine: Faster Whisper (on the server, streams words) or Vosk (in the browser); Whisper model tiny or small (download, ready, loaded); voice language (interface language or a fixed one); stop listening after N seconds of silence; wake word; conversation mode and its window |
| Voice, text to speech | engine: Supertonic (default) or Qwen3-TTS (experimental, 0.6B or 1.7B CustomVoice, download and restart); voice; speed; spoken replies only |
| Images | the local model (Z-Image through `sd-cli`): download, checking, ready, with its quality model |
| Music | YuE2 through `ace-server`: download, steps, method (midpoint or Wasserstein) |

What Lite would need, in order:

1. **Remote speech first.** OpenAI-compatible `/audio/transcriptions` and
   `/audio/speech` on the same saved setups (DeepSeek has none; OpenAI,
   Groq and local servers such as faster-whisper-server or Kokoro do).
   That costs nothing on the netbook: recording is a small PipeWire or ALSA
   capture, playback goes through lite-audio.
2. **Local engines only on strong machines,** behind the same checks as
   Ollama (not `is_slow`, enough RAM): a static or self-contained Whisper
   (whisper.cpp) and TTS, downloaded with a pinned SHA-256 into
   `~/.local/share/lite/` and supervised like Ollama.
3. **Images and music** need a GPU and several GB of models; they would follow
   the local model's pattern (shown only where the hardware matches).

## Cost

The page asks only while it is on screen: the model lists when it opens and
after a change, the state of Ollama and of the local model every 8 seconds
(every second while a download runs). Nothing runs while Settings is closed.
The chat reads `ai.json` (a few hundred bytes) before a turn and when Settings
says `reload`. Numbers are in [performance.md](performance.md#assistant-settings-lite-settings-lite-ai).
