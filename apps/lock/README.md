# lite-lock

The lock screen: the time over the blurred wallpaper and the password, on every screen. It locks at once, when nobody is there and before sleep, and turns the screens off.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-lock             # locks; returns 0 once the session is locked
lite-lock --daemon    # started with the session: idle, sleep, screens off
lite-lock --status    # 0 while the session is locked
lite-lock --check     # reads a password on stdin: 0 when it is this user's
```

- **Security:** the compositor holds the lock, so a crash never opens the session; the password is checked by the system's `unix_chkpwd` or `su`. How, why, and the way back in: [docs/lock.md](../../docs/lock.md).
- **Settings:** Settings, Display, Lock screen.
- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-lock.sock`): `reload`, `locked`, `unlocked`. None of them locks or unlocks.
- **Needs at run time:** a compositor with `ext-session-lock-v1` and `ext-idle-notify-v1` (sway), PAM's `unix_chkpwd`.
- **Build:** `cargo build --release -p lite-lock`
- **Test:** `scripts/lock-test.py`
- **Package:** `scripts/package.sh lite-lock`

Licensed under GPL-3.0, like LiteAura.
