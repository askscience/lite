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
| Assistant name | Up to 32 characters; the chat and the menu of the assistant's dots use it |
| Saved setups | Save the current provider, endpoint, key and model under a name (suggested `model · host`), apply one, delete it. The chosen one shows its context window (Automatic, or 512 to 10,000,000 tokens, "about N pages"); a setup on this machine also shows its start and stop commands and the idle time after which Lite stops it |
| Model for summaries | Any model of any saved setup, or the chat's own |
| Thinking | Off, Low, Medium, High (the chat's brain button turns it off and back to the last level) |
| Provider | Ollama (local), a known service (below), or another OpenAI-compatible endpoint |
| Ollama | Its state (below), the model picker with delete |
| A known service | API key (hidden) with where to get one, model; no URL to type |
| Other endpoint | Base URL, API key (hidden), model |
| Model | A select of the models the endpoint lists (plus "Other model…" to type one), or a text field when it lists none; under it whether the endpoint answers and how many models it lists |
| Local model | The Strata card, on graphics-card machines where the hardware can run it ([below](#the-local-model-strata)) |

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
| Graphics card | also the local model card (Strata, Neutrino) |

A provider already chosen stays shown whatever the class. Switching never
loses a key: an endpoint with a key that is not a saved setup is saved as one
first (`model · host`), switching to a URL with a saved setup applies it, and
a new host starts with an empty key.

## Files

| Path | What |
|---|---|
| `~/.config/lite/ai.json` (0600) | everything above: `enabled`, `name`, `provider`, `ollama_model`, `openai_base_url`, `openai_api_key`, `openai_model`, `think_level`, `think_last`, `summary_profile`, `summary_model`, `ollama_url`, `idle_minutes`, `profiles` (LiteAura's profile shape: `id`, `name`, `provider`, `base_url`, `api_key`, `model`, `context_tokens`, `start_command`, `stop_command`), `music` ([below](#music)), `images` ([below](#images)). `LITE_AI_CONFIG` moves it |
| `~/.config/lite/chat.conf` | the chat's own state only (`detached`, `current`) |
| `~/.local/share/lite/ollama/` | the Ollama Lite downloaded (`dist/`), its models (`models/`) and log. `LITE_OLLAMA_DIR` moves it |
| `~/.local/share/lite/yue2/` | YuE2, when Lite downloaded it: `engine/`, `models/yue2/` |
| `~/.local/share/lite/images/` | the image engine and models Lite downloaded |
| `~/.local/share/lite/qwen-tts/` | Qwen3-TTS, when Lite downloaded it: its models, and `engine/` where there was none ([voice.md](voice.md#qwen3-tts)) |
| `~/.local/share/lite/downloads.json` | the downloads that are not finished |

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
| This computer (YuE2) | HOT-Step-CPP's `ace-server` and its models, downloaded here (Compact or Studio, [below](#yue2)) or found where LiteAura or the user put them; about 3.5 GB on disk (5 GB for the larger size) and 4 GB of free memory for a song. Measured: 75 s of music in 8 minutes on an 8 GB Radeon. Nothing was measured without a graphics card. The engine is HOT-Step-CPP 1.3.6 (MIT, x86-64 only, 410 MB); the weights are CC BY-NC 4.0, not for commercial use |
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

### YuE2

With "This computer" chosen the page has YuE2's size, as LiteAura calls them:
Compact (`Q4_K_M`, 2.4 GB) and Studio (`q8_0`, 3.9 GB). The button beside it
downloads what is missing, the engine and the files both sizes share included
([Downloads](#downloads)); once there it deletes that size, and with the last
one everything. The lines under it say what it takes on the disk and in
memory, how long a song takes, where it comes from and that the weights are
not for commercial use.

The engine is published for x86-64 with the GNU C library only. On another
system (Alpine, ARM) the page says that there is none ready-made and offers no
download; an engine built there is used through "Engine (ace-server)".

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
first when it is loaded, then removes it (`/api/delete`). As in LiteAura the
page does not pull models: that is `ollama pull`.

## Downloads

Three things of the page are downloaded besides Ollama: YuE2 for songs
([above](#yue2)), the image models ([below](#pictures-on-this-computer)) and Qwen3-TTS, engine and models, in Settings › Voice
([voice.md](voice.md#qwen3-tts)). They go through `lite_ai::downloads`: a list
of files, each with its address, size and SHA-256 written in the code.

`lite-settings --models-daemon` does them, one at a time, outside the window:
closing Settings does not stop them, and there is no process when none runs.
A row on the page has the bytes, the speed, the time left, pause, go on, try
again and cancel (which deletes what came). The bytes go to `<file>.part` and
go on from there after a pause, a lost connection or a restart (after a
restart they wait, paused). A file gets its name only when its size and
SHA-256 are the ones in the code. The disk is looked at before (the whole
download, and 1 GB left free) and every 64 MB. A file LiteAura already has is
checked and linked instead of fetched.

Only `https`, only huggingface.co and its storage (`*.hf.co`), github.com and
its storage, and Lite's packages site (askscience.github.io), checked again at every redirect; the page names them before the
click. Nothing is chosen or downloaded by itself.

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

- **Adopted when it is there.** An engine and model LiteAura installed
  (`/usr/lib/liteaura-strata`, `~/.local/share/liteaura/strata/qwen4`), a
  build of the user's own in `~/strata` (`build-hip/strata`, its models in
  `~/strata/models/*`), or `LITE_STRATA_DIR` and `LITE_STRATA_MODEL` are used:
  Use it saves and applies the setup `Qwen4 · local (Strata)`, Start and Stop
  drive the server on port 8092 (`--prefill 512`), and the idle time stops it.
- **One server, the quantizations that are there.** With more than one
  converted model in those folders (Q4, Q3, Q2; the parts they share may be in
  any of them) the card has a Quality select. In use, another one is the
  chat's at once and the server starts again with it at the next question;
  before that, "Use it" and "Start now" take the one picked. The chat's model
  picker has them too. A saved setup whose start command names its models
  (`{model:a,b,c}`) offers those there.
- **Installed on any distribution**, without a password: Install on the card
  gets the engine (one archive with the Radeon libraries, the Python and the C
  library it needs, [packaging/strata](../packaging/strata/README.md)) and 35 GB
  from Hugging Face (checked, resumed, files already there reused), and the
  engine's own tools convert them. 59 GB must be free meanwhile, 36 stay. The
  downloads' process does it all (`lite_ai::strata_install`), so Settings can be
  closed, and at the end the chat uses the model. Lite never installs it by
  itself, and the installer does not offer it.

### Neutrino 2

The same card offers a second model where a graphics card has 8 GB of its own:
Fermion's Neutrino-2 (`lite_ai::neutrino`). It is a mixture of experts small
enough to stay whole in that memory, 5.2 GB against Qwen4's 35. With both on offer
the card has a Model select; starting one stops the other, since each wants the
whole card.

- **The engine** is llama.cpp with the patches of
  [neutrino2-vulkan](https://github.com/danslo/neutrino2-vulkan) (MIT), one archive
  for every distribution ([packaging/neutrino](../packaging/neutrino/README.md)).
  It needs a Vulkan driver, nothing of ROCm. Tried on a Radeon Pro 5500M only;
  other makers' cards get a line that says so.
- **The model** is not Lite's to give: it comes from Hugging Face, at a fixed
  revision, checked with SHA-256. First the file somebody has already converted
  (`hirokidesuyo/Neutrino-2-GGUF`). When that is gone, or is another file, Fermion's
  own weights (4.8 GB) are downloaded and converted on this computer, in Rust
  (`neutrino/convert.rs`, half a minute, 10 GB free meanwhile), and the result is
  checked too. No connection is not "gone": the first file is tried again.
- **The licence** is Fermion's: free for personal use, paid for larger
  organisations. The card says so, links to it and carries the line it asks for,
  "Powered by Neutrino, Fermion Research".
- **The server** is on port 8093, with a context of 32K, prompts read 256 tokens at
  a time and checkpoints 256 tokens apart (the thoughts of a turn leave the next
  prompt, and it resumes from the last one before them). After the idle time it
  frees the memory and loads again with the next question, in about 4 seconds.
  On the 5500M it writes 27-33 tokens a second and reads 145-240.
- `LITE_NEUTRINO_DIR` and `LITE_NEUTRINO_DATA` point to another engine and folder;
  `the_real_server` and `the_real_weights` are the ignored tests that use them and
  the real files.

## Voice

Settings › Voice, the voice daemon (lite-voice: Vosk and eSpeak NG offline,
OpenAI-compatible `/audio/transcriptions` and `/audio/speech` on the saved
setups above), the machine tiers they are chosen by, and the design for
Whisper, Piper and GPU engines are in [voice.md](voice.md). A remote voice
names a saved setup (or the chat's own service) in `voice.json`; the URL and
key stay in `ai.json`.

## The choice made while installing

lite-installer writes `~/.config/lite/first-ai.json` (`lite_ai::first`): who
answers (Ollama, an online service, nobody), and whether to have speech
recognition, spoken answers and songs. The session runs `lite-settings
first-ai` while that file exists: it waits for the internet, starts the
downloads as the page's own buttons do, opens Settings › Assistant and removes
the file. For "No AI" the installer writes the assistant and the voice off itself.

## Images

Who draws the pictures asked for in [the chat](chat.md#pictures): the last part
of the page (`lite-settings images`). It starts with **None**: nothing is
preselected, sent or downloaded. Every choice is offered on every machine.

| Choice | Needs |
|---|---|
| This computer | stable-diffusion.cpp's `sd-cli` and a model, downloaded here or found where LiteAura put them ([below](#pictures-on-this-computer)) |
| Your own server | the address of a server with OpenAI's image API (stable-diffusion.cpp's `sd-server`, LocalAI), a key if it asks for one |
| Stable Diffusion WebUI / Forge | its address, started with `--api` |
| OpenAI, Google Gemini, FLUX, Recraft, MiniMax | an API key. The page shows the price of a picture where the service publishes one, with the day it was read, and links to its prices and terms |

Each keeps its own address, key and model (`images` in `ai.json`: `active`,
`setups`). The free test asks for nothing that costs; Recraft and FLUX also
answer with the credit left. All of them take a picture to change, except
Recraft's fast model and, on this computer, Z-Image.

### Pictures on this computer

The models, their four sizes and the engine's settings are LiteAura's, measured
on an 8 GB Radeon Pro 5500M (RDNA1, Vulkan):

| Model | To download with the smallest size | Measured | Licence |
|---|---|---|---|
| Z-Image Turbo | 6 GB | 512x512 in 55 s | Apache-2.0 |
| Qwen-Image 2.1 Turbo | 10 GB | 1024x1024 in 193 s (Q4); changing a picture, 310 s | Qwen Research, non-commercial only |

The engine is the public one, unmodified; the speed is in how it is asked:

- the text encoder on the processor (some seconds) and the weights in RAM, so a
  picture fits beside other things on the card; for a change Qwen's encoder goes
  on the card, where it looks at the picture in 21 s instead of 386;
- a fixed `--max-vram` (2 GB, Qwen 3): with "whatever is free" the engine picks a
  plan that does not fit;
- `cache-dit` skips what hardly changes between steps (512x512: 79 s to 55);
- Qwen: its own schedule of eight steps, its text cache in 8 bits, and the small
  decoder (3 s instead of 58). Together 503 s became 193;
- without integer dot products on AMD cards, where Mesa computes them wrong.

One process draws one picture and ends, so its memory is free at once. Before it
starts, when less than 1 GB is free on the card or 6 GB in RAM, Ollama unloads
its models and the chat's own local server stops; it starts again when the
picture is there. A picture that fails for memory is tried once more: Mesa
sometimes reports a full card that is not. After 20 minutes it is given up.

The engine is looked for in `$LITE_IMAGE_ENGINE`, `$Z_IMAGE_SD_CLI`,
`~/.local/share/lite/images/engine` and LiteAura's folders, the models in
`~/.local/share/lite/images/<model>` and LiteAura's folders. Lite's build of it
runs on every distribution ([packaging/image-engine](../packaging/image-engine/README.md)).

## Cost

The page asks only while it is on screen: the model lists when it opens and
after a change, the state of Ollama and of the local model every 8 seconds
(every second while a download runs). Nothing runs while Settings is closed,
but a download the user started.
The chat reads `ai.json` (a few hundred bytes) before a turn and when Settings
says `reload`. Numbers are in [performance.md](performance.md#assistant-settings-lite-settings-lite-ai).
