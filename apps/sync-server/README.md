# lite-sync-server

Keeps what your computers sync for the ones that are off. Install it on any machine that is
always on: a small server at home or a rented one. It needs no desktop, and it cannot read what
it keeps: everything arrives sealed, and the key never comes here. Off until you pair it: before
that nothing listens on the network.

```sh
sudo systemctl enable --now lite-sync-server   # Alpine: rc-update add lite-sync-server && rc-service lite-sync-server start
sudo lite-sync-server pair              # shows a code: enter it in Settings, Sync, "Add a computer"
sudo lite-sync-server status [--json]   # what it keeps, and where it is
sudo lite-sync-server remove [--yes]    # leave your computers, delete everything
lite-sync-server serve                  # run by systemd or OpenRC
lite-sync-server --version
```

## Use

Setting it up, reaching it from outside, what it can see and backups:
[docs/sync-server.md](../../docs/sync-server.md). How sync works:
[docs/sync.md](../../docs/sync.md).

## Files and settings

- `/etc/lite-sync-server.conf`: `name`, `address`, `port` (UDP, 7685), `limit` (2G), `days`
  (30), `public`, `relay`.
- `/var/lib/lite-sync-server`: the data.
- `LITE_SYNC_SERVER_CONFIG`, `LITE_SYNC_SERVER_DATA` and `LITE_SYNC_SERVER_SOCKET` name other
  places.

## Messages

The commands talk to the running server on `/run/lite-sync-server/control.sock`, which only root
may open.

## Needs

Nothing: one static program.

## Build

```sh
cargo build --release -p lite-sync-server
cargo test -p lite-sync-server
scripts/package.sh lite-sync-server
```

See [docs/apps.md](../../docs/apps.md#lite-sync-server). Licensed under GPL-3.0, like LiteAura.
