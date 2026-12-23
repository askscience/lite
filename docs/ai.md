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
| Provider | Ollama (local), a known service (below), or another OpenAI-compatible endpoint |
| Ollama | Its state (below), the model picker with delete |
| A known service | API key (hidden) with where to get one, model; no URL to type |
| Other endpoint | Base URL, API key (hidden), model |
| Model | A select of the models the endpoint lists (plus "Other model…" to type one), or a text field when it lists none; under it whether the endpoint answers and how many models it lists |
| Local models | A row that opens their page ([below](#local-models)); during a download it says how far it is |

Text fields are saved when they lose the focus or on Enter. Selects open a
menu; deleting a setup or a model asks first. Under 700 px the cards' buttons
are icons only.

`lite-settings assistant` opens the page (the chat's settings button sends the
running Settings `assistant`). After each change Settings sends the chat
`reload`.

## Providers and hardware classes

`lite_ai::presets` knows the usual OpenAI-compatible services, so picking one
needs only its key:

| Service | Base URL | Default model |
|---|---|---|
| OpenAI | `https://api.openai.com/v1` | gpt-4o-mini |
| DeepSeek | `https://api.deepseek.com/v1` | deepseek-chat |
| OpenRouter | `https://openrouter.ai/api/v1` | (from the list) |
| Groq | `https://api.groq.com/openai/v1` | llama-3.3-70b-versatile |
| Mistral AI | `https://api.mistral.ai/v1` | mistral-small-latest |
| Google Gemini | `https://generativelanguage.googleapis.com/v1beta/openai` | gemini-2.5-flash |
| xAI | `https://api.x.ai/v1` | (from the list) |
| Together AI | `https://api.together.xyz/v1` | (from the list) |
| Local models (Lite's own) | `http://127.0.0.1:8093/v1` | (from the list) |
| LM Studio (on this computer) | `http://127.0.0.1:1234/v1` | (from the list) |
| llama.cpp server (on this computer) | `http://127.0.0.1:8080/v1` | (from the list) |
| vLLM (on this computer) | `http://127.0.0.1:8000/v1` | (from the list) |

The config stays LiteAura's: a service is only its base URL, so `ai.json` and
the chat need nothing new. What the Provider select offers follows the
hardware class (lite-hw, `LITE_HW_TIER` overrides it):

| Class | Offered |
|---|---|
| Minimal (the netbook) | online services and other endpoints only; the hint says so |
| Mid, Strong | also Ollama and the local servers |
| Graphics card | also the Strata card, on the page of the local models |

A provider already chosen stays shown whatever the class. Switching never
loses a key: an endpoint with a key that is not a saved setup is saved as one
first (`model · host`), switching to a URL with a saved setup applies it, and
a new host starts with an empty key.

## Files

| Path | What |
|---|---|
| `~/.config/lite/ai.json` (0600) | everything above: `enabled`, `name`, `provider`, `ollama_model`, `openai_base_url`, `openai_api_key`, `openai_model`, `think_level`, `think_last`, `summary_profile`, `summary_model`, `ollama_url`, `idle_minutes`, `profiles` (LiteAura's profile shape: `id`, `name`, `provider`, `base_url`, `api_key`, `model`, `context_tokens`, `start_command`, `stop_command`), `music` ([below](#music)). `LITE_AI_CONFIG` moves it |
| `~/.config/lite/chat.conf` | the chat's own state only (`detached`, `current`) |
| `~/.local/share/lite/ollama/` | the Ollama Lite downloaded (`dist/`), its models (`models/`) and log. `LITE_OLLAMA_DIR` moves it |
| `~/.local/share/lite/models/` | downloaded models, `<owner>--<name>/`, and the list of unfinished downloads (`queue.json`). `LITE_MODELS_DIR` moves it |
| `~/.local/share/lite/llama/`, `runtime/` | llama.cpp (`dist/`) and its log; the private libraries where the system lacks them. `LITE_LLAMA_DIR`, `LITE_RUNTIME_DIR` |
| `~/.local/share/lite/yue2/` | YuE2: `engine/`, `models/yue2/` |
| `~/.config/lite/huggingface.token` (0600) | the optional token |

The first time `ai.json` is missing and an old `chat.conf` has a service, it
is imported once (provider OpenAI-compatible, the same base URL, key, model,
name and thinking), written with mode 0600; the key then leaves `chat.conf`.
The key is never printed: `Debug` of the settings shows `***`.

## Music

Who writes the AI songs of [lite-studio](../apps/studio/README.md): a part of
its own under the assistant's settings (`lite-settings music`), with its own
saved setups. It starts with **None**: nothing is preselected, sent or
downloaded. Every choice is offered on every machine, with the plain facts
beside it.

| Choice | Needs |
|---|---|
| This computer (YuE2) | HOT-Step-CPP's `ace-server` and its models, downloaded on the page of the [local models](#local-models) or found where LiteAura or the user put them; about 3.5 GB on disk (5 GB for the larger size) and 4 GB of free memory for a song. Measured: 75 s of music in 8 minutes on an 8 GB Radeon. Nothing was measured without a graphics card. The engine is HOT-Step-CPP 1.3.6 (MIT, x86-64 only, 410 MB); the weights are CC BY-NC 4.0, not for commercial use |
| Your own YuE2 server | its address, and a key if it asks for one |
| A service | an API key |
| Another service | a JSON file that describes it ([below](#a-service-of-your-own)) |

The engine is looked for in `$YUE2_ENGINE`,
`~/.local/share/lite/yue2/engine/ace-server` and LiteAura's folders, the
models in `$YUE2_MODELS_DIR`, `~/.local/share/lite/yue2/models` and
LiteAura's. The engine runs for one song, on a private loopback port.

Services with a public, documented API, as their own pages described it on
2026-12-22. Prices and terms change: the page links to both.

| Service | Price | Words | Length | To know |
|---|---|---|---|---|
| ElevenLabs Music | $0.15 a minute | yes | 3 s to 10 min | paid plans only; the plan decides commercial use; no artist or song names in the prompt |
| Google Lyria | $0.10 a song (Lyria 4), $0.08 (3.5) | yes | 45 s to 5 min | a project with billing; inaudible SynthID watermark; blocked requests are not billed |
| Stable Audio | $0.08 a song (8 credits) | no singing | 1 s to 6 min 20 s | commercial use allowed by its terms |
| Mureka | on its site | yes | 2 to 5 min (9.5, 9.6) | prepaid, not refunded; commercial use of API songs allowed |
| MiniMax Music | $0.15 a song | yes | chosen by the service | closed to new customers since 20 August 2026 |

Not here: Suno and Udio, which have no public API.

**Test (free)** asks for the account or the model list, never for a song. For
this computer it checks the files; for a file with no `test`, the file.

Before a song that costs money Studio asks, naming the service and the price.
Keys stay in `ai.json`; they travel in one header, are cut from every error
text, are never sent along a redirect nor to the address a finished song is
downloaded from.

### A service of your own

A JSON file; [fal's Stable Audio 2.5](../ai/music-services/fal-stable-audio-2.5.json)
is a whole one. Unknown names are refused, so a typing error is told.

| Field | What |
|---|---|
| `lite_music_service` | the version of the format: `1` |
| `name`, `website`, `key_url`, `terms` | what to call it, its pages |
| `price` | in its own words, shown before each song |
| `free` | `true`: no question before each song |
| `model` | the default for `{model}` |
| `auth` | `header` and `value`, with `{key}` in it (`"Bearer {key}"`); left out: no key |
| `capabilities` | `lyrics`, `instrumental`, `seed` (yes or no), `seconds` (`[shortest, longest]`) |
| `submit` | `url`, `method` (POST), `headers`, `json` or `form` (multipart), `id`: where the job is in the answer. No `id`: the answer is the result |
| `status` | `url`, `state`, the values that mean `done`, `failed`, `queued`; `progress` (0 to 1 or 0 to 100), `error`, `every` (seconds) |
| `result` | `url` (left out: the last answer), `audio`: where the sound is, `encoding`: `url`, `base64`, `hex` or `body`; `lyrics` |
| `cancel`, `test` | `url`, `method`, `ok` (other status codes that mean yes) |

Places in an answer are JSON pointers (`/data/0/url`). In texts `{style}`,
`{lyrics}`, `{title}`, `{seconds}`, `{seed}`, `{instrumental}`, `{model}` and
`{id}` are replaced; a text that is only one of them becomes its value (a
number, a yes or no) and is left out when there is none.

With a key every address must be https (or this computer), and all of them of
the same site as `submit`: a file cannot send the key elsewhere.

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
  a slow machine (`lite_ai::machine::slow`: [lite-hw](../hw/README.md)'s
  minimal tier, the netbook class), less than
  7 GB of RAM, a processor with no official build, or a system without the GNU
  C library (the official binaries need it; such a system installs Ollama from
  its distribution and Lite uses it).

The picker lists what Ollama has (`/api/tags`) and Delete unloads the model
first when it is loaded, then removes it (`/api/delete`). Lite does not pull
models through Ollama: it downloads GGUF files itself, for llama.cpp (next
section), and never fetches one that Ollama already holds.

## Local models

The row "Local models" of the page, on every machine, opens a page of its own
(back arrow or Escape returns). The logic is `lite_ai::local`; the page is
`apps/settings/src/assistant/models.rs`.

| Part | What it does |
|---|---|
| Downloads | each one with bytes, speed, time left, a bar; pause, go on, try again, cancel (deletes what came) |
| On this computer | every chat model found, with its quantization, size and place; the bubble makes it the chat's, the bin deletes it (asks first, says how much was freed) |
| Search | words, `owner/name` or a pasted link, on Hugging Face (GGUF models that write text, by downloads) |
| Quality | the quantizations of the chosen model with their sizes, the recommended one marked; memory needed, whether it fits, licence, the hosts, Download |
| llama.cpp | the engine: Lite's copy, the user's, or its download; which model is loaded, Stop, the idle time |
| Strata | the card [below](#the-local-model-strata), where the card was offered before |
| YuE2 | songs for Studio: its two sizes, download, delete |

Nothing is chosen or downloaded by itself. On the netbook class a line says
that local models are too heavy there; everything stays on offer.

**Found, not fetched again.** Lite looks in its own folder, `~/models`,
`~/Downloads`, and in what LM Studio, llama.cpp, Hugging Face's tools and
LiteAura left, reads the start of each GGUF file and leaves out what does not
chat (picture encoders, embeddings, drafts, sets with a part missing).
Ollama's models come from its manifests and run through Ollama; their digest
is the file's SHA-256, so a quantization of the hub that Ollama already has is
recognised under any name. A download first checks files of the same size on
the computer by their SHA-256 and links them. Only files in Lite's folder,
`~/models` and `~/Downloads` can be deleted, and Ollama's through Ollama.

**Whether it fits** is a plain sum (`fit.rs`): the file, a tenth of it for the
conversation, 600 MB for the engine, against nine tenths of the graphics
card's memory (fast), or the computer's memory without 3 GB (half of it on
small machines) plus most of the card's. Under 70 % of that it fits, up to all
of it is tight. The recommended quantization is the best one from Q4 to Q6
that fits the card whole, else a Q4 in memory, else the largest smaller one.
The conversation's length (4,096 to 32,768 tokens) is chosen the same way
from the model's own header when it starts.

### The engine

llama.cpp's own release (`llama-server`, MIT, build b13368 of v1.2.0), pinned
by SHA-256: one archive for x86-64 (29 MB) and one for ARM64 (24 MB), with the
Vulkan backend and one for every processor generation inside, so a card of any
maker is used when its Vulkan driver is there. Ollama's is 1.8 GB and has no
build for musl; it stays for those who use it.

The archive needs glibc 2.34, libstdc++, libgomp and OpenSSL 3. After
unpacking Lite runs `llama-server --version`; where that fails (Alpine and
every other musl system) it adds a private copy of those libraries, five
packages of Ubuntu 24.04 from Launchpad (6 MB, pinned), and starts the engine
through that copy's loader. A process of that kind cannot load the system's
Vulkan driver, so **there models run on the processor only**, and the page
says it. A graphics card on musl needs `llama-server` from the distribution:
one on `PATH` (or in `LITE_LLAMA_SERVER`) is used when Lite's is not
installed, if it is recent enough to fit itself to the memory and to sleep
when idle. Deleting Lite's copy leaves a program of the user's alone.

The chat starts it with the first question (`lite-settings --llama-daemon
MODEL`, `127.0.0.1:8093`, offline, the child dies with it, `nice 5`); asking
for another model starts it again with that one, so the chat's model picker
lists every file of this computer. When llama.cpp has been idle for the idle
time the whole process ends and its memory is free.

### Downloads

`lite-settings --models-daemon` does them, one at a time, outside the window:
closing Settings does not stop them, and there is no process when none runs.
The bytes go to `<file>.part` and go on from there after a pause, a lost
connection or a restart (after a restart they wait, paused). A file gets its
name only when its size and SHA-256 are the ones Hugging Face stated for the
commit that was shown. The disk is looked at before (the whole download, and
1 GB left free) and every 64 MB.

Only `https`, only huggingface.co and its storage (`*.hf.co`), github.com and
its storage, launchpad.net and launchpadlibrarian.net, checked again at every
redirect; the page names them before the click. A Hugging Face token is asked
for only by models with terms to accept: kept in
`~/.config/lite/huggingface.token` (0600), sent to huggingface.co alone, never
shown again or logged.

## Local servers started on demand

A saved setup whose endpoint is on this machine can have a start and a stop
command (LiteAura's `local_launch`). Before a request the chat asks `lite-ai`
(`launch::before_request`): a server that is down is started (its command, or
Lite's own Ollama, llama.cpp, or the Strata engine) and waited for; a command with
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
  (`/usr/lib/liteaura-strata`, `~/.local/share/liteaura/strata/qwen4`), a
  build of the user's own in `~/strata` (`build-hip/strata`, its models in
  `~/strata/models/*`), or `LITE_STRATA_DIR` and `LITE_STRATA_MODEL` are used:
  Use it saves and applies the setup `Qwen4 · local (Strata)`, Start and Stop
  drive the server on port 8092 (`--prefill 512`), and the idle time stops it.
- **One server, the quantizations that are there.** Every converted model in
  those folders (Q4, Q3, Q2; the parts they share may be in any of them) is a
  row of "On this computer" and a model of the chat's picker; asking for
  another starts the server again with it. A saved setup whose start command
  names its models (`{model:a,b,c}`) shows them the same way.
- **Not yet portable.** LiteAura installs the engine as a Debian package; Lite
  has no portable engine, so where none is found the card says so, and
  llama.cpp above is what runs. A portable one would take: a build against an
  old glibc with the HIP runtime, HSA and the compiler library shipped beside
  it (ROCm's packages do not support RDNA1, so its code objects are built in),
  the small API server without Python or with a private one, the converter
  with room for both the source and the result, and access to `/dev/kfd`. It
  could not run on musl except through the private libraries above. Lite never
  builds Strata.

## Voice

Settings › Voice, the voice daemon (lite-voice: Vosk and eSpeak NG offline,
OpenAI-compatible `/audio/transcriptions` and `/audio/speech` on the saved
setups above), the machine tiers they are chosen by, and the design for
Whisper, Piper and GPU engines are in [voice.md](voice.md). A remote voice
names a saved setup (or the chat's own service) in `voice.json`; the URL and
key stay in `ai.json`.

## Images (not in Lite)

LiteAura downloads Z-Image and Qwen-Image for `sd-cli`. Nothing in Lite makes
pictures yet, so its page has no image models: they would be gigabytes nobody
can use. The downloads, the engine's folder and the page's parts are made to
take another family when there is an app for it.

## Cost

The page asks only while it is on screen: the model lists when it opens and
after a change, the state of Ollama and of the local model every 8 seconds
(every second while a download runs). The folders of models are read again
only when the page of the local models opens and after a change. Nothing runs
while Settings is closed, but a download the user started.
The chat reads `ai.json` (a few hundred bytes) before a turn and when Settings
says `reload`. Numbers are in [performance.md](performance.md#assistant-settings-lite-settings-lite-ai).
