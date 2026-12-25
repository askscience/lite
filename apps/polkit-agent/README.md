# lite-polkit-agent

The session's polkit authentication agent: when an app needs administrator rights (lite-store installing through PackageKit or apk-polkit-rs, `pkexec`), it asks for the password in a small window. Details and what each distribution needs: [docs/store.md](../../docs/store.md#lite-polkit-agent).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-polkit-agent            # the supervisor (started with the session): runs --agent, restarts it on a crash
lite-polkit-agent --agent    # the agent itself
lite-polkit-agent --dialog   # one password dialog, the request as JSON on stdin (started by the agent)
```

## Use

- The window shows polkit's message, the program that asks, who may authenticate and the password. Enter authenticates, Esc cancels.
- Requests wait in a queue, one dialog at a time. Passwords are never logged.
- It exits at once when polkit is not installed or another agent already serves the session.
- On a touch screen a tap is a click and a finger held still and lifted is a right click.

## Needs

A Wayland compositor, the system bus and polkit, with its helper (`/run/polkit/agent-helper.socket` or the setuid `polkit-agent-helper-1`).

## Build

```sh
cargo build --release -p lite-polkit-agent
cargo test -p lite-polkit-agent
scripts/package.sh lite-polkit-agent
```

The tests run the agent on a private bus against a fake authority (`lite-store-core`'s `mock`), a fake dialog and a fake helper; no real authentication happens.

Source: `src/main.rs` (supervisor), `src/agent.rs` (registration and requests), `src/dialog.rs` (window), `src/helper.rs` (polkit's helper and PAM conversation), `src/users.rs` (identities).

See [docs/apps.md](../../docs/apps.md#lite-polkit-agent). Licensed under GPL-3.0, like LiteAura.
