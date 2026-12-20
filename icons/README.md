# Lite icon library

The icons every Lite app draws, copied from LiteAura's shared icon library
(`web/ui/icons/` and `web/ui/iconsets/`) by `scripts/sync-icons.py`. Do not edit
the files here: change them in LiteAura and run the script again.

| Folder | What | Licence |
|---|---|---|
| `base/` | the base catalog: `ui/*`, `hud/*`, `apps/*` line icons (KDE Slot-Beauty and in-house glyphs); `INDEX.md` lists every name | GPL-3.0 (`ui/brain` derives from Lucide, ISC) |
| `infinity/`, `infinity-dark/` | the Infinity set, coloured, light and dark artwork | GPL-3.0 |
| `frostedglass/` | the FrostedGlass set, frosted-glass app tiles, folders and file types | GPL-3.0 |

Each folder has an `index.json` (the names it ships and the tint palette of every
coloured glyph) and a `NOTICE.md` with its source and credits. `LICENSE` is the
GNU General Public License, version 3.

The package `lite-icons` installs the folders to `<prefix>/share/lite/icons/`.
How apps find and draw them: [docs/icons.md](../docs/icons.md).
