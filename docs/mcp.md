# MCP: every app serves its own tools

LiteAura's plugins gave its agent "skills": markdown pasted into the system
prompt and tools called through LiteAura's own JSON protocol. Lite has no agent
host. Instead **every app is an MCP server** (Model Context Protocol, revision
2025-06-18): `lite-<app> --mcp` answers JSON-RPC on stdin and stdout and opens no
window. lite-chat (and any other MCP client) is the client. The user can add
servers of their own, and turn any server or tool off ([below](#the-users-servers)).

The tools are LiteAura's agent tools, ported: the same names, parameters and
result JSON, calling the app's ported core and the same files and database the
window uses. The skill text became the server's short `instructions` and the
tools' descriptions and JSON Schemas.

The library is `lite-mcp` (`mcp/`): the server, the client, the catalog with its
cache, the lazy pool, the list of servers with what is off, and the client's side
of HTTP and OAuth (through the `curl` program). No async runtime.

## The protocol subset

Transport: stdio, one JSON-RPC 2.0 message per line (UTF-8, no embedded
newlines). Stdout carries only protocol messages; anything else goes to stderr.
The server ends when its stdin closes (MCP's stdio shutdown).

| Message | Direction | What it does |
|---|---|---|
| `initialize` | client to server | `{protocolVersion, capabilities, clientInfo}`, answered with `{protocolVersion, capabilities: {tools: {listChanged: false}}, serverInfo: {name, version, title}, instructions}` |
| `notifications/initialized` | client to server | no answer |
| `ping` | either way | answered with `{}` |
| `tools/list` | client to server | `{cursor?}`, answered with `{tools, nextCursor?}` (100 tools a page) |
| `tools/call` | client to server | `{name, arguments}`, answered with `{content: [{type: "text", text}], structuredContent?, isError}` |
| `notifications/cancelled` | client to server | sent by the client after a timeout; the synchronous server ignores it |

- **Versions.** A server answers the client's `protocolVersion` when it is
  2025-06-18, 2025-03-26 or 2024-11-05, and 2025-06-18 otherwise.
- **Tools** carry `name`, `title`, `description`, `inputSchema` (a JSON Schema
  object) and `annotations`. A hint equal to MCP's default is left out, so the
  defaults matter: a tool is destructive and reaches the network unless it says
  otherwise. A read-only tool says `readOnlyHint: true`; a change that deletes
  nothing says `destructiveHint: false`; `idempotentHint: true` where it holds;
  every local tool says `openWorldHint: false`. The title is written once.
- **Results.** A tool's JSON result is `structuredContent` (when it is an object)
  and, serialized, the one `text` item, as the spec asks for compatibility.
- **Errors.** A failed tool (bad arguments, a missing note, a core error) is a
  result with `isError: true` and the message as text, so the model can read it
  and retry; the messages are LiteAura's. Protocol mistakes are JSON-RPC errors:
  `-32700` parse error (id null), `-32600` invalid request (a batch, a wrong
  `jsonrpc`, an id that is not a string or number), `-32601` unknown method,
  `-32602` unknown tool, arguments or params that are not objects, a bad cursor.
- **Argument checks.** Before a handler runs, the server checks the schema's
  `required` keys and the `type` and `enum` of each property given (an explicit
  `null` counts as absent). Ranges are left to the handler, which clamps as
  LiteAura did. Properties the schema does not name pass through.
- **Aliases.** LiteAura's alternative tool names (`calculate` for
  `calculator_eval`) still work in `tools/call` but are not listed: they cost no
  tokens. Parameter spellings are not aliased: the schema is the contract.
- Not used: resources, prompts, sampling, logging, `listChanged`, progress.

## Token cost

The model reads an app's `instructions` and tool list on every request that
carries them, so both are kept short:

- `instructions`: only what no tool description says: when to use this app
  rather than another, the id rules, the two to four rules that matter. Under
  about 120 words, no example calls.
- Tool descriptions: one or two sentences. Parameters are described only when
  the name does not say it all. No synonym lists.
- A client first sends the model only an **index**: per app its one-line
  summary (the desktop entry's `Comment`) and its tool names, all read from the
  catalog cache. An app's full schemas and instructions go in only when the model
  asks for that app.

`lite-mcp size` prints, per installed app, the index and the full size in
characters (about four per token); `scripts/mcp-bench.py` measures the built
binaries. On LiteAura 0.6.2's tools, ported (measured before the `*_pins`
tools: an app with pinned tags now has one tool more than its row says):

| App | Tools | Instructions | Full (instructions + tools/list) | Index (tool names) |
|---|---|---|---|---|
| lite-calculator | 3 | 365 chars | 1,616 chars, ~400 tokens | 63 chars |
| lite-clock | 4 | 592 | 3,500, ~875 | 54 |
| lite-notes | 15 | 668 | 6,764, ~1,690 | 204 |
| lite-tasks | 6 | 700 | 6,132, ~1,530 | 80 |
| lite-monitor | 3 | 611 | 2,082, ~520 | 49 |
| lite-contacts | 13 | 640 | 7,529, ~1,880 | 224 |
| lite-calendar | 15 | 687 | 8,997, ~2,250 | 299 |
| lite-files | 14 | 590 | 5,430, ~1,360 | 187 |
| lite-feeds | 16 | 407 | 7,496, ~1,870 | 240 |
| lite-editor | 6 | 550 | 3,891, ~970 | 83 |
| lite-pdf | 12 | 417 | 6,331, ~1,580 | 157 |
| lite-photos | 15 | 682 | 8,166, ~2,040 | 210 |
| lite-reader | 14 | 688 | 10,055, ~2,510 | 227 |
| lite-music | 20 | 782 | 12,554, ~3,140 | 337 |
| lite-mail | 14 | 389 | 8,373, ~2,090 | 179 |
| lite-word | 17 | 611 | 8,325, ~2,080 | 192 |
| lite-calc | 14 | 473 | 8,758, ~2,190 | 158 |
| lite-impress | 12 | 505 | 10,251, ~2,560 | 146 |
| lite-studio | 20 | 817 | 14,647, ~3,660 | 378 |
| all nineteen | 233 | 11,174 | 140,897, ~35,220 | 3,464 (+ summaries) |

LiteAura's full prompt carried 52.9K characters for five plugins (13.6K in its
index mode). Here the index is about 1K characters plus one summary line per
app, and an app's full text goes in only when the model asks for it.

## Serving tools from an app

```rust
// src/mcp.rs
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use serde_json::{json, Value};

pub fn run() -> i32 {
    let info = ServerInfo::new("lite-calculator", env!("CARGO_PKG_VERSION")).title("Calculator");
    match lite_mcp::serve_stdio(&info, include_str!("../mcp/instructions.md").trim(), tools()) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

fn tools() -> Vec<Tool> {
    vec![Tool::new("calculator_history", history)
        .title("Calculation history")
        .description("Recent calculations, newest first: expression, result, at (UTC).")
        .aliases(&["calc_history"])
        .schema(json!({
            "type": "object",
            "properties": { "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 } }
        }))
        .read_only()]
}

fn history(a: &Value) -> Result<Value, ToolError> {
    let limit = a.param_u32("limit").unwrap_or(20).clamp(1, 100);
    // ...
    Ok(json!({ "count": 0, "history": [] }))
}
```

```rust
// src/main.rs: the first thing in main(), before the theme, the translations,
// the database and any Wayland connection.
if std::env::args().nth(1).as_deref() == Some(lite_mcp::FLAG) {
    std::process::exit(mcp::run());
}
```

- `Tool::new(name, handler)` with `.title`, `.description`, `.schema`,
  `.aliases`, and the hints `.read_only()` (also idempotent), `.destructive()`,
  `.idempotent()`, `.open_world()`.
- **Destructive**: every delete or permanent action, and every tool LiteAura
  asked the user to approve first. A client asks before calling one.
- The handler gets the arguments object and returns the result JSON or a
  `ToolError`. Any error that can be shown converts with `?` (the cores'
  `AppError`, `io::Error`, `String`).
- `lite_mcp::Args` reads arguments as LiteAura's `ParamHelpers` did
  (`param_str`, `param_u32`, `param_bool`, `require_str`, ...): a value of
  another type is `None`, so the tool's default applies.
- `apps/<app>/mcp/instructions.md` holds the instructions; `mcp/skill.md`, where
  present, is LiteAura's skill text it was written from.
- **Start fast and small.** The `--mcp` path loads no fonts, icons, theme or
  translations and connects to no display; the database is opened (and
  migrated) on the first tool call, not before `initialize`.
- Everything runs on one thread: a request is read, answered, and the next one
  is read.

## The window follows

The server and the window are separate processes on the same files. After a
tool changes data it sends `refresh` to the app (`lite_core::bus::send(APP,
"refresh")`) and to its widgets process (`<app>-widgets`); both read their data
again ([messages.md](messages.md)). A message to an app that is not running is
dropped, which is fine: it reads the files when it starts.

Files written by both sides are re-read before each write (the calculator's
`history.json`), and SQLite databases are shared as they are (each process has
its own connection).

## Finding the servers: the desktop key

An app with a server says so in its desktop entry:

```ini
Exec=lite-notes
X-Lite-MCP=--mcp
```

The server command is the entry's program (the first word of `Exec`, found on
`PATH`) followed by the words of `X-Lite-MCP`. Entries are read from
`$XDG_DATA_HOME/applications` (else `~/.local/share/applications`) and then each
of `$XDG_DATA_DIRS`; an id found first hides the same id further on, as in the
launcher. `lite_mcp::catalog::discover(lang)` returns one `AppEntry` per app:
id, name, summary (`Comment`, localized when asked), the program and its
arguments.

