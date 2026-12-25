# lite-photos

Your photo and video library by date, place and album, with a viewer and a
non-destructive editor.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-photos               # the window
lite-photos FILE          # that picture in the viewer (the arrows walk its folder)
lite-photos "open 42"     # photo 42 in the viewer
lite-photos --widgets     # the Photo frame widget
lite-photos --mcp         # the MCP server
```

A running window takes over the command of a second start.

## Use

- **Pages** (top): Library, Places, Albums. The library's sections (All photos,
  Favourites, Videos, Recently added, Trash) stand at the side, or in a line of
  chips in a narrow window.
- **Head**: the newest photo of the section, or the album's cover; it plays a
  slideshow or opens that photo.
- **Timeline**: grouped by year, month or day (size buttons, `+` and `-`,
  Ctrl+wheel). PageUp, PageDown, Home and End scroll.
- **Search** (Ctrl+F): file names, folders, cameras, places, albums, years and
  month names.
- **Select**: the Select button, Ctrl or Shift click, a long press, Ctrl+A.
  Then favourite, add to or remove from an album, export, move to the Trash
  (Delete); in the Trash restore or delete for good. A right click opens a
  photo's menu.
- **Albums**: new, rename, delete, set cover. **Places**: geotagged photos by
  place. Albums, places and saved searches also sit behind the tags button; the
  pinned ones stay in a line.
- **Import** copies chosen files into `Pictures/Imported`. **Export** copies to a
  folder or downloads (several photos as one zip).
- **Settings**: library folders, cameras and memory cards, place names online,
  Rescan.
- **Viewer**: the wheel, `+`, `-` and `0` zoom, a double click toggles fit and
  actual size, a drag pans; Left, Right and the side arrows step. `i` info, `e`
  edit, Space slideshow (4.5 s a photo), Delete trash, Esc close. A video plays
  in the system's video player. In a narrow window the info panel is a bottom
  sheet.
- **Editor**: brightness, contrast, exposure, vibrance, saturation, blur,
  sharpen, vignette, quarter turns, flips, crop with fixed ratios. Ctrl+Z,
  Ctrl+Shift+Z or Ctrl+Y, Ctrl+S saves a copy. The edit is a recipe kept with
  the photo: the original file is never changed.
- **Widget** Photo frame (2x2, 4x2, 4x4): shuffles photos; `config` in the
  layout takes `interval` (5, 10, 30, 60 or 300 s; 10 by default) and `source`
  (`all`, the newest 500; `day`, this day in past years; `album` with an
  `album` id). A tap opens the photo.

The window can be made as small as 320 x 360 px; at 640 px and under the tools
fold into More.

## Files and settings

- The library: `~/Pictures` (or the localised XDG folder), the folders added in
  Settings, and the DCIM folder of cameras and memory cards (optional).
- `~/.local/share/lite/photos/photos.db`: index, albums, favourites, place
  names, settings, edit recipes.
- `~/.local/share/lite/photos/settings.json`: the timeline's size.
- `~/.cache/lite/thumbnails`: thumbnails, shared with Files.
- `~/.Trash`: trashed photos, shared with Files.

The indexer runs at idle priority, reads only new or changed files and then
follows the folders with inotify. Place names are asked of OpenStreetMap only
when "Place names online" is on (coordinates rounded to about 5 km).

## Messages

Bus name `lite-photos`: `show`, `open <id>`, `file <path>`, `view <json>` (from
`photos_show`), `refresh`, `scan`, `pins` (pinned tags changed), `debug …`
(tests, see `src/input.rs`).

## MCP

`lite-photos --mcp`: `photos_search`, `photos_show`, `photos_get`,
`photos_albums`, `photos_favorite`, `photos_trash`, `photos_rotate`,
`photos_places`, `photos_export`, `photos_library`, `photos_pins`, and the
editor's `image_list`, `image_get`, `image_edit`, `image_export`,
`image_delete`.

## Needs

`fonts`, `lite-icons`. Recommended: `xdg-utils`. Optional: `ffmpeg` (and
`ffprobe`) for video frames and facts; `curl` or `wget` for online place names.

## Build

```sh
cargo build --release -p lite-photos
cargo test -p lite-photos -p lite-photos-core
scripts/package.sh lite-photos
```

See [docs/apps.md](../../docs/apps.md#lite-photos). The port from LiteAura is described in PORTING.md. Licensed under GPL-3.0, like LiteAura.
