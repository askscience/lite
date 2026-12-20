//! Where apps keep their files.

use std::path::PathBuf;

/// The data folder of `app` (history, libraries, state):
/// `$XDG_DATA_HOME/lite/<app>`, else `~/.local/share/lite/<app>`. Not created here.
pub fn data_dir(app: &str) -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into())).join(".local/share")
    });
    base.join("lite").join(app)
}

/// Writes `data` to `path` through a temporary file and a rename, so a crash never
/// leaves half a file. Creates the folder.
pub fn write_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(tmp, path)
}