## The catalog cache

A client must not start ten servers to learn what tools exist, least of all on
the 953 MB netbook. Each app's `initialize` answer and `tools/list` are cached in

```
$XDG_CACHE_HOME/lite/mcp/<app>.json      (else ~/.cache/lite/mcp/<app>.json)
```

keyed by the program's path, modification time (nanoseconds) and size, and the
`X-Lite-MCP` arguments:

```json
{
  "version": 1,
  "key": { "path": "/usr/local/bin/lite-notes", "mtime_ns": "1797...", "size": 1234567, "args": ["--mcp"] },
  "described_at": 1797000000,
  "app": { "id": "lite-notes", "name": "Notes", "summary": "Notes: markdown notes ..." },
  "initialize": { "protocolVersion": "2025-06-18", "serverInfo": {}, "instructions": "..." },
  "tools": [ { "name": "notes_create", "inputSchema": {}, "annotations": {} } ]
}
```

- `AppEntry::cached()` returns the cached description when the key still
  matches; `AppEntry::describe(timeout)` returns it, or starts the server, reads
  `initialize` and every `tools/list` page, stops it and writes the cache.
- `Described` has `instructions()`, `server_info()`, `tool_names()` (with the
  summary, the index), `tool(name)` (one full schema, on demand) and
  `full_chars()`.
- Installing a new version of an app changes its program's mtime and size, so
  the next client start reads its tools again; nothing else is needed.

## The client and the lazy pool

`lite_mcp::Client` starts a command with piped stdin and stdout (stderr goes to
the client's stderr, that is the session log), sends `initialize` and
`notifications/initialized`, and then:

- `list_tools(timeout)` follows `nextCursor`, at most 50 pages;
- `call(name, arguments, timeout)` returns `CallResult {content, structured,
  is_error}` (`text()` joins the text items);
- `request(method, params, timeout)` for anything else.

A thread reads the server's stdout into a channel, so every wait has a timeout.
After a timeout the client sends `notifications/cancelled` and skips the late
answer when it comes. Lines that are not JSON are skipped. A server's own
requests are answered (`ping`) or refused (`-32601`). `shutdown(grace)` closes
stdin, waits up to `grace`, then kills; dropping a client does the same with a
200 ms grace.

`lite_mcp::Pool` holds the catalog's apps and their running servers:

- `call(app, tool, arguments)` starts the app's server on first use (8 s start
  timeout; 120 s per call by default) and refreshes a stale cache entry while it
  runs anyway.
- A server that timed out is stopped (it may be stuck); one that exited is
  started again on the next call.
- Nothing runs in the background: the owner calls `reap()` from its own timer,
  waking at `next_reap()`, and every server unused for `idle` (60 s by default,
  `Pool::with_idle`) is stopped with a 3 s grace. A chat that sleeps when idle
  stays at zero CPU, and so do its stopped servers.
- `describe_all()` gives every app's description, starting only the servers
  whose cache is missing or stale.

## lite-chat as the client

lite-chat ([chat.md](chat.md)) is the client the servers are made for:

