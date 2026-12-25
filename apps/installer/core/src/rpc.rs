//! What the window asks and what the helper answers, one JSON object a line over
//! the helper's standard input and output, and the helper's side of it.

use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde::{Deserialize, Serialize};

use crate::engine::{self, Paths, RealSystem};
use crate::plan::*;
use crate::probe;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "lowercase")]
pub enum Request {
    Options,
    Probe,
    Validate { plan: InstallPlan },
    /// `confirm_serial` is the serial of the disk the user acknowledged.
    Apply { plan: InstallPlan, confirm_serial: String },
    Status,
    Cancel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "answer", content = "data", rename_all = "lowercase")]
pub enum Response {
    Options(SystemOptions),
    Probe(ProbeResponse),
    Validation(ValidationResult),
    Started { dry_run: bool },
    Status(JobStatus),
    Ok,
    Error(String),
}

pub trait Backend {
    fn handle(&mut self, request: Request) -> Response;
}

/// The window's end: the helper started through pkexec, asked line by line.
pub struct Helper {
    program: &'static str,
    child: Option<(Child, ChildStdin, BufReader<ChildStdout>)>,
}

pub const HELPER_PATH: &str = "/usr/bin/lite-installer-helper";

impl Default for Helper {
    fn default() -> Self {
        Helper { program: HELPER_PATH, child: None }
    }
}

impl Helper {
    fn ask(&mut self, request: &Request) -> io::Result<Response> {
        if self.child.is_none() {
            let mut child = Command::new("pkexec").arg(self.program).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
            let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
            let (Some(stdin), Some(stdout)) = (stdin, stdout) else { return Err(io::Error::other("no pipes to the helper")) };
            self.child = Some((child, stdin, BufReader::new(stdout)));
        }
        let Some((_, stdin, stdout)) = &mut self.child else { return Err(io::Error::other("no helper")) };
        let mut line = serde_json::to_string(request)?;
        line.push('\n');
        stdin.write_all(line.as_bytes())?;
        let mut answer = String::new();
        if stdout.read_line(&mut answer)? == 0 {
            return Err(io::Error::other("the installer service stopped"));
        }
        Ok(serde_json::from_str(&answer)?)
    }
}

impl Backend for Helper {
    fn handle(&mut self, request: Request) -> Response {
        match self.ask(&request) {
            Ok(response) => response,
            Err(error) => {
                if let Some((mut child, ..)) = self.child.take() {
                    let _ = child.try_wait();
                }
                Response::Error(error.to_string())
            }
        }
    }
}

struct Job {
    status: Mutex<JobStatus>,
    cancel: AtomicBool,
}

/// The helper's end. `live` is whether this is the live session: outside it
/// nothing is ever written, whatever is asked.
pub struct Service {
    pub dry_run: bool,
    pub live: bool,
    job: Option<(Arc<Job>, Option<JoinHandle<()>>)>,
}

impl Service {
    pub fn new(dry_run: bool, live: bool) -> Service {
        Service { dry_run, live, job: None }
    }

    fn running(&self) -> bool {
        self.job.as_ref().is_some_and(|(j, _)| !j.status.lock().unwrap_or_else(|e| e.into_inner()).done)
    }

