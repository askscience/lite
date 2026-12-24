# lite-sync

Settings, themes, AI services, bookmarks, history and passwords the same on your own computers. They talk to each other directly, encrypted from one to the other: no account. A [server of your own](../sync-server) can keep the sealed documents for computers that are never on together; it cannot read them.

Part of the Lite shell. It is off until you switch it on in Settings, Sync; while it is off nothing runs.

```sh
lite-sync on              # switch it on and run
lite-sync pair            # show a code (Settings does it with a QR code)
lite-sync join            # on the other computer: asks for the code; then compare the number on both
lite-sync yes             # it is the same number
lite-sync item themes 1   # share the themes; also settings, ai, ai-keys, bookmarks, history, passwords
lite-sync                 # how things are, as JSON
lite-sync off
```

- **How it works, who sees what, and what never travels:** [docs/sync.md](../../docs/sync.md).
- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-sync.sock`): [docs/messages.md](../../docs/messages.md#sync).
- **Libraries:** `net/` (`lite-sync-net`) is the network, for lite-sync-server too. `core/` (`lite-sync-core`) is everything else: the group and its keys, sealed documents, merging, the list of what syncs. Without its `engine` feature it is only what a settings page needs.
- **Needs at run time:** nothing.
- **Build:** `cargo build --release -p lite-sync`
- **Test:** `cargo test -p lite-sync -p lite-sync-core`, `scripts/sync-test.py`
- **Package:** `scripts/package.sh lite-sync`

Licensed under GPL-3.0, like LiteAura.
