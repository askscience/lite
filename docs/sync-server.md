# The sync server

`lite-sync-server` keeps what a person's computers sync ([sync.md](sync.md)) for the ones
that are not on at the same time. It is for any machine that is always on: a small server
at home, an old computer, a rented one. It needs no desktop and nothing of Lite's, and it
is one static program.

It is optional. Without it the computers exchange when two of them are on together.

- [Setting it up](#setting-it-up)
- [Reaching it from outside](#reaching-it-from-outside)
- [What it can see, and what it can do](#what-it-can-see-and-what-it-can-do)
- [What it keeps](#what-it-keeps)
- [Configuration](#configuration)
- [Removing it](#removing-it), [backups](#backups), [how it is locked in](#how-it-is-locked-in)

## Setting it up

Install the package `lite-sync-server` from Lite's repository ([install.md](install.md)).
Installing starts nothing. Then:

```sh
sudo systemctl enable --now lite-sync-server     # Debian, Fedora
doas rc-update add lite-sync-server && doas rc-service lite-sync-server start   # Alpine

sudo lite-sync-server pair
```

`pair` shows a code, and a line to paste when the two are not on the same network. On one
of your computers, in Settings, Sync, "Add a computer", enter either. Both then show the
same six digits; say yes on both when they are the same. The other computers hear of the
server by themselves.

The page says that it is a server. It is never shown as a computer, and nothing can be
sent to it but sealed documents.

`lite-sync-server status` says how many computers it works for, how much it keeps, and
where it can be reached; with `--json` for a program. Only root may use the commands: who
can open `/run/lite-sync-server/control.sock` can pair it with other computers.

## Reaching it from outside

On the same network, or over a private VPN (Tailscale and others that use 100.64.0.0/10),
the computers find it by themselves. For any other place there are two ways:

- `public = sync.example.org` in the configuration, with UDP port 7685 open to it. The
  computers go to that address **even when "Local network only" is chosen on them**;
  Settings says so under the server's name.
- `relay = https://relay.example.org`, a relay of your own, the same as on the computers.
  iroh's public relays are never used by the server.

It does not call anybody. The computers visit it: when there is news, once an hour, and
every ten minutes while another computer is away.

## What it can see, and what it can do

It has the group's signed statements, sealed documents, and the group's keys only in
boxes that open on one computer each. It never gets a key of its own to them, and no
statement can make one be sent to it: every computer seals new keys for the *computers* of
the group, and a server is not one.

| It sees | It does not see |
|---|---|
| the public keys of the computers, who added and removed whom, and when a key was replaced | the computers' names, which items are synced |
| the IP address of each visit, and when | settings, themes, services, keys, bookmarks, addresses, logins |
| how many documents each computer wrote, their sizes rounded up to whole KiB, and how often each changes | what a document is: it has a random name |
| that a recovery code exists, and when it is used | the code, unless somebody types it there |

What it could do with that is work out habits: when a computer is on, and that something
is written often. A large document that changes many times a day is probably the history.

| It can | It cannot |
|---|---|
| keep something back, or give an older copy | make a computer take an older state: each remembers the number it saw last, and merges by the stamps inside |
| be full, be off, lose everything | delete anything on a computer |
| leave the group | add or remove a computer, or change a byte: everything is signed |

A new computer that comes back with the recovery code has nothing to compare with. A
server that wants to can give it an older state than the last one, never an invented one.

## What it keeps

Of each document the copy in use, and of each earlier day the last one, for `days` days.
So a mistake that has already travelled can be taken back on a computer:

```sh
lite-sync restore settings 2026-12-20     # as it was at the end of that day
```

The items are those of [sync.md](sync.md#what-travels-and-what-never-does). It is a change
like any other: it goes to the other computers too, and Settings has what it replaced.

When there is no more room, replaced copies go first, the oldest first. When only copies
in use are left it keeps nothing new, and Settings says that it is full.

## Configuration

`/etc/lite-sync-server.conf`, read when it starts:

| Key | At first | What |
|---|---|---|
| `name` | the machine's | what the computers show |
| `address` | all | the address to listen on |
| `port` | 7685 | the UDP port, the only one |
| `limit` | 2G | the most room for documents |
| `days` | 30 | how long a replaced copy stays; 0 keeps none |
| `public` | none | where it is reached from outside, separated by commas |
| `relay` | none | a relay of your own |

A line it does not understand is written to its log, and the default is used.

## Removing it

From a computer: Settings, Sync, the bin beside the server. It is told, and deletes
everything. If it is off, the computers go on trying to tell it when they can. When
the *last* computer removes a server that is off, nobody is left to tell it: delete its
data there, with `lite-sync-server remove`.

Once told, it is off the network; the computers hear of it from each other.

From the server: `lite-sync-server remove` deletes everything and leaves. It stays on the
network until one computer has called and heard it (30 days at most, `status` says so); the
others hear it from that one. It can be paired again, as a new one.

Uninstalling the package leaves `/var/lib/lite-sync-server`; run `remove` first.

## Backups

`/var/lib/lite-sync-server` can be copied while it is stopped. A copy is as sealed as the
server is. It is no way to read the data without a computer of the group or the
[recovery code](sync.md#the-recovery-code). Never run two servers with copies of one
folder: they would have one identity.

## How it is locked in

- One thread, no privileges, a user of its own: with systemd one that exists only while it
  runs (`DynamicUser`), on Alpine `lite-sync`.
- systemd lets it read its configuration, write its folder, and use the network. It sees no
  home folder, no device and no other process, may not make memory executable, and has a
  limit of 256 MB.
- Before it is paired there is no port. After that the TLS handshake lets in only the
  computers of the group; anybody else is refused before a byte of the protocol.
- At most eight visits at a time, a limit on every message, on the number of documents
  (12000, and 2048 for one computer) and on the room.

What it costs is in [performance.md](performance.md#the-sync-server).
