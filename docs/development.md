# Writing a new app

An Lite app is a binary crate in `apps/` that depends on `lite-ui` (and on
`lite-core` if it needs shell settings, apps, status or panels).

## A new app

1. Create the crate:

   ```toml
   # apps/clock/Cargo.toml
   [package]
   name = "lite-clock"
   version = "0.1.0"
   edition = "2021"
   description = "..."
   license = "GPL-3.0-only"

   [[bin]]
   name = "lite-clock"
   path = "src/main.rs"

   [dependencies]
   lite-ui = { path = "../../ui", version = "0.1.0" }
   lite-core = { path = "../../core", version = "0.1.0" }
   ```

2. Add `"apps/clock"` to `members` in the root `Cargo.toml`.
3. Add its name to `lite_core::bus` if other apps will message it.
4. Write `src/main.rs` with `App` and `app::run` (see [lite-ui.md](lite-ui.md) and
   `ui/examples/hello.rs`).
5. Put its desktop entry and SVG icon, if it has any, in `apps/clock/data/`.
6. Add a `README.md` (the package ships it) and a section in [apps.md](apps.md).
7. If AI clients should use it, give it an MCP server: `src/mcp.rs` with its
   tools, the `--mcp` hook first in `main()`, `X-Lite-MCP=--mcp` in the desktop
   entry and a `tests/mcp.rs` ([mcp.md](mcp.md)).
8. Add `lite-clock &` to the shell start command in `session/sway-config`, and the name to `APPS` in
   `scripts/package.sh`.

## A new panel

Panels (launcher, quick, power, settings) follow one shape. Copy
`apps/power/src/main.rs`, the smallest, and change the view:

```rust
struct View { text: Text, hits: Vec<(R, Hit)>, panel: Option<R>, fx: Fades<Hit> }

impl View {
    fn paint(&mut self, cv: &mut Canvas) { /* card, rows, push hit rects */ }
}

struct MyPanel { ov: Overlay, v: View, fx_running: bool }

impl App for MyPanel {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        let v = &mut self.v;
        self.ov.paint(cv, |cv| v.paint(cv));      // the overlay adds backdrop and fades
    }
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {
        match msg {
            "open" => self.ov.open(cx),
            "close" => self.ov.close(cx),
            "toggle" if self.ov.is_open() => self.ov.close(cx),
            "toggle" => self.ov.open(cx),
            _ => {}
        }
    }
    fn tick(&mut self, cx: &mut Cx<Self>) {
        self.ov.tick(cx);
        let running = self.v.fx.running();
        self.fx_running = !running.is_empty();
        // mark_area the hit rects of `running`
    }
    fn animating(&self, id: Id) -> bool {
        self.ov.is(id) && (self.ov.animating() || self.fx_running)
    }
}

fn main() {
    let start_open = bus::panel_command_line("lite-mypanel");
    app::run("lite-mypanel", |cx: &mut Cx<MyPanel>| {
        let mut p = MyPanel { ov: Overlay::new("lite-mypanel", rgba(0, 0, 0, 0.18)), /* ... */ };
        if start_open { p.ov.open(cx); }
        p
    });
}
```

To make it one of the panels that close each other, add its name to
`bus::PANELS`. To give it a bar button, add a `Button` in `apps/bar`.

Rules the existing panels keep:

- The panel's card starts 6 px below the overlay's top edge (the overlay itself
  starts below the bar).
- Hover fades go through `Fades`, and only the hovered rects are marked, never the
  whole panel.
- A click outside the card closes; Esc closes.
- Settings that other apps read are saved through `lite_core::Settings`, then
  `bus::settings_changed()`.

## Style of the code

- Logic in Rust, small functions, one job per app.
- Strings the user sees go through `lite_ui::i18n`: English in `apps/<app>/i18n/en.json`
  (built in), the other languages next to it; keys are `lite.<app>.<name>` for shell
  apps and `plugin.<name>.*` for ported ones. `scripts/i18n-fill.py` fills missing
  keys from LiteAura's catalogs where the English text is the same.
- Colors through `lite_core::theme` or `lite_ui::Theme` where possible (see
  [theming.md](theming.md)).
- Before committing: `cargo clippy --workspace`, `cargo test --workspace`.

## Work branches

