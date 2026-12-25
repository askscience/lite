# lite-sync

Settings, themes, AI services, bookmarks, history and passwords the same on your own computers.
They talk to each other directly, encrypted from one to the other: no account. A
[server of your own](../sync-server) can keep the sealed documents for computers that are never
on together; it cannot read them. It is off until you switch it on in Settings, Sync; while it
is off nothing runs.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-sync --daemon        # started by the session; ends at once while sync is off
lite-sync on              # switch it on and run
lite-sync pair            # show a code (Settings does it with a QR code)
lite-sync join            # on the other computer: asks for the code; then compare the number on both
lite-sync yes             # it is the same number
lite-sync item themes 1   # share the themes; also settings, ai, ai-keys, bookmarks, history, passwords
lite-sync recover         # asks for the recovery code and the server's line
lite-sync restore history YYYY-MM-DD   # as a server had it at the end of that day
lite-sync                 # how things are, as JSON
lite-sync off
```

## Use

It has no window: Settings, Sync is where it is used. How it works, who sees what, and what
never travels: [docs/sync.md](../../docs/sync.md). `join` and `recover` do not take the code on
the command line: every user of the computer can read it there.

## Files and settings

- `~/.config/lite/sync.json`: whether it is on, and the choices.
- `~/.local/share/lite/sync/`: the group, its keys and documents
  ([docs/sync.md](../../docs/sync.md#files)).
- `$XDG_RUNTIME_DIR/lite/sync.json`: how things are.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-sync.sock`; the list is in
[docs/messages.md](../../docs/messages.md#sync).

## Needs

Nothing.

## Build

```sh
cargo build --release -p lite-sync
cargo test -p lite-sync -p lite-sync-core
scripts/package.sh lite-sync
```

`scripts/sync-test.py` checks it end to end.

### Libraries

`net/` (`lite-sync-net`) is the network, for lite-sync-server too. `core/` (`lite-sync-core`) is
everything else: the group and its keys, sealed documents, merging, the list of what syncs.
Without its `engine` feature it is only what a settings page needs.

See [docs/apps.md](../../docs/apps.md#lite-sync). Licensed under GPL-3.0, like LiteAura.
