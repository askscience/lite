# Applications on a board

In the experimental session ([the thread](thread.md)) the thing worked on has the whole
window, with no bars, panels or title. Its tools are small widgets that come beside what is
touched and go when it is left, and every change is a point of the thread underneath. What
waits for a decision stands in the work itself, in fog, with a question beside it. The
application is the same program: its state, its actions, its settings and its MCP tools do not
change, it only wears another face.
Nothing of this shows in normal Lite: the face is on when the session sets `LITE_LOOM=1`.

The common part is `ui/src/loom.rs`. `apps/capture/src/face.rs` (recording) and
`apps/capture/src/cut.rs` (a timeline and panels that were there already) are the examples.

## The pieces

- `Face::wanted()` gives the face when `LITE_LOOM` is `1`. It holds a `Loom<Hit>`, where `Hit`
  is the application's own enum of what can be touched, and a `Text` of its own.
- `Look::load().dress(HUE)`, once at the start: every control of lite-ui (menus, dialogs,
  fields, panels) follows the look, color, dark or light.
  The look is chosen on the thread; an open application takes a new one by itself.
- `Tile`: `Tile::main` is the thing worked on and has the window, `Tile::tool` a tool;
  `.filled()` with its color, `.calm()` not once it has grown, `.grows(..)` what a touch makes
  of it. On a phone the tools stand two by two at the foot, by themselves.
- `loom.touched(area, &[names])` brings these tools beside what was touched in the work, where
  there is room; `loom.untouched()` sends them away.
- `loom.fogs(vec![Fog { .. }])`: what waits for a decision, where it stands in the work and what
  is asked. The application paints it as if it were decided, the board lays the fog over it, and
  the fog opens when the pointer is near. `loom.decided(id, kept)` after an answer,
  `loom.undecided(id)` when it is taken back, `loom.settled()` those that can be forgotten.
- `loom.set(&TILES); loom.resize(w, h); loom.knots(points, current)` in the layout.
- `loom.paint(cv, text, title, say, |id, pen| ..)`: `Pen` has the drawings of the tools
  (`title`, `number`, `foot`, `words`, `choice`, `chips`, `button`, `slider`, `knob`, `bars`,
  `round_at`, `column`, `tools`), each with the action a touch gives.
- `loom.pointer(&ev)` and `loom.key(&key)` give `Out`: `Press` and `Drag` of an action, `Go` to
  a point, `Say` words for the assistant (`lite-chat`, `ask …`). Then paint `loom.dirty()`.
- `loom.tick(dt)`, `loom.moving()`: the runtime's `tick` and `animating`.

## What is there already is used

A page, a grid, a timeline or a panel with fields is not drawn again. The widget gives it a
place in the window, `loom.body(id, head)`, the application lays it out there, and
`pen.window(|cv, text| ..)` paints it in the window's coordinates. The pointer, the wheel, the
right button and the keys go to it as always while they are over it (`on_live`, `hit_at` in
Capture) unless `loom.holding()`. Dialogs, menus and the file chooser stay over the board.

## Rules

- The work has the whole window and no title. A tool shows two to four things, beside what it
  changes; the rest is there once it has grown.
- Full of color is certain, fog is not decided, plain and dark is a list. Nothing is put in the
  document, moved or thrown away by itself: it is shown in fog and asked, and what was answered
  can be undone for five seconds.
- What the program computes shows by itself. What needs the assistant starts with a touch and is
  never sent before.
- Nothing is out of reach: `Loom::new(look).with_all()` puts three dots after the name of the
  document, and they and F10 give `Out::All`. The application answers with
  `loom.everything(&self.window_menu(id))`, and `Out::Run(n)` goes to `window_menu_run`. So the
  list must be complete: `chrome::from_actions` for the commands, `chrome::from_tools` for a
  formatting row (every tool needs a name). Letters look for a tool; what is none goes to the
  assistant. While the sheet is open the pointer and the keys are the board's: ask
  `loom.takes(&key)` before the application's own keys.
- No bars, no close buttons: Esc puts a tool away, then goes back to the day.
- Every change of the document is a point: the application's own history, named with the words
  it has. Undo is a point back, not a new one.
- Arrows go along the thread only where the application does not need them; letters typed where
  no text is being written are words for the assistant.
- Only strings that exist in the 26 catalogs, or new ones in all 26.
- Only the parts that changed are painted.
