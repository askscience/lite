//! Made-up machines and an install that writes nothing: what `--simulate` shows,
//! for screenshots and tests. Nothing here reads or touches the computer.

use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::engine::STAGES;
use crate::plan::*;
use crate::probe;
use crate::rpc::{Backend, Request, Response};

/// The machines `--simulate` knows: a PC with Windows and free space, a PC with
/// an empty disk, a T2 Mac and a computer with no disk to install on.
pub const MACHINES: &[&str] = &["pc", "blank", "mac", "none"];

/// How long a simulated stage takes.
const STAGE_TIME: Duration = Duration::from_millis(1200);

#[derive(Deserialize)]
struct Fixture {
    hardware: HardwareInfo,
    lsblk: serde_json::Value,
    parted: std::collections::HashMap<String, String>,
}

/// What a probe of `name` answers.
pub fn machine(name: &str) -> Option<ProbeResponse> {
    let text = match name {
        "pc" => include_str!("../fixtures/pc.json"),
        "blank" => include_str!("../fixtures/blank.json"),
        "mac" => include_str!("../fixtures/mac.json"),
        "none" => include_str!("../fixtures/none.json"),
        _ => return None,
    };
    let f: Fixture = serde_json::from_str(text).ok()?;
    let disks = probe::parse_disks(&f.lsblk.to_string(), &|p| f.parted.get(p).cloned(), &|_| Vec::new()).ok()?;
    Some(ProbeResponse { disks, hardware: f.hardware })
}

pub fn options() -> SystemOptions {
    let list = |s: &str| s.split(' ').map(str::to_string).collect::<Vec<_>>();
    SystemOptions {
        locales: list("de_DE.UTF-8 en_GB.UTF-8 en_US.UTF-8 es_ES.UTF-8 fr_FR.UTF-8 it_CH.UTF-8 it_IT.UTF-8 nl_NL.UTF-8 pl_PL.UTF-8 pt_PT.UTF-8"),
        keyboards: list("ch de es fr gb it nl pl pt us"),
        timezones: list("America/New_York Europe/Berlin Europe/London Europe/Madrid Europe/Paris Europe/Rome Europe/Zurich UTC"),
        default_locale: "en_US.UTF-8".into(),
        default_keyboard: "us".into(),
        default_timezone: "Europe/Rome".into(),
    }
}

pub struct Sim {
    probe: ProbeResponse,
    job: Option<(Instant, bool)>,
}

impl Sim {
    pub fn new(name: &str) -> Option<Sim> {
        Some(Sim { probe: machine(name)?, job: None })
    }

    fn status_at(&self, elapsed: Duration, cancelled: bool) -> JobStatus {
        let step = (elapsed.as_millis() / STAGE_TIME.as_millis()) as usize;
        let mut status = JobStatus::default();
        for (stage, progress) in STAGES.iter().take(step + 1) {
            status.stage = stage.to_string();
            status.progress = *progress;
            status.log.push(format!("simulated: {stage}"));
        }
        if cancelled {
            status.done = true;
            status.stage = "failed".into();
            status.error = Some("cancelled".into());
        } else if step >= STAGES.len() {
            status.done = true;
            status.success = true;
            status.stage = "done".into();
            status.progress = 100;
            status.log.push("simulated: no disk was modified".into());
        }
        status
    }
}

impl Backend for Sim {
    fn handle(&mut self, request: Request) -> Response {
        match request {
            Request::Options => Response::Options(options()),
            Request::Probe => Response::Probe(self.probe.clone()),
            Request::Validate { plan } => Response::Validation(probe::validate(&plan, &self.probe)),
            Request::Apply { plan, confirm_serial } => {
                let v = probe::validate(&plan, &self.probe);
                if !v.ok || confirm_serial != plan.target.serial {
                    return Response::Error(v.errors.join("; "));
                }
                self.job = Some((Instant::now(), false));
                Response::Started { dry_run: true }
            }
            Request::Status => match self.job {
                Some((start, cancelled)) => Response::Status(self.status_at(start.elapsed(), cancelled)),
                None => Response::Error("no install is running".into()),
            },
            Request::Cancel => {
                if let Some(job) = &mut self.job {
                    job.1 = true;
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
    fn every_machine_loads() {
        for m in MACHINES {
            assert!(machine(m).is_some(), "{m}");
        }
        assert!(machine("mac").unwrap().hardware.is_t2);
    }

    #[test]
    fn a_simulated_install_walks_the_stages() {
        let sim = Sim::new("pc").unwrap();
        assert_eq!(sim.status_at(Duration::ZERO, false).stage, "prepare");
        let done = sim.status_at(STAGE_TIME * 20, false);
        assert!(done.done && done.success && done.progress == 100);
        assert!(!sim.status_at(STAGE_TIME, true).success);
    }
}
