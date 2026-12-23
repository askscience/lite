# PDF plugin — agent tools

PDFs are stored server-side as real **.pdf** bytes and open in the PDF window. This app opens, reads, annotates and organises PDFs; it does not write new documents. **To write a document or make a new PDF, use Word:** `doc_create` with the content, then `doc_export` with `format: "pdf"`. Page indices are **0-based**. Every edit (yours or the user's) is undoable with `pdf_undo`.

- `pdf_list` — List the user's PDFs. `{"action":"pdf_list","params":{}}` → `{documents:[{pdf_id,title,page_count,updated_at}], count}`
- `pdf_read` — Read text. `{"action":"pdf_read","params":{"pdf_id":"…","pages":"0-19"}}`: read ranges, not page after page (0-based, "20-" runs to the end; pages are joined, each headed `--- Page N ---` with N 1-based). A call returns as many whole pages as fit and then `next_page` and `truncated`: continue from there only if you need more. `page` reads one page. Returns `{pdf_id, title, content, page_count}`.
- `pdf_replace_text` — Find & replace, keeping the original font. `{"action":"pdf_replace_text","params":{"pdf_id":"…","old":"foo","new":"bar"}}` — every occurrence, on every page unless `page` is given; returns `{…, replaced, pages_touched}`. Fails (nothing saved) when `old` is not found or the PDF's embedded font lacks a new character — read the exact wording with `pdf_read` first.
- `pdf_annotate` — Add a real PDF comment (the user sees it in the Comments panel and can edit or delete it). `{"action":"pdf_annotate","params":{"pdf_id":"…","page":0,"kind":"highlight","rect":[72,700,200,14]}}` — `kind` and `rect` required, `page` defaults to 0; `kind`: `highlight`, `underline`, `strikeout`, `squiggly`, `box`, `oval`, `note`, `free_text` (text box), `link` (`text` is the URL / note / box text; `note` needs it). Optional `color` = `[r,g,b]` 0..1. `rect` = `[x, y, width, height]` in points, origin bottom-left (A4 595×842, Letter 612×792).
- `pdf_add_note` — Sticky note without a rectangle. `{"action":"pdf_add_note","params":{"pdf_id":"…","page":0,"text":"Check this","x":40,"y":700}}` — `text` required; `x`/`y` in points from bottom-left (default near the top-left).
- `pdf_rotate` — `{"action":"pdf_rotate","params":{"pdf_id":"…","pages":[0],"degrees":90}}` (multiple of 90, default 90; negative = counter-clockwise; omit `pages` or pass `"all":true` for every page).
- `pdf_delete_pages` — `{"action":"pdf_delete_pages","params":{"pdf_id":"…","pages":[1]}}`
- `pdf_reorder` — `{"action":"pdf_reorder","params":{"pdf_id":"…","order":[2,0,1]}}` — the document becomes exactly these pages (repeats are copies).
- `pdf_merge` — Append another PDF's pages to the end of `pdf_id`. `{"action":"pdf_merge","params":{"pdf_id":"…","other_id":"…"}}` — `other_id` required.
- `pdf_watermark` — Diagonal translucent text (removable later as one mark). `{"action":"pdf_watermark","params":{"pdf_id":"…","text":"DRAFT"}}` — marks every page; `pages` = 0-based page indexes (e.g. `[0,2]`) limits it to those pages (`all:true` forces every page). A new watermark replaces the earlier one.
- `pdf_undo` — Undo the last edit (`"redo":true` re-applies). `{"action":"pdf_undo","params":{"pdf_id":"…"}}` → `{pdf_id, page_count, label, redo}`.
- `pdf_to_word` — For a document written in the PDF app's old editor (`editable` in `pdf_list`): saves its text as an .html file in Documents and returns `{path}`. Then call `doc_import` with that `path` so the user can keep writing it in Word. `{"action":"pdf_to_word","params":{"pdf_id":"…"}}`
- `pdf_delete` — Delete a PDF (not undoable). `{"action":"pdf_delete","params":{"pdf_id":"…"}}` — `pdf_id` required.

## Rules

- Without `pdf_id`, tools (except `pdf_delete`) target the most recently updated PDF. Editing tools return `{pdf_id, title, page_count}`.
- New documents, letters, reports, invoices: write them in Word (`doc_create`, then `doc_export` as `pdf` when the user wants a PDF). Never try to build a document out of PDF edits.
- To change a word/name/number in an existing PDF use `pdf_replace_text`. To rewrite a document that was written in the PDF app, move it to Word with `pdf_to_word` + `doc_import` and edit it there.
