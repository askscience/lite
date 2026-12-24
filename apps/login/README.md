# lite-login

The login screen, with the look of the lock screen: the time over the wallpaper, the user, the password, the session, the keyboard layout, restart and shut down.

Part of the Lite shell; it needs [greetd](https://git.sr.ht/~kennylevinsen/greetd), which checks the password and starts the session.

- **Run by:** `lite-greeter` (lite-session), inside a small sway. Setting it up: [docs/session.md](../../docs/session.md#login-screen).
- **Keys:** Enter goes on, Up and Down change user, Tab moves between the name and the password of another user, Escape starts over.
- **Sessions:** the commands of `/etc/greetd/environments` and the entries of `wayland-sessions`.
- **Alpine:** restart and shut down need the two `greetd` lines of the doas rule.
- **Build:** `cargo build --release -p lite-login`
- **Package:** `scripts/package.sh lite-login`

Licensed under GPL-3.0, like LiteAura.
