//! One pane: a shell on a PTY and the terminal it draws into.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use lite_terminal_core::exec;
use lite_terminal_core::integration;
use lite_terminal_core::pty::{Pty, Spawn};
use lite_terminal_core::term::select::{Match, Query, Selection};
use lite_terminal_core::term::Term;
use lite_ui::R;

/// Bytes read from a PTY in one go before the window gets a turn: a flood
/// (`yes`, `cat` of a big file) is parsed in slices so keys and frames still
/// come through.
pub const READ_BUDGET: usize = 128 * 1024;
/// And at most this long: on a slow machine a slice of short lines (`yes`)
/// takes far longer to scroll than one of long ones.
const READ_TIME: Duration = Duration::from_millis(8);
/// A program that starts a synchronized frame and never ends it is shown
/// anyway after this.
const SYNC_LIMIT: Duration = Duration::from_millis(200);

/// What a run from the Command widget printed, kept until the shell is quiet.
pub struct Run {
    pub command: String,
    pub bytes: Vec<u8>,
    pub started: Instant,
    pub last: Instant,
}

pub struct Pane {
    pub id: u32,
    pub pty: Option<Pty>,
    pub term: Term,
    /// The shell's exit code once it ended.
    pub exited: Option<i32>,
    /// Where it is drawn, in window coordinates.
    pub rect: R,
    pub last_output: Instant,
    /// Input the PTY did not take yet.
    pending: Vec<u8>,
    pub sel: Option<Selection>,
    pub matches: Vec<Match>,
    pub current: Option<usize>,
    /// Wheel movement not yet a whole line.
    pub scroll_acc: f32,
    pub run: Option<Run>,
    sync_since: Option<Instant>,
    /// A flood is read at most half the time: the program waits on a full
    /// PTY meanwhile, and the rest of the desktop gets the CPU.
    pub paused_until: Option<Instant>,
    pub shell: String,
}

impl Pane {
    /// Starts the user's shell (or `command`) in `cwd`.
    pub fn spawn(id: u32, cols: usize, rows: usize, history: usize, cwd: Option<PathBuf>, command: Option<&[String]>) -> std::io::Result<Pane> {
        let mut s = Spawn::shell(cols as u16, rows as u16);
        s.cwd = cwd.or_else(|| std::env::var_os("HOME").map(PathBuf::from));
        match command {
            Some(argv) if !argv.is_empty() => {
                s.program = argv[0].clone().into();
                s.args = argv[1..].iter().map(Into::into).collect();
            }
            _ => {
                let shell = s.program.to_string_lossy().into_owned();
                integration::configure(&mut s, &shell);
            }
        }
        let shell = s.program.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let pty = Pty::spawn(&s)?;
        Ok(Pane {
            id,
            pty: Some(pty),
            term: Term::new(cols, rows, history),
            exited: None,
            rect: (0.0, 0.0, 0.0, 0.0),
            last_output: Instant::now() - Duration::from_secs(10),
            pending: Vec::new(),
            sel: None,
            matches: Vec::new(),
            current: None,
            scroll_acc: 0.0,
            run: None,
            sync_since: None,
            paused_until: None,
            shell,
        })
    }

