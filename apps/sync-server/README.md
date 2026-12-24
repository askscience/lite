# lite-sync-server

Keeps what your computers sync for the ones that are off. Install it on any machine that is always on: a small server at home or a rented one. It needs no desktop, and it cannot read what it keeps: everything arrives sealed, and the key never comes here.

Off until you pair it: before that nothing listens on the network.

```sh
sudo systemctl enable --now lite-sync-server   # Alpine: rc-update add lite-sync-server && rc-service lite-sync-server start
sudo lite-sync-server pair      # shows a code: enter it in Settings, Sync, "Add a computer"
sudo lite-sync-server status    # what it keeps, and where it is
sudo lite-sync-server remove    # leave your computers, delete everything
```

- **Setting it up, what it can see, backups:** [docs/sync-server.md](../../docs/sync-server.md). How sync works: [docs/sync.md](../../docs/sync.md).
- **Configuration:** `/etc/lite-sync-server.conf` (address, port, room, days). Data: `/var/lib/lite-sync-server`.
- **Needs at run time:** nothing; one static program.
- **Build:** `cargo build --release -p lite-sync-server`
- **Test:** `cargo test -p lite-sync-server`
- **Package:** `scripts/package.sh lite-sync-server`

Licensed under GPL-3.0, like LiteAura.