    fn apply(&mut self, plan: InstallPlan, confirm_serial: String) -> Response {
        if plan.target.serial.trim().is_empty() || confirm_serial != plan.target.serial {
            return Response::Error("the disk serial was not confirmed".into());
        }
        if self.running() {
            return Response::Error("an install is already running".into());
        }
        if !self.dry_run && !self.live {
            return Response::Error("refusing to write outside the live session: /run/live/medium is missing".into());
        }
        let checked = match probe::probe() {
            Ok(p) => probe::validate(&plan, &p),
            Err(e) => return Response::Error(e),
        };
        if !checked.ok {
            return Response::Error(format!("plan validation failed: {}", checked.errors.join("; ")));
        }
        let job = Arc::new(Job { status: Mutex::new(JobStatus { stage: "queued".into(), ..Default::default() }), cancel: AtomicBool::new(false) });
        let (running, dry_run) = (job.clone(), self.dry_run);
        let thread = std::thread::spawn(move || {
            let update = |f: &dyn Fn(&mut JobStatus)| f(&mut running.status.lock().unwrap_or_else(|e| e.into_inner()));
            let mut progress = |stage: &str, percent: u8| {
                update(&|s| {
                    s.stage = stage.into();
                    s.progress = percent;
                    s.log.push(format!("{stage}: {percent}%"));
                })
            };
            let result = if dry_run {
                engine::STAGES.iter().try_for_each(|(stage, percent)| {
                    progress(stage, *percent);
                    std::thread::sleep(std::time::Duration::from_millis(350));
                    if running.cancel.load(Ordering::SeqCst) { Err("cancelled".to_string()) } else { Ok(()) }
                })
                .map(|()| None)
            } else {
                engine::apply(&plan, &mut RealSystem, &Paths::default(), &running.cancel, &mut progress)
            };
            update(&|s| {
                s.done = true;
                s.success = result.is_ok();
                if let Ok(Some(why)) = &result {
                    s.no_driver = true;
                    s.log.push(format!("NVIDIA: {why}"));
                }
                s.error = result.as_ref().err().cloned();
                s.stage = if s.success { "done" } else { "failed" }.into();
                if let Some(e) = &s.error {
                    let line = format!("job stopped: {e}");
                    s.log.push(line);
                } else {
                    s.progress = 100;
                }
            });
        });
        self.job = Some((job, Some(thread)));
        Response::Started { dry_run: self.dry_run }
    }

    /// Answers requests until the input ends, then waits for a running install:
    /// a window that closes must not leave a disk half written.
    pub fn serve(&mut self, input: impl BufRead, mut output: impl Write) {
        for line in input.lines() {
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            let response = match serde_json::from_str::<Request>(&line) {
                Ok(request) => self.handle(request),
                Err(error) => Response::Error(format!("invalid request: {error}")),
            };
            let Ok(mut text) = serde_json::to_string(&response) else { break };
            text.push('\n');
            // The window may be gone: the install goes on.
            let _ = output.write_all(text.as_bytes()).and_then(|()| output.flush());
        }
        if let Some((_, thread)) = &mut self.job {
            if let Some(thread) = thread.take() {
                let _ = thread.join();
            }
        }
    }
}

impl Backend for Service {
    fn handle(&mut self, request: Request) -> Response {
        match request {
            Request::Options => Response::Options(probe::system_options()),
            Request::Probe => probe::probe().map_or_else(Response::Error, Response::Probe),
            Request::Validate { plan } => probe::probe().map_or_else(Response::Error, |p| Response::Validation(probe::validate(&plan, &p))),
            Request::Apply { plan, confirm_serial } => self.apply(plan, confirm_serial),
            Request::Status => match &self.job {
                Some((job, _)) => Response::Status(job.status.lock().unwrap_or_else(|e| e.into_inner()).clone()),
                None => Response::Error("no install is running".into()),
            },
            Request::Cancel => {
                if let Some((job, _)) = &self.job {
                    job.cancel.store(true, Ordering::SeqCst);
                }
                Response::Ok
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip() {
        let line = serde_json::to_string(&Request::Apply { plan: InstallPlan::default(), confirm_serial: "S".into() }).unwrap();
        assert!(matches!(serde_json::from_str(&line).unwrap(), Request::Apply { .. }));
        let line = serde_json::to_string(&Response::Error("x".into())).unwrap();
        assert!(matches!(serde_json::from_str(&line).unwrap(), Response::Error(e) if e == "x"));
    }

    // These stop before any probe: nothing of this computer is read or written.
    #[test]
    fn nothing_is_applied_without_the_serial_or_outside_the_live_session() {
        let mut plan = InstallPlan::default();
        plan.target.serial = "S".into();
        let mut service = Service::new(false, false);
        assert!(matches!(service.handle(Request::Apply { plan: plan.clone(), confirm_serial: "T".into() }), Response::Error(e) if e.contains("serial")));
        assert!(matches!(service.handle(Request::Apply { plan, confirm_serial: "S".into() }), Response::Error(e) if e.contains("live")));
        let mut out = Vec::new();
        service.serve(&b"nonsense\n"[..], &mut out);
        assert!(String::from_utf8(out).unwrap().contains("invalid request"));
    }
}
