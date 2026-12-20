//! lite-files: File browser: browse, preview and manage your home folders
//!
//! Set up by scripts/port-plugin.py; the interface is written with lite-ui.

use lite_compat::Db;
use lite_files_core::MIGRATIONS;
use lite_ui::app::{self, App, Cx, Id, WindowSpec};
use lite_ui::{i18n, Canvas};

/// The one user of a Lite desktop, where LiteAura's code takes a user id.
#[allow(dead_code)]
const USER: &str = "local";

struct Main {
    /// Opened and migrated at start; the window that reads it is still to come.
    _db: Db,
}

impl App for Main {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        cv.fill(lite_ui::theme::current().color("palette.panel"));
    }
}

fn main() {
    lite_core::theme::init();
    i18n::load("lite-files", include_str!("../i18n/en.json"));
    let path = lite_core::paths::data_dir("files").join("files.db");
    let db = Db::open_file(&path).unwrap_or_else(|e| {
        eprintln!("lite-files: {}: {e}", path.display());
        std::process::exit(1);
    });
    if let Err(e) = db.migrate(MIGRATIONS) {
        eprintln!("lite-files: migrations: {e}");
    }
    app::run("lite-files", |cx: &mut Cx<Main>| {
        cx.open_window(WindowSpec { app_id: "lite-files", title: "Files".to_string(), size: (420, 560), min_size: (300, 360) });
        Main { _db: db }
    });
}
