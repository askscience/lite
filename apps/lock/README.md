# lite-lock

The lock screen: the time over the blurred wallpaper and the password, on every screen. It also locks when nobody is there and before sleep, and turns the screens off.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-lock             # locks; returns 0 once the session is locked
lite-lock --daemon    # started with the session: idle, sleep, screens off
lite-lock --status    # 0 while the session is locked
lite-lock --check     # reads a password on stdin: 0 right, 1 wrong, 2 cannot tell
```

## Use

- `Super+L`, Lock in the power menu, `loginctl lock-session`, or by itself after the idle time.
- Type the password and press Enter or the arrow button; Esc empties the field.
- The keyboard layout button switches layout; the music's controls work while locked.
- On a touch screen a tap is a click and a finger held still and lifted is a right click.
- The compositor holds the lock, so a crash never opens the session; the password is checked by the system's `unix_chkpwd` or `su`. How, why, and the way back in: [docs/lock.md](../../docs/lock.md).

## Files and settings

Settings > Display, Lock screen: `lock_after`, `screen_off_after`, `lock_on_suspend`, `lock_music`, `lock_notifications` in `settings.conf`. Colors: the theme's `lock.*` keys.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-lock.sock`: `reload`, `locked`, `unlocked`. None of them locks or unlocks.

## Needs

A compositor with `ext-session-lock-v1` and `ext-idle-notify-v1` (sway), PAM's `unix_chkpwd`.

## Build

```sh
cargo build --release -p lite-lock
cargo test -p lite-lock
scripts/package.sh lite-lock
```

`scripts/lock-test.py` tests it in a private headless sway.

See [docs/apps.md](../../docs/apps.md#lite-lock). Licensed under GPL-3.0, like LiteAura.
