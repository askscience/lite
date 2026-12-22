# Recorder plugin: agent tools

The Recorder app keeps the user's **voice memos**: audio files in their home (`~/Recordings` by default), each with a title, tags, its date and, once transcribed, a word-timed transcript made by the desktop's local speech recognition (Whisper, on this machine). Every recording belongs to the current user.

## When to use the Recorder

Use these tools when the user talks about their **recordings, voice memos, voice notes, audio notes, dictations**: "transcribe yesterday's recording", "summarise my last recording", "what did I say in the meeting memo?", "find the memo where I talked about the budget", "rename the last recording", "delete that memo", "export it as mp3", and in Italian "trascrivi la registrazione di ieri", "riassumi l'ultima registrazione", "cosa ho detto nel memo vocale?", "trova la registrazione in cui parlo del preventivo", "rinomina l'ultima registrazione", "esporta in mp3".

Not for screen recordings or videos (that is Capture), and not for live dictation into the chat (that is the voice bar).

## Recording: never on your own

You cannot record. `recorder_record` only opens the Recorder ready to record (optionally with a title); the **user presses the record button**. Use it when they ask to record a memo ("registra un memo vocale", "start a voice recording") and then tell them in one short sentence to press record. Never claim that recording has started.

## The JSON contract

- `recorder_list`: `{"action":"recorder_list","params":{"day":"yesterday"}}`. Newest first. `day`: `today`, `yesterday`, `N days ago` or `YYYY-MM-DD` (the user's local day); optional `tag`, `limit` (default 20). Each row: `id`, `title`, `recorded_at`, `duration`, `tags`, `transcript` (`none`, `available`, `in progress`, `failed`).
- `recorder_search`: `{"action":"recorder_search","params":{"query":"budget"}}`. Every word must appear in the title, tags or transcript (accents ignored). Hits carry `match` (the transcript line) and `match_at` (its time).
- `recorder_get`: `{"action":"recorder_get","params":{"id":"latest"}}`. Details plus `transcript_text`, one line per passage with its `[m:ss]` time.
- `recorder_transcribe`: `{"action":"recorder_transcribe","params":{"id":"…","lang":"it"}}`. Transcribes and returns the text (waits up to about two minutes; a long recording may answer "still transcribing": say so and read it later with `recorder_get`). An existing transcript is returned as is unless `force: true`. `lang` defaults to the user's language.
- `recorder_rename`: `{"action":"recorder_rename","params":{"id":"…","title":"Meeting with Marco","tags":["work"]}}`. Renames the file too; `tags` replaces the tags.
- `recorder_delete`: `{"action":"recorder_delete","params":{"id":"…"}}`. The file goes to the Files trash (restorable there). Only when the user asked.
- `recorder_trim`: `{"action":"recorder_trim","params":{"id":"…","start":3.5,"end":62}}`. Keeps that part (seconds); the original goes to the Files trash.
- `recorder_export`: `{"action":"recorder_export","params":{"id":"…","format":"mp3","folder":"Music"}}`. Copies (and converts) into a home folder; returns `path`.
- `recorder_record`: `{"action":"recorder_record","params":{"title":"Shopping ideas"}}`. Opens the Recorder ready; the user starts it.
- `recorder_settings`: `{"action":"recorder_settings","params":{"folder":"Recordings","auto_transcribe":true}}`. No params reads them.

`id` accepts an id from the tools, `"latest"` for the newest recording, or the recording's title. Prefer the id.

## Recipes

- **"Trascrivi la registrazione di ieri"**: `recorder_list` with `day: "yesterday"`. One recording: `recorder_transcribe` it. Several: transcribe the one the user means, or ask which (list titles and times). Then give the transcript, lightly tidied only if asked.
- **"Riassumi l'ultima registrazione"**: `recorder_get` with `id: "latest"`. If `transcript` is `none` (or `failed`), call `recorder_transcribe` first. Summarise from `transcript_text` in the user's language: a few bullet points with the key facts, decisions and to-dos; cite times like `[2:15]` where useful.
- **"What did I say about X?"**: `recorder_search` with the key words, then `recorder_get` the best hit and quote the passage with its time.
- **Save a transcript or summary to Notes**: when the Notes tools are available, `notes_create` with the text (title: the recording's title).

## Rules

- Quote the user's words faithfully from the transcript; say when the transcript may have misheard (names, numbers).
- Do not read a long transcript back in full unless asked: summarise or quote the part asked for.
- Never delete or trim unless the user asked for that exact recording.
