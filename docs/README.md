# Lite documentation

Lite is a desktop shell for sway made of small, separate Rust programs drawn on the
CPU. These pages explain how it is built, how the parts talk, how to build and
package each part, and how to install the whole session.

| Page | For |
|---|---|
| [architecture.md](architecture.md) | how the workspace is split: libraries, apps, session |
| [apps.md](apps.md) | every app: what it does, command line, messages, files |
| [messages.md](messages.md) | the message protocol between the apps |
| [mcp.md](mcp.md) | every app's MCP server: tools for AI clients, the catalog cache, the lazy pool |
| [chat.md](chat.md) | the assistant: its agent loop, tools, approvals, thinking, files |
| [ai.md](ai.md) | the assistant's models: Settings › Assistant, Ollama, saved setups, the local model, lite-ai |
| [lite-ui.md](lite-ui.md) | the UI library and its app runtime |
| [development.md](development.md) | writing a new app or panel |
| [porting.md](porting.md) | turning a LiteAura plugin into a Lite app, translations |
| [widgets.md](widgets.md) | desktop widgets: the grid, edit mode, manifests, writing an app's widgets |
| [building.md](building.md) | building, testing, cross-building for old CPUs |
| [packaging.md](packaging.md) | one package per app; deb, rpm and apk repositories, releases, keys |
| [install.md](install.md) | installing the session on a machine |
| [session.md](session.md) | session start, sway config, login screen |
| [configuration.md](configuration.md) | user files and environment variables |
| [theming.md](theming.md) | colors and looks: where they live today |
| [icons.md](icons.md) | the icon library: sets, names, resolution, tint, caches |
| [performance.md](performance.md) | the optimizations and measured numbers |
| [netbook.md](netbook.md) | the reference machine (Atom N2600, 1 GB, GMA 3600) |
