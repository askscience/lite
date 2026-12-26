# lite-ai

The logic behind Settings › Assistant and the chat's endpoint: LiteAura's AI
model settings (`assistant.js`, `localModel.js`, `ai_profiles.rs`,
`ai_context.rs`, `local_launch.rs`, `local_ai.rs`) in Rust, with no UI. The
Settings page draws and calls; lite-chat reads the same setup. The page, the
files and the rules are in [docs/ai.md](../docs/ai.md).

| Module | What |
|---|---|
| `config` | the setup in use in `~/.config/lite/ai.json` (0600; `LITE_AI_CONFIG` moves it), the one-time import of the chat's old `chat.conf`, `update` (read, change, write), `Watch` |
| `profiles` | saved setups with LiteAura's shape and rules: save, apply, delete, the context window and start and stop commands, the suggested name |
| `presets` | the known OpenAI-compatible services (OpenAI, DeepSeek, OpenRouter, Groq, Mistral, Gemini, xAI, Together; LM Studio, llama.cpp, vLLM on this computer), which ones a hardware class offers, `use_endpoint` (switch without losing a key) |
| `models` | the provider's models and whether it answers; every saved setup's models (for the summary model) |
| `context` | the context window: fixed by hand, asked of the server, known families, else 32,768; "about N pages" |
| `ask` | one question, one answer (no tools, no stream, no reasoning), for the games |
| `music` | who writes songs for Studio: saved setups, one `Service` trait (test, submit, progress, fetch, cancel) over YuE2 (this computer or a server), ElevenLabs, Google Lyria, Stability, Mureka, MiniMax and any service described by a file (`music-services/`); `write` drives one from the request to the sound ([docs/ai.md](../docs/ai.md#music)) |
| `image` | who draws pictures: this computer (`local`: LiteAura's models and settings for `sd-cli`), a server with OpenAI's image API, a WebUI, OpenAI, Google, FLUX, Recraft, MiniMax ([docs/ai.md](../docs/ai.md#images)) |
| `service`, `curl` | what the clients of songs and pictures share: what can go wrong, forms, base64; HTTPS through `curl` where there is no `net` (the chat) |
| `launch` | local servers started before a request and stopped after the idle time (`before_request`, `next_stop`, `reap`) |
| `ollama` | the machine's Ollama or Lite's copy: status, models, delete; `install` (download, SHA-256, unpack; `net`), `daemon` (`lite-settings --ollama-daemon`) |
| `downloads` | YuE2's and Qwen3-TTS's files: `jobs` (`lite-settings --models-daemon`), `fetch` (resume, SHA-256, known hosts), `unpack`; `net` ([docs/ai.md](../docs/ai.md#downloads)) |
| `qwen_tts` | Qwen3-TTS: its models, its engine (found, or Lite's build), how it is started ([docs/voice.md](../docs/voice.md#qwen3-tts)) |
| `daemon` | starting, reaching and ending those small processes |
| `strata` | the local Qwen4 model on an RDNA1 Radeon: hardware probe, adopting an engine and model, start and stop |
| `machine` | whether this computer can run local models (slow class, RAM), on [lite-hw](../hw/README.md): `slow()`, `tier()`, `gpu_backend()`, `has_rdna1()` |
| `http`, `url` | a small blocking HTTP/1.1 client for loopback servers; HTTPS through reqwest with `net` |

Every network call blocks: call them from a worker thread. The `net` feature
(HTTPS, the Ollama download) is for Settings; the chat builds without it
(its own requests go through curl).

Distribution-neutral: no package manager, no init system. Ollama is the
machine's when one answers, else the official tarball with a pinned version
and SHA-256 in `$XDG_DATA_HOME/lite/ollama`, run as the user by a supervisor.
Strata is only adopted where LiteAura installed it; Lite has no portable
engine yet and never builds it. YuE2's engine is the official release, pinned,
where there is one for the system. Qwen3-TTS's has no release: Lite's own build
(`voice/native/qwen-tts.sh`, glibc and musl) is downloaded, pinned, where
neither LiteAura nor the user built one.

## Tests

`cargo test -p lite-ai --features net`. They use temporary folders and a
small in-process HTTP server (`src/testing.rs`) for Ollama, OpenAI-compatible
endpoints, the music and image services and the download (an in-memory `.tar.zst`); no model is ever
downloaded or run (the engine's tests run a stand-in script), and the user's `~/.config/lite` is never read.

Licensed under GPL-3.0-only, like LiteAura.
