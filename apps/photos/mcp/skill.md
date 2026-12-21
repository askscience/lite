# Photos editor: agent tools (Lite)

LiteAura's Photos opened a photo in its editor (the former Image app). Lite's
Photos keeps the part a photo library needs, as a recipe stored per photo: the
original file is never changed, and "Save a copy" (`image_export`) writes a new
file. `image_id` is the photo id from `photos_search`; without it the tools
work on the last edited photo. You never see pixel data.

- `image_list`: the photos with a saved edit (`image_id`, `title`, `width`, `height`, `updated_at`).
- `image_get`: one photo's edit: `width` and `height` of the result, `adjust` (the dials set), `rotate`, `flip_h`, `flip_v`, `crop` (fractions), `original` size.
- `image_edit`: `{ image_id?, operations: [ {op, ...}, ... ] }`, applied in order and saved.
- `image_export`: `{ image_id?, format?: "png"|"jpeg", quality?: 1-100, name? }`; renders the edit at full size into Pictures and returns the home-relative `path`.
- `image_delete`: `{ image_id, confirm: true }` drops the edit; the photo stays.

**Operations:**
- **Dials** (LiteAura's names and ranges): `brightness` `{amount:-100..100}`, `contrast` `{amount:-100..100}`, `exposure` `{exposure:-2..2}` (stops), `vibrance` `{amount:-100..100}`, `saturation` `{amount:-100..100}` (also `hue_saturation` `{saturation}`), `blur` `{radius:0..20}`, `sharpen` `{amount:0..200}`, `vignette` `{amount:0..100}`; `adjust` `{brightness?, contrast?, ...}` sets several. A dial is a value, not a step: sending it again replaces it.
- **Rotate / flip:** `rotate` `{angle}` in quarter turns (90, 180, 270, -90), `flip_h`, `flip_v`.
- **Crop:** `crop` `{x,y,width,height}` in pixels of the picture as it is now (or percentages like `"50%"`), or `{ratio}` (`"1:1"`, `"4:3"`, `"3:2"`, `"16:9"`, `"9:16"`, `"original"` or a number) for the largest centred box of that shape. A crop on a cropped picture cuts further.
- **Reset:** `reset` clears the whole edit.

Looks, text, drawings, shapes, resize, straighten and undo/redo are not in
Lite's editor: say so instead of trying them.

# Photos plugin: agent tools

The Photos window is the user's photo and video library: the Pictures folder
(`~/Pictures`, or the localised XDG folder such as `~/Immagini`), any folders
they added, and the DCIM folder of plugged-in cameras and memory cards. It
reads the date, camera, place (GPS) and orientation from the photos, groups
them by day, month and year, lists them by place, and keeps albums and
favourites. Photo ids come from `photos_search`, `photos_show` and
`photos_get`.

## Finding and showing photos

- `photos_search`: find photos without opening anything. Filters (all optional, combined with AND):
  - `from`, `to`: dates `YYYY-MM-DD`, `YYYY-MM` or `YYYY`, both inclusive.
  - `place`: a city, region or country, in any language ("Roma", "Rome", "Toscana", "Japan").
  - `album`: an album name or id.
  - `camera`: make or model ("iPhone", "Canon", "EOS R6").
  - `text`: free text over file names, folders, cameras, places and albums; years and month names work too.
  - `kind`: `"photo"` or `"video"`. `favorites: true` for favourites only.
  - `view`: `"recent"` (recently added) or `"trash"`.
  - `limit`: how many photos to describe (default 15, at most 50).
  Returns the count, the date span and the first photos (id, name, taken_at, place, camera).
- `photos_show` (aliases `show_photos`, `photos_open`): open the Photos window on photos. Same filters as `photos_search`, or `ids`, plus `title?` for the view, `viewer?: true` to open the first one full screen (one photo always opens in the viewer) and `slideshow?: true` to play them. With no filter it opens the library. Use this whenever the user wants to SEE photos ("show me", "mostrami", "zeig mir"); it brings the window forward by itself.
- `photos_get`: everything about one photo or video: `{ id }`. Date taken, place and coordinates, camera, lens, exposure, size, file path, albums, favourite.
- `photos_places`: the places the photos were taken (city, country, count) and the cameras used. Use it to answer "where have I taken photos?" or to find the exact place name before searching.

### Dates

Turn relative dates into absolute `from`/`to` from today's date (in the context):

- "last summer": 21 June to 22 September of the most recent summer that has ended (northern hemisphere; for a user clearly in the southern hemisphere use 21 December to 20 March). If today is in summer, "this summer" is the current one and "last summer" is the year before.
- "last year": the previous calendar year (`from: "2025"`, `to: "2025"` when today is in 2026).
- "in March": the most recent March that has started.
- "at Christmas": 24 to 26 December; "New Year's Eve": 31 December.
- A day ("on my birthday, 3 May") is `from` and `to` on that date.

The date is the moment the camera recorded, in the camera's local time.
Photos without one use a date from the file name, then the file date.

### Example

User: "mostrami le foto di Roma dell'estate scorsa" (today is 2026-12-05).

`{"action":"photos_show","params":{"place":"Roma","from":"2026-06-21","to":"2026-09-22","title":"Roma, estate 2026"}}`

If nothing matches, try the place in another language or a wider range, or
call `photos_places` to see what the library holds. Do not invent photos.

More examples:

- "photos from my trip to Japan in 2024": `{"action":"photos_show","params":{"place":"Japan","from":"2024","to":"2024"}}`
- "how many videos did I take last month?": `photos_search` with `kind: "video"` and that month.
- "play a slideshow of my favourites": `{"action":"photos_show","params":{"favorites":true,"slideshow":true}}`
- "where was this photo taken?" (with an id): `photos_get`.

## Albums and favourites

- `photos_albums`: `action` is `list` (default), `create`, `add`, `remove`, `rename`, `delete` or `cover`.
  - `album`: name or id; `name`: the new name for `create` and `rename`; `ids`: photo ids.
  - `create` and `add` also take the search filters instead of ids: "add my Rome photos to the album Italy" is `{"action":"photos_albums","params":{"action":"add","album":"Italy","place":"Roma"}}`.
  - `cover` sets the album cover to the first id. `delete` removes the album only; the photos stay.
- `photos_favorite`: `{ ids, on?: boolean (default true) }`.

## Editing and files

- `photos_rotate`: `{ id, direction?: "right"|"left", turns? }`. JPEG photos are rotated losslessly in the file; other formats are rotated in the library only.
- `photos_trash`: `action` is `trash` (default), `restore`, `delete` or `empty`, with `ids`. Trashed photos go to the Files trash and can be restored. `delete` and `empty` remove files for good: only when the user explicitly asks, and say so first.
- `photos_export`: copy photos into a folder of the home to share them: `{ ids, folder: "~/Desktop/Rome" }`.
- To edit a photo, open it with `photos_show` and tell the user about the "Edit" button, or use the `image_*` tools with the photo id.

## The library

- `photos_library`: `action` is `status` (default), `scan` (look for new photos now), `add_folder` or `remove_folder` with `folder` (`~/Photos/2019`). `include_drives` turns the cameras and memory cards on or off; `online_places` turns place names from OpenStreetMap on or off (it sends rounded coordinates, about 5 km). The window rescans by itself when opened.
