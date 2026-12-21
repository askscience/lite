# Porting the Plugins window from LiteAura

LiteAura's Plugins window (`web/js/pluginsWindow.js`, `activePlugins.js`,
`pluginIcon.js`) manages LiteAura's own plugins, served from its plugin
catalogue. Lite has no plugins: its apps are distribution packages, and so is
everything else a user may want. lite-store keeps the window and replaces what
is behind it. Written by hand (`scripts/port-plugin.py` ports plugins, not the
host's windows).

| LiteAura | Lite |
|---|---|
| plugin catalogue (`catalog.json` from the plugin site) | AppStream: the distribution's catalogues and Lite's `appstream/lite.xml.gz` |
| install into `~/.local/share/shiny/plugins` | the system's package service (PackageKit, apk-polkit-rs) through polkit; per user only for Lite's apps when there is none |
| Explore, Installed, Updates tabs | the same |
| hero with today's plugin, shelves, categories | the same, Lite's apps first |
| plugin page: screenshots, description, changes, size, version | the same, from AppStream (releases, sizes from the backend) |
| store screenshots (`store/screenshots`) | `apps/<x>/store/screenshots`, published by `scripts/release/appstream.py` |
| `changes.json` in 26 languages | the same file, as the release's notes in the metainfo |
| a plugin's `min_host` | dependencies in `packaging/packages.toml`; `Lite::tier` and memory for the machine |
| keep in the dock | the same, through Lite's settings and `settings-changed` |
| plugin icons (`pluginIcon.js`) | the icon library (`Lite::icon`), AppStream icons for the rest |
| the agent's plugin tools | `lite-store --mcp` |

Not carried over: Install from a file (a `.zip` or `.tar.gz` plugin; a
downloaded package is installed with the package manager) and AI control for
other programs (each Lite app serves its own MCP tools; desktop entries say so
with `X-Lite-MCP`). Enable and disable have no meaning for packages.

The translations reuse LiteAura's words where they exist
(`scripts/i18n-fill.py`), the rest is translated by hand in the 26 languages.
