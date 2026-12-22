## Browser

Open and read web pages inside the **Browser** window. Pages are fetched
through the app's own ad-blocking engine, so ads, trackers and known annoyances
are removed before the page reaches the window.

### Tools

- `browser_open` — Open a page in the Browser window. params: `{ url: string }`.
  Accepts a full URL (`https://example.com`) or a search phrase
  (`"best espresso machine"`), which searches instead. Returns `{ url }` (the
  resolved URL).
- `browser_search` — Search the web in the Browser window. params:
  `{ query: string }`. Uses the configured SearXNG instance when the server has
  `SEARXNG_URL` set, otherwise DuckDuckGo. Returns `{ query, url }`.
- `browser_read` — Fetch a page and return its readable text **without**
  opening the window. params: `{ url: string, max_chars?: number }` — `url` may
  also be a search phrase (reads the results page); `max_chars` defaults to
  20000, max 100000. Returns `{ url, text, chars, truncated }`.

- `browser_find` — Highlight text in the page open in the window (the find
  bar, with a match counter). params: `{ query: string, backwards?: bool }`; an
  empty query closes the bar. To read the page yourself, use `browser_read`.
- `browser_zoom` — Make the page bigger or smaller; remembered per site.
  params: `{ level: "in" | "out" | "reset" | number, host?: string }` (a number
  is a percent, 25 to 500). Without `host` it zooms the active tab's site.
- `browser_print` — Print the page open in the window to a PDF in
  Files → Downloads. params: `{}`.

Example: `{"action":"browser_read","params":{"url":"https://example.com","max_chars":5000}}`

### When to use which

- The user asks to **see** something, or to open/search/watch something →
  `browser_open` or `browser_search` (it also focuses the window).
- You need a page's **contents to answer a question** → `browser_read`.
- For a plain fact you can already answer, do not call a tool at all.

### Notes

- `browser_read` returns text only: images, layout and interactive elements are
  lost. If the user needs those, open the window instead.
- Pages that render entirely in JavaScript may return little text. Say so
  rather than inventing the content.
- If a page looks wrong because a site needs its trackers, the user can pause ad
  blocking from the window's **shield toggle** on the right of the toolbar (it
  applies to every page until turned back on).
- The window also has a **Downloads** manager (every download from every site,
  with progress and controls; files land in Files → Downloads) and **incognito**
  tabs. You do not need to describe these unless the user asks.
- `browser_read` fetches the page text directly (scripts and styles are
  dropped); the ad blocker runs in the window for rendered pages, so
  `browser_read` filtering is best-effort.
- The window's home surface (the Home button, shown when it opens) lists
  **related news** chosen from what the user has recently searched for. Those
  cards are a UI feature, not a tool: do not offer to "open the news shelf" —
  just open or read the pages the user actually asks about.
