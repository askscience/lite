//! Files in the user's home for the import/export tools: the same rule as
//! Files and Mail (the real OS home with Linux-user binding, otherwise the
//! account's virtual `~/.shiny/home/<id>`); nothing may leave it.

use std::path::{Component, Path, PathBuf};

use lite_compat::errors::AppError;
use lite_compat::util::sanitize_user;

pub fn home_for(user_id: &str, os_home: Option<&str>) -> PathBuf {
    match os_home.map(str::trim).filter(|h| !h.is_empty()) {
        Some(home) => PathBuf::from(home),
        None => std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".shiny").join("home").join(sanitize_user(user_id)),
    }
}

fn relative(path: &str) -> Result<&str, AppError> {
    let rel = path.trim().trim_start_matches("~/").trim_start_matches('/');
    if rel.is_empty() || Path::new(rel).components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(AppError::BadRequest(format!("path must be inside the home: {path}")));
    }
    Ok(rel)
}

/// Read a home file (home-relative path, or absolute inside the home).
pub fn read(home: &Path, path: &str, max: u64) -> Result<Vec<u8>, AppError> {
    let candidate = if Path::new(path.trim()).is_absolute() { PathBuf::from(path.trim()) } else { home.join(relative(path)?) };
    let home_real = home.canonicalize().map_err(|_| AppError::BadRequest("the home folder is not available".into()))?;
    let real = candidate.canonicalize().map_err(|_| AppError::NotFound(format!("file not found: {path}")))?;
    if !real.starts_with(&home_real) || !real.is_file() {
        return Err(AppError::BadRequest(format!("not a file in the home: {path}")));
    }
    if real.metadata().map(|m| m.len()).unwrap_or(0) > max {
        return Err(AppError::BadRequest(format!("file is too large: {path}")));
    }
    std::fs::read(&real).map_err(|e| AppError::BadRequest(format!("could not read {path}: {e}")))
}

/// Write a file at a home-relative path (folders created); an existing file
/// is not overwritten: " (1)", " (2)"… is added. Returns the relative path.
pub fn write(home: &Path, path: &str, bytes: &[u8]) -> Result<String, AppError> {
    let rel = relative(path)?;
    let target = home.join(rel);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| AppError::BadRequest(format!("could not create the folder: {e}")))?;
        let home_real = home.canonicalize().map_err(|_| AppError::BadRequest("the home folder is not available".into()))?;
        if !parent.canonicalize().map(|p| p.starts_with(&home_real)).unwrap_or(false) {
            return Err(AppError::BadRequest(format!("path must be inside the home: {path}")));
        }
    }
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "contacts.vcf".into());
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    let dir = target.parent().map(Path::to_path_buf).unwrap_or_else(|| home.to_path_buf());
    let mut candidate = target.clone();
    let mut n = 1;
    while candidate.exists() {
        candidate = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    std::fs::write(&candidate, bytes).map_err(|e| AppError::BadRequest(format!("could not save the file: {e}")))?;
    Ok(candidate.strip_prefix(home).unwrap_or(&candidate).to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_in_the_home() {
        let home = std::env::temp_dir().join(format!("contacts-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let p = write(&home, "Documents/a.vcf", b"x").unwrap();
        assert_eq!(p, "Documents/a.vcf");
        assert_eq!(write(&home, "Documents/a.vcf", b"y").unwrap(), "Documents/a (1).vcf");
        assert_eq!(read(&home, "~/Documents/a.vcf", 10).unwrap(), b"x");
        assert!(read(&home, "../etc/passwd", 10).is_err());
        assert!(read(&home, "/etc/passwd", 10_000).is_err());
        assert!(write(&home, "../x.vcf", b"x").is_err());
        let _ = std::fs::remove_dir_all(&home);
    }
}
