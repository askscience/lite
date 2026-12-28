# lite-mail

Mail client: IMAP and SMTP accounts, a local cache that works offline, threads, search, compose with attachments and drafts.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-mail                          # the window (a running one comes forward)
lite-mail compose                  # the window with a new message
lite-mail mailto:ADDRESS           # a new message from a mail link
lite-mail open ACCOUNT FOLDER ID   # the window with that message open
lite-mail folder ACCOUNT FOLDER    # the window on that folder
lite-mail refresh                  # a running window reads the cache again
lite-mail --widgets                # the desktop widgets process (Inbox)
lite-mail --mcp                    # the MCP server
```

## Use

- **Top** (`lite_ui::top`): the search (the cache, 300 ms after the last key,
  then the server's folders not downloaded yet), unread only, starred only,
  conversations, sync now, Mail accounts and, on the key button, New message.
  What does not fit goes under More.
- **Side column**: the account with its menu (every account, then Mail
  accounts), Inbox, Starred (starred mail of every folder), Drafts, Sent,
  Archive, Junk, Trash, then the other folders, with their unread counts; at
  the bottom whether the account is connected, or a ring while it syncs.
- **List**: under the folder's name, newest first, 60 rows at a time (the next
  page loads near the end): the sender's initials, sender, date, subject, a
  snippet; a dot while unread, a star, a file mark for attachments, the message
  count of a thread.
- **Message**: a head with the date, the subject and the sender, Reply, Forward,
  Archive, Delete, Star and More (reply all, mark unread, move to a folder);
  To and Cc; the body as styled text (below); the attachments, each with
  Open and Save (to Downloads); the other messages of the conversation,
  folded, each opening in place. The arrow in the top closes it.
- **Right click**: new message, sync, mark all as read; on a message also
  reply, reply all, star, mark unread, archive, delete. Deleting moves to
  Trash; in Trash (or on an account without one) it asks first.
- **Keyboard**: j/k or Down/Up the next and previous message, Enter opens,
  r reply, a reply all, f forward, s star, u unread, e archive, Delete
  deletes, Page Up/Down scroll the message, / or Ctrl+F search, c, n or
  Ctrl+N a new message, Ctrl+R sync, Escape closes and goes back.

At 700 px and under, folders, list and message are a pane stack
(`lite_ui::panes`) with a back button; wider, the side column is 250 px and the
rest is the list, or while a message is open the message, with the list beside
it from 960 px. The window opens at 1040 x 640 px.

Touch: a tap is a click, a finger held still is a right click, a finger moved up or down scrolls, moved sideways it drags.

### HTML mail

A mail with a look of its own (tables, colours, pictures) is shown as its
sender laid it out, on white paper in every theme: `apps/mail/page`
(`lite-mail-page`) lays it out with [litehtml](https://github.com/litehtml/litehtml),
a small HTML and CSS engine without scripts, and lite-ui draws the letters,
boxes and pictures. A mail wider than the window is made smaller to fit. A
mail that is only words (`body::designed` says which) becomes
`lite_ui::richtext` blocks in Lite's own type, and so does one the engine
gives up on. The other messages of a conversation follow the same rule,
without pictures.

Mail comes from anyone, so:

- `tidy` drops scripts, forms, frames, SVG, event handlers and remote style
  sheets first, and keeps links only for http, https and mailto.
- litehtml runs in a process of its own (the program again, with
  `--mail-page`): no environment, no open files but one socket, 512 MB of
  memory at most, and a seccomp filter that leaves only memory, reading,
  writing and the end. It cannot open files, connect, start programs or see
  the app. It asks the app for the width of words and the size of pictures
  and answers with a list of things to draw, which the app checks.
- The app waits 2.5 s at most, then shows the text.

Pictures that came inside the mail (`cid:`) show at once and are not listed
as attachments. Pictures from the web are held back by default, as in
LiteAura, with what they say of themselves in their place: a bar says so,
with Show pictures (this message) and Always from this sender (kept in
`settings.json`). Allowed pictures are fetched by a picture thread with no
cookies, no referrer, a size cap and never from a private address, decoded
at the size drawn and kept in `~/.cache/lite/mail/images`.

`page/vendor/litehtml` is litehtml 0.10 with a few corrections, marked
`Lite`: the height of table cells, margins inside them, empty columns that
share the room, and the `align` attribute, which a table inside does not
take over. `cargo run -p lite-mail-page --example mailshot -- MAIL.html
OUT.png 700` draws a file.

### Compose

New message, reply, reply all, forward and drafts open the compose card:
the sending account, To, Cc and Bcc with suggestions from Lite's Contacts
(read-only) and the addresses seen in mail, the subject, a formatting bar
(bold, italic, underline, list, quote, link), the text, the attachments
(added with the lite-ui file chooser, 18 MB in all) and Discard, Attach and
Send. Ctrl+Enter sends. The text is saved as a draft two seconds after the
last change and to the server's Drafts when the card closes; a sent draft
is deleted and a copy goes to Sent. Replies quote the original, forwards
carry its attachments.

The formatting bar writes light markup into the text (`**bold**`,
`*italic*`, `++underline++`, `- ` lists, `> ` quotes, `[text](address)`
links): lite-ui's text area has no rich editing yet. The message goes out
as HTML with its plain-text twin, as LiteAura's did.

### Accounts

The add-account form takes a provider (Gmail, Outlook, Yahoo, iCloud,
Zoho, Fastmail, Proton through its Bridge, or another), which fills the
IMAP and SMTP servers and shows the provider's help (app passwords);
typing an address of a known provider picks it. Test connection checks
without saving; Add account saves and checks. The Mail accounts card lists
the accounts with their state: test again, edit, signature, remove.

Connections use TLS (implicit or STARTTLS, as the core picks). Passwords
are kept encrypted in the database (AES-256-GCM, the key in
`~/.local/share/lite/mail/mail.key`, mode 0600); no part of the app prints
or logs them.

### Widget

Inbox (2x1, 2x2, 4x2, 4x4): the unread count, the newest messages and a
button for a new one, read from the cache (every two minutes and on
`refresh`). A tap opens the message, the pencil opens the compose.

### Background work

- Network on a small Tokio runtime (one worker, up to four blocking
  threads): sync, send, attachments, account checks. Answers wake the window
  through a socket it polls; painting never waits.
- While the window runs, each account keeps an IMAP IDLE session on INBOX
  (a STATUS poll every two minutes on servers without IDLE); a change in the
  cache makes the window reload what it shows and the widgets refresh.
- A folder is synced when shown if its last sync is older than a minute.
  The first sync of a folder downloads its newest 300 messages; newer ones
  always come in, older ones arrive through search.
- New mail raises a notification (sender and subject, or a count) through
  `lite-notifications`; a click opens the message or the folder.

## Files and settings

`~/.local/share/lite/mail/mail.db` (accounts, cache, drafts, signatures),
`mail.key` and `settings.json` there; `~/.cache/lite/mail/images`.

## Messages

`show`, `open <account> <folder> <id>`, `folder <account> <folder>`, `compose`, `mailto:…`, `refresh`, and `debug …` (screenshot tests).

## MCP

`lite-mail --mcp` ([docs/mcp.md](../../docs/mcp.md)): `mail_status`, `mail_list`, `mail_search`, `mail_read`, `mail_thread`, `mail_sync`, `mail_send`, `mail_reply`, `mail_drafts`, `mail_mark`, `mail_move`, `mail_archive`, `mail_delete`, `mail_save_attachment`.

## Needs

Installed with it: fonts and `lite-icons`, `ca-certificates` (TLS checks the server against them). Optional ([packaging/packages.toml](../../packaging/packages.toml)): `xdg-open` (links, attachments) and `lite-contacts` (recipient suggestions).

## Build

```sh
cargo build --release -p lite-mail
cargo test -p lite-mail -p lite-mail-core
scripts/package.sh lite-mail
```

See [docs/apps.md](../../docs/apps.md#lite-mail). Ported from LiteAura's `mail` plugin: see [PORTING.md](PORTING.md). Licensed under GPL-3.0, like LiteAura.
