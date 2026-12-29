# The phone

The Lite app for Android joins a phone or a tablet with a computer that runs Lite. It has a
repository of its own: [askscience/lite-android](https://github.com/askscience/lite-android).
The home of the app is the thread ([thread.md](thread.md)), and a card on it grows into its app.
The thread, Notes, Tasks, Calendar and Contacts are Lite's own programs, running on the phone, with
their data on the phone: they work with no connection and are made one with the computer's when the
two meet. The chat is the computer's, with its models: it needs the computer.

On the computer it is `lite-phone`: a window (pairing, ring, send files, forget) and a
service that runs only while a phone is paired. It is a package of the
experimental branch (`experimental` in packaging/packages.toml).

## Parts

| Folder | What |
|---|---|
| `apps/phone` | `lite-phone`: the window and the service |
| `apps/phone/link` | the link between the two, the same code on both sides (iroh, as Sync has it) |
| `apps/phone/same` | the rows of Tasks, Calendar and Contacts made one, on both sides |
| `apps/thread` | the home, the same program as on the computer; `src/phone.rs` is what differs |
| lite-android, `shell` | a small Wayland compositor inside the Android app: it shows one Lite app on the phone's screen |
| lite-android, `app` and `native` | Kotlin for the chat page and what only Android can do, and the library that joins it with the crates above |

lite-ui draws for a phone when `LITE_UI_PHONE=1` is set, which the app does for the programs
it starts. Nothing in Notes, Tasks, Calendar or Contacts knows it is on a phone.

## Pairing

Open Phone on the computer: it shows a QR code, and the same code to write by hand. It is good
once and runs out. Then both show six digits, and both persons say whether they are the
same: that is what keeps somebody in between out ([sync.md](sync.md) has the details, the
exchange is the same). A phone is not a computer of Sync's group: it gets none of its
documents and keys.

`lite-phone pair` does the same in a terminal.

## The link

Encrypted from one to the other, and only a paired device gets past the handshake. The two go
straight to each other on the same network, or through a way out that both routers allow. Where
neither works, a public relay passes the sealed bytes: it sees that the two talk, not what they
say. No account and no VPN.

## What travels

| What | How |
|---|---|
| Chat | By writing or by voice (the phone listens and reads aloud, with Android's own recognition). The conversation open on the computer, both ways. What the assistant may only do after a yes asks on the phone too: a yes to something that cannot be undone counts only when the phone's secure chip signed it, after a finger or the PIN |
| Files and photos of the computer | Their names, for the days one looks at and for what is searched, with small pictures. A file comes over when it is touched on the phone, and only one whose name was given to a phone since the service started |
| Files | Both ways. One for a phone that is away waits and goes when it is back. They land in the downloads |
| Notes, tasks, events, contacts | Made one, see below |
| Clipboard | Text, both ways, 8000 bytes at most, only while it is on in the app's settings. What a password manager marks as secret stays |
| Notifications | The phone's, on the computer, when switched on in the app |
| Music, battery, lock | The phone sees and moves what plays, sees the battery, and can lock the screen |

Never: the keys of AI services, the passwords of calendar and contacts accounts, Sync's
documents.

## One copy out of two

The computer leads. It keeps, for each phone, the rows as they were when the two last agreed:
what differs from that is what changed, here or there.

- Changed on one side: it goes to the other.
- Changed on both: column by column; of the same column the newer wins, and long texts are woven
  together, or both kept.
- Deleted on one side and changed on the other: it is kept.
- The phone's copy and the computer's must have the same tables (`shape`): with an app of
  another version that app waits, the others go on.

A connection that breaks off changes nothing by half: a row counts as agreed only when both have
it. An account's events and contacts written on the phone are sent to the account by the computer.
Reminders
ring on the phone too, also while its app is closed: Android wakes it for the next one.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-phone.sock`:

| Message | What |
|---|---|
| `show`, `cancel` | show a code for a new phone; stop |
| `yes`, `no` | the number is the same there, or not |
| `ring [ID]` | the phone rings, to find it |
| `send ID PATH` | a file for a phone |
| `forget ID` | the phone is no longer paired |
| `closed` | the window is gone: its code ends, and with no phone the service too |
| `copied TEXT` | from lite-clipboard, while a phone shares the clipboard |

The service writes how things are in `$XDG_RUNTIME_DIR/lite/phone.json` and tells the window
`status`. The window listens on `lite-phone-window.sock`, also to `send <a file a line>`.

## Files

In `~/.local/share/lite/phone/`: `phone.json` (this computer's key and the paired phones),
`keys.json` (the public keys that sign a yes), `<app>-<phone>.json` (what the two last agreed on),
`waiting.json` (files that wait). Forgetting a phone removes what is its own.

## The app

How it is built is in its own readme. `PHONE_TRIAL` puts an identity paired ahead into a build for
tests; whoever has such an app is that phone, so it is never given out.

`cargo test -p lite-phone -p lite-phone-link -p lite-phone-same` tests the computer's side and what
both share.
