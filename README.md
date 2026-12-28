# Lite

A light desktop shell for sway, written in Rust and drawn on the CPU. It is made
for old machines without a usable GPU: the reference is an Atom N2600 netbook
with 1 GB of RAM, where the whole shell (nine processes) takes about 22 MB.

Every part of the shell is its own program and its own package:

| Package | What it is |
|---|---|
| [lite-background](apps/background) | the desktop background |
| [lite-bar](apps/bar) | the top bar: launcher, chat, clock, status, power |
| [lite-dock](apps/dock) | pinned and running apps, with intellihide |
| [lite-launcher](apps/launcher) | app search and grid |
| [lite-quick](apps/quick) | Wi-Fi, volume, brightness |
| [lite-power](apps/power) | lock, suspend, log out, restart, shut down |
| [lite-lock](apps/lock) | lock screen, idle lock, screens off |
| [lite-login](apps/login) | login screen (greetd), with the lock screen's look |
| [lite-overview](apps/overview) | the windows of every workspace |
| [lite-clipboard](apps/clipboard) | the clipboard's history |
| [lite-sync](apps/sync) | settings, themes, AI services and the browser the same on your own computers |
| [lite-phone](apps/phone) | the Lite app for Android and this computer together: chat, files, notes, tasks, events, contacts |
| [lite-sync-server](apps/sync-server) | an optional server for lite-sync that cannot read what it keeps; needs no desktop |
| [lite-settings](apps/settings) | dock, icon size, background, icon set, pinned apps |
| [lite-chat](apps/chat) | the AI assistant: any OpenAI-compatible service, acting through the apps' MCP tools |
| [lite-theme](apps/theme) | theme editor: themes, every color, size and switch |
| [lite-calculator](apps/calculator) | basic and scientific calculator, ported from LiteAura |
| [lite-clock](apps/clock) | alarms, timers, stopwatch and world clock, ported from LiteAura |
| [lite-notes](apps/notes) | Markdown notes with checklists, tags and search, ported from LiteAura |
| [lite-tasks](apps/tasks) | tasks and lists with dates, repeats and reminders, ported from LiteAura |
| [lite-widgets](apps/widgets) | desktop widget manager: place, move, resize, remove |
| [lite-session](session) | sway config, session start, login screen, system rules |

They share two libraries: [lite-ui](ui) (drawing, text, widgets, animations, themes,
translations and the Wayland app runtime) and [lite-core](core) (settings, installed apps, sway
IPC, machine status, messages between the apps).

Every app is translated with LiteAura's catalog format, in the same 26 languages.
LiteAura plugins are ported with [scripts/port-plugin.py](docs/porting.md), which
detaches their Rust core and translations; the interface is redrawn with lite-ui.

The apps talk through short text messages on Unix sockets, so any of them can be
left out, replaced or restarted on its own.

Every app ported from LiteAura is also an MCP server (`lite-<app> --mcp`): it
serves LiteAura's agent tools for that app, with JSON Schemas, to the chat or
any MCP client, without opening a window. Clients find the servers through the
desktop entries and read their tools from a cache, so a server only runs while
it is used ([docs/mcp.md](docs/mcp.md)). The library is [lite-mcp](mcp).

## Install

Signed package repositories for Debian 13, Fedora and Alpine 3.24, built from
one build: <https://askscience.github.io/lite-packages/>.

```sh
# Debian 13
sudo curl -fsSLo /usr/share/keyrings/lite-archive.gpg https://askscience.github.io/lite-packages/lite-archive.gpg
echo 'deb [signed-by=/usr/share/keyrings/lite-archive.gpg] https://askscience.github.io/lite-packages/apt lite main' \
  | sudo tee /etc/apt/sources.list.d/lite.list
sudo apt update && sudo apt install lite-desktop

# Fedora
sudo curl -fsSLo /etc/yum.repos.d/lite.repo https://askscience.github.io/lite-packages/lite.repo
sudo dnf install lite-desktop

# Alpine 3.24 (then the setup in docs/packaging.md#installing)
doas wget -O /etc/apk/keys/lite-packages.rsa.pub https://askscience.github.io/lite-packages/lite-packages.rsa.pub
echo https://askscience.github.io/lite-packages/apk | doas tee -a /etc/apk/repositories
doas apk update && doas apk add lite-desktop
```

Then pick **Lite** on the login screen, or run `lite-session` on a console.
`lite-desktop` is everything; each part installs on its own too. Releases,
keys and the package list: [docs/packaging.md](docs/packaging.md).

## Build

```sh
cargo build --release                 # everything
scripts/package.sh                    # one .tar.gz per package in dist/
```

Documentation: [docs/](docs/README.md).

Licensed under GPL-3.0, like LiteAura.
