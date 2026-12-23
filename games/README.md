# lite-games

What lite-happywalk and lite-oorbit share ([docs/games.md](../docs/games.md)).

| Module | What |
|---|---|
| `graphics` | why a game cannot use the graphics card (no card, no kernel driver, no access to it, no Mesa or vendor libraries, drawing on the processor) and the command that fixes it on this distribution; reads `/sys`, `/dev/dri` and `/etc/os-release`, runs nothing |
| `notice` | the window that says so, with the command to copy, Try again (or Play anyway when the game would run on the processor) and Close; 26 languages |

A game calls `notice::show` only when its engine could not start, so a machine
where everything works pays nothing for it.
