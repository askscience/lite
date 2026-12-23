# Sync

The same settings and themes on a person's own computers. They talk to each other;
there is no account and no server that keeps anything. Off until it is switched on in
Settings, Sync.

- [What it does](#what-it-does)
- [What travels, and what never does](#what-travels-and-what-never-does)
- [Who sees what](#who-sees-what)
- [Pairing](#pairing)
- [The group and its keys](#the-group-and-its-keys)
- [Documents and merging](#documents-and-merging)
- [An exchange](#an-exchange)
- [What it costs](#what-it-costs)
- [Files](#files), [threats](#threats), [tests](#tests), [what may come later](#what-may-come-later)

## What it does

`lite-sync` is a service of one thread. The session starts `lite-sync --daemon`, which
ends at once while sync is off: no process, no network, no file.

| Sync is | Running | On the network |
|---|---|---|
| off | nothing | nothing |
| on, nobody paired | the process: its message socket and a watch on `~/.config/lite` | nothing |
| on, a code is shown or entered | the same | an endpoint for that pairing, for three minutes at most |
| on, paired | the same | one UDP port, the same each time; with a relay chosen, also a connection to it |
| on, the last other one was just removed | the same | the port, to tell it: under a second when it is there, else about seven (four of trying, three until QUIC gives up on the last word) |

Nothing is chosen at first. On each computer one switches on what it shares and takes:
settings, themes. An item travels between two computers when both have it on.

A change goes out when it is made (0.7 s after the last write, so that a slider is one
change) and takes effect on the others at once, with the same messages Settings sends.
Computers that were away are looked for every ten minutes, on the minute by the clock,
and everybody once an hour. When they meet they exchange what the other lacks.

Connections are not held: iroh keeps one alive with a packet every five seconds, and
settings change a few times a day.

## What travels, and what never does

`apps/sync/core/src/items.rs` is a list of what does. Anything not on it stays, and a
test fails when a new setting of Lite is neither in `SETTINGS` nor, knowingly, in
`LOCAL`.

| Item | Travels | Stays |
|---|---|---|
| settings | the dock (shown, hiding, its apps), windows or tiling, the gap, the window menu, whether the clipboard keeps a history, Lite's own wallpapers, the pointer's taps, scroll direction and hand, the keyboard's repeat, the language | the dock's icon size, the pointers' speed, the keyboard's layout, everything about the lock and the screens, how much the clipboard keeps, a picture of one's own as wallpaper and whether it moves |
| themes | saved themes, and the theme in use with its changes | the text's size and smoothing, the animations' speed, the blur: they belong to a screen and to a processor |

Files that are never read: `ai.json`, `voice.json`, `mcp.json` and `mcp-tokens.json`
(the assistant's servers: their secrets, and commands that would run there), any `*.env`, passwords, tokens,
screens and their scale, sound devices, window positions. A theme file is taken apart
key by key, so something else written into one does not travel either.

The lock stays because a stolen computer must not be able to weaken another's.

## Who sees what

Two layers of encryption, both from one computer of the person's to another:

1. **On the way**: QUIC with TLS 1.3 between the two computers' own keys (iroh). Each
   checks the other's key against its group before a byte of its own goes over.
2. **Each document**: sealed with a key only the group has, and signed by the computer
   that wrote it. This is for a later node that keeps documents for computers that are
   not on at the same time: it could store and pass them on, not read or forge them.

How computers that are not on the same network find each other is chosen in Settings:

| Choice | Who is involved | What they see |
|---|---|---|
| **Local network only** (at first) | nobody else. Connections go only to addresses of the same network, or of one's own VPN (100.64.0.0/10, when this computer has such an address) | others on that network can notice 75 random bytes sent to 239.255.76.84:7684 and to the network's broadcast address when a computer starts or has news, and encrypted UDP between two of its machines |
| **iroh's public relays** | the four relays run by n0, the company behind iroh | see below |
| **Your own relay** | whoever runs it ([iroh-relay](https://crates.io/crates/iroh-relay)) | see below |

A relay sees, for the computers connected to it:

- their endpoint ids (a public key, not a name) and IP addresses;
- when each is on, because the connection to the relay is held while somebody is paired;
- which two talk to each other, when, and how many bytes go through it;
- that the protocol is `lite/sync/1` or `lite/pair/1`: it is in the first packet, which
  QUIC protects with a key anyone can work out.

It does not see names of computers, settings, themes, which items are shared, or the
addresses the two tell each other to connect directly. Once they have a direct way, the
relay carries nothing of the exchange.

Nothing is published: no DNS record, no pkarr, no DHT. iroh's servers that do this are
not used in any of the three choices. A relay another computer names is used only when
it is one chosen here. What a relay sees was read in the sources of iroh 1.7.0,
not observed at one.

## Pairing

One computer shows a QR code and a code of twelve letters and digits; the other is given
it. Then both show the same six digits, and both have to say yes.

1. The code is 60 random bits (Crockford's base 32: no I, L, O, U). It is good for three
   minutes and one computer; five wrong proofs burn it.
2. Argon2id (19 MiB, two passes) and HKDF make three keys of it: of a passing iroh
   endpoint, of the calls on the local network, and of the proof.
3. Who has the code knows that endpoint's public key. So TLS leads to the computer that
   shows the code or to nobody, and nobody has to introduce the two.
4. The one that enters proves that it knows the code: an HMAC over a secret exported
   from this very TLS connection, worthless on any other.
5. Each commits to a random number before it sees the other's. The six digits come from
   both numbers and both identities.
6. After two yeses the group's key goes over, inside this connection.

**Why no PAKE.** A PAKE protects a code that can be guessed, four or six digits. This
one cannot be guessed in the three minutes it lives, nor afterwards from a recording:
the connection's own keys do not come from it. What is left is somebody who *saw* the
code, on a screen or over a shoulder, and was quicker. No PAKE helps against that; the
six digits do. Somebody in between has one chance in a million to make them equal,
because of the commitment, and the person sees a different number.

The code is not taken from the command line, where every user of a computer could read
it: `lite-sync join` asks for it.

## The group and its keys

Every computer has an Ed25519 key of its own, made there; it never leaves. The group is
a set of signed statements: founded, added (with the new one's consent), removed.
Whoever has the same statements agrees on the members.

- Removing works from any computer of the group, for good, and takes effect there at
  once: what is under way with the removed one stops, the next connection is refused
  before anything but that word is sent. The others hear of it at their next meeting.
- **A removed computer keeps what it already received.** It cannot read what is written
  after: the group gets a new key, which goes to each remaining one in a sealed box.
- The one that removes goes to the removed one and tells it, for four seconds, also when
  nobody else is left. All it sends are the signed statements, the removal among them;
  it takes nothing but the word that they were read.
- The removed computer, when it hears, starts anew with another key, alone. It can be
  paired again, as a new one.
- **When it was off**, the remover keeps the statements for it. With somebody else still
  paired the remover is on the network, and tells it when it comes back and calls. With
  nobody paired the remover is not on the network, so the one that is back shows it as
  away and nothing travels. Removing it there, leaving the group there, or pairing the
  two again all work.
- Pairing two that were together before starts with what the other has not heard: that it
  is out, or that this one left. It takes that in, with a new key if it needs one, and
  only then the six digits are made. So it works the first time, whichever shows the
  code. A code alone, without a statement signed in the group, takes nobody out of it.
- A computer that leaves tells the others for the same four seconds, then has another
  key. One that was off hears it from the others, or when paired with it again.
- When two computers have contradicting news, somebody is out rather than in.

A computer in the group is trusted with everything that syncs: it can change any
setting on the list, on all of them. It cannot send anything that is not on the list.

## Documents and merging

A document is a flat map: the settings, the theme in use, each saved theme. Every key
has its value, and a stamp of who changed it when. Two computers changing different keys
both keep their change. The same key changed on both: the later one wins.

The stamp is a hybrid logical clock. It is the time of day, unless this computer has
already seen a later stamp; then it goes on from that. So a change made after seeing
another is always the later one, whatever the clocks say. A stamp more than a day ahead
of this computer's clock is refused, with everything that came with it, and nothing here
changes; when the wrong clock is right again, what was stamped then is stamped anew.

What another computer's change replaced is kept (the last hundred) and can be brought
back in Settings, Sync. That is a change like any other and travels. A deleted theme
leaves a tombstone; its file goes to `~/.local/share/lite/sync/deleted-themes/` and
comes back the same way.

A document is sealed with XChaCha20-Poly1305: a random 192-bit nonce, a key derived with
HKDF from the group's, sizes rounded up to whole KiB. Its header, readable, has random
names for the group, the key and the document, the author's id and a number that only
goes up. The author signs all of it. Refused: altered, signed by somebody else or by
nobody in the group, made for another group, older than what was seen.

Everything received is opened, checked and merged before the first file is written. When
one part is refused, nothing of that exchange is taken and no file is touched. Files are
replaced whole (written beside, then renamed). A file that is missing or broken here is
not a deletion.

## An exchange

The protocol is `lite/sync/1`: three messages each way, each a length and
[postcard](https://docs.rs/postcard) bytes, with a limit on every size.

1. **hello**: the group's statements. Whoever learns that it or the other is out stops.
2. **offer**: the shared items, the group's key when the other needs it, and the hash of
   each document.
3. **documents**: those whose hash is not the same on the other side, sealed.

iroh does the connections: keys as addresses, ways through routers, relays. On top of
it iroh-docs or an Automerge document would have worked. They were left out because all
there is to sync is a few hundred short values: iroh-docs brings a blob store and its
gossip, Automerge a history that grows; and the list of what travels, the sealed
documents and the values to bring back would still have to be written.

## What it costs

See [performance.md](performance.md#sync-lite-sync).

## Files

| File | What |
|---|---|
| `~/.config/lite/sync.json` (0600) | what was chosen: on, the name, the items, the network, the relay |
| `~/.local/share/lite/sync/key` (0600) | this computer's secret key |
| `~/.local/share/lite/sync/state` (0600) | the group, its keys, the documents, the replaced values |
| `~/.local/share/lite/sync/port` | the UDP port |
| `~/.local/share/lite/sync/deleted-themes/` | themes deleted from another computer |
| `$XDG_RUNTIME_DIR/lite/sync.json` (0600) | how things are, for Settings; gone when the service ends |

Like Lite's other files, they are as safe as the account and the disk: whoever can read
them is this computer.

A `state` that cannot be read is kept as `state.old`, and the computer is alone again:
its settings stay, it has to be paired anew.

## Threats

| Threat | Answer | Tested in |
|---|---|---|
| a computer that is not paired connects | refused after the TLS handshake, before a byte is sent | `a_stranger_gets_not_a_byte` |
| a code is guessed, reused or too old | 60 bits, one use, three minutes, five tries | `a_code_is_good_once_and_a_no_is_a_no` |
| somebody saw the code and is quicker, or sits in between | the six digits differ | `somebody_in_the_middle_with_the_code_shows_another_number` |
| a relay or a storing node reads, alters, repeats or reorders | sealed, signed, numbered | `a_middleman_reads_nothing_and_cannot_change_repeat_or_swap` |
| a removed computer comes back, or listens | refused by its key, no key for what is new | `a_removed_computer_gets_nothing_and_reads_nothing_later`, `a_third_one_joins_and_is_removed` |
| a removed computer goes on believing it is paired | told within four seconds, or when they meet, or in the pairing itself | `of_two_one_is_removed_and_paired_again`, `of_two_one_is_removed_while_it_is_off`, `a_removed_one_hears_it_when_it_is_back`, `of_two_one_leaves` |
| somebody with the code says that this computer is out of its group | only a statement signed in the group counts | `who_was_not_told_hears_it_when_paired_again` |
| a stolen computer adds another before it is removed | what a removed one added counts only if its remover knew | `a_stolen_computer_cannot_bring_in_another_after_its_removal` |
| a paired computer sends huge or odd things | limits on every size and number, values checked by kind, unknown keys passed over | `a_paired_computer_cannot_send_odd_things` |
| a theme is called `../../.bashrc`, or its file is a link | names are letters, digits, `-` and `_`; links are left alone | `names_that_are_paths_go_nowhere`, `a_link_in_the_place_of_a_theme_is_left_alone` |
| a clock is years ahead | bounded, see above | `a_clock_far_ahead_does_not_win_for_ever` |
| API keys travel by mistake | a list of what does travel | `nothing_but_the_list_travels`, `scripts/sync-test.py` |

Not covered: somebody who controls one of the computers while it is paired. Until it is
removed it is one of the group.

## Tests

`cargo test -p lite-sync -p lite-sync-core` has whole services against each other on
127.0.0.1, one of them through a relay of its own. `scripts/sync-test.py --bin DIR` runs
the real programs as three computers with a folder each, and takes pictures of the
Settings page; with `--cost SECONDS` it measures the service at rest.

`LITE_SYNC_NET=loopback` keeps the service on 127.0.0.1, `LITE_SYNC_NET=relay` lets it
connect only through the chosen relay; `LITE_SYNC_MINUTE_MS` makes its minutes shorter.

## What may come later

Notes, browser and files, and a node that is always on. What is there for them: items
are names in the exchange, so a computer that does not know one passes it over;
documents are sealed for the group whoever carries them, and hide which item they are;
the group's statements and keys do not depend on settings. Files would need a protocol
of their own, for pieces of large content, beside this one.
