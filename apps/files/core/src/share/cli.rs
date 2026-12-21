//! Uploads through `gokapi-cli`.
//!
//! `gokapi-cli upload` handles chunking and resumable transfer; `--json`
//! makes it print the resulting `FileApiOutput` on stdout. Folders go through
//! `upload-dir`, which zips them into [`super::tmp_dir`] first. Only long flag
//! names are used except `-x` (the v1.1.x CLI has no long form for it).
//!
//! [`upload`] blocks until the CLI is done (the window runs it on a worker
//! thread) and reports progress as the bytes the CLI has written so far
//! (`wchar` in `/proc/<pid>/io`: for a file, what it sent to the server).

use std::ffi::OsString;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::rest::GokapiFile;
use super::store::Share;

/// Cap on captured CLI output (it prints one JSON object).
const MAX_OUTPUT: u64 = 1024 * 1024;
/// Upper bounds for the share options (Gokapi itself accepts any int).
pub const MAX_EXPIRY_DAYS: u32 = 3650;
pub const MAX_DOWNLOADS: u32 = 100_000;
pub const MAX_PASSWORD: usize = 256;

#[derive(Debug, Clone, Default)]
pub struct UploadRequest {
    pub abs_path: PathBuf,
    /// Home-relative path, as stored and shown.
    pub rel_path: String,
    pub is_dir: bool,
    /// 0 = no time limit.
    pub expiry_days: u32,
    /// 0 = unlimited.
    pub max_downloads: u32,
    pub password: Option<String>,
    /// Sender name and note shown on the download page (`theme.rs`).
    pub from: String,
    pub message: String,
    /// Encrypt locally; the key ends up after `#` in the link (`e2e.rs`).
    pub e2e: bool,
}

impl UploadRequest {
    /// LiteAura's checks on a share request.
    pub fn validate(&self) -> Result<(), String> {
        if self.rel_path.trim().is_empty() {
            return Err("the home folder itself cannot be shared".into());
        }
        if self.expiry_days > MAX_EXPIRY_DAYS || self.max_downloads > MAX_DOWNLOADS {
            return Err("expiry or download limit out of range".into());
        }
        if self.password.as_deref().is_some_and(|p| p.len() > MAX_PASSWORD) {
            return Err("password too long".into());
        }
        Ok(())
    }
}

/// Arguments for one upload (without the binary).
pub fn build_args(config: &Path, req: &UploadRequest, tmp: &Path) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    if req.is_dir {
        a.push("upload-dir".into());
        a.push("--directory".into());
        a.push(req.abs_path.clone().into());
        a.push("--tempfolder".into());
        a.push(tmp.into());
    } else {
        a.push("upload".into());
        a.push("--file".into());
        a.push(req.abs_path.clone().into());
    }
    a.push("--configuration".into());
    a.push(config.into());
    a.push("--json".into());
    if !req.e2e {
        a.push("-x".into());
    }
    if req.expiry_days > 0 {
        a.push("--expiry-days".into());
        a.push(req.expiry_days.to_string().into());
    }
    if req.max_downloads > 0 {
        a.push("--expiry-downloads".into());
        a.push(req.max_downloads.to_string().into());
    }
    if let Some(pw) = req.password.as_deref().filter(|p| !p.is_empty()) {
        a.push("--password".into());
        a.push(pw.into());
    }
    a
}

/// The CLI's JSON result: the last stdout line that parses as an object.
/// Anything else it printed is an error message.
pub fn parse_output(stdout: &str) -> Result<GokapiFile, String> {
    stdout
        .lines()
        .rev()
        .map(str::trim)
        .filter(|l| l.starts_with('{'))
        .find_map(|l| serde_json::from_str::<GokapiFile>(l).ok())
        .filter(|f| !f.id.is_empty() && !f.url_download.is_empty())
        .ok_or_else(|| {
            let msg: Vec<&str> = stdout.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            if msg.is_empty() {
                "gokapi-cli returned no result".to_string()
            } else {
                msg.join(" ")
            }
        })
}

/// Bytes process `pid` has written so far (`wchar` of `/proc/<pid>/io`).
pub fn written_bytes(pid: u32) -> Option<u64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/io")).ok()?;
    s.lines().find_map(|l| l.strip_prefix("wchar:")).and_then(|v| v.trim().parse().ok())
}

fn reader(src: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = src {
            let _ = s.take(MAX_OUTPUT).read_to_end(&mut buf);
        }
        buf
    })
}

