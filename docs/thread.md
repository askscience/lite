# The thread (experimental)

The thread is a desktop without a bar, a dock or a launcher: one line of dots at the left of
the screen, with what happened above, what is going on in the middle and what comes below. It
is an experiment, in packages of its own, beside the usual Lite.

## Try it

With Lite installed from its repository, install one package more and choose
**Lite (experimental)** on the login screen:

| | |
|---|---|
| Debian 13 | `sudo apt install lite-experimental` |
| Fedora 45 | `sudo dnf install lite-experimental` |
| Alpine 3.25 | `doas apk add lite-experimental` |

Removing it takes the session away and leaves everything else as it was.

## What it does

- **Come and go.** Bring the mouse to the left edge, tap Super, or swipe right with three
  fingers. Click a window or press Escape and it goes. With no window open it comes over the first screen.
- **The first screen.** With no window open the screen is dark water with one line of dots on
  it. The hour stands on the line for a moment, made of dots, and is mirrored below; then the
  dots become what matters now, with a sentence under it: rain on its way, a train, a call,
  things to do, mail, a film left halfway. Each is a small scene made only of light. Only what
  happens now moves; the rest is still. The graphics card draws the dots where there is one
  ([gl/README.md](../gl/README.md)); elsewhere the processor does, and they look the same.
  - A click, or a key, brings **the day**: up to eight widgets that say what is going on. The
    next appointment, the weather, what comes later, the hours that are free, what there is to
    do, the music, and what waits for you. A widget full of color is certain. A dark one with
    its dots strewn about waits for a decision: somebody asked something in a mail of these
    days, or an answer was never sent. Say that it needs no answer and it takes its shape and
    goes; for five seconds that can be undone.
  - A click on a widget brings it near: it takes the whole board, with all there is to know and
    to do. Escape, a click beside the words or **Back to the day** puts it back, the arrows go
    to the next one. The words that are underlined work on the small widget too.
  - The line is half hidden at the bottom with the hour on it. It rises when the pointer goes
    there, when something is told, and for a moment when you go to another part of the day.
  - The clumps of the line are the parts of the day and what is in them. Under the pointer a
    clump shows its scene and its name; a click makes it big, another opens it.
  - Write or speak and the assistant answers there: the line follows the voice, gathers while
    it thinks, and takes the shape of the answer. What is found on the computer comes first.
  - Volume, brightness, headphones, a USB disk, a notification: the line says it for a moment
    and goes back. A recording started with Ctrl + Print counts three, two, one, and its clump
    stays red until it stops.
  - The left edge or Super bring the day's thread over it. Any window covers it.
- **Now, before, later.** The wheel goes from one thing to the next, and the window behind
  follows. Enter or a click opens the thing in its app. A day has no fixed hours: what is
  past is there because it happened, and only what has a time stands in the future.
- **Search by writing.** With the thread out, just write: names, words inside, app names.
  Enter keeps what was found as a thread of its own on that subject. It can be changed in
  words ("only mail", "without photos", "add notes"), always with a way back.
- **The assistant.** There is no chat window here: the chats live on the thread, your words
  in a bubble on the right and the answer on the left. What is selected decides where your
  words go. With a chat selected, what you write is its next bubble, even one word. Anywhere
  else writing searches, and the last result is always to ask the assistant what you wrote;
  it is chosen by itself for a question, or when nothing is found. It is called by the name
  given in Settings, Laura until there is one. **Chats** at the top shows
  only the chats, with the last question and the start of its answer; press it again, or
  Escape, for the day. A search finds any word of a question or of an answer and opens the
  chat there. What the assistant may do only with your permission has its buttons there, and
  the things it speaks of come beside it. You can write while it is still answering: it reads
  that before its next step. A right click has copy, stop, the model, rename and delete. Files
  dropped while you write, or just before, go with the question. With a table or code in the
  answer the thread is wider.