    /// Reads what the program wrote (up to [`READ_BUDGET`]) and applies it.
    /// Returns the terminal's [`events`]; `Err` once the shell has ended.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<u32, ()> {
        let Some(pty) = self.pty.as_mut() else { return Err(()) };
        let t0 = Instant::now();
        let mut total = 0;
        let (mut ended, mut drained) = (false, false);
        while total < READ_BUDGET && t0.elapsed() < READ_TIME {
            match pty.read(buf) {
                Ok(0) => {
                    drained = true;
                    break;
                }
                Ok(n) => {
                    total += n;
                    self.term.feed(&buf[..n]);
                    if let Some(run) = self.run.as_mut() {
                        if run.bytes.len() < 256 * 1024 {
                            run.bytes.extend_from_slice(&buf[..n]);
                        }
                        run.last = Instant::now();
                    }
                }
                Err(_) => {
                    ended = true;
                    break;
                }
            }
        }
        // Stopped by the budget: more is waiting. Rest as long as the parsing took.
        self.paused_until = (!drained && !ended).then(|| Instant::now() + t0.elapsed());
        if total > 0 {
            self.last_output = Instant::now();
            if self.term.has_replies() {
                let r = self.term.take_replies();
                self.write(&r);
            }
        }
        self.flush();
        if ended {
            let code = self.pty.as_mut().and_then(|p| p.try_exit()).unwrap_or(0);
            self.exited = Some(code);
            self.pty = None;
            return Err(());
        }
        Ok(self.term.take_events())
    }

    /// Sends input to the program; what the PTY cannot take now waits.
    pub fn write(&mut self, data: &[u8]) {
        if self.pty.is_none() {
            return;
        }
        self.pending.extend_from_slice(data);
        self.flush();
    }

    /// Writes waiting input. True when some is still waiting.
    pub fn flush(&mut self) -> bool {
        let Some(pty) = self.pty.as_mut() else {
            self.pending.clear();
            return false;
        };
        while !self.pending.is_empty() {
            match pty.write(&self.pending) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    self.pending.drain(..n);
                }
            }
        }
        !self.pending.is_empty()
    }

    /// Whether its PTY is waited on now.
    pub fn polled(&self, now: Instant) -> bool {
        self.pty.is_some() && self.paused_until.is_none_or(|t| now >= t)
    }

    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// New size in cells: the terminal and the program follow.
    pub fn resize(&mut self, cols: usize, rows: usize) {
        if cols == self.term.cols() && rows == self.term.rows() {
            return;
        }
        self.term.resize(cols, rows);
        self.sel = None;
        self.matches.clear();
        self.current = None;
        if let Some(p) = &self.pty {
            p.resize(cols as u16, rows as u16);
        }
    }

    /// Whether a command (not the shell) is running.
    pub fn busy(&self) -> bool {
        self.pty.as_ref().is_some_and(|p| p.busy())
    }

    /// The working directory: the shell's report (OSC 7), else /proc.
    pub fn cwd(&self) -> Option<PathBuf> {
        if let Some(c) = self.term.cwd() {
            return Some(PathBuf::from(c));
        }
        self.pty.as_ref().and_then(|p| p.cwd())
    }

    /// Whether repaints wait for a synchronized frame to end; gives up on a
    /// frame that never ends.
    pub fn check_sync(&mut self) -> bool {
        if self.term.modes.sync {
            let since = *self.sync_since.get_or_insert_with(Instant::now);
            if since.elapsed() > SYNC_LIMIT {
                self.term.modes.sync = false;
                self.term.mark_all();
                self.sync_since = None;
                return true;
            }
        } else {
            self.sync_since = None;
        }
        false
    }

    /// Searches the scrollback; the match nearest the bottom becomes current
    /// (or the first, searching down).
    pub fn find(&mut self, q: &Query, backwards: bool) -> Result<usize, String> {
        self.matches = lite_terminal_core::term::select::find_all(&self.term, q, 5000)?;
        self.current = if self.matches.is_empty() {
            None
        } else if backwards {
            Some(self.matches.len() - 1)
        } else {
            let bottom = self.term.view_line(0);
            Some(self.matches.iter().position(|m| m.start.line >= bottom).unwrap_or(0))
        };
        if let Some(m) = self.current.map(|i| self.matches[i]) {
            self.term.reveal_line(m.start.line);
        }
        Ok(self.matches.len())
    }

    /// Moves to the next (`dir` > 0) or previous match.
    pub fn step_match(&mut self, dir: i32) {
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len() as i32;
        let i = self.current.map_or(0, |c| (c as i32 + dir).rem_euclid(n)) as usize;
        self.current = Some(i);
        let line = self.matches[i].start.line;
        self.term.reveal_line(line);
        self.term.mark_all();
    }

    /// The selection's text, if any.
    pub fn selected_text(&self) -> Option<String> {
        let s = self.sel.as_ref().filter(|s| s.valid(&self.term))?;
        let t = s.text(&self.term);
        (!t.is_empty()).then_some(t)
    }

    /// A Command widget run that has gone quiet: what it printed.
    pub fn finished_run(&mut self, quiet: Duration, limit: Duration) -> Option<(String, String, bool)> {
        let run = self.run.as_ref()?;
        let done = run.last.elapsed() >= quiet && run.bytes.len() > run.command.len();
        let over = run.started.elapsed() >= limit || run.bytes.len() >= 256 * 1024;
        if !done && !over {
            return None;
        }
        let run = self.run.take()?;
        let text = exec::run_output_text(&run.bytes, &run.command, 40, 4000);
        Some((run.command, text, over && !done))
    }
}