- **Index first.** Its system prompt lists every app in one line (id, the
  desktop entry's summary, the tool names) from the catalog cache; no server
  starts for it. The system prompt stays the same through a chat, so a provider
  can cache it.
- **Schemas on demand.** The request carries only four built-in tools
  (`use_app`, `ask_user`, `plan_propose`, `choose`) until the model loads an
  app with `use_app`, whose result is the server's `instructions`; from then on
  that app's tools go with every request of the chat. A direct call to a tool of
  an app not loaded yet loads it as well.
- **Annotations drive approvals.** A tool that is not `readOnlyHint` and not
  `destructiveHint: false` asks the user before it runs.
- **What is off is off.** Before each step the chat looks at the settings file's
  state; a server or tool turned off meanwhile leaves the index and the request, and
  `Pool::call` refuses it whatever the model writes. A call that runs when its
  server is turned off ends, and the server stops.
- **Results** go back as the text content, capped at 64 KB (an error adds the
  tool's correct use); the card on screen shows up to four meaningful fields of
  the structured content (ids and `*_at` times left out). Old results are clipped as the chat grows.
- **One pool per chat process**, shared by the turns: a server started for one
  turn serves the next, and stops after 60 s unused. The chat reaps from its own
  timer and is otherwise asleep.

With all seven apps the first request of a chat carries about 2,700 characters
of system prompt and 1,600 of tools; loading Notes adds about 5,200.

## The user's servers

Settings › Assistant › Tools (`lite-settings tools`) shows Lite's apps and the
servers the user added. Lite's come from the desktop entries, are on from the
moment they are installed, and can only be turned off. The user's can be added,
changed, turned off and removed. Each server's tools have a switch of their own.

`lite_mcp::servers` is the one place that knows the list: the chat (which also
answers the voice) and Settings both read `servers::all` and `Choices`.

### The file

`~/.config/lite/mcp.json`, mode 0600, written whole under a lock:

- `off`, `off_tools`: only what is off; a newly installed app is not in it, so it
  is on.
- `servers`: the user's, each with its id, name, switch, command or address, and
  the fingerprint (`ok`) of the definition the user agreed to.
- `allowed`, `used`: what "Always allow" and the first use stored, below.

The tokens of a sign-in are in `mcp-tokens.json` beside it, also 0600. Neither
file ever syncs ([sync.md](sync.md)): a secret stays on its computer, and a
command agreed to on one does not run on another. A file that cannot be read is
set aside, not overwritten.

### Adding

One field takes an address, a command line, or JSON; the clipboard button takes
the same from the clipboard. `lite_mcp::import::parse` reads the forms servers
print in their instructions: `mcpServers`, VS Code's `servers` (also inside
`mcp`), Zed's `context_servers`, one server alone, a fenced block, comments and
trailing commas. Values left open (`${input:...}`, `<your key>`, `YOUR_API_KEY`)
become empty fields. One server opens in the form; several are added turned off.
Pasting never runs or contacts anything. A store of servers can use the same path:
`import::parse`, then `Choices::put`.

A command is a program and a list of arguments. No shell sees it, so `;`, `$` and
`|` are plain characters. Before a command is saved, the exact words, the folder
and the names of its variables are shown to be allowed; the same for an
unencrypted address in a private network. The fingerprint stored then covers the
whole definition: when anything in the file differs from it, the server does not
start until it is allowed again. Plain `http` to a public address is refused.

### Two transports

**A command** speaks stdio. It gets a small environment (`PATH`, `HOME`, the
language and the like, plus its own variables), not the session's: no API keys of
other programs. It runs in a process group of its own, so what it started ends
with it, with a limit on its memory, and is the first to go when memory runs out.
*Isolated*, offered where `bwrap` (bubblewrap) is installed, hides the home folder
and makes the system read-only; the server writes only in
`~/.local/share/lite/mcp/<id>`.

**An address** speaks streamable HTTP, through `curl`; headers and tokens go to it
through a pipe, never on its command line. The client speaks revision 2026-07-28
(no session: `server/discover`, then every request on its own), falls back to
`initialize` for older servers (2025-11-25 and before), and to the HTTP and SSE
transport of 2024-11-05. Redirects to another origin are not followed with
secrets.

**Signing in** follows the authorization part of the specification: the server's
401 leads to its resource metadata (RFC 9728) and the authorization server's
(RFC 8414 or OpenID), the browser opens, and the answer comes back to a port on
127.0.0.1. PKCE with S256, the `resource` parameter and the check of `iss` are
always on. Tokens are renewed when they run out. Not there yet: client ID metadata
documents (they need a page published at a fixed https address); a service that
offers neither those nor dynamic registration needs a client ID typed in the form.
A stream that breaks is not resumed with `Last-Event-ID`; the call fails and the
model can repeat it.

### Trust

A server of the user's is a stranger:

- The first use asks, whatever the tool says about itself. Then a tool that calls
  itself read-only runs, and any other asks each time.
- *Always allow* on the question remembers the tool as it was: name, description,
  schema and hints. When the server changes any of them, it asks again.
- Names are given a prefix, `<server>__<tool>`, so no server can take the name of
  an app's tool or of another server.
- Descriptions and results reach the model marked as data of that server, with
  its limits: 500 tools, the length of each text, 4 MB a message, 64 KB of a
  result to the model.
- Secrets are never shown, logged or given to the model. What a failing server
  wrote is shown in Settings with them taken out; the chat drops it.

Limits: 60 s to start (`npx` and `uvx` download the first time), 120 s a call,
stopped after 60 s unused, like the apps' servers.

### Tests

`mcp/tests/fake_mcp.py` is a server for both transports, in every revision above,
that can be slow, crash, answer endlessly, claim to be read-only, or leak its
secrets into errors. `mcp/tests/foreign.rs` runs it against the client and the
pool, `apps/chat/src/agent/live_tests.rs` against the whole loop.

## Testing a server from a shell

A raw session, one request per line:

```sh
lite-calculator --mcp <<'EOF'
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"sh","version":"0"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"calculator_eval","arguments":{"expression":"2^10"}}}
EOF
```

Each answer is one line of JSON (`| jq .` makes them readable). The `lite-mcp`
command does the same through the catalog:

```sh
lite-mcp apps                                  # apps with a server, summaries, cache state
lite-mcp tools lite-notes                      # initialize answer and full tool list
lite-mcp call lite-calculator calculator_eval '{"expression":"2^10"}'
lite-mcp size                                  # index and full size per app
```

`lite-mcp` is a developer tool (`cargo run -p lite-mcp -- apps`); it is not
packaged.

In Rust tests, `lite_mcp::testing::Sandbox` runs `lite-<app> --mcp` with its
own `HOME` and `XDG_*` folders, and `Sandbox::listen("lite-<app>")` takes the
app's message socket to check that `refresh` was sent. Every app's
`tests/mcp.rs` calls each tool through the real binary and checks the data on
disk the way the window reads it.

## Per-app tools

R: read only (`readOnlyHint`), D: destructive (`destructiveHint`), I:
idempotent, N: reaches the network (`openWorldHint`). A blank is a local change
that deletes nothing.

### lite-calculator

Data: `~/.local/share/lite/calculator/history.json` (newest first; each entry
now also keeps `at`, the UTC time, as LiteAura's table did).

| Tool | Arguments | Result | Hints |
|---|---|---|---|
| `calculator_eval` | `expression` | `expression`, `result`, `result_text` | |
| `calculator_history` | `limit?` (1-100, 20) | `history[{expression, result, at}]`, `count` | R |
| `calculator_clear_history` | | `cleared` | D I |

### lite-clock

Data: `~/.local/share/lite/clock/clock.db`. Alarms and timers changed by a tool
must ring with the window closed: when no `lite-clock` runs and there is a
display, the server starts `lite-clock background`, which runs without a window,
rings what is due and quits when nothing is left (LiteAura's host rang them).
`clock_alarm`, `clock_timer` and `clock_world` carry LiteAura's `action`
parameter, which includes deleting, so they are marked destructive. World clock
changes refresh only the window (the widgets show no cities).

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `clock_alarm` | action?, alarm?, days?, enabled?, in_minutes?, label?, snooze_minutes?, sound?, time? | D | Create, list, delete, switch on/off or change alarms. Returns the alarm with rings_in and rings_at. |
| `clock_timer` | action?, all?, duration?, hours?, label?, minutes?, preset?, seconds?, sound?, timer? | D | Start, list, cancel, pause, resume or extend countdown timers; several can run at once. |
| `clock_world` | action?, city? | D | Add, list or remove the cities of the Clock window's world clock. List gives each city's time, UTC offset and whether it is day. |
| `clock_time_in` | city | R | The current time in a city or time zone: local_time, local_date, weekday, offset, difference from here, is_day. |

### lite-notes

Data: `~/.local/share/lite/notes/notes.db`, the window's database. `note_id` is
an id the tools return or a note's exact title. Export and import work in the
user's home, like the window's Export. A note open with unsaved typing in the
window keeps the typing: the window's next save wins over a change made by a
tool to that same note.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `notes_create` | body?, color?, pinned?, tags?, title? |  | Create a markdown note. Without a title the first line is the title; #hashtags in the body become tags. |
| `notes_list` | limit?, tag?, view? | R | List notes, pinned first, then most recently changed. Each with note_id, title, excerpt, tags, checklist progress. |
| `notes_search` | limit?, query?, tag?, view? | R | Full-text search in titles, bodies and tags (prefix matching, accents ignored). Each result has `match`, the passage found. |
| `notes_read` | note_id | R | One note in full: markdown body, tags, state, dates. |
| `notes_update` | body?, color?, mode?, note_id, title? |  | Change a note's body, title or color; only what is given changes. To edit one line, read the note and send the whole body. |
| `notes_check` | done?, item, note_id |  | Tick or untick a checklist item of a note; without `done` it toggles. |
| `notes_tag` | add?, note_id, remove? |  | Add or remove tags. Removing a tag written as #tag in the body keeps the word. |
| `notes_pinned_tags` | action?, position?, tag? |  | The tags the user keeps pinned in the window: list them (with all there are), pin, unpin or move one. Pin only what the user asks for. |
| `notes_pin` | note_id, pinned? | I | Pin a note to the top of the list, or unpin it. |
| `notes_archive` | archived?, note_id | I | Move a note to the archive (out of the main list, still searchable) or back. |
| `notes_delete` | confirm?, note_id, permanent? | D | Move a note to the trash (restorable for 30 days). permanent and confirm both true delete it for good. |
| `notes_restore` | note_id | I | Take a note out of the trash. |
| `notes_empty_trash` | confirm | D I | Delete every note in the trash for good. |
| `notes_tags` |  | R | The tags in use, with how many notes carry each. |
| `notes_export` | folder?, note_id |  | Save a note as a Markdown file (pictures included) in the user's home, never overwriting. Returns its home-relative path. |
| `notes_import` | path |  | Make a note from a .md or .txt file in the user's home. A leading # heading becomes the title, else the file name. |

### lite-tasks

Data: `~/.local/share/lite/tasks/tasks.db`. Reminders still ring only while the
window or its widgets run, as in the app.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `tasks_add` | due?, list?, notes?, priority?, quick?, remind?, remind_at?, repeat?, repeat_interval?, subtasks?, tasks?, time?, title? |  | Add a to-do or a reminder (title, or quick). Returns the task with task_id, or tasks and count. |
| `tasks_list` | date?, from?, include_completed?, limit?, list?, query?, to?, view? | R | List tasks, with today's date. Without a view or dates: every open task. |
| `tasks_complete` | task_id?, task_ids?, undo? | I | Mark a task done, or reopen it with undo. A repeating task gets its next occurrence (returned as next). |
| `tasks_update` | add_subtasks?, check_subtasks?, due?, list?, notes?, position?, priority?, remind?, remind_at?, repeat?, repeat_interval?, snooze_minutes?, subtasks?, task_id, time?, title?, uncheck_subtasks? |  | Change a task: only the fields passed change; "" clears one, repeat none stops repeating, remind false drops the reminder. |
| `tasks_delete` | confirm?, task_id | D | Permanently delete a task; needs confirm true. To mark it done use tasks_complete. |
| `tasks_lists` | action?, color?, confirm?, delete_tasks?, icon?, list?, name?, new_name?, order? | D | List, create, update, delete (confirm true; tasks go to the Inbox unless delete_tasks) or reorder lists. The Inbox cannot be changed. |

### lite-monitor

Readings are taken only inside a call (a 300 ms baseline on the first one;
calls less than 0.8 s apart share a reading, as in LiteAura); no sampler runs
between calls. `monitor_kill` refuses Lite's shell, the session, system and
other users' processes. LiteAura asked the user on screen first; here the
client's approval of a destructive tool is that confirmation.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `monitor_status` | detail? | R | Live summary: CPU, memory and swap, GPUs, temperatures, fans, battery, top processes, local AI processes, and findings (plain observations). |
| `monitor_processes` | limit?, query?, sort? | R | The top processes, sorted. cpu_pct is a share of one core; vram_mb, gpu_pct, local_ai and cannot_end appear when they apply. |
| `monitor_kill` | name?, pid?, signal? | D | End one of the user's processes by pid or name. Lite's shell, the session, system and other users' processes are refused. |

### lite-contacts

Data: `~/.local/share/lite/contacts/contacts.db` and `contacts.key`. Import and
export stay inside `$HOME`. `contacts_get` shows the contact in the window only
when the window is running (LiteAura opened it). On `refresh` the window now
reloads in every mode; a form being edited is kept.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `contacts_search` | favorites?, group?, limit?, query? | R | Find contacts by any word of name, nickname, email, phone, company, city or group (accent- and case-insensitive). |
| `contacts_get` | contact_id | R | Every detail of one contact; also shows it in the Contacts window when that is open. |
| `contacts_create` | account?, addresses?, birthday?, company?, department?, emails?, family_name?, favorite?, given_name?, groups?, middle_name?, name?, nickname?, notes?, phones?, photo_path?, prefix?, suffix?, title?, urls? |  | Add a contact; it needs at least a name, company, email or phone. Returns it with its contact_id. |
| `contacts_update` | account?, add_emails?, add_groups?, add_phones?, contact_id, remove_photo? |  | Change a contact: any contacts_create field, and only the fields given. A list given replaces the stored one; add_* append. |
| `contacts_delete` | confirm, contact_id?, contact_ids? | D | Permanently delete contacts, also from their CardDAV server. Only when the user asks. |
| `contacts_import` | account?, path?, vcf? |  | Import vCards (2.1, 3.0, 4.0) from a .vcf in the user's home or from text. A known UID updates that contact. |
| `contacts_export` | contact_ids?, group?, path?, query?, version? |  | Save contacts as a .vcf in the user's home: the ids given, else those matching query, else a group, else everyone. Never overwrites. |
| `contacts_birthdays` | days?, from?, to? | R | Birthdays in a date range, in date order, with the age reached when the year is known. |
| `contacts_pins` | action?, position?, tag? |  | The tags the user keeps pinned in the window: list them (with all there are), pin, unpin or move one. Pin only what the user asks for. |
| `contacts_groups` | action?, contact_ids?, group?, to? | D | List groups with member counts, or add/remove contacts, rename a group (to) or delete it (contacts stay). |
| `contacts_duplicates` |  | R | Groups of contacts that look like the same person (same email, phone or full name), each with a reason. |
| `contacts_merge` | contact_ids | D | Merge contacts into the first id, which gets the others' missing details; the others are deleted. |
| `contacts_sync` | account? | N | Two-way sync with the CardDAV accounts (added only in the Contacts window) and list them. |
| `contacts_settings` | birthday_reminders?, sort_order? | I | Read or change the preferences: a notification on birthdays, and list order by family or given name. |

### lite-calendar

Data: `~/.local/share/lite/calendar/calendar.db` and its `calendar.key` (CalDAV
passwords). Import and export stay inside `$HOME`. CalDAV calls run on a
current-thread tokio runtime only during the call. When a change brings a
reminder within 35 days and neither the window nor the widgets run, the server
starts `lite-calendar remind` (the windowless reminder mode). The window's
`refresh` now also starts its CalDAV interval check, for an account added by a
tool. A sync by a tool and one by the window at the same moment are not guarded
against each other.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `calendar_create` | all_day?, calendar?, date, description?, end_date?, end_time?, location?, recurrence?, reminders?, start_time?, title |  | Schedule an event; returns it with event_id. |
| `calendar_list` | calendar?, date?, from?, include_hidden?, limit?, month?, query?, to? | R | Events in a period, recurring ones expanded into occurrences (each with event_id and occurrence_date). |
| `calendar_get` | date?, event_id? | R | One day's events (date), or one event's stored record (event_id): a series shows rrule, exdates and overrides. |
| `calendar_update` | all_day?, calendar?, date?, description?, end_date?, end_time?, event_id, location?, occurrence_date?, recurrence?, reminders?, scope?, start_time?, title? |  | Change an event; only the fields passed change. For a series, scope all moves every occurrence by the same days. |
| `calendar_delete` | confirm?, event_id, occurrence_date?, scope? | D | Remove an event, or some occurrences of a series; needs confirm true. |
| `calendar_calendars` |  | R | List calendars and CalDAV accounts. |
| `calendar_calendar_create` | color?, name |  | Create a calendar. |
| `calendar_calendar_update` | calendar, color?, hidden?, new_name? | I | Rename, recolour, hide or show a calendar. Hidden calendars leave the views and fire no reminders. |
| `calendar_calendar_delete` | calendar, confirm? | D | Delete a calendar with all its events; needs confirm true. The default calendar cannot be deleted. |
| `calendar_import` | calendar?, ics?, path? |  | Import an .ics file from the home folder (path) or ICS text (ics). Events with a known UID are updated, not duplicated. |
| `calendar_export` | calendar?, event_id?, path? | I | Save one event (its whole series) or a calendar (default: the default one) as an .ics file in the home folder. |
| `calendar_account_add` | name?, password, sync_minutes?, url, username | N | Connect a CalDAV account (Nextcloud, iCloud app password, Fastmail, Radicale): discovers its calendars and syncs; stores nothing when the server refuses. |
| `calendar_account_update` | account, name?, password?, sync_minutes? | I | Change a CalDAV account's name, password or sync interval. |
| `calendar_account_remove` | account, confirm? | D | Disconnect a CalDAV account; its calendars leave this device (the server keeps them). Needs confirm true. |
| `calendar_sync` | account? | N | Sync CalDAV accounts now (default: all); returns pushed, pulled, removed and errors per account. |

### lite-files

Data: the files in the user's real home (`$HOME`) and on mounted drives
(`@volumes/<id>/…`); the sidebar bookmarks in
`~/.local/share/lite/files/files.db`, the window's database, opened only by
`file_bookmarks` and by a `file_move` of a folder when it already exists (the
bookmarks follow the folder). Paths are home-relative; absolute paths, `..`
and symlinks out of the home are refused. Deleting moves to `~/.Trash`; only a
path already inside it is deleted for good, and nothing on a drive is deleted
(no Trash there: the user deletes it in the window). `file_move` and
`file_copy` refuse the home itself as source or target, `file_copy` a folder
into itself (two guards LiteAura lacked). A change refreshes the window and the
widgets; a bookmark change only the window. The `action` enum of
`file_bookmarks` is checked by the schema, so `"Add"` is refused where LiteAura
lowercased it. Share links have no tools: LiteAura's plugin has none, and a public
link is the user's call in the window.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `file_list` | path? | R | List a folder, folders first; each entry has name, path, kind, size, modified (Unix seconds) and type flags. |
| `file_read` | path | R | Read a text file, cut at 256 KB (`truncated`). Binary files and non-regular files are refused. |
| `file_write` | append?, content, path | D | Create or overwrite a text file, or add to its end; missing parent folders are made. |
| `file_mkdir` | path | I | Create a folder and its missing parents. |
| `file_move` | from, to | D | Move or rename; `to` is the full new path. A file already there is replaced. |
| `file_copy` | from, to | D | Copy a file or a whole folder to the full path `to`. |
| `file_delete` | path | D | Move to the Trash (`trashed`: its `.Trash/…` path); a path inside `.Trash` is deleted for good (`deleted`). |
| `file_restore` | name?, path? |  | Put a trashed entry back in the home folder, by its name in `.Trash` or the path `file_delete` returned. |
| `file_search` | path?, query | R | Up to 100 entries whose name contains query (2 characters at least, any case), nearest first; skips the Trash. |
| `file_info` | path | R | Kind, size, modified, MIME type, is_image, is_text, is_pdf, is_office. |
| `file_compress` | format?, name?, path?, paths?, to? |  | Pack into a new .zip, .tar or .tar.gz next to the first item (or in folder `to`); never overwrites. |
| `file_extract` | path, to? |  | Extract into a new folder beside the archive (or in `to`); unsafe paths and zip bombs are refused. |
| `file_archive_contents` | path | R | The first 200 entries of an archive (`truncated` beyond), total_entries, total_size. |
| `file_bookmarks` | action?, name?, path? | D | List, add or remove the folders pinned to the Files sidebar; returns the list with `exists` per folder. |

### lite-feeds

Data: `~/.local/share/lite/feeds/feeds.db`, the window's database. OPML files
stay inside `$HOME`; downloads go to `~/Podcasts/<podcast>/`, on the window's
download thread when it runs, else on a thread of the server (an unfinished one
resumes when the window starts). `feeds_read` with no id reads the article the
window opened last (within six hours). Lite has no built-in player:
`podcasts_play` opens the episode in the default app and `podcasts_control` keeps
only the speed (the other ops return an error saying so). A change refreshes
the window and the widgets.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `feeds_list` |  | R | The subscriptions (news feeds and podcasts) with unread counts and folders, plus totals. |
| `feeds_subscribe` | folder?, title?, url | N | Subscribe to a news feed or podcast; url may be a website (its feed is found). Several feeds on a site return choices: call again with one url. |
| `feeds_unsubscribe` | feed | D | Remove a subscription and its items; its downloaded episodes are deleted. |
| `feeds_update` | feed, folder?, full_text?, keep_days?, keep_items?, title? | I | Change one subscription: only the fields given. |
| `feeds_folders` | name?, new_name?, op? |  | List, create, rename or delete folders; a deleted folder's feeds move to the top level. |
| `feeds_items` | feed?, filter?, folder?, limit?, query?, since_hours? | R | Articles and episodes, newest first, with item_id, feed, excerpt and episode state. |
| `feeds_read` | full?, item_id?, mark_read?, max_chars? | N | The text of one article, to summarise or answer about it; marks it read. Without item_id: the article open in the Feeds window. |
| `feeds_mark` | all?, feed?, folder?, item_ids?, older_than_hours?, played?, read?, starred? | I | Mark items read, starred or played; or everything read with all: true (optionally one feed, folder or older items). |
| `feeds_refresh` | feed? | N | Check feeds for new items now (they also refresh by themselves). |
| `feeds_suggest` | lang? | R | Starter news sources and podcasts for a language; nothing is subscribed. |
| `feeds_opml` | op?, path? |  | Import subscriptions from an OPML file or export them to one, inside the user's home. |
| `feeds_pins` | action?, position?, tag? |  | The tags the user keeps pinned in the window: list them (with all there are), pin, unpin or move one. Pin only what the user asks for. |
| `feeds_settings` | keep_days?, keep_items?, mark_on_scroll?, proxy_images?, refresh_minutes?, speed? | I | Read or change settings; no params reads them. |
| `podcasts_play` | from_start?, item_id?, podcast?, query? |  | Open an episode in the system's media player (the download when there is one). No params: the first of the queue. |
| `podcasts_control` | op?, value? |  | Only speed is kept here; the other controls belong to the media player playing the episode. |
| `podcasts_queue` | index?, item_id?, op? |  | The listening queue: list, add, next (puts it first), remove, move (to index) or clear. |
| `podcasts_download` | delete?, item_id | N | Download an episode to ~/Podcasts/<podcast>/ in the background, or delete the download with delete: true. |

### lite-editor

Data: the files in the user's home (`$HOME`), and
`~/.local/share/lite/editor/editor.db`, the window's database (open tabs with
their unsaved drafts, recent files, the queue of files to open), opened on the
first call that needs it. Paths are home-relative; `..` and symlinks out of the
home are refused; files over 16 MB and binaries are refused. `editor_open`
queues the file and sends the window `pending` (starting it when it is not
running and there is a display). `editor_write` and `editor_patch` keep the
file's line endings and encoding and send the window `changed <ranges> <path>`:
an open tab without edits reloads and flashes the changed lines, one with
edits shows the "changed on disk" banner. Every change refreshes the widget.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `editor_find` | case_sensitive?, max?, path, query, regex? | R | Matches (line, column, text, line_text) and the total, at most 500. |
| `editor_list_open` |  | R | The tabs open in the window (path, title, language, dirty, active) and the 15 recent files. |
| `editor_open` | create?, line?, path | I | Open a file in the window (a new tab or the existing one), selecting `line`; `create` makes an empty file first. |
| `editor_patch` | dry_run?, edits, path | D | Apply edits in order (exact snippet, find and replace, whole lines, insert); returns the changed ranges and a numbered preview. |
| `editor_read` | end_line?, path, start_line?, unsaved? | R | Numbered lines, at most 2000 or 200,000 characters per call; `unsaved` reads the window's draft. |
| `editor_write` | content, path | D | Create a file (and its folders) or replace its whole content. |

### lite-pdf

Data: the user's PDF files, `~/.local/share/lite/pdf/recent.json` (the PDFs
opened lately) and `history/<key>/` (earlier versions of each file, written
before every save by the window or a tool). A `pdf_id` is the file's path
(home-relative or with `~`), a title or a file name from the recent list; when
it is missing the tools use the PDF opened last. Every change is written to
the file, labelled in its history (author "Assistant") and announced with
`changed <path>` to the window (which reloads it) and a widgets refresh.
`pdf_undo` steps back through anyone's saves. `pdf_delete` moves the file to
the Trash (freedesktop, restorable). `pdf_to_word` is not ported.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `pdf_add_note` | page?, pdf_id?, text, x?, y? |  | Add a sticky note to a page; x and y are PDF points from the bottom-left (default: near the top-left). |
| `pdf_annotate` | color?, kind, page?, pdf_id?, rect, text? |  | Add an annotation. rect is [x, y, width, height] in PDF points from the bottom-left (Letter is 612x792); text is the URL (link) or the note text; color is 0..1 RGB. |
| `pdf_delete` | pdf_id | D | Move a PDF to the Trash and drop it from the recent list. |
| `pdf_delete_pages` | pages, pdf_id? | D | Remove pages (0-based indexes). pdf_undo brings them back. |
| `pdf_list` |  | R | List the user's PDFs (opened lately): pdf_id (the path), title, page_count, updated_at. |
| `pdf_merge` | other_id, pdf_id? |  | Append another PDF's pages (other_id) to the end of this one. |
| `pdf_read` | pages?, page?, pdf_id? | R | Read a PDF's text in ranges (`pages` "0-19", 0-based) joined under "--- Page N ---" heads: whole pages up to about 24,000 characters, then `next_page` and `truncated` say where to continue. `page` reads one page. Returns content and page_count. |
| `pdf_reorder` | order, pdf_id? |  | Reorder or keep pages: the document becomes exactly these 0-based pages, in this order. |
| `pdf_replace_text` | new, old, page?, pdf_id? |  | Replace every occurrence of old with new, on page or on every page. Fails (nothing saved) when old is not found; new characters must exist in the PDF's font. |
| `pdf_rotate` | all?, degrees, pages?, pdf_id? |  | Rotate pages by a multiple of 90 degrees (positive clockwise). Omit pages (or set all) for every page. |
| `pdf_undo` | pdf_id?, redo? |  | Undo the last change saved to a PDF (yours or the user's); redo: true re-applies an undone one. |
| `pdf_watermark` | all?, pages?, pdf_id?, text |  | Add a diagonal text watermark to pages (0-based), or every page when pages is omitted. Replaces an earlier watermark. |

### lite-word

Data: the user's documents and `~/.local/share/lite/word/` (`recent.json`,
`versions/`). A `doc_id` is a file's path or its title; without it the tools use
the document used last. A change is written into the file in place; one that could not be placed without
removing content is refused and says what would go; `allow_loss: true` writes
anyway (ask the user first). Documents with a password are refused: only the user
opens those. Every
write keeps the version it replaces, is announced with `changed <path>` to the
window and refreshes the widgets. Deleting moves the file to the Trash.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `doc_append` | allow_loss?, content, doc_id? |  | Add Markdown content at the end of a document. |
| `doc_comment` | action?, allow_loss?, anchor?, comment_id?, doc_id?, text? |  | Add a comment on the text `anchor`, or reply to, resolve, reopen, edit or delete comment `comment_id`. |
| `doc_comments` | doc_id?, resolved? | R | List the comment threads in the order of the text. |
| `doc_create` | content?, template?, title? |  | Create a document from Markdown content, a template, or both. |
| `doc_delete` | doc_id | D | Move a document to the Trash. |
| `doc_design` | accent?, allow_loss?, author?, cover?, date?, doc_id?, header?, lang?, margin_bottom?, margin_left?, margin_right?, margin_top?, page_numbers?, paper?, subtitle?, template?, toc? | I | Set the look of the exported pages: template, cover, contents, header, page numbers, paper, margins (mm). Only the keys given change; a template turns on header and page numbers. |
| `doc_edit` | allow_loss?, doc_id?, new?, old |  | Replace the first occurrence of `old` with `new`, keeping its formatting. |
| `doc_export` | doc_id?, format? |  | Save a copy in Documents as docx, pdf, odt, md or html, composed with the design. |
| `doc_find` | doc_id?, match_case?, text, whole_word? | R | Count and show where a text occurs. |
| `doc_footnote` | action?, after?, allow_loss?, doc_id?, kind?, number?, text? |  | Add a footnote or endnote after the text `after`, or edit or delete the note shown as `number`. |
| `doc_import` | path |  | Open a file from the user's home in Word (.odt, .docx, .rtf, .md, .html, .txt). |
| `doc_insert_image` | after?, allow_loss?, caption?, doc_id?, path, width? |  | Put a picture file into a document, after the paragraph holding `after` or at the end. |
| `doc_list` |  | R | List the recent documents, latest first. |
| `doc_read` | doc_id? | R | Read a document as Markdown, notes as [^1]. |
| `doc_replace` | all?, allow_loss?, doc_id?, find, match_case?, replace?, whole_word? |  | Replace every occurrence of a text (or the first, with all: false). |
| `doc_templates` |  | R | List the templates doc_create takes. |
| `doc_write` | allow_loss?, content, doc_id? | D | Replace the whole text of a document; its notes and comments go too. |

### lite-calc

Data: the user's spreadsheets and `~/.local/share/lite/calc/`. `sheet_id` is a
file's path or title, `sheet` a tab. `calc_write` puts cells into the original
file without rewriting the rest. Loss, versions and messages as lite-word.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `calc_chart` | action?, allow_loss?, anchor?, chart_id?, header?, height?, labels?, range?, sheet?, sheet_id?, title?, type?, width? |  | Add, update, delete or list charts drawn from a range, on the tab or another one (`Data!A1:C8`). |
| `calc_clear` | allow_loss?, range?, sheet?, sheet_id? | D | Empty cells: a range, a tab, or every tab; formats and charts stay. |
| `calc_create` | cells?, cols?, data?, rows?, sheets?, title? |  | Create a spreadsheet, filled in the same call: `cells` for the first tab, or `sheets` for several. |
| `calc_delete` | confirm?, sheet_id | D | Move a whole spreadsheet to the Trash. |
| `calc_export` | format?, sheet_id? |  | Save a copy in Documents as xlsx, ods or csv. |
| `calc_filter` | allow_loss?, clear_column?, column?, condition?, off?, range?, sheet?, sheet_id?, values? |  | Show only the rows of a table whose `column` has one of `values` or meets `condition` (>100, <>x, ap*); `off` removes the filter. |
| `calc_format` | align?, allow_loss?, bold?, border?, border_style?, clear?, col_width?, color?, currency_symbol?, decimals?, fill?, font?, font_size?, hide_columns?, hide_rows?, indent?, italic?, number_format?, range?, ranges?, rotation?, row_height?, sheet?, sheet_id?, strike?, thousands?, underline?, valign?, wrap? | I | Format cells: only the properties given change; "none" clears a color, `clear` starts from plain. |
| `calc_freeze` | allow_loss?, cols?, rows?, sheet?, sheet_id? | I | Keep the first `rows` and `cols` in view while scrolling; 0 unfreezes. |
| `calc_import` | path |  | Open a spreadsheet file from the user's home in Calc. |
| `calc_list` |  | R | List the recent spreadsheets, latest first. |
| `calc_read` | range?, sheet?, sheet_id? | R | Read a tab: its cells, what formulas compute to, formats, notes, links, allowed values, charts, filter. |
| `calc_sheets` | action?, allow_loss?, confirm?, name?, position?, sheet?, sheet_id? |  | List, add, rename, delete, duplicate, move or activate the tabs of a spreadsheet; formulas follow a rename. |
| `calc_sort` | allow_loss?, by?, desc?, header?, range, sheet?, sheet_id? |  | Sort the rows of a range by one or more columns; rows move whole, `header` keeps the first in place. |
| `calc_write` | allow_loss?, cells?, sheet?, sheet_id? |  | Write cells (only the ones listed); an empty string clears one, a key like "Data!B2" names its tab. |

### lite-impress

Data: the user's decks and `~/.local/share/lite/impress/`. `deck_id` is a file's
path or title, `index` a slide from 0. Object ids stay the same between calls;
picture ids (`media:p1`) are those of the last `slide_read`. A deck of another
program keeps its design: title and bullets go to its own places, `elements` are
its objects. Loss, versions and
messages as lite-word. A deck's title is its file name: `slide_write` takes no
`title` (LiteAura's did).

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `slide_create` | slides?, theme?, title? |  | Create a presentation, filled in the same call from `slides`. Give every slide a transition and lists reveal: "bullets" unless asked otherwise. |
| `slide_delete` | confirm?, deck_id | D | Move a whole presentation to the Trash. |
| `slide_edit` | allow_loss?, deck_id?, index?, slide |  | Replace the slide at `index` (0-based), or append one without it. The slide is replaced whole, so read it first; its objects stay unless `elements` is given. |
| `slide_element` | action?, align?, allow_loss?, alt?, behind?, bold?, color?, deck_id?, element_id, fill?, fit?, h?, index?, italic?, rows?, size?, stroke?, text?, valign?, w?, x?, y? |  | Change, reorder or delete one object of a slide, by the id slide_read gives. |
| `slide_export` | deck_id?, format? |  | Save a copy in Documents as pdf (a page a slide), pptx or odp. |
| `slide_image` | allow_loss?, alt?, deck_id?, element_id?, fit?, h?, index?, media?, path?, placement?, w?, x?, y? |  | Put a picture on a slide: `full` behind the text, `left` or `right` beside it, `center` framed, or a box of its own. |
| `slide_import` | path |  | Open a .pptx or .odp file from the user's home in Impress. |
| `slide_list` |  | R | List the recent presentations, latest first. |
| `slide_read` | deck_id? | R | Read a presentation: theme and slides, in the shape slide_edit and slide_write take. |
| `slide_shape` | align?, allow_loss?, behind?, bold?, color?, deck_id?, element_id?, fill?, h?, index?, italic?, shape?, size?, stroke?, stroke_width?, text?, valign?, w?, x?, y? |  | Put a text box or a shape on a slide; a line or arrow runs from x,y to x+w,y+h. |
| `slide_table` | allow_loss?, deck_id?, element_id?, h?, header?, index?, rows?, size?, title?, w?, x?, y? |  | Put a table on a slide, in the theme's colors; keep it to about 6 rows by 5 columns of short text. |
| `slide_write` | allow_loss?, deck_id?, slides, theme? |  | Replace every slide of a presentation, and its theme when given; only for full rewrites. A slide without `elements` keeps the objects at its position. |

### lite-photos

Data: `~/.local/share/lite/photos/photos.db`, the window's store (index,
albums, favourites, place names, settings, edit recipes), and the photo files.
Ids are the store's photo ids from `photos_search`. `photos_show` sends the
window `view {json}` with the ids found (a place name already resolved),
starting it when a display is there. `photos_library` with `scan` asks a
running window's indexer, else scans in the server. LiteAura's editor tools
work on the photo's edit recipe (`image_id` is the photo id): the dials,
quarter turns, flips, crop and reset; looks, text, drawings, resize,
straighten and undo are not in Lite's editor and answer with an error.
`image_export` renders the edit into Pictures; `image_delete` drops the edit,
not the photo. Every change refreshes the window and the widget.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `image_delete` | confirm, image_id | D | Drop a photo's saved edit (the photo itself stays). Needs confirm: true. |
| `image_edit` | image_id?, operations |  | Edit a photo non-destructively with an ordered list of operations: the dials, rotate, flip_h, flip_v, crop, reset. |
| `image_export` | format?, image_id?, name?, quality? |  | Save the edited photo as a new file (default in Pictures); returns the path. |
| `image_get` | image_id? | R | A photo's edit: image_id, title, width and height of the result, adjust dials, rotate, flips, crop. |
| `image_list` |  | R | The photos with a saved edit, newest first. |
| `photos_albums` | action?, album?, name?, ids?, the search filters | N | List, create, add to, remove from, rename, delete albums or set a cover; add and create also take the search filters. |
| `photos_export` | folder, ids |  | Copy photos into a folder of the home. |
| `photos_favorite` | ids, on? | I | Mark photos as favourites or unmark them. |
| `photos_get` | id | R | Everything about one photo or video: date, place and coordinates, camera, lens, exposure, size, path, albums, favourite. |
| `photos_library` | action?, folder?, include_drives?, online_places? |  | The library's state and folders; scan, add or remove a folder, cameras and cards, online place names. |
| `photos_pins` | action?, position?, tag? |  | The tags the user keeps pinned in the window: list them (with all there are), pin, unpin or move one. Pin only what the user asks for. |
| `photos_places` |  | R | Where the geotagged photos were taken (place, country, count) and the cameras used. |
| `photos_rotate` | direction?, id, turns? |  | Rotate a photo a quarter turn (lossless in JPEG files). |
| `photos_search` | album?, camera?, favorites?, from?, ids?, kind?, limit?, place?, text?, to?, view? | R N | Find photos and videos; returns the count, the date span and the first photos. |
| `photos_show` | the search filters, slideshow?, title?, viewer? | N | Open the Photos window on photos. No filter opens the library. |
| `photos_trash` | action?, ids? | D | Move to the trash, restore, delete for good or empty the trash. |

### lite-studio

Data: `~/.local/share/lite/studio/studio.db` (patterns, projects, presets) and
the WAV files under `~/Music`. A project can be named by id or title; without
one the tools take the most recent. Renders and measures run in the server
with the engine the window plays with; nothing is played. After a change the
window gets `track <id>` (a new pattern goes on a new track), `changed <id>`
(it loads the project, asking first when it has unsaved edits) or `refresh`.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `studio_analyze` | bpm?, fx?, steps?, swing?, title?, tuning?, voices | R | Render a pattern without saving it and measure it: lufs, peak, rms_db, crest_db, clipped, range_lu, bands (sub, low, mid, highmid, air). |
| `studio_arrangement_delete` | confirm, id |  | Permanently delete an arrangement, by its id. |
| `studio_arrangement_edit` | arrangement_id?, ops |  | Change an arrangement with up to 64 small operations, in order. op: set, add_track, update_track, remove_track, add_clip, update_clip, remove_clip, set_automation. Returns the updated summary. |
| `studio_arrangement_get` | id | R | A full arrangement: tracks, clips, automation, master. |
| `studio_arrangement_list` |  | R | The user's arrangements (projects), newest first. |
| `studio_arrangement_save` | bpm?, clips, fx?, id?, length_beats?, master?, master_fx?, returns?, title?, tracks |  | Create an arrangement, or replace the one with this id. For later changes prefer studio_arrangement_edit. |
| `studio_audio_info` | path? | R | A WAV file's duration, tempo (bpm, may be null) and loudness. Without path: the WAV files under Music/, newest first. |
| `studio_catalog` | plugin? | R | Every instrument, effect, Grid module, MIDI effect, tuning and master option, with parameter names, ranges and defaults, and the CLAP and VST3 plug-ins on this computer. With plugin: the parameters of that one. |
| `studio_create` | bpm?, fx?, steps?, swing?, title?, tuning?, voices |  | Compose a pattern, render it and put it on a new track of the open project. Returns its track_id, loudness and peak. |
| `studio_delete` | confirm, track_id |  | Permanently delete a saved pattern. |
| `studio_export` | arrangement_id?, bits?, name? |  | Master an arrangement and save it as a WAV under Music/Studio/. Returns its path, lufs, peak and duration_ms. |
| `studio_get` | track_id | R | A saved pattern's metadata and its full config. |
| `studio_import_audio` | arrangement_id?, create?, level?, match_tempo?, path, start_beat?, track_name? |  | Put a WAV on a new audio track of an arrangement (the most recent, or a new one with create). |
| `studio_list` |  | R | The user's saved patterns (tracks), newest first. |
| `studio_mix_analyze` | arrangement_id? | R | Render an arrangement and measure the master (as studio_analyze), the loudness trim, and each track's lufs and peak after its fader. |
| `studio_preset_delete` | id |  | Delete a saved preset. |
| `studio_preset_list` |  | R | Saved presets: instruments, SynthMe synths and WaveMe patches. |
| `studio_preset_save` | kind?, name, params |  | Save a reusable sound: params as in a voice (synth, midi, fx, level, pan; grid for a WaveMe patch). |
| `studio_render` | track_id | I | Render a saved pattern again from its config. Returns its length, loudness and peak. |
| `studio_update` | bpm?, fx?, steps?, swing?, title?, track_id, tuning?, voices | I | Replace a saved pattern's config (send it whole, from studio_get); then studio_render. |

### lite-capture

Files: the recordings folder (`~/Videos/Screen recordings`), its `Projects`,
`Exports` and `Voices`. The window and the server change a project under one lock
and the window follows (`project ID` on its socket). Exports and transcriptions run
in a process of their own (`lite-capture --job`), so a server that its client stops
does not take them along. Who transcribes and who speaks is chosen by the user in
the editor (the desktop's own voice, any saved assistant setup, a server's address);
until then those tools say so.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `capture_status` | | R | Is something recording or live, for how long, any problem. |
| `capture_record_start` | desktop_audio?, mic?, source?, webcam?, window? |  | Asks to record: the user confirms on screen. |
| `capture_live_start` | desktop_audio?, destinations?, mic?, record?, source?, webcam?, window? |  | Asks to go live on the user's destinations: the user confirms on screen. |
| `capture_stop`, `capture_marker` | label? (marker) |  | Ends the recording or stream; marks this moment. |
| `capture_recordings` | limit? | R | The recordings, newest first. |
| `capture_projects` | | R | The editor's projects. |
| `capture_project_create` | media?, title? |  | A new project with media one after another. |
| `capture_project_get` | project | R | Tracks, clips, transcripts, events, style, proposals, the last export. |
| `capture_import` | files, place?, project |  | Adds media. |
| `capture_transcribe` | lang?, project | I N | Words with times, in the background. |
| `capture_edit` | ops, project |  | Applies operations at once, all or nothing. |
| `capture_propose` | ops, project, summary |  | Operations the user accepts, rejects or refines on the timeline. |
| `capture_proposal` | accept, project, proposal |  | Accepts or drops one, when the user says so. |
| `capture_graphic` | at, dur, html, id?, name?, project, propose?, rect? |  | An HTML graphic over the video. |
| `capture_style` | css?, guide?, project | I | The look every graphic follows. |
| `capture_undo` | project, version? |  | Back one change, or to a version. |
| `capture_export` | preset?, project |  | Renders to a file, in the background. |
| `capture_voices` | lang? | R N | The chosen service's voices. |
| `capture_voice` | at?, captions?, lang?, lines, project, speed?, track?, voice?, voices? | N | Speaks lines onto the timeline: a narrator or a dialogue. |

Nothing here deletes a file, so no tool is destructive: the steps back are
`capture_undo` and the proposals.

### lite-reader

Data: `~/.local/share/lite/reader/reader.db` (the library, each book's place,
bookmarks, highlights and notes, the look, OPDS catalogues) and the books in
`~/Books` and the other library folders. A `book` is a book_id or a title;
when it is missing the tools use the book being read. Locations are
`chapter:offset` as in LiteAura. Changes reach the window with `refresh` and
the Reading widget with a widgets refresh. `reader_discover` and
`reader_download` reach Project Gutenberg, Standard Ebooks, arXiv and the
user's catalogues; `reader_read_aloud` answers that Lite has no
text-to-speech.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `reader_arxiv` | action?, category?, id? |  | arXiv helpers: the categories, followed categories, a paper's BibTeX or metadata (default the paper being read). Search papers with reader_discover source "arxiv". |
| `reader_bookmarks` | action?, book?, bookmark_id?, label? |  | List, add (where the user is reading) or delete a book's bookmarks. |
| `reader_catalogs` | action?, catalog?, confirm?, password?, title?, url?, username? |  | The user's OPDS catalogues (a Calibre server, a library): list, add (checks the feed), rename, remove. Passwords are never returned. |
| `reader_discover` | author?, catalog?, category?, field?, language?, limit?, list?, page?, query?, sort?, source?, url? | R | Find legally free e-books (Project Gutenberg, Standard Ebooks, the user's OPDS catalogues) or arXiv papers (source arxiv); results in the user's language first. Download one with reader_download. |
| `reader_download` | format?, id?, open?, url? |  | Download a free e-book (an id from reader_discover, or its address) into ~/Books, add it to the library and open it; arXiv papers go to ~/Books/Papers. A book already downloaded just opens. |
| `reader_finished` | book, finished? | I | Mark a book as finished or not. |
| `reader_highlights` | action?, all_books?, book?, color?, highlight_id?, note?, quote?, save? |  | The user's highlights and notes: list (all_books for every book), add (an exact quote), note (change note or colour), delete, export as markdown (save: also write it to ~/Documents). |
| `reader_library` | filter?, limit?, query?, rescan?, sort? | R | List or search the user's e-books (EPUB, TXT, MD, CBZ, PDF in ~/Books) and the book being read. |
| `reader_open` | book?, chapter?, location?, path?, percent?, query?, reflow? |  | Open a book in the Reader window, optionally at a chapter, percent, phrase or location. A PDF opens in the PDF app unless reflow is true (then it is converted to text once). |
| `reader_read` | book?, chapter?, max_chars?, part?, start?, to_chapter? | R | The text of a book (default the chapter the user is on); part read_so_far stops at the user's place (no spoilers). Continue with start = next_start when truncated. |
| `reader_read_aloud` | action?, book?, chapter?, location?, sleep?, sleep_minutes?, speed? |  | Read the book aloud (not available in Lite: there is no text-to-speech). |
| `reader_remove` | book, confirm?, delete_file? |  | Remove a book from the library (the file stays); delete_file with confirm also deletes the file and its highlights. |
| `reader_search` | book?, limit?, query | R | Find words inside a book (case and accents ignored): hits with location and passage; open one with reader_open location. |
| `reader_settings` | font?, justify?, layout?, line_height?, margins?, publisher_styles?, size?, theme? | I | Read (no params) or change how books look in the Reader. |

### lite-music

Data: `~/.local/share/lite/music/music.db` (the library, playlists,
favourites, stations, settings) and the files in `~/Music` and the other
library folders. Playback goes to the player process (`lite-music --player`,
[messages.md](messages.md#the-music-player)), which starts when a tool needs
it and keeps playing with the window closed; `music_now_playing` reads its
state, `music_stop` and the transport commands never start it. Track ids come
from `music_search`, `music_browse` and `music_playlists`; `discover_ids` from
`music_discover` are stored as tracks before they play. Changes reach the
window with `refresh` (folders with `roots`, a scan with `scan`) and the Now
playing widget with a widgets refresh. A scan with the window closed runs in
the server and answers when it is done.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `music_browse` | album?, artist?, folder?, genre?, limit?, view? | R | List the library: albums narrow by artist/genre, songs by artist/album/genre, folders lists a folder's sub-folders and tracks. |
| `music_control` | command, value? |  | Control what plays (a track or a station). seek takes seconds ("+30"/"-10" relative), volume 0 to 100 ("+10" relative), shuffle true/false, repeat off/all/one. |
| `music_discover` | collection?, genre?, id?, limit?, mood?, query?, source?, view? | RN | Find free, legal music to stream (not the user's library). Returns tracks and collections with ids for music_play discover_ids. |
| `music_download` | id? | N | Save a streamed track as a file in ~/Music/<Artist>/<Album or Discover>/ and add it to the library, only when its licence allows it (downloadable Jamendo tracks, Creative Commons or public domain Archive items; never Audius). |
| `music_favorite` | on?, track_ids? | I | Mark tracks as favourites or unmark them; without track_ids, the track playing now. |
| `music_library` | add_folders?, full?, online_lookup?, remove_folders?, scan? |  | The library's folders, counts and scan state; scan (incremental unless full) or change the folders (~/... in the home, or under /media, /mnt). |
| `music_lookup` | album?, artist?, track_ids? | N | Look tracks up on MusicBrainz now to fill a missing title, artist, album, year or cover (shown in the library, files untouched). Nothing given: the track playing now. |
| `music_now_playing` |  | R | What plays now: kind (track, station, none), title, artist, album or station, position, volume, shuffle, repeat, queue length. |
| `music_pins` | action?, position?, tag? |  | The tags the user keeps pinned in the window: list them (with all there are), pin, unpin or move one. Pin only what the user asks for. |
| `music_play` | album?, artist?, discover_ids?, favorites?, folder?, genre?, path?, paths?, playlist?, query?, shuffle?, start?, track_ids?, view? |  | Play music, replacing the queue: one selection (track_ids, discover_ids, playlist, album with artist, artist, genre, folder, favorites, view, query, path/paths). Nothing named plays the whole library. |
| `music_playlist_create` | album?, artist?, discover_ids?, favorites?, folder?, genre?, name, path?, paths?, playlist?, query?, track_ids?, view? |  | Create a playlist, filled with an optional music_play selection. |
| `music_playlist_edit` | album?, artist?, discover_ids?, favorites?, folder?, from?, genre?, name?, op, path?, paths?, playlist, position?, positions?, query?, to?, track_ids?, view? |  | Change a playlist: rename (name), add (a music_play selection, optional position), remove (positions from 0 or track_ids), move (from, to), delete. Ask the user before delete. |
| `music_playlists` | playlist? | R | The user's playlists, or one playlist's tracks. |
| `music_queue` | album?, artist?, discover_ids?, favorites?, folder?, genre?, path?, paths?, playlist?, position?, query?, track_ids?, view? |  | Add a music_play selection to the queue without interrupting; position next or end (default). |
| `music_radio_favorite` | on?, stationuuid? | IN | Keep a station as a favourite or drop it; without stationuuid, the station playing now. |
| `music_radio_play` | favorite?, query?, stationuuid?, tag? | N | Tune in a station: stationuuid exactly, favorite one of the user's favourites by name, else the most voted match for query ("BBC") or tag ("jazz"). |
| `music_radio_search` | country?, language?, limit?, query?, tag? | RN | Search internet radio stations (Radio Browser), ranked by votes, with the stationuuid music_radio_play takes. |
| `music_radio_stations` | list? | R | The user's favourite or recently played stations. |
| `music_search` | limit?, query | R | Search the library (titles, artists, albums, genres, file names): tracks with ids, albums, artists. |
| `music_stop` |  | I | Stop whatever plays (a track or a station). |
| `music_write_tags` | album?, album_artist?, apply_found?, artist?, disc_no?, genre?, title?, track_id?, track_no?, year? | D | Write tags into the user's music file; only when the user asked. apply_found writes what music_lookup found; without track_id, the track playing now. |

### lite-mail

Data: `~/.local/share/lite/mail/mail.db`, the window's database (accounts with
their passwords encrypted, the message cache, drafts, signatures), and its key
`mail.key`. Lists, reads and searches answer from the cache; `mail_sync` and
`mail_search` reach the server for what is not downloaded. Message ids come from
`mail_list` and `mail_search`. `to`, `cc`, `bcc`, `ids` and `attachments` take a
list or a comma string. `mail_send` (and `mail_delete`, `mail_drafts`,
`mail_save_attachment`) ask the user in the chat first; `mail_reply` only writes
a draft, sent afterwards with `mail_send { draft_id }`. Attachments are
home-relative paths, 18 MB in all. A change refreshes the window and the Inbox
widget.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `mail_archive` | account?, folder?, id?, ids? | IN | Move messages to the account's Archive folder (created when missing). |
| `mail_delete` | account?, folder?, id?, ids? | DN | Move messages to Trash (recoverable). Mail already in Trash, or an account without Trash, is refused. |
| `mail_drafts` | account?, action?, bcc?, body?, cc?, id?, subject?, to? | DN | List, get, save (no id: new) or delete unsent drafts. Send one with mail_send { draft_id }. |
| `mail_list` | account?, filter?, folder?, page?, threads? | RN | Up to 60 envelopes of a folder from the local cache, newest first. |
| `mail_mark` | account?, flagged?, folder?, id?, ids?, seen? | IN | Mark messages read/unread and/or starred/unstarred. Pass seen and/or flagged. |
| `mail_move` | account?, folder?, id?, ids?, to | IN | Move messages to another existing folder of the same account. |
| `mail_read` | account?, folder?, id | RN | One full message: subject, from, to, cc, date, body, flags, thread_id, attachments. |
| `mail_reply` | account?, body?, folder?, id, mode?, to? | N | Prepare a reply, reply-all or forward as a DRAFT (nothing is sent): recipients, subject, quote and signature filled in; body is your text above the quote. Then mail_send with draft_id. |
| `mail_save_attachment` | account?, dir?, folder?, id, index? | DN | Save an attachment into the home; returns its home-relative path. |
| `mail_search` | account?, folder?, query | RN | Full-text search of cached mail (word prefixes; from:, to:, subject: narrow a word). No folder: all folders. |
| `mail_send` | account?, attachments?, bcc?, body?, cc?, draft_id?, forward_of?, reply_to?, subject?, to? | DN | Send an email (the user approves). attachments: home-relative paths, 18 MB total. reply_to/forward_of {folder, id} keep the thread; draft_id sends and deletes that draft. |
| `mail_status` |  | R | Which mail accounts are configured, verified and connected. |
| `mail_sync` | account?, folder? | IN | Bring a folder of the cache up to date now (default INBOX). |
| `mail_thread` | account?, folder?, id | RN | Every cached message of a conversation, oldest first; bodies shortened. |

### lite-terminal

`terminal_exec` runs in the server's own bash, started on the first call and
kept for the server's life, so `cd` and variables carry over; it never types
into the window's shells. The directory it ended in is kept in
`~/.local/share/lite/terminal/agent-cwd`, so a new server starts there. It is
marked destructive, so lite-chat asks before every command ("Allow for this
chat" makes that automatic for one conversation). A short list of commands
that would destroy the system (wiping the root tree, writing raw to a disk,
repartitioning, power actions, fork bombs) is refused by the guard
(`apps/terminal/core/src/guard.rs`) whatever was allowed. `terminal_find` and
`terminal_pane` act on the open window (`find {...}` and `pane {...}` on the
bus) and fail when none is open; `terminal_appearance` writes the settings
file and sends `refresh`.

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `terminal_appearance` | font_size?, palette? | I | Font size and colour palette of the Terminal window (remembered). No arguments: the current settings. |
| `terminal_exec` | command | D | Run a short non-interactive shell command in the assistant's own persistent shell and return its output. Not for editors, pagers or REPLs. |
| `terminal_find` | backwards?, case_sensitive?, query?, regex? |  | Highlight text in the focused pane's scrollback (the window's search bar); an empty query closes it. |
| `terminal_pane` | action |  | Split, close or move between panes of the window's current tab; each new pane runs its own shell. |

### lite-browser

`browser_open` and `browser_search` resolve the address or the search as the
address bar does (`SEARXNG_URL` first, else the chosen engine) and hand it to
the window, starting it when it is not running. `browser_read` fetches the
page in the server itself and returns its readable text (`fetch::text`: no
scripts run, so pages drawn by JavaScript give little). `browser_find`,
`browser_zoom` and `browser_print` act on the open window (`find`, `zoom`,
`print` on the bus) and fail when none is open; `browser_zoom` with a `host`
stores that site's level in the database and tells the window
(`zoom-refresh`).

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `browser_open` | url | N | Open a page in the Browser window: a URL, a host name or a search phrase. |
| `browser_search` | query | N | Search the web in the Browser window with the user's engine (or SearXNG). |
| `browser_read` | url (or query), max_chars? | RN | Fetch a page and return its readable text (`url`, `text`, `chars`, `truncated`), without showing it. |
| `browser_find` | query, backwards? | I | Highlight text in the open page (the find bar); an empty query closes it. |
| `browser_zoom` | level, host? | I | Zoom the active page in, out, reset or to a percent (a factor up to 5); with `host`, store that site's level. |
| `browser_print` | | | Print the open page to a PDF in Downloads. |

### lite-store

The store's tools work on the system's packages through the same backends as
the window ([store.md](store.md)): search and details come from the AppStream
index (built or loaded on the first call) and the package service. The three
that change the system are not read only, so lite-chat asks before each;
polkit then asks the password through lite-polkit-agent, and a refusal
returns `cancelled`. After a change the server tells a running window to
`reload`. 7 tools, 434 characters of instructions; about 580 tokens in full, measured
before `store_pins`. It
starts in 3 ms (4.1 MB RSS).

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `store_search` | query, limit? | R | Find apps to install by words: package, name, summary, installed, fits (false: too heavy for this computer). |
| `store_app` | package | R | One app: description, version, download size, installed version, update, license, website. |
| `store_pins` | action?, position?, tag? |  | The tags the user keeps pinned in the window: list them (with all there are), pin, unpin or move one. Pin only what the user asks for. |
| `store_updates` | | R | Packages with an update waiting: package, from, to. |
| `store_install` | package | | Install a package; the user confirms and may be asked the password. |
| `store_update` | packages? | | Update the given packages, or everything when none is given. |
| `store_remove` | package | D | Remove an installed package; its users' files stay. |

### lite-traveler

LiteAura's 22 tools on `traveler.db`. A missing position is gpsd's, else the one
set by hand, else the last known. Read only: `list_trips`, `get_trip`,
`get_active_trip`, `trip_stats`, `list_locations`, `trip_route`, `map_search`,
`map_reverse`, `map_route`, `map_poi`, `list_diary`, `get_diary`, `search_diary`.
Changes: `pinned_tags` (the tags pinned in the window), `create_trip`, `start_trip`, `end_trip`, `submit_location`, `plan_trip`,
`show_artifact`, `update_artifact`, `navigate_to` (starts guidance in the window).
Destructive: `generate_diary` (replaces the day's entry). The caller writes the
prose: `content`; `narrative`, `day_plans`, `guides`.

### lite-scanprint

| Tool | Arguments (`?` optional) | Hints | What it does |
|---|---|---|---|
| `printers_list` | | R | Printers with state, problems and ink. |
| `print_jobs` | finished? | R | Jobs under way and the last five finished. |
| `print_file` | path, printer?, copies?, pages?, two_sided?, grey? | D | Opens the print dialog; the user prints. Answers `pending`. |
| `scan_document` | scanner?, source?, mode?, resolution?, format?, name? | D | Asks in the window; the user scans. Answers `pending`. |