- **Screens made for you.** Ask for something to plan, compare or look at ("three days in
  Valencia", "dinner for six") and the assistant builds a screen of widgets for it: maps,
  days, steps, things to tick, costs, the weather, your photos, charts, people, timers,
  music. It sends only a few lines of data and the titles; the thread does the drawing.
  - Just write or speak to change it ("spend less"). Every request is a point on the thread
    below. Go back to any point and ask from there: a new strand starts, the others stay.
  - The left and right sides of the screen go one point back and on; so do the arrow keys,
    the wheel, and dragging the thread. The lower left corner is the day, the lower right one
    comes back to the screen.
  - Places to visit in order are joined by the real way along the roads, on foot when it can be
    walked: a color for each day, or for each stretch when there is one day.
  - A click ticks a thing, starts the timer, picks a day of the map. The upper right corner
    of a widget takes it away; that is a point too.
  - A right click goes from color to dark to light.
  - For prices, opening hours, news and whatever changes with time the assistant searches the
    web. A widget says which site its facts come from, or that they are an estimate.
    The search is DuckDuckGo's, which refuses many searches in a short time. With a key of
    your own it is Brave Search: write it in Settings, Assistant, Web search. It is tried and
    kept in `~/.config/lite/brave-key`, readable by you alone; an empty field goes back.
  - What needs your permission is shown in full, in place of the widgets, before you answer.
- **Farther away.** Ctrl and the wheel: days, then months. Many files of one place are one
  point that opens.
- **Later.** Hold a thing, or drag it to the side, and leave it on an hour, this evening,
  tomorrow, the weekend or when back home. It comes back by itself. A right click on the
  network's icon says that this network is home.
- **Pocket.** Drop files on the thread and they stay on it; drag them out into any program.
- **Two windows.** Drag a thing onto the right half of the screen to have it beside the
  window in front. Otherwise each window has the whole screen.
- **Notifications** are points that light up, with their buttons. The line shows for a moment
  and goes; do not disturb is respected.
- **Voice.** Say "Hey Laura" (the name you gave the assistant) and what you want, together or
  after a pause. An answer to something said aloud is said aloud, and when it ends with a
  question you just answer. The thread moves with the sound itself: your voice comes in from
  its ends, the answer goes out from the point it belongs to. ESC stops it. In Settings,
  Voice, the wake word can be turned off; then you click the dots to speak.
- Volume, network, battery and power are small, on top.
- **Applications as widgets.** In the experimental session Capture, Word, Calc, Impress, Photos,
  Mail and Studio have the whole window in the same look, with their tools beside what is
  touched ([docs/boards.md](boards.md)).

## Privacy

The thread reads the files of Lite's apps on this computer and writes only its own
(`~/.local/share/lite/thread/`): what was opened and when, what was put off, the pocket and
the subjects, and the screens the assistant built. The microphone waits for the
assistant's name on this computer: until then nothing is kept or sent
([voice.md](voice.md#waiting-for-its-name)). A map asks its server for the area shown, a route
its service for the way between the places,
and the weather its service for the town, as Traveler and the weather widget do. When the
assistant searches the web, its words go to DuckDuckGo, or to Brave Search with your key.
Searches on the thread stay on the computer. A question you send goes to the assistant
chosen in Settings, exactly as from Lite's Chat ([chat.md](chat.md)): the chats, the
permissions and the tools are the same. What the day says is computed on this computer: a
question in a mail is found by its question mark, and nothing is sent anywhere until you ask.
From the first screen it can also read what is
written there, so that "will it rain?" needs no town. With no assistant chosen, nothing is asked.

## Keys

| Key | |
|---|---|
| Super | the thread, ready to search; once more and it goes |
| Up, Down | one thing back or on |
| Page Up, Page Down | farther, closer |
| Enter | open what is selected; send, when a chat or the question is |
| Ctrl + Enter | ask the assistant, whatever else is selected |
| Ctrl + C, Ctrl + V | copy the answer in focus, paste |
| Ctrl + Print | record the screen; again to stop |
| Super + C | write to the assistant |
| Left, Right | on a screen of the assistant: one point back or on |
| Escape | one step back, then away |
| Super + Up, Super + Down | the window before or after |
| Super + Q | close the window |

The others are those of [Lite's session](session.md). They are in
`/etc/lite/sway-config-experimental`; a copy in `~/.config/lite/` wins.

## Building the packages

The three packages (`lite-thread`, `lite-phone`, `lite-experimental`) come from the
`experimental` branch and go out by themselves with tags of that branch. In
`packaging/packages.toml` they are marked `experimental = true`: their programs carry their own lite-ui
(never the shared one), lite-desktop does not name them, and the catalogue, the changelog
and the front page stay as published (see [packaging.md](packaging.md)).
