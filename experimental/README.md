# lite-experimental

A second session on the login screen, "Lite (experimental)", where
[lite-thread](../docs/thread.md) is the desktop. Lite's own session stays as it is.

| File | Installed as | What it does |
|---|---|---|
| `lite-experimental` | `<prefix>/bin/lite-experimental` | starts `lite-session` with the configuration below |
| `sway-config` | `/etc/lite/sway-config-experimental` | keys, windows without frames, and the parts of the session |
| `lite-experimental.desktop` | `/usr/share/wayland-sessions/` | the entry on the login screen |

The package also holds, in `<prefix>/lib/lite/experimental/` (`bin/`, and their translations in `share/`):

- a Chat (its chats are on the thread, it opens no window), a clipboard, a Settings that know
  the web search and the phone ([docs/phone.md](../docs/phone.md)), and a voice that waits for
  the assistant's name;
- Capture, Word, Calc, Impress, Photos, Mail and Studio, which open here as boards of widgets
  ([docs/boards.md](../docs/boards.md)).

This session starts those, Lite's own keeps the installed ones. To go back, choose "Lite" on the login
screen, or remove the package.
