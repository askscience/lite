//! `terminal_exec`: the assistant's commands, in a shell of their own.
//!
//! LiteAura's tool (`tool.rs`) without its async host: the command is typed
//! into a persistent shell the tool owns (never one of the window's), and
//! output is collected until the shell has been quiet for a moment, or
//! [`MAX_WAIT`] passes and the command is left running. The shell lives as
//! long as the MCP server; its working directory is remembered in a file, so
//! the next server's shell starts where the last one was.

use std::collections::VecDeque;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::pty::{Pty, Spawn};

/// Output counts as complete once the shell has been quiet this long.
pub const QUIET: Duration = Duration::from_millis(400);
/// Longest a single call waits before reporting back with what it has.
pub const MAX_WAIT: Duration = Duration::from_secs(10);
/// When the echo of the typed command is not visible (readline redrew a long
/// line, or the shell runs with echo off), any bytes count as output after
/// this grace period.
const ECHO_GRACE: Duration = Duration::from_millis(300);
/// Cap on the cleaned output returned to the model.
pub const MAX_OUTPUT_CHARS: usize = 16_000;
/// Only the start of the capture can hold the command echo.
const ECHO_WINDOW: usize = 8 * 1024;
const CAPTURE_HEAD_BYTES: usize = 32 * 1024;
const CAPTURE_TAIL_BYTES: usize = 1024 * 1024;

/// What a run gives back.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub command: String,
    pub output: String,
    pub timed_out: bool,
}

/// Variables never handed to the assistant's shell: secrets the desktop's
/// environment may carry.
fn secret(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    ["_KEY", "_TOKEN", "_SECRET", "_PASSWORD", "_PASSWD"].iter().any(|s| n.ends_with(s)) || n.contains("SECRET")
}

/// The assistant's shell.
pub struct AgentShell {
    pty: Pty,
    /// Where the working directory is remembered.
    state: Option<PathBuf>,
}

impl AgentShell {
    /// A plain login shell (no integration marks), 200 columns wide so lines
    /// rarely wrap, starting in the directory the last one ended in.
    pub fn start(state: Option<PathBuf>) -> std::io::Result<AgentShell> {
        let mut s = Spawn::shell(200, 50);
        s.args.push("-l".into());
        // No pager or colours: the model reads plain text.
        for (k, v) in [("PAGER", "cat"), ("GIT_PAGER", "cat"), ("SYSTEMD_PAGER", ""), ("NO_COLOR", "1"), ("TERM", "dumb")] {
            s.env.retain(|(name, _)| name != k);
            s.env.push((k.into(), v.into()));
        }
        s.env_remove = std::env::vars_os().filter_map(|(k, _)| k.to_str().filter(|k| secret(k)).map(|_| k.clone())).collect();
        let home = std::env::var_os("HOME").map(PathBuf::from);
        s.cwd = state.as_deref().and_then(|p| std::fs::read_to_string(p).ok()).map(|d| PathBuf::from(d.trim())).filter(|d| d.is_dir()).or(home);
        let pty = Pty::spawn(&s)?;
        let mut me = AgentShell { pty, state };
        // Let the login scripts run, and drop what they print.
        let mut sink = CaptureBuffer::default();
        me.collect(&mut sink, Duration::from_millis(250), Duration::from_secs(3), |_, _| true);
        Ok(me)
    }

    pub fn alive(&mut self) -> bool {
        self.pty.try_exit().is_none()
    }

    /// Types `command` and Enter, then waits for its output.
    pub fn run(&mut self, command: &str) -> std::io::Result<Outcome> {
        let command = command.trim().to_string();
        let mut line = command.clone();
        line.push('\n');
        self.pty.write_all(line.as_bytes())?;
        let started = Instant::now();
        let mut buf = CaptureBuffer::default();
        let timed_out = !self.collect(&mut buf, QUIET, MAX_WAIT, |acc, _| has_real_output(acc, &command, started.elapsed()));
        let bytes = buf.finish();
        let output = truncate_middle(&clean_output(after_echo(&bytes, &command)), MAX_OUTPUT_CHARS);
        if let (Some(p), Some(dir)) = (&self.state, self.pty.cwd()) {
            if let Some(parent) = p.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(p, dir.to_string_lossy().as_bytes());
        }
        Ok(Outcome { command, output, timed_out })
    }

    /// Reads into `buf` until the shell has been quiet for `quiet` after
    /// output that `counts`, or `max` passes. Returns false on the timeout.
    fn collect(&mut self, buf: &mut CaptureBuffer, quiet: Duration, max: Duration, counts: impl Fn(&[u8], Duration) -> bool) -> bool {
        let started = Instant::now();
        let mut last: Option<Instant> = None;
        let mut chunk = [0u8; 8192];
        loop {
            let elapsed = started.elapsed();
            if elapsed >= max {
                return false;
            }
            let mut wait = max - elapsed;
            if let Some(t) = last {
                let left = quiet.saturating_sub(t.elapsed());
                if left.is_zero() {
                    return true;
                }
                wait = wait.min(left);
            }
            let mut p = libc::pollfd { fd: self.pty.fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one pollfd we own.
            unsafe { libc::poll(&mut p, 1, wait.as_millis().max(1) as i32) };
            loop {
                match self.pty.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        buf.append(&chunk[..n]);
                        if last.is_some() || counts(&buf.head, started.elapsed()) {
                            last = Some(Instant::now());
                        }
                    }
                    Err(_) => {
                        // The shell ended.
                        return true;
                    }
                }
            }
        }
    }
}

