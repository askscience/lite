# Files

The Files plugin is a file browser over the user's own home folder. Everything
is real files on disk, sandboxed to the signed-in user's
home directory (`$HOME/.shiny/home/<user-id>/`, or the real Linux home when the
account is bound to a Linux user). Deleting moves entries to a `.Trash` folder
inside that home; nothing is removed permanently except by `file_delete` on a
path already inside `.Trash`.

The classic home folders (`Desktop`, `Documents`, `Downloads`, `Music`,
`Pictures`, `Public`, `Templates`, `Videos`) exist for every account.

## Working with files

- Paths are **relative to the user's home**. `""` or `"."` is the home root,
  `"Downloads"` is the Downloads folder, `"Documents/notes.txt"` a file.
- Never invent absolute paths or `..` — they are rejected.
- Read before you write when the user's intent depends on current content.
- Prefer `file_list` to discover what exists instead of guessing names.
- `file_delete` moves to Trash (recoverable with `file_restore`).
- A mounted USB stick or SD card is reachable as `@volumes/<id>/…` (e.g.
  `@volumes/sdb1/Photos`); the Files window shows its id in the path. Listing,
  reading, writing, copying and moving work there. `file_delete` refuses paths
  on a drive (there is no Trash on it): tell the user to delete those in Files.

## Tools

- `file_list` — `{ path?: string }` → `{ path, entries, count }`; each entry has
  `name`, `path`, `kind` (`dir` | `file` | `symlink`), `size`, `modified` (Unix
  seconds), plus `ext`, `hidden`, `is_image`/`is_text`/`is_pdf`/… flags.
  Folders first.
- `file_read` — `{ path: string }` → `{ path, content, size, truncated }`. Text
  only (binary files are rejected — say so instead of retrying); content is cut
  at 256 KB.
- `file_write` — `{ path: string, content: string, append?: boolean }` →
  `{ path, bytes }`. Overwrites unless `append: true`; creates missing parent
  folders.
- `file_mkdir` — `{ path: string }` → `{ path }` (creates parents too).
- `file_move` — `{ from: string, to: string }` → `{ from, to }`. Also renames.
  `to` is the full new path, not a folder to drop into.
- `file_copy` — `{ from: string, to: string }` → `{ from, to }`; copies folders
  recursively. `to` is the full destination path.
- `file_delete` — `{ path: string }` → `{ trashed }` (the new `.Trash/<name>`
  path), or `{ deleted }` when `path` was already inside `.Trash` (permanent;
  `./.Trash/x` counts too).
- `file_restore` — `{ name: string }` → `{ restored }`. `name` is the entry name
  inside `.Trash` (`"notes.txt"`) or the `trashed` path `file_delete` returned
  (`".Trash/notes.txt"`); it goes back to the home root.
- `file_search` — `{ query: string, path?: string }` → `{ query, results, count }`.
  Case-insensitive name match (at least 2 characters), up to 100 results in the
  same shape as `file_list` entries; skips `.Trash`.
- `file_info` — `{ path: string }` → `{ path, kind, size, modified, mime,
  is_image, is_text, is_pdf, is_office }`.

Example: `{"action":"file_write","params":{"path":"Documents/todo.txt","content":"milk\n","append":true}}`

### Archives

- `file_compress` — `{ paths: string[] (or path), name?: string, format?: "zip" | "tar" | "tar.gz", to?: string }`
  → `{ path, size, files, dirs }`. Default zip, written next to the first item
  (or into the folder `to`). The name defaults to the item's own name (or
  `Archive` for several) and never overwrites: an existing name gets a number.
- `file_extract` — `{ path: string, to?: string }` → `{ path, files, dirs, skipped }`.
  Extracts `.zip`, `.tar`, `.tar.gz` / `.tgz` into a NEW folder beside the
  archive (named after it, or after its single top folder); `path` is that
  folder. Unsafe entry paths, archives over 8 GB unpacked and zip bombs are
  refused: report the error, do not retry. `.7z`, `.rar` and `.tar.xz` are
  not supported.
- `file_archive_contents` — `{ path: string }` → `{ entries, total_entries, total_size }`.
  Look inside an archive without extracting it (first 200 entries).

Example: `{"action":"file_compress","params":{"paths":["Documents/report.odt","Pictures/chart.png"],"name":"Report"}}`

### Sidebar bookmarks

- `file_bookmarks` — `{ action?: "list" | "add" | "remove", path?: string, name?: string }`.
  `add` pins the folder `path` to the Files sidebar (optional label `name`),
  `remove` unpins it, `list` (default) returns `{ bookmarks: [{ path, name, exists }] }`.
  Use it for "add X to my favourites / sidebar".

## Share links

Public download links are made from the Files window: right-click a file or
folder and choose **Share link…**. **Shared links** in the window menu lists
and revokes them. No agent tool creates links yet. If the user asks for one,
tell them where to find it in the window.
