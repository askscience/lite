//! Installing Neutrino-2: the engine is an archive of Lite's own (`packaging/neutrino`), the
//! model comes from Hugging Face through [`crate::downloads::jobs`], from a fixed revision.
//!
//! The file asked for first is already what the engine reads. It is on somebody's page, not on
//! Fermion's: when it is gone, or is another file, Fermion's own weights are downloaded and
//! converted here instead ([`super::convert`]).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{Ctx, MODEL, MODEL_SIZE, SERVER};
use crate::downloads::jobs::{After, Item, Job, Program, Want};

pub const FAMILY: &str = "neutrino";
const READY: &str = "https://huggingface.co/hirokidesuyo/Neutrino-2-GGUF/resolve/6b1b91e42cf7f82685d58b7dff808c3de19fa4fb";
const READY_SHA: &str = "7bd313e3c31adb444cb1a047fec63424c795251b192fcf00852ea45a754220e9";
const OFFICIAL: &str = "https://huggingface.co/FermionResearch/Neutrino-2/resolve/1c3d929300a9c4629a469b33ca6c247f81939990";
const WEIGHTS: &str = "neutrino-2-server.weights";
const WEIGHTS_SIZE: u64 = 4_795_427_584;
const WEIGHTS_SHA: &str = "6829da9862772172c0b299a882e1529d4fbdf615f32700a428912c63bdeac7be";
const TOKENIZER: &str = "tokenizer.json";
const TOKENIZER_SIZE: u64 = 26_178_678;
const TOKENIZER_SHA: &str = "7f332727f9a3f093dd452a39cc978e6757627e5dad1b0673aa4e75174f236dd6";
/// What [`super::convert`] makes of the official weights, on every processor. Not
/// [`READY_SHA`]: about one embedding value in a hundred thousand is rounded the other way.
pub const CONVERTED_SHA: &str = "7f8a29d535db08319302acc6f50a579f50bdddc2ce732db3579c87e5c8304be4";
/// What comes from the network.
pub const DOWNLOAD: u64 = MODEL_SIZE + ENGINE_SIZE;

/// The engine, made by `packaging/neutrino`.
const ENGINE: &str = "https://github.com/askscience/lite/releases/download/neutrino-engine-1/neutrino-engine-x86_64.tar.gz";
const ENGINE_SIZE: u64 = 58_715_837;
const ENGINE_SHA: &str = "e3963f97f57b41466a8919b5d078e70a425763b9af4c3811aab6a51972501cd8";

/// Whether there is an engine for this computer's processor.
pub fn offered() -> bool {
    cfg!(target_arch = "x86_64")
}

/// The official weights made into what the engine reads.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Convert {
    pub tokenizer: PathBuf,
    pub out: PathBuf,
}

impl Convert {
    fn part(&self) -> PathBuf {
        self.out.with_extension("gguf.new")
    }

    /// Converts `from`, telling how far it is; the files it read go at the end.
    #[cfg(feature = "net")]
    pub fn run(&self, from: &std::path::Path, tell: &mut dyn FnMut(&str), stop: &dyn Fn() -> bool) -> Result<(), String> {
        let mut last = u32::MAX;
        let mut percent = |f: f32| {
            let p = (f * 100.0) as u32;
            if p != last {
                last = p;
                tell(&format!("{p}%"));
            }
        };
        let made = super::convert::convert(from, &self.tokenizer, &self.part(), &mut percent, stop).and_then(|sha| if sha == CONVERTED_SHA { Ok(()) } else { Err("the converted model is not the one expected".into()) });
        if let Err(e) = made {
            let _ = std::fs::remove_file(self.part());
            return Err(e);
        }
        std::fs::rename(self.part(), &self.out).map_err(|e| e.to_string())?;
        let _ = std::fs::remove_file(from);
        let _ = std::fs::remove_file(&self.tokenizer);
        Ok(())
    }

    /// Deletes what it made.
    pub fn undo(&self) {
        let _ = std::fs::remove_file(self.part());
        let _ = std::fs::remove_file(&self.out);
    }
}

/// The engine and the model, whatever of them is missing.
pub fn job() -> Job {
    let ctx = Ctx::from_env();
    let home = crate::paths::home();
    let places = [home.join("neutrino/models"), home.join("Downloads"), home.join("models")];
    let item = |from: &str, name: &str, sha: &str, size: u64, after: After| Item {
        want: Want { url: format!("{from}/{name}"), sha256: sha.into(), size, to: ctx.data.join(name) },
        copies: places.iter().map(|d| d.join(name)).collect(),
        after,
        ..Item::default()
    };
    let mut items = Vec::new();
    if ctx.engine().is_none() {
        let program = Program { to: ctx.data.join("engine"), inside: "engine".into(), leave: Vec::new(), exe: SERVER.into() };
        items.push(Item {
            want: Want { url: ENGINE.into(), sha256: ENGINE_SHA.into(), size: ENGINE_SIZE, to: ctx.data.join("engine.tar.gz") },
            after: After::Unpack(program),
            ..Item::default()
        });
    }
    let convert = Convert { tokenizer: ctx.data.join(TOKENIZER), out: ctx.data.join(MODEL) };
    items.push(Item {
        instead: vec![
            item(OFFICIAL, TOKENIZER, TOKENIZER_SHA, TOKENIZER_SIZE, After::Keep),
            item(OFFICIAL, WEIGHTS, WEIGHTS_SHA, WEIGHTS_SIZE, After::Neutrino(convert)),
        ],
        ..item(READY, MODEL, READY_SHA, MODEL_SIZE, After::Keep)
    });
    Job { id: format!("{FAMILY}/2"), title: "Neutrino 2".into(), items, chat: true, ..Job::default() }
}

/// The model is there: the chat uses it.
pub fn done() -> Result<(), String> {
    Ctx::from_env().model().ok_or("the model is incomplete")?;
    crate::config::update(|c| crate::profiles::save_endpoint_and_apply(c, super::PROFILE_NAME, &super::base_url(), super::MODEL_NAME)).map(|_| ()).map_err(|e| e.to_string())
}