/// Keeps the command echo/start and the latest output without retaining an
/// unlimited stream while a verbose command runs for the full capture window.
#[derive(Default)]
pub struct CaptureBuffer {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    truncated: bool,
}

impl CaptureBuffer {
    pub fn append(&mut self, chunk: &[u8]) {
        let prefix = (CAPTURE_HEAD_BYTES - self.head.len()).min(chunk.len());
        self.head.extend_from_slice(&chunk[..prefix]);
        self.tail.extend(&chunk[prefix..]);
        if self.tail.len() > CAPTURE_TAIL_BYTES {
            let discard = self.tail.len() - CAPTURE_TAIL_BYTES;
            self.tail.drain(..discard);
            self.truncated = true;
        }
    }

    pub fn finish(mut self) -> Vec<u8> {
        if self.truncated {
            self.head.extend_from_slice(b"\n... [output truncated] ...\n");
        }
        self.head.extend(self.tail);
        self.head
    }
}

/// Where the shell's echo of the typed command ends, if it is visible.
fn echo_end(acc: &[u8], command: &str) -> Option<usize> {
    let needle = command.as_bytes();
    if needle.is_empty() {
        return None;
    }
    let window = &acc[..acc.len().min(ECHO_WINDOW)];
    if window.len() < needle.len() {
        return None;
    }
    window.windows(needle.len()).position(|w| w == needle).map(|pos| pos + needle.len())
}

/// True once the capture holds something past the shell's echo of the typed
/// command: the command's own output or the next prompt.
fn has_real_output(acc: &[u8], command: &str, since_write: Duration) -> bool {
    if acc.is_empty() {
        return false;
    }
    match echo_end(acc, command) {
        Some(end) => acc[end..].iter().any(|b| !b.is_ascii_whitespace()),
        None => since_write >= ECHO_GRACE,
    }
}

/// Everything after the echo of the typed command.
fn after_echo<'a>(acc: &'a [u8], command: &str) -> &'a [u8] {
    match echo_end(acc, command) {
        Some(end) => &acc[end..],
        None => acc,
    }
}

/// Raw PTY bytes as text for the model: lossy UTF-8, escape sequences
/// removed, CRLF normalised, control characters dropped.
pub fn clean_output(bytes: &[u8]) -> String {
    let raw = String::from_utf8_lossy(bytes);
    let stripped = strip_ansi(&raw);
    let mut out = String::with_capacity(stripped.len());
    let mut chars = stripped.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    out.push('\n');
                }
            }
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.trim().to_string()
}

/// Removes ANSI/VT control sequences (CSI, OSC, DCS, two-char escapes).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            Some('[') => {
                chars.next();
                for c in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&c) {
                        break;
                    }
                }
            }
            Some(']') | Some('P') | Some('^') | Some('_') => {
                chars.next();
                for c in chars.by_ref() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' {
                        if chars.peek() == Some(&'\\') {
                            chars.next();
                        }
                        break;
                    }
                }
            }
            _ => {
                if matches!(chars.peek(), Some(c) if ('\u{20}'..='\u{2f}').contains(c)) {
                    for c in chars.by_ref() {
                        if ('\u{30}'..='\u{7e}').contains(&c) {
                            break;
                        }
                    }
                } else {
                    chars.next();
                }
            }
        }
    }
    out
}

/// Keeps the head and the tail when the text is longer than `max` chars:
/// results usually start at the top, errors at the bottom.
pub fn truncate_middle(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let half = max / 2;
    let head: String = text.chars().take(half).collect();
    let tail: String = text.chars().skip(count - half).collect();
    format!("{head}\n… [output truncated] …\n{tail}")
}

/// What a shell printed after the Command widget typed `command`, as the
/// widget shows it (LiteAura's `runOutputText`): escapes and control
/// characters removed, a carriage return keeps what was written last on its
/// line, the echoed command line and the returning prompt dropped, the last
/// `max_lines` lines (at most `max_chars` characters).
pub fn run_output_text(raw: &[u8], command: &str, max_lines: usize, max_chars: usize) -> String {
    let stripped = strip_ansi(&String::from_utf8_lossy(raw));
    let mut clean = String::with_capacity(stripped.len());
    let mut chars = stripped.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            while chars.peek() == Some(&'\r') {
                chars.next();
            }
            if chars.peek() == Some(&'\n') {
                continue;
            }
            clean.push('\r');
        } else if c == '\n' || c == '\t' || !c.is_control() {
            clean.push(c);
        }
    }
    let mut lines: Vec<String> = clean.split('\n').map(|l| l.split('\r').rfind(|s| !s.is_empty()).unwrap_or("").to_string()).collect();
    let cmd = command.trim();
    if !cmd.is_empty() {
        if let Some(at) = lines.iter().position(|l| l.contains(cmd)) {
            lines.drain(..=at);
        }
    }
    let ends_newline = clean.trim_end_matches([' ', '\t']).ends_with('\n');
    if !ends_newline && !lines.is_empty() {
        lines.pop();
    }
    while lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    let from = lines.len().saturating_sub(max_lines.max(1));
    let mut text = lines[from..].iter().map(|l| l.trim_end()).collect::<Vec<_>>().join("\n");
    let n = text.chars().count();
    if n > max_chars {
        text = text.chars().skip(n - max_chars).collect();
    }
    text
}

