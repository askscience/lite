# The assistant (lite-chat)

lite-chat is Lite's AI assistant: LiteAura's text chat, rebuilt natively on
lite-ui, with every Lite app's MCP server as its tools ([mcp.md](mcp.md)). It
talks to any OpenAI-compatible service (OpenAI, DeepSeek, OpenRouter, a local
server) through `curl`, so the binary carries no TLS stack and no async runtime.

The window side (panel, detach, Markdown, settings) is in
[apps.md](apps.md#lite-chat); this page is about how a turn works.

## Code

| File | What it holds |
|---|---|
| `apps/chat/src/main.rs` | the app on the lite-ui runtime: panel or window, painting, input, the turn's live state |
| `apps/chat/src/md.rs` | Markdown answers into styled spans, laid out into lines (display math too) |
| `apps/chat/src/math.rs` | LaTeX math: found before the Markdown is parsed, turned into Unicode text and stacked pieces |
| `apps/chat/src/view.rs` | the thread: rows laid out into blocks (bubbles, lines of steps, results, ask cards, thinking folds), painted with damage |
| `apps/chat/src/agent/mod.rs` | the agent loop, on a worker thread per turn |
| `apps/chat/src/agent/tools.rs` | the tool box: built-in tools, the app index, loaded apps' schemas |
| `apps/chat/src/agent/images.rs` | `generate_image`: asking, drawing, saving a picture |
| `apps/chat/src/agent/prompt.rs` | the words the model reads: system prompt, `## Context`, the loop's notes |
| `apps/chat/src/agent/context.rs` | fitting the window: clipping old results, the summary of older turns |
| `apps/chat/src/agent/parse.rs` | tool calls written as text (JSON or markup), for models without native calls |
| `apps/chat/src/agent/stream.rs` | server-sent events into an answer (text, reasoning, calls, usage) |
| `apps/chat/src/agent/sees.rs` | whether the model in use is given pictures |
| `apps/chat/src/attach.rs` | attached files for the model: the list of paths, pictures made small, content parts |
| `apps/chat/src/files.rs` | attached files on screen (lite-ui's `attachments` and `thumbs`) |
| `apps/chat/src/net.rs` | `curl` requests, streaming, cancel |
| `apps/chat/src/store.rs` | conversations on disk |
| `apps/chat/src/far.rs` | the chat on another screen, over a private socket: the phone, and the thread of the experimental session ([thread.md](thread.md)), where `LITE_CHAT_ON=lite-thread` leaves the engine running with no window |
| `apps/chat/src/ai.rs` | the link with the assistant's dots in lite-dock |
| `apps/chat/src/voice.rs` | the voice daemon's side: listening once for a question, reading the answer aloud ([voice.md](voice.md#the-chat-and-the-dock)) |
| `ui/src/chat.rs` | lite-ui's chat controls: pending row, thinking fold, line of steps, result row, ask card, stopped mark, context gauge |

## A turn

Send starts a turn on a worker thread. The thread streams the model's answer and
sends events back through a channel and a wake pipe, so the UI thread sleeps in
`poll` like every Lite app. Closing the panel does not stop the turn.

1. The user's message gets a `## Context` block in front: the local date, time
   and time zone, the open windows (from sway, the focused one marked) and the
   interface language. The system prompt never changes during a chat (the name,
   the app index, and the summary when there is one), so a provider can cache it.
2. The request carries the tools: four built-ins and the tools of the apps
   already loaded in this chat.
3. The model answers with text, tool calls, or both. Text streams onto the
   screen. Reasoning (`reasoning_content`) streams into a Thinking fold.
4. Each call runs, its result goes back, and the loop asks the model again, up
   to 40 steps. Then a closing request without tools asks for a short reply of
   what was done and what is left.

### Tools and tokens

The model first sees only an **index**: one line per installed app (its id, its
desktop entry's summary, its tool names), read from the MCP catalog cache
without starting any server. The tools it can call are:

| Tool | What it does |
|---|---|
| `use_app` | loads an app: its rules (the server's `instructions`) come back as the result, its tools join the request |
| `ask_user` | a question card: options as buttons, a free answer field (`allow_text`), `secret` for a password |
| `plan_propose` | a plan card: Approve, Ask for changes (with a note), Cancel |
| `choose` | a choice card: one row per option, with a hint; unavailable options are dimmed |
| `generate_image` | draws or changes a picture ([below](#pictures)); there only when somebody draws |

Calling an app's tool directly loads the app too. Loaded apps are remembered in
the conversation, so the next turn starts with them.

**A model on this computer keeps one list of tools for the whole chat.** Models
like Qwen4 and Neutrino-2 read the tools before the conversation, so a list that grows
makes them read everything again, at 100 to 240 tokens a second. There `use_app`
answers with the app's rules and the schemas of its tools, and one more built-in,
`call_tool` (the tool's name and its arguments), runs them; approvals and cards are
the same. Those answers are not clipped with the old results, and come back after a
summary took them away. The servers the user added still join the list.
`LITE_CHAT_STEADY_TOOLS` (0 or 1) decides it for a measurement.

Seven questions in one chat that load four apps, on a Radeon 5500M (one run each):

| Model | The list grows | One list |
|---|---|---|
| Qwen4 (Strata) | 317 s, 24,882 prompt tokens read | 148 s, 8,442 |
| Neutrino-2 (llama.cpp) | 203 s, 27,805 | 108 s, 10,238 |

Measured with all seven apps installed (the fake service logs every body):

| Part of a request | Characters | About |
|---|---|---|
| system prompt with the index | 2,816 | 1,000 tokens |
| tools, nothing loaded (built-ins and `use_app`) | 1,610 | 400 tokens |
| tools, Notes loaded | 6,855 | 1,700 tokens |
| tools, every app loaded | 30,976 | 7,700 tokens |

LiteAura sent 52.9K characters of prompt for five plugins.

### The loop's rules (from LiteAura)

- **Repeats:** the same call with the same arguments three times in a row ends
  the loop with a closing reply.
- **Results:** a result goes back as a `tool` message (for calls written as
  text, as a user message starting `[Done]`). A call to an unknown tool gets the
  three closest names; a call with wrong arguments gets `Correct use:` with the
  tool's parameters.
- **Unreadable answers:** a call the parser cannot read is sent back with a hint,
  twice at most, then the loop closes.
- **Text calls:** a model without native function calling can write a call as
  JSON or as `<tool_call>` markup; it is parsed and run the same way, and the
  text around it is shown.
- **Old results** over 2,000 characters are clipped to their head and tail once
  five newer results exist, with a note saying how much was cut.
- **The window:** the request is kept under 80 % of the model's context window
  (from a table of known models, 32K when unknown). Past 60 % (or 40 messages),
  older turns are summarized in the background by a request of their own; the
  notes go at the end of the system prompt and the summarized messages leave the
  log. A gauge beside Send shows how full the window is, from half of the way
  to that summary on.
- **Titles:** after the first answer a short request asks for a 2 to 4 word
  title.
- **Stop:** Stop (the Send button while working, Escape, or `lite-chat stop`)
  kills the request. What was already written stays, dimmed, marked Stopped; the
  log gets a note that the user stopped it, and calls not run yet get `Stopped`.
- **Steering:** a message sent while the assistant works shows as a queued
  bubble and goes to the model before its next step. One that arrives after the
  last step starts the next turn.

### What the thread shows of it

Everything the assistant does between two pieces of its text is one slim line:
the app's icon and a summary ("PDF · Read 12 times", "PDF, Files · 14 steps").
While it works, the spinner and the current step take the place of the icon and
the summary in that same line, so the thread does not grow. A click opens a list
with a row per step, equal ones counted together, and a row opens its fields. A
failed step only puts an error sign on the line; the reason is inside.

What the user asked to have stays visible by itself: approvals and questions,
and what was made, changed or removed (one row per app and kind with a strip in
the app's color, which opens the app). A result that names a picture (`cover` or
`picture`, a file on this computer: what Music plays) shows on it, with its
button to pause; a server the user added cannot show one. A tool counts as such by the verbs in its name, unless its app
marks it read-only. The grouping is computed from the stored rows
(`view.rs`, `Steps`), so an old conversation shows the same without a migration,
and a closed line lays out nothing of what is in it.

### Attached files

The words of a message with files end in `## Attached files`, one line each with
the full path, type and size: every model gets this, so the apps' tools can work
on the file. A message of the log keeps the paths (`files`), never the pictures.

PNG, JPEG, GIF, WebP and BMP pictures also go to a model that sees them, as
`image_url` content parts holding a JPEG data URL (long side at most 1536 px,
turned as the camera held it). The newest 8 go with each request (3 on Groq),
the older ones stay as paths. Whether the model sees them
(`lite_ai::vision`, `agent/sees.rs`):

1. what the service documents: Gemini and most of OpenAI's models do; DeepSeek's
   Flash models do, its Pro models do not;
2. else what the server says: `input_modalities` or `capabilities.vision` in
   `GET /models` (OpenRouter, Mistral), and for a server nearby `/props`
   (llama.cpp), `/api/show` (Ollama) and `/api/v0/models` (LM Studio);
3. else (Groq, xAI, Together, vLLM and others) the pictures are sent, and when
   the service answers with an error the request goes again without them. The
   answer is remembered while the chat runs.

Mistral takes `image_url` as a string, the others as `{"url": ...}`.

### Pictures

With somebody chosen in Settings › Assistant › Images ([ai.md](ai.md#images)) the
model can call `generate_image`: `prompt`, and if it wants `size` (`1024x768`),
`seed` and `image`, the path of a picture to change (the original is only read).
Otherwise the system prompt says where the user can choose. While it draws, the
line of steps says how far it is and Stop ends it. The picture is saved in
`Generated`, in the user's pictures folder, and is shown whole in the thread, in
its own shape; a click opens it.

A service that is paid asks first, with the price of a picture where it is
published. **Allow for this chat** counts for pictures only and until the chat's
program closes, and "allow" given to other tools never counts for pictures. A
picture that was not attached to this chat or drawn in it asks each time before
it is sent to a service or to a server that is not this computer.

### Approvals

A tool that is not read-only and not marked `destructiveHint: false` in its MCP
annotations (MCP's default is destructive) asks first. The approval card shows the
app, the call and its arguments, and three buttons: **Deny** (the model is told
not to try again), **Allow for this chat** (this tool asks no more in
this conversation; the others still do), **Allow**. The card shows the whole call; of
one over 12 000 bytes, its start and its end.

A tool that goes out to the network asks too when the chat has used an app with
the user's own things (mail, files, notes...) and the address is one that neither the
user nor a tool gave: a text the assistant read could have asked it to carry
something out in an address. What Mail, Feeds and Browser read is marked for the
model as written by others. A card that waits while the panel is closed makes the
assistant's dots in the dock livelier (`ai asks 1`).

A tool of a server the user added ([mcp.md](mcp.md#the-users-servers)) asks at the
server's first use, even when it says it only reads; the card names the
server and offers **Always allow** for this tool instead of the whole chat.

Every card goes inert once answered and shows its outcome (Allowed, Denied,
the chosen option, Approved...). A card left waiting when the turn ends (Stop)
shows Expired.

### Thinking

The level is Settings › Assistant's (Off, Low, Medium, High,
[ai.md](ai.md)); the top's brain button turns it off and back to the last
level. On: `reasoning_effort` `"low"`, `"medium"` or `"high"`
(and DeepSeek's `thinking: {"type": "enabled"}`). Off: DeepSeek's `disabled`,
otherwise `reasoning_effort: "none"` and `chat_template_kwargs.enable_thinking:
false` (for local servers). Every request also asks for
`stream_options.include_usage`. A service that answers 400 or 422 gets the request again without
these fields; the chat then remembers that this service and model refuse them,
greys the button and tells lite-dock `ai think unsupported`.

## The MCP pool

Which servers and tools there are, and which are off, is decided in Settings ›
Assistant › Tools and read from one file by both ([mcp.md](mcp.md#the-users-servers)).
A change counts from the next step of a running turn: what is off is neither
described to the model nor callable.

The servers start on the first call of one of their tools (`lite-<app> --mcp`)
and stop after 60 s unused. The chat wakes at the pool's next reap time; nothing
polls. The catalog (summaries, tool names) comes from the cache in
`~/.cache/lite/mcp/`, refreshed when a desktop entry or binary changed.

## Files

| Path | What |
|---|---|
| `~/.config/lite/ai.json` (0600) | the service, key, model, name, thinking level, saved setups: shared with Settings › Assistant ([ai.md](ai.md)) |
| `~/.config/lite/chat.conf` (0600) | `detached`, `current` (the open chat). An older chat.conf with `base_url`, `api_key`, `model`, `name`, `think` is imported once into `ai.json` |
| `~/.local/share/lite/chat/chats.json` | the history list: id, title, last message, time |
| `~/.local/share/lite/chat/<id>.json` (0600) | one chat: what the screen shows (rows), what the model reads (log), loaded apps, summary, Allow for this chat |

The single `~/.local/share/lite/chat.json` of earlier versions becomes the first
chat of the history (the old file is renamed `chat.json.migrated`).

## The service

The service, model, name and thinking come from Settings › Assistant
(`lite_ai::Config`, [ai.md](ai.md)): Ollama's `/v1` or an OpenAI-compatible
endpoint. The settings and Configure buttons open that page
(`lite-settings assistant`); only where lite-settings is not installed does
the chat show its own small form (base URL, key, model, name), which writes
the same file. The chat reads the file again before a turn and when Settings
sends `reload`. AI off in Settings makes the chat ask to configure.

Before each turn the chat calls `lite_ai::launch::before_request`: a server on
this machine that Lite knows how to start (Lite's Ollama, the local model, a
saved setup's start command) is started when it is down, and stopped after
the idle time; a local server with no way to start it that does not answer
ends the turn with an error that says so. The context window is the saved
setup's when it fixes one, else the model family's (`lite_ai::context`).
Summaries go to the model Settings chose for them, else to the chat's.

## Commands and messages

```sh
lite-chat ask "write a note that says milk and bread"    # opens the panel and sends it
lite-chat [show|hide|toggle|new|history|stop|think on|think off]
```

`ask` starts lite-chat when it is not running. The messages it takes and the
ones it sends to lite-dock are in [messages.md](messages.md).

`listen single` (a double tap or a long press on the assistant's dots) asks lite-voice to
listen once; the words heard become the question, as `ask` would send them,
and the answer is read aloud after a spoken question (Settings › Voice says
when). `stop` also stops the reading.

A turn whose answer will be heard is a conversation: the message carries the
rules for spoken replies (plain sentences, no Markdown) and no card is shown.
`ask_user`, `choose` and `plan_propose` make the assistant ask aloud; a tool
that needs approval is parked with its exact arguments and runs only if the
user's next spoken words, within two minutes, are a plain yes. Only a password
still opens its card. When the answer read aloud asks something, the microphone
opens by itself at its end; silence closes it.

The daemon's answers (`voice ...`) arrive on the chat's own socket.

## Testing

- `model_bench` (ignored, needs a model that runs) asks those seven questions and
  prints the time, the prompt read again and the tools: how to start it is at the top
  of `apps/chat/src/agent/model_bench.rs`.
- `cargo test -p lite-chat` runs the unit tests and two live tests against
  `apps/chat/tests/fake_openai.py`, a scripted OpenAI-compatible service
  (streaming, reasoning, native and text calls, errors, refused fields, delays).
  The second live test builds a sandbox with the seven apps' real MCP servers
  (from `target/debug`: build them first) and prints the request sizes.
- Visual checks run in a headless sway (`scripts/sway-headless.sh` in LiteAura's
  tree) with the fake service: point `openai_base_url` at it in a private
  `XDG_CONFIG_HOME` (`lite/ai.json`, or an old-style `lite/chat.conf` that is
  imported).
- Real services: put `LITE_TEST_AI_BASE_URL`, `LITE_TEST_AI_KEY` and
  `LITE_TEST_AI_MODEL` in a private file and write them into a sandbox
  `ai.json`; keep such runs few and short.
