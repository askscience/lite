# lite-contacts

Contacts: your address book

Ported from LiteAura's `contacts` plugin: see PORTING.md.

## Narrow windows

The window opens at 900 x 560 px and can be made as small as 320 x 400 px (in
sway: Super and the right button drag). Wide, the list and the contact sit side
by side. At 700 px and under the header is compact (no title, a narrower search
pill, New contact and the tools as icons, the rest in the More menu) and the
panes are a stack: the list is the floor, opening a contact or New contact
slides the detail or the editor over it, and its Back button (or Escape) slides
it out. Dialogs (settings, birthdays, duplicates, account, photo crop) are
centred cards that fit the window.

## Widgets

One widget, Favourites (LiteAura's `favorites`), in three sizes: 2 x 2 (3 x 2
faces), 4 x 2 (6 x 2) and 4 x 4 (4 x 4, larger faces). It shows the favourite
contacts (everyone when there are none) with their photo or initials and first
name; a face opens that contact in the window, the head opens the window, and
an empty address book offers Open Contacts.

`lite-contacts --widgets` is the resident process that draws every placed
Contacts widget (`lite_core::widgets::Host`, placements in
`~/.config/lite/widgets.json`). The window sends it `refresh` after each save,
import, merge, delete or sync, and it reads the database again every ten
minutes for changes made elsewhere.

## Messages

Single instance on the bus name `lite-contacts`: `show` raises the window,
`open <id>` opens a contact (from the widget), `new` starts a
new contact and `refresh` reads the database again.

## Files

Import, Export and Choose photo open lite-ui's file chooser
(`lite_ui::filechooser`) over the window. Import opens a `.vcf` file, starting
in `~/Documents` (the home folder when it does not exist); Export saves as
`<name>.vcf` (`contacts`, or the contact's name) there, asking before it
replaces a file; Choose photo opens a picture, starting in `~/Pictures`, then
the crop dialog.

## MCP server

`lite-contacts --mcp` serves the address book to AI clients over MCP (stdio,
see docs/mcp.md), on the window's database. Ported from LiteAura's agent tools:

- `contacts_search`: find contacts by any word (read only)
- `contacts_get`: every detail of one contact; an open window shows it (read only)
- `contacts_create`, `contacts_update`: add or change a contact (photo from a file in the home)
- `contacts_delete`: delete for good, needs `confirm: true` (destructive)
- `contacts_import`, `contacts_export`: vCard files in the home, or vCard text
- `contacts_birthdays`: birthdays in a date range (read only)
- `contacts_pins`: the groups the user keeps pinned over the list
- `contacts_groups`: list, fill, rename or delete groups (destructive: it can delete)
- `contacts_duplicates`, `contacts_merge`: find and merge duplicates (merge is destructive)
- `contacts_sync`: two-way CardDAV sync of the accounts added in the window (network)
- `contacts_settings`: birthday reminders and sort order

After a change the window and the widgets get `refresh`. The instructions are
in `mcp/instructions.md`.
