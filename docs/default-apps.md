# Default apps

Which program opens a file or a link is decided in one place, `lite_core::open`,
for every app of Lite: a double click in Files, a result of the launcher, a link
in Chat, Mail, Terminal or Notes. Programs that are not Lite's get the same answer
from the same files, through `xdg-open`, GIO or their own reader of the
[MIME applications](https://specifications.freedesktop.org/mime-apps-spec/latest/)
standard. Nothing is registered anywhere else.

## The order

1. **The user's choice**: `lite-mimeapps.list`, `sway-mimeapps.list` and
   `mimeapps.list` in `~/.config`, then in `~/.local/share/applications` (the old
   place). A default another desktop or program wrote there counts as well: the
   user has said it once and is not asked again.
2. **The administrator's**: the same files in `/etc/xdg` (`XDG_CONFIG_DIRS`).
3. **Lite's own app** for the type, when it is installed: `lite-mimeapps.list`,
   then any `lite-*.desktop` that names the type.
4. **The distribution's** `mimeapps.list` in the data folders.
5. Any other installed app whose entry names the type, those shown in menus first.
6. The same five steps for what the type is a kind of: a Rust source is plain text.
7. `xdg-open`, when `xdg-mime` knows an app this list does not.

An entry whose program is not installed is passed over at every step, and
`[Removed Associations]` of the user and the administrator are respected.

### Why Lite comes before the distribution

Debian and Fedora ship `gnome-mimeapps.list` and sometimes a `mimeapps.list` in
`/usr/share/applications`. Those say what GNOME's packagers prefer on every
computer; nobody using this one chose them. Taking them for a choice would make a
picture open in Eye of GNOME only because GNOME is installed too.

The standard has the place for this: a desktop's own list, read in each folder
before the general one, named after `XDG_CURRENT_DESKTOP`. The Lite session says
`XDG_CURRENT_DESKTOP=Lite:sway`, and the `lite-session` package installs
`lite-mimeapps.list` in `/usr/share/applications`. So Firefox opening a download
and `xdg-open` in a script agree with Files, and in a GNOME session of the same
computer nothing changes. `sway` stays in the variable for the desktop portals and
for entries with `OnlyShowIn=sway`.

The list is `core/data/lite-mimeapps.list`, built into every app too, so the order
is the same before the session package is updated. It names the apps in order where
two of Lite's open one type: HTML goes to the Browser, then the Editor; Markdown to
the Editor, then the Reader; CSV to Calc when installed, else the Editor. A test
compares it with the `MimeType` lines of `apps/*/data/*.desktop`: a new type goes
in both.

## Choosing

**Settings > System > Default apps** has a row for each kind of file some installed app
opens: Web, Mail, Photos, Video, Music, Documents, Spreadsheets, Presentations,
PDF, Text, Folders, Archives. Each is a list of the apps that open it, with
"Automatic" first, which gives the choice back to the order above. There is no row
for the terminal: it opens no kind of file, and the standard has no default for it.

In **Files**, "Always open with" in a file's menu does it for that one type.

`lite_core::open::choose` writes `~/.config/mimeapps.list` and only there: the
lines of those types in `[Default Applications]`, under every name a type has
(`audio/flac` and `audio/x-flac`), the rest of the file as it was, comments
included. The new file replaces the old one in one step; a link to a file kept
elsewhere stays a link. The same types are taken out of `~/.config/lite-mimeapps.list`
when there is one, or they would win over the new choice.

## Types

`lite_core::mime` gives a file's type: a folder, a table of the common extensions,
the system's `globs2` for the others, and the first bytes when the name says
nothing. It works without `shared-mime-info` installed.

## In an app

```rust
lite_core::open::later(url);            // a link or a file, on a thread of its own
if !lite_core::open::target(&path) { }  // the same, saying whether anything opened it
let p = lite_core::open::arg_path(arg); // a file on the command line: path or file://
```

An app that opens files says so with `MimeType=` in its desktop entry, takes a path
in `Exec` (`%f`, `%F`, or `%u` for links), and when it is running already hands the
path to its window. After starting one of Lite's apps, the opener brings its window
to the front, wherever it is.
