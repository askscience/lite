# lite-contacts

An address book with groups, favourites, birthdays, vCard files and CardDAV
accounts.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-contacts                     # the window
lite-contacts FILE.vcf            # import a vCard
lite-contacts open ID             # with that contact open
lite-contacts new                 # with a new contact
lite-contacts --widgets           # the Favourites widget
lite-contacts --check-birthdays   # notify today's birthdays
lite-contacts --mcp               # the MCP server
```

## Use

- Contacts in a column (all, favourites or a group), with an A to Z at its edge
  from twelve contacts on; the open one beside it. Groups pinned in More,
  Filter contacts, stay as a line of tags.
- Write, call, favourite and edit from the contact's head. A press on a value
  opens it (mail, website, phone app) or copies it; its copy button always
  copies.
- New contact is in the top; select, import, export, birthdays, duplicates and
  settings (with the CardDAV accounts) are under More.
- Keys: Ctrl+N new, Ctrl+F search (typing also starts one), Ctrl+S save, Up and
  Down previous or next contact, PageUp and PageDown scroll, Delete deletes,
  Esc closes what is open.
- Narrow: at 640 px and under the contact slides over the list, with Back.
  Minimum 320 x 400 px.
- Import opens a `.vcf` (from `~/Documents`), Export saves one (3.0 or 4.0),
  Choose photo (from `~/Pictures`) opens a crop dialog.
- CardDAV accounts sync when added, on demand, and when the window opens if the
  last sync is older than 15 minutes.
- Birthdays are announced from 8:00, once each, through
  [lite-notifications](../../docs/notifications.md), which runs
  `--check-birthdays` every hour.
- **Widget** Favourites (2x2, 4x2, 4x4): favourite contacts (the first contacts
  when there are none); a face opens the contact.

## Files and settings

- `~/.local/share/lite/contacts/contacts.db`, and `contacts.key` next to it for
  the account passwords.
- `~/.local/share/lite/contacts/settings.json`: the vCard version of exports.

## Messages

Bus name `lite-contacts`: `show`, `open <id>`, `new`, `import <path>`,
`refresh`, `pins` (pinned tags changed).

## MCP

`lite-contacts --mcp`: `contacts_search`, `contacts_get` (an open window shows
it), `contacts_create`, `contacts_update`, `contacts_delete` (`confirm: true`),
`contacts_import`, `contacts_export`, `contacts_birthdays`, `contacts_pins`,
`contacts_groups`, `contacts_duplicates`, `contacts_merge`, `contacts_sync`,
`contacts_settings`. Instructions in `mcp/instructions.md`.

## Needs

`fonts`, `lite-icons`. Recommended: `xdg-utils` (to open mail, web and phone
links).

## Build

```sh
cargo build --release -p lite-contacts
cargo test -p lite-contacts -p lite-contacts-core
scripts/package.sh lite-contacts
```

See [docs/apps.md](../../docs/apps.md#lite-contacts). The port from LiteAura is described in PORTING.md. Licensed under GPL-3.0, like LiteAura.
