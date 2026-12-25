# lite-scanprint

Scan & Print: printers, the print queue and scanning, without drivers (IPP Everywhere, eSCL).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-scanprint                       # the window
lite-scanprint print FILE            # the print dialog for a PDF, a picture or a text file
lite-scanprint devices | queue | scan
lite-scanprint --widgets             # the Printer widget process
lite-scanprint --mcp                 # the MCP server
```

## Use

In the scan section Left and Right turn the scanned pages and Delete removes one. Esc closes a
menu or the print dialog, or stops a scan.

Touch: a tap clicks, a finger held still and lifted is the right click, a swipe up or down
scrolls, and a sideways move (or holding, then moving) drags
([lite-ui](../../docs/lite-ui.md#touch-screens)).

### Nothing prints without a click

A file always opens the print dialog; the test page and Print again ask first
(Enter does not confirm). The MCP tools `print_file` and `scan_document` do
nothing themselves: they open the window with a question, every time, and are
marked destructive so the client asks too.

### Without drivers, the same everywhere

- **Finding**: `mdns` asks the local network itself (no avahi), for three
  seconds, when the Devices or Scan section looks; `ipp-usb`'s ports on localhost
  are tried for USB devices.
- **Printing**: `direct` speaks IPP. A printer that takes PDF gets the PDF; for
  the others `doc` draws the pages (PdfCraft) and `raster` packs them as PWG
  raster (every IPP Everywhere printer) or Apple's URF.
- **Scanning**: `escl` (AirScan). JPEG pages go into the PDF untouched.
- **Where they run**, the queues of CUPS show beside these printers (pause,
  resume, hold and print again are theirs only) and scanners only SANE knows are
  read through `scanimage`. Cameras are never listed.

Printers' own TLS certificates are accepted as they come, as CUPS does.

### Widget

Printer (`lite-scanprint --widgets`).

### Printing from another app

```rust
if lite_core::print::available() { lite_core::print::file(&path) }
lite_core::print::bytes("Report.pdf", &pdf)?;   // a document not saved yet
```

A document in memory waits in `$XDG_RUNTIME_DIR/lite/print` and is deleted once
read. lite-pdf uses both.

### Not ported

- Adding queues to CUPS (printers are added in Lite) and "Save as PDF" in the
  dialog.
- Documents other than PDF, JPEG, PNG and text; short-edge binding.

## Files and settings

`~/.local/share/lite/scanprint/`: `printers.json`, `jobs.json` (jobs sent without
CUPS), `scan.json` (the choices). Pages wait in `~/.cache/lite/scan` until saved
into `Scans` in the Documents folder.

## Messages

`show`, `print FILE`, `devices`, `queue`, `scan`, `refresh`, and `ask-print JSON` and
`ask-scan JSON` (from the MCP server).

## MCP

`lite-scanprint --mcp` serves `printers_list`, `print_jobs`, `print_file` and `scan_document`
([docs/mcp.md](../../docs/mcp.md#lite-scanprint)).

## Needs

Nothing: no CUPS, SANE or avahi. CUPS queues and SANE's `scanimage` are used where present.
`notify-send` and `xdg-utils` are recommended.

## Build

```sh
cargo build --release -p lite-scanprint
cargo test -p lite-scanprint-core --features sim -p lite-scanprint
scripts/package.sh lite-scanprint
```

**Never test on a real device.** `core/src/sim.rs` is an IPP printer, an eSCL
scanner and an mDNS responder on localhost.

```sh
cargo run -p lite-scanprint-core --features sim --example simulator -- raster
```

The example prints the environment (`LITE_MDNS_ADDR`, `LITE_CUPS_SOCKET`,
`LITE_SCANIMAGE`) with which the app sees only the simulator. For window tests run
both inside `unshare -rn`, where there is no other network at all.

See [docs/apps.md](../../docs/apps.md#lite-scanprint). Ported from LiteAura's `scanprint`
plugin: see PORTING.md. Licensed under GPL-3.0, like LiteAura.
