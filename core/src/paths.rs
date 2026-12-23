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

/// Where lite-clock leaves its next alarm for the clock's menu: the time (epoch, ms),
/// a space and the label. No file: no alarm.
pub fn next_alarm_file() -> PathBuf {
    data_dir("clock").join("next-alarm")
}

/// The next alarm after `now` (epoch, ms).
pub fn next_alarm(now: i64) -> Option<(i64, String)> {
    let text = std::fs::read_to_string(next_alarm_file()).ok()?;
    let (at, label) = text.trim_end().split_once(' ').unwrap_or((text.trim_end(), ""));
    Some((at.parse().ok().filter(|t| *t > now)?, label.to_string()))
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
