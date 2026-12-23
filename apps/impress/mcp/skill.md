# Impress plugin: agent tools

Presentations are just JSON to you. A presentation is a deck of **slides**; each slide has a `layout`, a few optional text fields and optional **objects** (`elements`: pictures, tables, text boxes, shapes). Decks are stored server-side and open in the Impress window. They export as **OpenDocument Presentation (.odp)**, **PowerPoint (.pptx)** and **PDF**, and .odp/.pptx files can be imported.

**The JSON contract (a slide object):**
- `layout`: one of `title` (big title + subtitle), `section` (divider), `content` (title + bullets), `two-column` (title + two bullet columns), `quote` (body + attribution), `blank`. Default (and any unknown value) `content`.
- `title`: the slide heading (string).
- `subtitle`: secondary line (title layout).
- `bullets`: array of bullet strings (`content` layout).
- `columns`: array of arrays of strings, one array per column (`two-column` layout).
- `body`: free text (`quote`/`blank` layouts).
- `attribution`: byline (`quote` layout).
- `notes`: speaker notes (shown in the editor, written to .odp and .pptx).
- Keep text short: a box whose text does not fit shrinks it, down to 40 %. About six bullets of one line each is what a content slide holds at full size.
- `transition`: how the slide animates in during Present mode: `none` (default), `fade`, `slide`, `push`, `zoom`.
- `reveal`: `all` (default: bullets arrive with the slide) or `bullets` (one bullet per advance, a build). Editor/Present mode only.
- `image_side`: `left` or `right` when a picture fills that half of the slide (a picture layout); the slide's own text then sits in the other half. Set for you by `slide_image` with `placement:"left"|"right"`.
- `elements`: the slide's objects, drawn in order (later on top). Each has `id`, `kind` and a box `x`, `y`, `w`, `h` in px on the 640×360 slide, plus `behind: true` to sit under the layout's text:
  - `image`: `src` (`media:<id>`, a stored picture), `fit` (`contain` shows it whole, `cover` fills and crops), `alt`.
  - `text`: `text` (lines split by `\n`), `size`, `color`, `bold`, `italic`, `align` (left|center|right), `valign` (top|middle|bottom), `fill`.
  - `table`: `rows` (array of rows of strings), `header` (first row is a header, default true), `size`.
  - `shape`: `shape` (`rect`|`ellipse`|`line`|`arrow`), `fill`, `stroke`, `stroke_width`; a rect/ellipse may carry a `text` label (`size`, `color`, `bold`, `align`). A line/arrow runs from (x, y) to (x+w, y+h).
  - Colours: a theme token (`auto`, `accent`, `ink`, `body`, `light`, `onDark`, `darkA`, `darkB`, `none`) or `#rrggbb`. Prefer tokens: they follow the deck's theme.
  - At most 60 objects per slide; tables up to 30 rows × 12 columns.

**Motion:** a slide's `transition` is written to .odp and .pptx (LibreOffice and PowerPoint play it); `reveal` is app-side only. Keep a deck calm: one transition for the whole deck (often `fade`) and `reveal: "bullets"` only on slides that really are lists. `slide_edit`/`slide_write` replace a whole slide/list, so pass the existing `transition`/`reveal` back when you only mean to change the text. A slide you pass without an `elements` key keeps the objects already on that slide; pass `elements: []` to remove them all.

**Themes:** `aurora` (indigo, default; also used for unknown names), `slate`, `ocean`, `mono`, `ember`.

