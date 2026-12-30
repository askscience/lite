# Applications on a board

In the experimental session ([the thread](thread.md)) an application has no window with bars
and panels: the thing worked on is the large widget, its tools are small widgets around it,
and every change is a point of the thread underneath. The application is the same program: its
state, its actions, its settings and its MCP tools do not change, it only wears another face.
Nothing of this shows in normal Lite: the face is on when the session sets `LITE_LOOM=1`.

The common part is `ui/src/loom.rs`. `apps/capture/src/face.rs` (recording) and
`apps/capture/src/cut.rs` (a timeline and panels that were there already) are the examples.

## The pieces

- `Face::wanted()` gives the face when `LITE_LOOM` is `1`. It holds a `Loom<Hit>`, where `Hit`
  is the application's own enum of what can be touched, and a `Text` of its own.
- `Look::load().dress(HUE)`, once at the start: every control of lite-ui (menus, dialogs,
  fields, panels) follows the look, color, dark or light.
  The look is chosen on the thread; an open application takes a new one by itself.
- `Tile`: a widget and its place on a grid of 5 by 4. `Tile::main` is the thing worked on,
  `Tile::tool` a tool; `.filled()` with its color, `.calm()` not once it has grown, `.grows(..)`
  what a touch makes of it. A place without a width: only there beside one that has grown.
  On a phone the main one takes the width and the tools stand two by two, by themselves.
- `loom.set(&TILES); loom.resize(w, h); loom.knots(points, current)` in the layout.
- `loom.paint(cv, text, title, say, |id, pen| ..)`: `Pen` has the drawings of the tools
  (`title`, `number`, `foot`, `words`, `choice`, `chips`, `button`, `slider`, `knob`, `bars`,
  `round_at`, `column`), each with the action a touch gives.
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

- The main widget has 60 to 75% of the board, a tool shows two to four things. The rest is
  there once it has grown.
- No bars, no close buttons: a touch on a title or Esc puts a widget back.
- Every change of the document is a point: the application's own history, named with the words
  it has. Undo is a point back, not a new one.
- Arrows go along the thread only where the application does not need them; letters typed where
  no text is being written are words for the assistant.
- Only strings that exist in the 26 catalogs, or new ones in all 26.
- Only the parts that changed are painted.
