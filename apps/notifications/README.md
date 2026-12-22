# lite-notifications

The session's notification daemon: banners at the top right, the history the
bar's bell opens, Do not disturb, `org.freedesktop.Notifications` on the
session bus, and the periodic checks (Store updates, Contacts birthdays).
See [docs/notifications.md](../../docs/notifications.md).

```sh
lite-notifications                    # the daemon (started by session/sway-config)
lite-notifications post TITLE [BODY]  # post one from a shell
lite-notifications toggle             # open or close the center
```

- `src/main.rs`: the window side: banners, the center, messages, the bar's state.
- `src/model.rs`: notifications, the JSON and bus mapping, the history.
- `src/server.rs`: the D-Bus service.
- `src/checks.rs`: the periodic checks.

`cargo test -p lite-notifications`.