**Tools:**
- `slide_create`: new deck, one call creates AND fills it: `{"action":"slide_create","params":{"title":"Pitch","theme":"aurora","slides":[{"layout":"title","title":"Pitch","subtitle":"2026","transition":"fade"},{"layout":"content","title":"Why us","bullets":["…","…"],"transition":"fade","reveal":"bullets"}]}}` returns `{ deck_id, title, theme, count }`. `title` defaults to "Untitled", `slides` may be omitted (empty deck: avoid, see Rules).
- `slide_read`: read the whole deck back: `{"action":"slide_read","params":{"deck_id":"…"}}` returns `{ deck_id, title, theme, slides, count, hint }`. The `slides` array IS the shape you write back (with each slide's `elements` and their ids).
- `slide_write`: replace the ENTIRE slide list (and optionally `title`/`theme`): `{"action":"slide_write","params":{"deck_id":"…","slides":[…]}}` returns `{ deck_id, title, count }`. Only for full rewrites: always pass the complete list (a missing or empty `slides` is refused; it never empties the deck).
- `slide_edit`: change ONE slide: `{"action":"slide_edit","params":{"deck_id":"…","index":2,"slide":{…}}}` (`slide` required; 0-based `index`; omit `index`, or pass one past the end, to append a new slide) returns `{ deck_id, title, count }`.
- `slide_list`: list decks: `{"action":"slide_list","params":{}}` returns `{ presentations: [{ deck_id, title, slide_count, updated_at }], count }`.
- `slide_delete`: permanently delete a deck: `{"action":"slide_delete","params":{"deck_id":"…","confirm":true}}` (`deck_id` required; without `confirm:true` it refuses).
- `slide_image`: put a picture from the user's files on a slide: `{"action":"slide_image","params":{"deck_id":"…","index":0,"path":"Pictures/Generated/sunrise.png","placement":"right","alt":"Sunrise over the hills"}}`. `path` is relative to the home (the `path` `generate_image` returns works as is). `placement`: `full` (fills the slide under its text), `left`/`right` (fills that half, the text moves to the other half), `center` (default, a framed picture); or pass `x`, `y`, `w`, `h` and `fit`. Omit `index` to add a new blank slide with the picture. `element_id` replaces or moves an existing picture; `media:"media:<id>"` reuses a stored one.
- `slide_table`: put a table on a slide: `{"action":"slide_table","params":{"deck_id":"…","index":3,"rows":[["Plan","Price"],["Basic","9 €"],["Pro","19 €"]]}}`. The first row is the header unless `header:false`; a markdown table string works as `rows` too. Default box: the slide's content area (or `x`, `y`, `w`, `h`), `size` for the text. Omit `index` to add a new slide (`title` names it). `element_id` changes an existing table (pass the full new `rows`).
- `slide_shape`: a free text box or a shape anywhere on any layout: `{"action":"slide_shape","params":{"deck_id":"…","index":1,"shape":"arrow","x":200,"y":250,"w":180,"h":0}}`. `shape`: `text`, `rect`, `ellipse`, `line`, `arrow`; plus `text`, `size`, `color`, `bold`, `italic`, `align`, `valign`, `fill`, `stroke`, `stroke_width`, `behind`. `element_id` changes an existing object.
- `slide_element`: change, reorder or delete one object: `{"action":"slide_element","params":{"action":"update","deck_id":"…","index":1,"element_id":"e3","x":40,"w":300}}`. `action`: `update` (default: apply the fields you pass), `delete`, `front`, `back`, `forward`, `backward`. Ids come from `slide_read`.
- `slide_export`: save the deck in the user's Documents folder: `{"action":"slide_export","params":{"deck_id":"…","format":"pdf"}}`. `format`: `pdf` (one page per slide, exactly as the editor draws it), `pptx` (PowerPoint/Keynote: pictures, text, tables, notes) or `odp` (LibreOffice). The Impress window writes the file; tell the user it is in Documents.
- `slide_import`: open a .pptx or .odp from the user's files as a new deck: `{"action":"slide_import","params":{"path":"Documents/Quarterly.pptx"}}` returns `{ deck_id, title, count }`. Text, notes, pictures and tables come along; layouts are approximated.

**Rules (CRITICAL: never leave an empty deck, never wipe the user's work):**
- **When the user asks for a presentation, you MUST put real slides in it before replying.** Either pass `slides` inside `slide_create`, or call `slide_write`/`slide_edit` immediately after. If the user didn't give the outline, invent a sensible structure (a strong `title` slide first, then one slide per topic with 3 to 5 concise bullets). NEVER reply "I created the deck" with an empty deck.
- **ALWAYS animate the deck, do not wait to be asked.** Every slide you write gets `"transition":"fade"` (or `slide`/`push`/`zoom` when it fits the tone) and every `content`/`two-column` slide gets `"reveal":"bullets"`. Set them in the same `slide_create`/`slide_write`/`slide_edit` call that writes the text.
- **ALWAYS pass the `deck_id`** you got from `slide_read`/`slide_list`/`slide_create`: never write without knowing which deck.
- **NEVER call `slide_delete`** unless the user explicitly asks to delete the whole presentation.
- To change ONE slide, use `slide_edit` with its `index`; to change one object, use `slide_element`. Never rewrite the whole deck for a small change.
- **Pictures:** to illustrate a deck, make pictures with `generate_image` and place them with `slide_image` (a `left`/`right` placement on a content slide reads well; `full` behind a title or section slide). Always give `alt`. Never invent `media:` ids: use `path` or ids from `slide_read`.
- **Tables** for comparisons and numbers: keep them small (about 6 rows × 5 columns of short text). **Text boxes and shapes** for callouts and diagrams: keep them inside the 640×360 slide and away from the layout's own text.
- Keep slides scannable: short titles, 3 to 6 bullets, about 6 to 10 words per bullet. Vary layouts (`section` to separate chapters, `quote` for a memorable line, `two-column` for comparisons) so the deck feels modern, not monotonous.
- Without `deck_id`, tools (except `slide_delete`) target the most recently used presentation.
