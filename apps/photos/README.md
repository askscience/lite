# lite-photos

Photos: your photo and video library by date, place and album, with a viewer
and a non-destructive editor.

Ported from LiteAura's `photos` plugin: see PORTING.md.

```sh
lite-photos               # the window
lite-photos "open 42"     # the window on photo 42 in the viewer (a running one takes it)
lite-photos --widgets     # the desktop widgets process (Photo frame)
lite-photos --mcp         # the MCP server
```

## The library

The library is the Pictures folder (`~/Pictures`, or the localised XDG folder),
the folders added in Settings, and the DCIM folder of plugged-in cameras and
memory cards (when "Cameras and memory cards" is on). An indexer thread reads
the date taken (EXIF, else the file name, else the file time), camera, lens,
exposure, size, orientation and GPS position of every photo and video into the
store, `~/.local/share/lite/photos/photos.db` (LiteAura's tables, same
migrations). It runs at the lowest CPU and I/O priority (nice 19, idle I/O
class), sleeps as long as each batch took, and is incremental: a file whose
size and time did not change is not read again. After the first scan it
follows the folders with inotify (new, changed, moved and deleted files, new
subfolders) and indexes again two seconds after the last change; while nothing
changes it sleeps in `poll`. Place names come from OpenStreetMap only when
"Place names online" is on (rounded coordinates, about 5 km).

## The window

- **Pages** (the strip in the top): Library, Places, Albums. The library's
  sections stand in the side column, or in a line of chips when the window is
  narrow: All photos, Favourites, Videos, Recently added, Trash.
- **Head**: the newest photo of the section, or the album's cover, with its day,
  place and count; it plays them as a slideshow or opens that photo.
- **Timeline**: photos grouped by year, month or day (the size buttons, `+`
  and `-`, or Ctrl+wheel), newest first, each group with
  its date, count and "Select these". A video shows its length, a favourite its
  star.
- **Search** (the bar, Ctrl+F): file names, folders, cameras, places, albums,
  years and month names, 250 ms after the last key.
- **Select** (the Select button, a long press or Ctrl+A): favourite, add to
  album, remove from album, export (download or copy to a folder), move to the
  trash, restore and delete for good in the Trash: the top is their bar then. A
  right click opens them for one photo (with open and set as album cover).
- **Albums**: cards with their cover; new, rename, delete, set cover, remove
  from album.
- **Places**: the places of geotagged photos with their count and cover,
  named when online names are on; a place opens its photos.
- **Trash**: trashed photos go to the Files trash (`~/.Trash`), are restored
  or deleted for good from here (Empty trash), and leave the list when Files
  empties its trash.
- **Import**: pictures and videos chosen with the file chooser are copied into
  `Pictures/Imported` and indexed.
- **Export**: Copy to (a folder chosen with the file chooser) and Download
  (a save chooser in Downloads; several photos are one zip).
- **Settings**: the library folders (add with the chooser, remove), cameras and
  memory cards, place names online, Rescan.

## Viewer

Opens on a click. The picture fits the window; the wheel, `+`, `-`, `0` and a
double click zoom around the pointer, a drag pans, Left and Right (or the side
buttons) step through the view. The picture on screen is decoded for the box
it fills (JPEG at a DCT scale: a 12 MP photo on a 1024 x 600 screen is decoded
at an eighth or a quarter), the next ones are decoded ahead, and a zoom past
the decode decodes again at the new size once the zoom stops. The top bar has
favourite, info (`i`), edit (`e`), rotate, slideshow (Space), delete and More
(add to album, set as cover, remove from album, download, copy to, play a video
in the system player). The info panel (a bottom sheet under 700 px) lists date,
place and coordinates, camera, lens, exposure, size, file and albums, as
LiteAura's did. The slideshow advances every 4.5 s (on a video's poster it waits
the video's length, 30 s at most).

## Editor

`e` or Edit opens the photo in the editor (LiteAura opened its Image editor):
the eight dials with LiteAura's names, ranges and maths (brightness, contrast,
exposure, vibrance, saturation, blur, sharpen, vignette), quarter turns, flips,
and a crop with LiteAura's ratios in a select (free, original, 1:1, 4:3, 3:2,
16:9, 9:16), dragged by its corners or moved. Undo and redo (Ctrl+Z, Ctrl+Shift+Z or
Ctrl+Y). The edit is a recipe stored with the photo: the file is never
changed, the recipe comes back the next time, and Save a copy (Ctrl+S) renders
the full picture into a new file chosen with the file chooser, which the
library then indexes. The preview is rendered in the worker on a screen-sized
copy of the photo.

## Narrow windows

The window opens at 980 x 620 px and can be made as small as 320 x 360 px. At
700 px and under the rail shows icons only, the bar's tools and the selection
commands fold into More, the timeline uses smaller cells, and the viewer's info
panel is a bottom sheet.

## Thumbnails and memory

Thumbnails come from the cache Lite's Files keeps in `~/.cache/lite/thumbnails`
(the same names and sizes, 256, 384 and 1024 px): a photo seen in either app is
decoded once. A miss is made in the worker thread from a JPEG decoded at an
eighth, a quarter or half its size. Only the cells on screen are asked for, and
the list is replaced on every frame, so a fast scroll never queues work for
rows already gone. The window keeps about 12 MB of grid pixmaps and at most
three viewer pictures (40 MB) in LRU caches; the library itself is 20 bytes a
photo in memory.

## Widgets

One widget, Photo frame (LiteAura's `frame`), in three sizes: 2 x 2 (the photo
full-bleed), 4 x 2 (with the date at the bottom) and 4 x 4 (with where the
photos come from above the date). The photos are shuffled and crossfade every
`interval` seconds (5, 10, 30, 60 or 300; 10 by default); `source` picks all
photos (the newest 500), `day` (this day in past years, all photos when there
are none) or `album` (with `album`, an album id), set in the widget's
`config` in the layout. A tap opens the photo in the viewer. Pictures come from
the shared thumbnail cache, decoded one at a time off the main thread.

## Messages

Single instance on the bus name `lite-photos`: `show`, `open <id>` (the viewer
on a photo), `view <json>` (a filtered view, what `photos_show` sends: `ids`,
`title`, `viewer`, `slideshow`, or a section in `view`), `refresh` (read the
store again), `scan` (index now). `debug …` messages drive the window for the
screenshot tests (see `Photos::debug` in `src/input.rs`); `debug stats` prints
the decode times.

## MCP server

`lite-photos --mcp` serves LiteAura's fifteen tools: `photos_search`,
`photos_show`, `photos_get`, `photos_albums`, `photos_favorite`,
`photos_trash`, `photos_rotate`, `photos_places`, `photos_export`,
`photos_library`, and the editor's `image_list`, `image_get`, `image_edit`,
`image_export`, `image_delete` on the photos' edit recipes. After a change the
window and the widgets get `refresh`.

## Files

- `~/.local/share/lite/photos/photos.db`: the index, albums, favourites, place
  names, settings and edit recipes.
- `~/.local/share/lite/photos/settings.json`: the timeline's size.
- `~/.cache/lite/thumbnails`: thumbnails (shared with Files).
- `~/.Trash`: trashed photos.
