# lite-login

The login screen, with the look of the lock screen: the time over the wallpaper, the user, the password, the session, the keyboard layout, restart and shut down.

```sh
lite-login    # started by greetd through lite-session's lite-greeter; needs GREETD_SOCK
```

## Use

- Enter goes on, Up and Down change user, Tab moves between the name and the password of another user, Esc starts over.
- The keyboard button switches layout. Restart and shut down act on a second click within 4 seconds.
- On a touch screen a tap is a click and a finger held still and lifted is a right click.
- Setting it up: [docs/session.md](../../docs/session.md#login-screen).

## Files and settings

Sessions: the commands of `/etc/greetd/environments` and the entries of `wayland-sessions`. The last user and session are kept in `~/.cache/lite-login/last` of the greeter's user.

## Needs

[greetd](https://git.sr.ht/~kennylevinsen/greetd), which checks the password and starts the session, and sway. On Alpine restart and shut down need the two `greetd` lines of the doas rule.

## Build

```sh
cargo build --release -p lite-login
cargo test -p lite-login
scripts/package.sh lite-login
```

See [docs/apps.md](../../docs/apps.md#lite-login). Licensed under GPL-3.0, like LiteAura.
