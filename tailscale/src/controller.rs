//! What the Settings page drives: the assistant, with the private daemon run
//! by the supervisor process instead of the page's own.

use std::time::{Duration, Instant};

use tsassist::{Action, Assistant, Mode, Problem, ProblemCode, Status, Task};

use crate::{daemon, Target};

/// How long Start waits for the private daemon to answer.
const START_WAIT: Duration = Duration::from_secs(20);

/// The assistant as a page sees it. Not shared: the page keeps one on its
/// worker thread. Every method blocks briefly (long actions run on the
/// assistant's own threads, [`Status::task`] shows them).
pub struct Controller {
    assistant: Assistant,
    target: Option<Target>,
    /// Start was pressed at this time and the daemon has not answered yet.
    starting: Option<Instant>,
    /// How the last Start ended, when it failed.
    start_problem: Option<Problem>,
}

impl Controller {
    /// For `target` (an app's port to put on Funnel), or for no app.
    pub fn new(target: Option<Target>) -> Controller {
        Controller { assistant: crate::assistant(target.as_ref()), target, starting: None, start_problem: None }
    }

    pub fn target(&self) -> Option<&Target> {
        self.target.as_ref()
    }

    /// The current state (a probe reused for under a second).
    pub fn status(&mut self) -> Status {
        let s = self.assistant.status();
        self.merge(s)
    }

    /// Probe now.
    pub fn refresh(&mut self) -> Status {
        let s = self.assistant.refresh();
        self.merge(s)
    }

    fn merge(&mut self, mut s: Status) -> Status {
        if let Some(t0) = self.starting {
            if s.daemon_running {
                self.starting = None;
            } else if t0.elapsed() > START_WAIT {
                self.starting = None;
                let log = crate::layout().log_file();
                self.start_problem = Some(Problem::new(ProblemCode::DaemonExited, format!("tailscaled did not answer; see {}", log.display())));
            } else if s.task.is_none() {
                s.task = Some(Task::Starting);
            }
        }
        if s.problem.is_none() {
            s.problem = self.start_problem.clone();
        }
        s
    }

    /// Run `action`. Start, Stop and the switch back to the system daemon go
    /// through the supervisor process ([`daemon`]); everything else is the
    /// assistant's.
    pub fn act(&mut self, action: Action) -> Result<(), Problem> {
        self.start_problem = None;
        let layout = crate::layout();
        match action {
            Action::Start => {
                let s = self.assistant.refresh();
                if s.task.is_some() || self.starting.is_some() {
                    return Err(Problem::new(ProblemCode::Busy, format!("{:?}", s.task)));
                }
                if s.mode == Mode::System {
                    // The system daemon is in use: Start belongs to the private one.
                    return Err(Problem::new(ProblemCode::NotReady, "using the system daemon"));
                }
                if !s.installed {
                    return Err(Problem::new(ProblemCode::NotReady, "Tailscale is not installed"));
                }
                let mut settings = layout.load_settings();
                settings.mode = Some(Mode::User);
                settings.run = true;
                layout.save_settings(&settings).map_err(|e| Problem::new(ProblemCode::Io, e.to_string()))?;
                if !daemon::start() {
                    return Err(Problem::new(ProblemCode::DaemonExited, format!("could not start {} {}", daemon::PROGRAM, daemon::FLAG)));
                }
                self.starting = Some(Instant::now());
                Ok(())
            }
            Action::Stop => {
                let mut settings = layout.load_settings();
                settings.run = false;
                layout.save_settings(&settings).map_err(|e| Problem::new(ProblemCode::Io, e.to_string()))?;
                self.starting = None;
                daemon::stop();
                // Also ends a daemon left without its supervisor (pid file).
                self.assistant.act(Action::Stop)
            }
            Action::UseSystem => {
                self.starting = None;
                daemon::stop();
                self.assistant.act(Action::UseSystem)
            }
            other => self.assistant.act(other),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The tests move `LITE_TAILSCALE_DIR`: one at a time.
    pub(crate) static ENV: Mutex<()> = Mutex::new(());

    fn offline(dir: &std::path::Path) {
        std::env::set_var("LITE_TAILSCALE_DIR", dir.join("ts"));
        std::env::set_var("LITE_TAILSCALE_SYSTEM_SOCKETS", "");
        std::env::set_var("LITE_TAILSCALE_SYSTEM_BINARIES", "0");
        std::env::set_var("XDG_RUNTIME_DIR", dir);
    }

    #[test]
    fn empty_root_starts_at_install_and_refuses_start() {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        offline(dir.path());
        let mut c = Controller::new(None);
        let s = c.refresh();
        assert_eq!(s.mode, Mode::User);
        assert_eq!(s.step, tsassist::Step::Install);
        assert_eq!(c.act(Action::Start).unwrap_err().code, ProblemCode::NotReady);
        assert!(!crate::wanted(), "a refused Start saves nothing");
        // Stop with nothing running is harmless and keeps the daemon off.
        c.act(Action::Stop).unwrap();
        assert!(!crate::wanted());
    }

    #[test]
    fn use_private_then_system_saves_the_choice() {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        offline(dir.path());
        let mut c = Controller::new(Some(Target::new(4242, 8443)));
        c.act(Action::UsePrivate).unwrap();
        assert_eq!(crate::layout().load_settings().mode, Some(Mode::User));
        c.act(Action::UseSystem).unwrap();
        assert_eq!(crate::layout().load_settings().mode, None);
        assert_eq!(c.target(), Some(&Target::new(4242, 8443)));
    }

    #[test]
    fn the_supervisor_quits_when_not_wanted() {
        let _g = ENV.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        offline(dir.path());
        assert_eq!(daemon::run(), 0);
        assert!(!daemon::running());
    }
}