/// Where the assistant's shell remembers its working directory.
pub fn state_file(data_dir: &Path) -> PathBuf {
    data_dir.join("agent-cwd")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_end_finds_the_command() {
        let acc = b"Last login: today\r\nalice@box:~$ ls\r\n";
        assert_eq!(echo_end(acc, "ls"), Some(acc.len() - "\r\n".len()));
        assert_eq!(echo_end(acc, "top"), None);
    }

    #[test]
    fn after_echo_drops_the_banner_and_echo() {
        let acc = b"Last login: today\r\nalice@box:~$ ls\r\nfile1  file2\r\nalice@box:~$ ";
        let tail = String::from_utf8(after_echo(acc, "ls").to_vec()).expect("utf8");
        assert_eq!(tail, "\r\nfile1  file2\r\nalice@box:~$ ");
    }

    #[test]
    fn echo_alone_is_not_real_output() {
        assert!(!has_real_output(b"alice@box:~$ ls\r\n", "ls", Duration::from_millis(10)));
        assert!(has_real_output(b"alice@box:~$ ls\r\nfile1\r\n", "ls", Duration::from_millis(10)));
        assert!(!has_real_output(b"partial", "a-much-longer-command", Duration::from_millis(50)));
        assert!(has_real_output(b"partial", "a-much-longer-command", ECHO_GRACE));
    }

    #[test]
    fn strips_escapes_and_cleans() {
        let input = "\u{1b}[31mred\u{1b}[0m \u{1b}]0;title\u{7}plain\u{1b}(B";
        assert_eq!(strip_ansi(input), "red plain");
        assert_eq!(clean_output(b"\r\nfile1\r\nfile2\x07\r\n"), "file1\nfile2");
        assert_eq!(clean_output(b"progress\rdone"), "progress\ndone");
    }

    #[test]
    fn truncates_in_the_middle() {
        let s: String = "a".repeat(MAX_OUTPUT_CHARS + 500);
        let t = truncate_middle(&s, MAX_OUTPUT_CHARS);
        assert!(t.len() < s.len() && t.starts_with("aaaa") && t.ends_with("aaaa"));
        assert!(t.contains("[output truncated]"));
    }

    #[test]
    fn capture_stays_bounded() {
        let mut output = CaptureBuffer::default();
        output.append(b"command echo\n");
        for _ in 0..2000 {
            output.append(&[b'x'; 8192]);
        }
        output.append(b"final diagnostic");
        let bytes = output.finish();
        assert!(bytes.len() < 2 * 1024 * 1024);
        assert!(bytes.starts_with(b"command echo\n") && bytes.ends_with(b"final diagnostic"));
    }

    #[test]
    fn widget_output_text() {
        let raw = b"\x1b]133;A\x07$ ls -1\r\na\r\nb\r\n\x1b[1m$ \x1b[0m";
        assert_eq!(run_output_text(raw, "ls -1", 40, 4000), "a\nb");
        let raw = b"$ df\r\n10%\rdone\r\n$ ";
        assert_eq!(run_output_text(raw, "df", 40, 4000), "done");
        let many: String = (0..50).map(|i| format!("line{i}\r\n")).collect();
        let out = run_output_text(format!("$ x\r\n{many}$ ").as_bytes(), "x", 3, 4000);
        assert_eq!(out, "line47\nline48\nline49");
    }

    #[test]
    fn secrets_stay_out() {
        assert!(secret("OPENAI_API_KEY"));
        assert!(secret("github_token"));
        assert!(!secret("PATH"));
        assert!(!secret("KEYBOARD"));
    }

    /// End to end through a real PTY: start the shell, type `echo`, read it back.
    #[test]
    fn runs_a_command_in_an_agent_shell() {
        let dir = std::env::temp_dir().join(format!("lite-terminal-exec-{}", std::process::id()));
        let mut sh = AgentShell::start(Some(state_file(&dir))).expect("shell");
        let out = sh.run("echo lite-terminal-exec-ok").expect("run");
        assert!(out.output.contains("lite-terminal-exec-ok"), "{out:?}");
        assert!(!out.timed_out);
        let out = sh.run(&format!("cd {}", dir.display())).expect("cd");
        assert!(!out.timed_out);
        assert_eq!(std::fs::read_to_string(state_file(&dir)).unwrap().trim(), dir.to_string_lossy());
        let _ = std::fs::remove_dir_all(dir);
    }
}
