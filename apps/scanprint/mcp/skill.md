# Scan & Print plugin: agent tools

The printers and scanners of this computer. Use these whenever the user
asks to print something, why a print did not come out, what the printer
is doing (paper, ink, jams), or to scan a page or document, in any
language.

- `printers_list`: `{"action":"printers_list","params":{}}`. Every printer
  with `state` (ready, printing, paused), `default`, `problems`
  (`media-empty` = out of paper, `media-jam`, `door-open`,
  `marker-supply-low` / `-empty` = ink or toner, `offline`), ink levels.
- `print_jobs`: `{"action":"print_jobs","params":{}}`. `active` (waiting or
  printing, with `reasons`) and the last `finished` jobs.
- `print_file`: `{"action":"print_file","params":{"path":"Documents/Invoice.pdf"}}`;
  `printer` (name or label, else the default), `copies`, `pages`
  ("1-3, 5"), `two_sided`, `grey`. It does NOT print by itself: the user
  confirms on screen. Say in one short sentence that they need to confirm.
  If the answer lists `problems`, mention them (no paper, no ink).
- `scan_document`: `{"action":"scan_document","params":{}}` scans what is
  on the glass into Documents/Scans as a PDF. `source` glass, feeder
  (every page it holds) or duplex; `mode` color, gray or bw; `resolution`
  (300 by default; 150 is enough for a quick copy, 600 for photos);
  `format` pdf, jpeg or png; `name` for the file. Only when the user asks
  to scan now: the paper must already be in place. Answers `files`.

## "Why didn't it print?"

1. Call `print_jobs`, then `printers_list`.
2. Lead with the cause in plain words: a job `held` waits for someone to
   release it; `stopped` or a paused printer means printing is paused; the
   printer's `problems` say what it needs (paper, ink, a closed door, power
   or network).
3. Tell the user where to fix it: Scan & Print, Queue or Devices.

Never print or scan more than once for one request.