A branch called `work/<topic>` is built and tested on GitHub at every push
(`.github/workflows/check.yml`); nothing is published. `scripts/ci-changed.py`
compares it with where it left master and picks:
Crates with C++ inside (`lite-mail-page` and what uses it) are tested on glibc: the check's
Ubuntu has no C++ compiler for musl. Their packages are built in Alpine like the others.

- the crates with changed files, new crates included, and every crate that
  depends on one of them: their programs are built (static, for any x86-64
  processor) and their tests run;
- `lite-browser` (Debian's Qt), the games and SwayFX only when the push itself
  touches `apps/browser` or `packaging/browser`, the games' folders,
  `packaging/swayfx`.

A commit message can ask for more: `[build: lite-files lite-pdf]` names crates,
`[build: lite-browser]`, `[build: games]` and `[build: swayfx]` those jobs,
`[build: all]` the whole workspace. `[build: qwen-tts]` builds the engine of
Qwen3-TTS, which nothing else asks for
([voice/README.md](../voice/README.md#building-qwen3-ttss-engine)). `[tests: lite-word lite-calc]` keeps the test
programs of these crates, for tests on files that stay out of the repository
(`scripts/office-corpus.py --exe`). `[symbols: lite-dock]` puts these programs with their
symbols in `lite-test-bin/symbols`, for a profile. The last commit of a push counts.

`[readers]` tries files of Word, Calc and Impress in other programs
(`scripts/office-readers.py`): the apps write new files, edit and convert those of
python-docx, openpyxl, python-pptx, LibreOffice and a sample of the test files of Apache POI
and the ODF Toolkit, downloaded for the run. LibreOffice reads every one and the job names
those it refuses and any sheet, slide, text, formula, picture, chart or note that is in the
original and not there; `scripts/ooxml-check` holds the `.docx`, `.xlsx` and `.pptx` against
Office's own schemas. `[readers: 51500043133]` takes the programs of that run and builds
nothing, `[each: 60]` takes more files of each kind (25). The report is in the run's summary
and in the artifact `office-readers`.

A push cancels the branch's build in progress: collect corrections and push them together,
name the crates at work, and keep `[build: all]` for the last commit before a release.

| Artifact | Holds |
|---|---|
| `lite-bin` | the programs as they are published, and `COMMIT` with the commit they are from; `lib/` is the shared lite-ui they load (`/usr/lib/lite`), `examples/` and `test/` what the headless tests use |
| `lite-symbols` | the programs of `[symbols: lite-dock]`, not stripped |
| `lite-tests` | the test programs a message asked for, as `<crate>-test` |
| `browser-deb` | `lite-browser` for Debian 13, as its archive |
| `games-glibc`, `games-shots` | the games for glibc, as their archives; pictures of `scripts/games-test.py` |
| `qwen-tts-gnu`, `qwen-tts-musl` | Qwen3-TTS's engine with its SHA-256, kept thirty days |
| `swayfx-deb`, `swayfx-rpm`, `swayfx-apk` | SwayFX |
| `lite-sync-server-packages` | the server's .deb, .rpm and .apk, unsigned, each installed and started in its distribution; when it changed |

The programs are built beside the crates' tests, once: the headless tests, the lock
screen's packages and the publication ([packaging.md](packaging.md)) all take these.
`scripts/shell-test.py --bin DIR` and `scripts/lock-test.py --bin DIR` run a build's
panels and lock screen in a private headless sway, with a home, buses, sound server and
lights of their own, and leave a picture of each. The two helpers they need
(`clickbot`, `typebot`) and the lock screen's test build are in `lite-test-bin`.
`scripts/widget-shot.py --bin DIR --out DIR` takes a picture of every desktop widget at every
size and `scripts/widget-add-test.py` goes through the list of widgets
([widgets.md](widgets.md#the-look)).
`scripts/sync-test.py --bin DIR` runs lite-sync as three computers with a folder each,
with Settings beside it ([sync.md](sync.md#tests)). Artifacts are kept three days. To fetch one:

```sh
id=$(gh api "repos/askscience/lite/actions/artifacts?name=lite-bin&per_page=50" \
    --jq '[.artifacts[] | select(.workflow_run.head_branch == "work/<topic>")][0].id')
d=$(mktemp -d -p ~/.cache) && gh api "repos/askscience/lite/actions/artifacts/$id/zip" > "$d/a.zip" &&
    python3 -I -m zipfile -e "$d/a.zip" "$d/bin" && chmod +x "$d"/bin/lite-*
```