/// Run one upload to its end. `progress` gets the bytes written so far, about
/// four times a second. The CLI dies with the calling process.
pub fn upload(bin: &Path, config: &Path, tmp: &Path, req: &UploadRequest, progress: &mut dyn FnMut(u64)) -> Result<GokapiFile, String> {
    if req.is_dir {
        std::fs::create_dir_all(tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    }
    let mut cmd = Command::new(bin);
    cmd.args(build_args(config, req, tmp)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    // If the window goes away mid-upload, the CLI goes with it instead of
    // finishing a share nobody records.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { "gokapi-cli is not installed".to_string() } else { format!("gokapi-cli: {e}") })?;
    let pid = child.id();
    let out = reader(child.stdout.take());
    let err = reader(child.stderr.take());
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if let Some(n) = written_bytes(pid) {
                    progress(n);
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            Err(e) => return Err(format!("gokapi-cli: {e}")),
        }
    };
    let stdout = String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned();
    match parse_output(&stdout) {
        Ok(f) if status.success() => Ok(f),
        Ok(_) => Err(format!("gokapi-cli failed ({status})")),
        Err(msg) => {
            let e = stderr.trim();
            Err(if e.is_empty() { msg } else { format!("{msg} {e}") })
        }
    }
}

/// The record of a finished upload.
pub fn share_of(file: &GokapiFile, req: &UploadRequest) -> Share {
    Share {
        id: file.id.clone(),
        path: req.rel_path.clone(),
        name: file.name.clone(),
        url: file.url_download.clone(),
        size_bytes: file.size_bytes,
        expires_at: if file.unlimited_time { 0 } else { file.expire_at },
        max_downloads: req.max_downloads as i64,
        has_password: file.is_password_protected,
        created_at: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(is_dir: bool) -> UploadRequest {
        UploadRequest {
            abs_path: PathBuf::from("/home/u/Documents/a b.txt"),
            rel_path: "Documents/a b.txt".into(),
            is_dir,
            expiry_days: 7,
            max_downloads: 0,
            password: Some("pw".into()),
            ..UploadRequest::default()
        }
    }

    fn strs(v: Vec<OsString>) -> Vec<String> {
        v.into_iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn file_upload_args() {
        let a = strs(build_args(Path::new("/c.json"), &req(false), Path::new("/t")));
        assert_eq!(a, ["upload", "--file", "/home/u/Documents/a b.txt", "--configuration", "/c.json", "--json", "-x", "--expiry-days", "7", "--password", "pw"]);
    }

    #[test]
    fn folder_upload_args_and_unlimited_omits_flags() {
        let mut r = req(true);
        r.expiry_days = 0;
        r.password = None;
        r.max_downloads = 5;
        let a = strs(build_args(Path::new("/c.json"), &r, Path::new("/t")));
        assert_eq!(&a[..5], ["upload-dir", "--directory", "/home/u/Documents/a b.txt", "--tempfolder", "/t"]);
        assert!(!a.contains(&"--expiry-days".to_string()));
        assert!(!a.contains(&"--password".to_string()));
        assert!(a.ends_with(&["--expiry-downloads".to_string(), "5".to_string()]));
    }

    #[test]
    fn e2e_upload_drops_disable_flag() {
        let mut r = req(false);
        r.e2e = true;
        let a = strs(build_args(Path::new("/c.json"), &r, Path::new("/t")));
        assert!(!a.contains(&"-x".to_string()));
        assert!(a.contains(&"--json".to_string()));
    }

    #[test]
    fn parses_json_line_and_reports_errors() {
        let ok = "Compressing...\n{\"Id\":\"x1\",\"Name\":\"a\",\"UrlDownload\":\"https://h/d?id=x1\"}\n";
        assert_eq!(parse_output(ok).unwrap().id, "x1");
        let err = parse_output("ERROR: Unauthorised API key.\n").unwrap_err();
        assert!(err.contains("Unauthorised"));
        assert_eq!(parse_output("").unwrap_err(), "gokapi-cli returned no result");
    }

    #[test]
    fn validates_like_liteaura() {
        assert!(req(false).validate().is_ok());
        let mut r = req(false);
        r.rel_path = String::new();
        assert!(r.validate().is_err());
        let mut r = req(false);
        r.max_downloads = MAX_DOWNLOADS + 1;
        assert!(r.validate().is_err());
        let mut r = req(false);
        r.password = Some("x".repeat(MAX_PASSWORD + 1));
        assert!(r.validate().is_err());
    }

    #[test]
    fn runs_a_fake_cli_and_reports_progress() {
        let dir = std::env::temp_dir().join(format!("lite-gokapi-cli-{}", super::super::random_alnum(8)));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("gokapi-cli");
        std::fs::write(&bin, "#!/bin/sh\nhead -c 200000 /dev/zero > /dev/null\nsleep 0.6\necho '{\"Id\":\"f1\",\"Name\":\"a.txt\",\"UrlDownload\":\"http://h/d?id=f1\",\"UnlimitedTime\":true,\"IsPasswordProtected\":true}'\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut seen = 0;
        let f = upload(&bin, Path::new("/c.json"), &dir, &req(false), &mut |_| seen += 1).unwrap();
        assert_eq!(f.id, "f1");
        assert!(seen >= 1);
        let s = share_of(&f, &req(false));
        assert_eq!((s.expires_at, s.has_password, s.path.as_str()), (0, true, "Documents/a b.txt"));
        std::fs::write(&bin, "#!/bin/sh\necho 'ERROR: nope'\nexit 1\n").unwrap();
        assert!(upload(&bin, Path::new("/c.json"), &dir, &req(false), &mut |_| {}).unwrap_err().contains("nope"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
