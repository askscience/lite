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

Lite has no file chooser yet: Import, Export and Choose photo ask for a path
in a prompt that starts at `~/Documents/` (the home folder when it does not
exist): Import asks for a `.vcf` file there, Export proposes
`~/Documents/<name>.vcf` (`contacts`, or the contact's name), Choose photo
starts at `~/Pictures/`; `~` is expanded.
