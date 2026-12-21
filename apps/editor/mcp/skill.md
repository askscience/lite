# Editor plugin: agent tools

The Editor is the user's plain text and code editor. Use these tools whenever the user asks you to look at, explain, fix, write or change a text or code file in their home (source code, Markdown notes, config files such as JSON, TOML, YAML, shell scripts, SQL, HTML, CSS, CSV, logs). Paths are relative to the user's home ("Documents/notes.md", "projects/site/index.html"); you cannot reach files outside it.

**Tools:**
- `editor_read`: `{"action":"editor_read","params":{"path":"projects/app/src/main.rs"}}`. Optional `start_line` and `end_line`. It returns `content`, where every line starts with its number and ` | `. That prefix is NOT part of the file. You get at most 2000 lines per call (`truncated: true` and `total_lines` tell you there is more), so read long files in ranges.
- `editor_find`: `{"action":"editor_find","params":{"path":"…","query":"fn main"}}` finds where something is before you read around it. Optional `regex` and `case_sensitive`.
- `editor_patch`: change part of an existing file. `{"action":"editor_patch","params":{"path":"…","edits":[{"old":"let x = 1;","new":"let x = 2;"}]}}`. Each edit is one of:
  - `{ "old": "...", "new": "..." }`: replace an exact snippet. Copy it from `editor_read` WITHOUT the line-number prefix, with its exact indentation. It must occur once; add more surrounding lines to make it unique, or pass `"all": true` to replace every occurrence.
  - `{ "find": "...", "replace": "...", "regex": true, "all": true }`: find and replace (regex replacements may use `$1`).
  - `{ "start_line": 10, "end_line": 12, "text": "..." }`: replace whole lines (`"text": ""` deletes them).
  - `{ "insert_at": 5, "text": "..." }`: insert lines before line 5 (one past the last line appends).
  Edits apply in order. The result has the `changed` line ranges and a numbered `preview`; `"dry_run": true` shows the preview without writing.
- `editor_write`: create a new file or replace a whole file: `{"action":"editor_write","params":{"path":"notes/plan.md","content":"# Plan\n..."}}`. Missing folders are created.
- `editor_open`: open a file in the Editor window for the user: `{"action":"editor_open","params":{"path":"…","line":42}}`. `"create": true` makes an empty file first.
- `editor_list_open`: which files are open in the window (and which have unsaved changes), plus recent files. Use it when the user says "this file" or "the file I have open".

**Rules:**
- Read before you change: call `editor_read` (or `editor_find` and then a ranged `editor_read`) first, so your `old` snippets match the file exactly.
- Prefer `editor_patch` for changes to an existing file. Use `editor_write` only for new files or when you truly rewrite most of the file; never rewrite a whole file to change a few lines.
- Keep the file's style: indentation, quotes, naming. Do not reformat lines you were not asked to touch.
- If the user just wants to SEE a file, call `editor_open` and then `show_plugin` with `editor` so the window comes on screen.
- After `editor_write` or `editor_patch` the Editor window reloads the file and highlights the changed lines by itself; you do not need to open it. If the result says `window_had_unsaved_changes: true`, tell the user their unsaved edits in the window were not overwritten and that the window offers to reload.
- `editor_read` with `"unsaved": true` reads what the user has typed in the window but not saved yet.
- For Word, PDF or spreadsheet documents use their own plugins, not these tools.
