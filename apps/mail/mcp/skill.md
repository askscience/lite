# Mail tools

The user has mail accounts configured in the Mail window. Each tool takes an
optional `account` parameter (the account id or email) and falls back to the
first verified account when omitted.

Mail is cached locally: `mail_list`, `mail_search`, `mail_read` and
`mail_thread` read from the local cache (instant, no network). The plugin keeps
every account's INBOX current on its own, and refreshes another folder when you
list it; the first time you list or search a folder it is downloaded
automatically. Call `mail_sync` only when the user wants a folder checked right
now.

Messages are named by `folder` + `id` (the `id` is the IMAP UID, unique only
inside its folder). Always pass the `folder` a message came from; rows from
`folder: "starred"` and from searches carry their own `folder`.

## Reading

- `mail_status`: the user's mail setup. params: `{}`. Returns
  `{ configured, accounts }` (each account: `id`, `label`, `email`,
  `provider`, `verified`, `last_error`; never the password).
- `mail_list`: messages in a folder, newest first. params:
  `{ account?, folder?: string = "INBOX", page?: number = 0, filter?: "unread"|"flagged", threads?: boolean }`.
  `folder: "starred"` lists starred mail of every folder. `threads: true`
  returns one row per conversation (`thread_count`, `thread_unread`). Returns
  `{ folder, messages, total, page }`, up to 60 per page, each
  `{ id, folder, subject, from, date, seen, flagged, answered, has_attachment, thread_id, snippet }`.
- `mail_search`: full-text search of subject, sender, recipients and body.
  params: `{ account?, folder?, query: string }`. Words match as prefixes,
  accents are ignored; `from:ann`, `to:bob`, `subject:invoice` narrow a word to
  a field. Omit `folder` to search everywhere (never-cached folders with mail,
  up to 8, are downloaded first). Returns `{ query, messages }` (up to 60).
- `mail_read`: one full message. params: `{ account?, folder?, id }`. Returns
  `subject`, `from`, `to`, `cc`, `date`, `text`, `html`, `seen`, `flagged`,
  `thread_id`, `folder`, `account`, `attachments` (`index`, `filename`,
  `content_type`, `size`).
- `mail_thread`: the whole conversation of a message, every folder, oldest
  first, bodies shortened. params: `{ account?, folder?, id }`.
- `mail_sync`: bring a folder up to date now. params:
  `{ account?, folder?: string = "INBOX" }`. Returns `{ new, total, ... }`.
- `mail_save_attachment`: save one attachment of a received message into the
  user's home. params: `{ account?, folder?, id, index?: number = 0, dir?: string = "Downloads" }`.
  Returns `{ path, name, size }` (`path` is home-relative).

## Organising

- `mail_mark`: read/unread and star/unstar. params:
  `{ account?, folder?, id?: string, ids?: string[], seen?: boolean, flagged?: boolean }`.
- `mail_move`: move to another folder. params: `{ account?, folder?, id?, ids?, to: string }`.
  `to` must be an existing folder name.
- `mail_archive`: move to the account's Archive folder. params:
  `{ account?, folder?, id?, ids? }`.
- `mail_delete`: move to Trash (recoverable). params: `{ account?, folder?, id?, ids? }`.
  You cannot delete mail for good; mail already in Trash is refused, and the
  user empties Trash in the Mail window.

Act only on the messages the user asked about; for many messages, say what you
will do first.

## Writing

When the user names a person rather than an address ("mail Marco the
report"), look the address up with `contacts_search` (`{ query: "Marco" }`)
if that tool is available, or with `mail_search` on past mail, and confirm
with the user when more than one address matches; never guess an address.
(In the Mail window the To/Cc/Bcc fields complete names from Contacts and
from addresses already seen in mail on their own; that needs no tool.)

- `mail_reply`: prepare a reply, reply all or forward of a message as a
  DRAFT; nothing is sent. params:
  `{ account?, folder?, id, mode?: "reply"|"reply_all"|"forward" = "reply", body?: string, to?: string[] }`.
  Recipients (reply all: everyone, deduplicated, without the user's own
  addresses), the `Re:`/`Fwd:` subject, the threading headers, the signature
  and the quoted original are filled in; `body` is your text, placed above the
  quote. A forward needs `to`. Returns `{ draft_id, to, cc, subject, body }`.
  Show the user the draft, then send it with `mail_send` once they agree,
  passing `draft_id` together with the draft's `to`, `cc` and `subject` (the
  approval prompt shows those) and no `body`.
- `mail_drafts`: manage drafts. params:
  `{ action?: "list"|"get"|"save"|"delete" = "list", account?, id?, to?, cc?, bcc?, subject?, body? }`.
  `save` without `id` creates a draft; with `id` it replaces the given fields.
- `mail_send`: send an email. params: `{ account?, to: string[], cc?, bcc?,
  subject: string, body: string, attachments?: string[], reply_to?: { folder, id },
  forward_of?: { folder, id }, draft_id?: string }`. `to` (and `cc`, `bcc`) is
  an array, or one string with comma-separated addresses. The sender is the
  account's email. With `draft_id` the fields you leave out (normally `body`)
  come from the draft and
  the draft is deleted once sent; a draft made by `mail_reply` already knows
  what it answers. `reply_to` threads a new text as a reply to that message
  and marks it answered. `attachments` are files in the user's home as
  home-relative paths (`Documents/report.pdf`), 18 MB in total; to forward a
  received attachment, save it with `mail_save_attachment` first. Returns
  `{ to, sent, attachments, message_id }`; `sent: false` means an identical
  email was just sent and this duplicate was skipped. Refused when both
  `subject` and `body` are empty. The user is asked to approve every send.

  Example: `{"action":"mail_send","params":{"to":["ann@example.com"],"subject":"Report","body":"Here it is.","attachments":["Documents/report.pdf"]}}`

  Reply example: `{"action":"mail_reply","params":{"folder":"INBOX","id":"4521","body":"Thanks, Thursday works for me."}}`
  then `{"action":"mail_send","params":{"draft_id":"<draft_id>","to":["ann@example.com"],"subject":"Re: Meeting"}}`.
