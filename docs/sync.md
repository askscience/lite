# Sync

Settings, themes, AI services and what the browser knows, the same on a person's own
computers. They talk to each other; there is no account. A server of one's own can keep
the sealed documents for computers that are never on together, and cannot read them
([sync-server.md](sync-server.md)). Off until it is switched on in Settings, Sync.

- [What it does](#what-it-does)
- [What travels, and what never does](#what-travels-and-what-never-does)
- [Who sees what](#who-sees-what)
- [Pairing](#pairing)
- [The group and its keys](#the-group-and-its-keys)
- [Documents and merging](#documents-and-merging)
- [The browser](#the-browser)
- [Handing over sign-ins](#handing-over-sign-ins)
- [The server](#the-server), [the recovery code](#the-recovery-code)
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
settings, themes, AI services, their keys, bookmarks, history, passwords. An item travels
between two computers when both have it on.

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
| AI services | services at a public address, their models, the assistant's name, the service in use | every service on this computer or its network (Strata, Ollama, any address that is not public) and the commands that start them, voice models, MCP servers |
| keys of the AI services | the key of each service that travels | the keys of the others |
| bookmarks | the address, the title, the day | |
| history | the last 90 days, at most 10000 visits | what is older; incognito tabs were never written down |
| passwords | the logins of the vault, sealed a second time | the vault itself, and the login password it opens with |
| themes | saved themes, and the theme in use with its changes | the text's size and smoothing, the animations' speed, the blur: they belong to a screen and to a processor |

A key is on the list with the host it was typed for. A computer that has another address
under the same service does not get it, and a service that moves to another host loses the
key it had. Keys arrive in `ai.json` (0600), like the ones typed there; they are in no log
and not in the state Settings reads. The switch for the keys is its own, because every
computer that has it on can use and read them.

Files that are never read: `voice.json`, `mcp.json` and `mcp-tokens.json` (the assistant's
servers: their secrets, and commands that would run there), any `*.env`, tokens, screens
and their scale, sound devices, window positions. A theme file is taken apart
key by key, so something else written into one does not travel either.

The lock stays because a stolen computer must not be able to weaken another's.

## Who sees what

Two layers of encryption, both from one computer of the person's to another:

1. **On the way**: QUIC with TLS 1.3 between the two computers' own keys (iroh). Each
   checks the other's key against its group before a byte of its own goes over.
2. **Each document**: sealed with a key only the group has, and signed by the computer
   that wrote it. That is why a server can keep documents for computers that are not on
   at the same time: it stores and passes them on, and can neither read nor forge them.
   What it does see is in
   [sync-server.md](sync-server.md#what-it-can-see-and-what-it-can-do).

How computers that are not on the same network find each other is chosen in Settings:

| Choice | Who is involved | What they see |
|---|---|---|
| **Local network only** (at first) | nobody else. Connections go only to addresses of the same network, or of one's own VPN (100.64.0.0/10, when this computer has such an address), and to a server at the public address its owner wrote down for it | others on that network can notice 75 random bytes sent to 239.255.76.84:7684 and to the network's broadcast address when a computer starts or has news, and encrypted UDP between two of its machines |
| **iroh's public relays** | the four relays run by n0, the company behind iroh | see below |
| **Your own relay** | whoever runs it ([iroh-relay](https://crates.io/crates/iroh-relay)) | see below |

A relay sees, for the computers connected to it:

- their endpoint ids (a public key, not a name) and IP addresses;
- when each is on, because the connection to the relay is held while somebody is paired;
- which two talk to each other, when, and how many bytes go through it;
- that the protocol is `lite/sync/1`, `lite/pair/1` or `lite/store/1`: it is in the first packet, which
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

A **server** is let in by a statement of another kind. It is a member that is no computer:

- keys are sealed for the computers, so it never gets one, whatever anybody says of it;
- it can sign one thing that counts, that it leaves. A statement of its that adds or
  removes somebody is refused by every computer;
- an identity is one or the other for good. One that was added as a server cannot become a
  computer, so a key is never sent to it by mistake;
- the six digits are made in another way when one of the two is a server, and Settings
  says that it is one. A server cannot pass itself off as a computer to get the key, nor
  a computer as a server;
- it works for one group, and lets in only that group's computers;
- the line a server shows for pairing may name a public address, marked as such. A
  computer goes there when a person pastes it; it ignores any other address that is not on
  its own networks;
- a computer believes no "you are out" of a server's own. Only the group's signed
  statements count, which the server may carry. When a server just refuses, Settings says
  that it does not work for this group any more, and nothing here changes;
- a server that a stolen computer brought in goes when that computer is removed.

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

## The browser

The three items come from the browser's database, `browser.db`, one row at a time. Two
computers that add, change and delete different bookmarks or logins keep all of it.

**How the running browser and lite-sync share it.** It is one SQLite file, and SQLite's own
locks decide. Each side reads and writes in one short transaction that takes the write
lock at its start (`BEGIN IMMEDIATE`); the second one waits up to five seconds. If it is
still busy, or broken, nothing is written and it is tried again later. lite-sync never
makes the database: until the browser was opened once, what came waits in lite-sync's own
files. After a write each tells the other with a message, so an open window shows it.

- **Deletions** are noticed as rows that are gone, and only in the very database that had
  them: each has a random name inside. A database that is new, or was deleted, deletes
  nothing on the other computers; it is filled again.
- **Bookmarks** are in 64 documents by a hash of the address, so one more sends about a
  64th of them.
- **History** is one document for a quarter of a day. Only the quarters that changed are
  sent, and lite-sync looks for new visits every ten minutes at most. It is bounded on
  every computer in the same way: 90 days, 10000 visits, 400 kB for one quarter. Clearing
  the history, the one way the browser has to delete visits, clears it everywhere up to
  that moment.

**Passwords.** The vault is sealed with each computer's login password, and lite-sync cannot
open it. The browser does that part, and only while the vault is unlocked:

1. each vault has a key pair, its secret half sealed in the vault;
2. the vaults share a key, sealed for each vault's public key. The first one makes it;
3. each login is sealed with that key into a table of the database, and that table is what
   lite-sync carries. Neither the site nor the user name is readable in it;
4. what came is opened with the shared key, sealed for this vault, and written there.

So logins travel after the vault was unlocked on the computer that has them, and arrive
when it is unlocked on the other. The very first time it takes one unlocking more on the
first computer, which has to seal the shared key for the second. Until then they wait.

When one login was changed on both, the later change counts, and the other password is
kept in Settings, Sync, among what was replaced, and can be brought back. Settings shows
only that there is one: the value is opened in the browser.

Setting a new vault password after forgetting the old one empties that vault. It deletes
nothing on the others, and its logins come back from them.

## Handing over sign-ins

Cookies are not synced. A person can send them once, from one computer to another: in
Settings, Sync, "Send my sign-ins".

1. On the sending computer one picks the other computer and the sites. Nothing is chosen
   at first. Then a question, and a yes.
2. The other computer shows who offers what, and asks. Nothing but the names of the sites
   and a number was sent until then.
3. After the yes it waits until its browser is closed, and only then the cookies are sent.

**Why the browser has to be closed there.** Chromium reads its cookies from the file when
it starts and writes the file from its memory. New rows would not be seen by a running one,
and might be overwritten. Qt's interface can add a cookie to a running browser, but it does
not know the partition, nor the scheme and port, and a sign-in that is almost right is worse
than none. So the rows go from file to file, column by column, in one transaction: partition,
SameSite, HttpOnly, Secure, scheme, port and end stay as they were. What the receiving
browser had of the same sites is replaced. The sending browser may run.

Cookies that last until the browser is closed are in that file too, but a browser drops
them when it starts. They are sent when the sending browser runs and made them since it
started. On the other side they wait in a file for this user only in `$XDG_RUNTIME_DIR`
(memory, not the disk); the browser takes them at its next start and deletes the file, or
lite-sync does after ten minutes. Of these, the ones of a partition are left out, since Qt's
interface cannot say which. Chromium writes its file within half a minute, so a sign-in of
the last seconds may not be there yet.

Expired cookies are not sent. They go only over a direct connection between the two: with
nothing but a relay between them they are refused, although the relay could not read them.
They are never a document, so no server has them, and no log names a site or a value. Some
sites tie a sign-in to the computer and will ask again.

Who receives them is signed in there as the sender. That is why both are asked.

## The server

[sync-server.md](sync-server.md) is about setting it up. A visit is the protocol
`lite/store/1`; the computer calls, the server answers:

1. both send the group's statements, as in an exchange;
2. the server lists what it has: author, random name, number and size of each document, and
   the keys in their envelopes;
3. the computer takes what is newer than what it has seen. It is opened, checked and merged
   by the same rules as from another computer;
4. it gives its own documents that are not there. When several computers have the same
   state only one of them stores it.

**Larger things later.** Files and projects are not here yet. The server keeps each document
as a file of its own under author, name and number, reads one at a time, and never holds
more than one in memory, so its store does not have to change for content of any size:
large content will be pieces with names of their own, sealed in the same way, listed and
fetched like these, with a document that says which pieces make a file. The room and the
days already hold for all of them. What it will need is its own message for pieces, so that
a list of a million does not go over at each visit.

## The recovery code

When all computers are lost, the server still has the documents, and nobody can open them.
A recovery code is for that: 28 letters and digits (130 random bits and a check against
slips), to write on paper.

The code *is* a member of the group. An identity is made of it, and it is let in like a
computer, so there is no second way to the keys: every new key is sealed for it too, and it
waits on the server. Making a new code, or dropping it, removes that member, and the group
gets a new key. The code is shown once, for ten minutes at most, and is kept nowhere.

On a new computer: Settings, Sync, "Add a computer", and enter the recovery code. On the
network of the server that is all. From elsewhere add the line that `lite-sync-server
status` prints. The computer calls the server as the code does, reads who is in the group,
checks that the code belongs to it, and lets itself in. Then remove the computers that were
lost: they are still in the group.

Passwords come back too: the shared key of the vaults is sealed for the code as well. They
are put into the new vault when it is unlocked for the first time.

Whoever finds the paper and reaches the server can read everything. A lost paper is
answered by making a new code. What was read before that stays read.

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
| `~/.local/share/lite/browser/browser.db`, table `browser_sync` | the sealed logins, the vaults' public keys, whether logins are shared |
| `$XDG_RUNTIME_DIR/lite/browser-cookies-in.json` (0600) | cookies of the other computer's session, until the browser starts, ten minutes at most |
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
| API keys travel by mistake | a list of what does travel, and a switch of their own | `nothing_but_the_list_travels`, `keys_travel_only_with_their_own_switch`, `the_keys_of_ai_services_go_only_with_their_own_switch`, `scripts/sync-test.py` |
| a key ends in a file others can read | written as 0600 before a byte is in it | `keys_arrive_in_a_file_for_its_owner_only` |
| a key is sent to another service than its own | a key belongs to a host | `a_key_never_goes_to_another_service` |
| a paired computer points a service at this one, or brings a command to run | only public addresses, no commands | `local_engines_and_commands_stay` |
| the server reads or forges | it has no key; everything is signed | `the_server_reads_nothing_and_can_change_nothing`, `a_server_belongs_and_never_gets_the_key`, `a_change_reaches_a_computer_that_was_off_through_the_server` |
| the server adds or removes a computer | its signature counts only for leaving | `a_server_cannot_add_or_remove_anybody_but_itself` |
| a server passes itself off as a computer to get the key | other digits, and one kind for good | `a_server_is_not_taken_for_a_computer`, `a_server_is_no_computer_whatever_somebody_says` |
| a stranger connects to the server | refused in the handshake; no port before it is paired | `a_stranger_gets_nothing_from_a_server`, `only_computers_of_the_group_and_each_for_itself` |
| a removed computer goes to the server | its documents and keys are gone; it is told that it is out | `a_removed_computer_loses_its_place_and_reads_nothing_later`, `a_removed_computer_gets_nothing_more` |
| the server gives an old copy, or holds one back | numbered, and merged by stamps | `an_old_copy_brings_nothing_back_and_one_held_back_is_no_harm` |
| a server that was removed keeps its data | it deletes everything when it hears | `a_server_that_is_out_keeps_nothing`, `a_removed_server_forgets_everything` |
| a server without a group goes on listening | off the network once out; when it left by itself, once one computer heard it, 30 days at most | `a_server_that_is_out_keeps_nothing`, `a_server_that_leaves_is_gone_from_the_page`, `a_removed_server_forgets_everything` |
| somebody fills the server, or the group, up | limits on room, documents, visits and statements | `a_full_server_says_so_and_keeps_what_is_in_use`, `a_full_server_says_so`, `strangers_cannot_fill_the_group_up` |
| a stolen computer leaves a server behind | it goes with the computer | `a_server_added_by_a_stolen_computer_goes_with_it` |
| a browser database that was deleted empties the others | deletions count only in the database that had the row | `a_new_or_missing_database_deletes_nothing` |
| a paired computer writes odd rows into the browser | addresses, times and names are checked | `odd_records_are_not_wanted` |
| logins are readable in lite-sync's files, on the server, or while the vault is locked | sealed by the vault, for the vaults | `a_locked_vault_waits_and_nothing_is_readable_meanwhile`, `a_row_moved_to_another_name_or_made_up_does_not_open` |
| a password is lost when two change it, or a vault is thrown away | the other one is kept; an empty vault deletes nothing | `of_two_changes_the_later_counts_and_the_other_can_be_had_back`, `a_vault_thrown_away_deletes_nothing_elsewhere_and_gets_its_logins_back` |
| the recovery code is guessed, or was thrown away | 130 bits; a dropped one is a removed member | `a_code_is_read_back_and_a_slip_is_found`, `a_dropped_recovery_code_opens_nothing` |
| a server makes up a group for a recovery code | the group must have the code as a member, signed | `a_recovery_code_opens_what_the_server_has` |
| sign-ins are taken without a yes, or more than was offered | both say yes; only the offered sites are taken | `sign_ins_are_handed_over_once_when_both_said_yes`, `what_was_not_offered_is_refused` |
| sign-ins go through a relay, or stay somewhere | direct or not at all; in no document, file or log | `sign_ins_do_not_go_through_a_relay`, `sign_ins_are_handed_over_once_when_both_said_yes`, `no_file_no_harm_and_nothing_is_shown` |
| a cookie arrives weaker than it was | whole rows, every column | `a_cookie_arrives_as_it_was` |

Not covered: somebody who controls one of the computers while it is paired. Until it is
removed it is one of the group. With the switches for keys and passwords on, that is worth
more than before: remove a lost computer soon, and change what it knew.

## Tests

`cargo test -p lite-sync -p lite-sync-core -p lite-sync-server` has whole services against each other on
127.0.0.1, one of them through a relay of its own. `scripts/sync-test.py --bin DIR` runs
the real programs as three computers with a folder each, and takes pictures of the
Settings page, with a server too when `lite-sync-server` is in DIR; with `--cost SECONDS` it measures the service at rest.

`LITE_SYNC_NET=loopback` keeps the service on 127.0.0.1, `LITE_SYNC_NET=relay` lets it
connect only through the chosen relay; `LITE_SYNC_MINUTE_MS` makes its minutes shorter.

## What may come later

Files and projects. What is there for them: items
are names in the exchange, so a computer that does not know one passes it over;
documents are sealed for the group whoever carries them, and hide which item they are;
the group's statements and keys do not depend on settings. Files would need a protocol
of their own, for pieces of large content, beside this one.
