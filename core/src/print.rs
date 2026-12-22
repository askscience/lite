//! Printing from any Lite app: hand a file to Scan & Print, which opens its
//! print dialog. Nothing prints until the user presses Print there.
//!
//! ```ignore
//! if print::available() {                    // show the Print action only then
//!     print::file(&path);                    // a PDF, a picture or a text file
//!     print::bytes("Report.pdf", &pdf)?;     // or a document not saved yet
//! }
//! ```

use std::io;
use std::path::{Path, PathBuf};

/// The app that prints.
pub const APP: &str = "lite-scanprint";

/// Whether Scan & Print is installed (on `PATH`), looked up once: a toolbar
/// may ask on every paint.
pub fn available() -> bool {
    static YES: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *YES.get_or_init(|| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(APP).is_file())))
}

/// Opens the print dialog for a file.
pub fn file(path: &Path) {
    crate::bus::send_or_start(APP, &format!("print {}", path.display()));
}

/// Where documents wait for the dialog: in the session's own memory, gone at
/// the latest when it ends. Scan & Print deletes each once it has read it.
pub fn spool_dir() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| crate::paths::data_dir("print"));
    base.join("lite/print")
}

/// Opens the print dialog for a document held in memory; `name` is what the
/// dialog and the job are called ("Report.pdf").
pub fn bytes(name: &str, data: &[u8]) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    let name: String = name.chars().map(|c| if c == '/' || c.is_control() { '_' } else { c }).collect();
    // A folder of its own each time: two documents of one name can wait.
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = spool_dir().join(format!("{}-{nanos}", std::process::id()));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    let path = dir.join(if name.trim_matches('.').is_empty() { "Document" } else { &name });
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
    io::Write::write_all(&mut f, data)?;
    drop(f);
    file(&path);
    Ok(())
}

/// Deletes a waiting document that was read; other files are left alone.
pub fn done(path: &Path) {
    if path.starts_with(spool_dir()) {
        let _ = std::fs::remove_file(path);
        if let Some(d) = path.parent() {
            let _ = std::fs::remove_dir(d);
        }
    }
}
