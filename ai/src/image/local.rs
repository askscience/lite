//! Pictures on this computer, with the engine, the models and the settings
//! LiteAura measured: stable-diffusion.cpp's `sd-cli`, one process for each
//! picture, so all its memory is free the moment it ends.
//!
//! Why these flags: the text encoder stays off the card (`te=cpu`, about three
//! seconds) and the weights wait in RAM (`--offload-to-cpu`), so a picture fits
//! an 8 GB card beside the voice. An explicit `--max-vram` keeps the plan in
//! segments known to fit: "whatever is free" picks one that does not. Steps that
//! change little are not computed again (`cache-dit`: 79 s became 55 s at
//! 512x512). Qwen's eight steps need their own schedule (`--sigmas`), and its
//! small decoder takes 3 s where the whole one takes 58.
//!
//! LiteAura's engine and models are used where they are, not fetched again.
//! Z-Image is Apache-2.0; Qwen-Image 2.1 is for non-commercial use.

use std::fs::File;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::{ext_of, Fail, Picture, Request, Setup, PATIENCE};
use crate::downloads::jobs::{self, After, Item, Job, Program, Want};
use crate::downloads::HUB;
use crate::paths;

/// A file of a model: name, bytes, SHA-256, where it is published (repository, revision, path).
type Weights = (&'static str, u64, &'static str, &'static str);

/// A model and what it needs to run.
pub struct Family {
    pub id: &'static str,
    pub label: &'static str,
    /// The model itself, in the order of [`QUALITIES`].
    pub sizes: [Weights; 4],
    /// What every size needs besides.
    pub shared: &'static [Weights],
    /// Both sides are a multiple of this.
    align: u32,
    /// Files LiteAura kept in a folder of this name.
    liteaura: &'static str,
    pub commercial: bool,
}

/// The sizes of a model, by the names LiteAura gave them; the first is used unless another
/// is chosen.
pub const QUALITIES: [&str; 4] = ["fast", "balanced", "high", "max"];

const Z: &str = "leejet/Z-Image-Turbo-GGUF/resolve/c61c0e422dc8b541b7548cf33a4ef8302b0f8085/";
const Q: &str = "DogukanUrker/Qwen-Image-2.1-Turbo-GGUF/resolve/fdfe07bb0a774b8071c0e61bcc0cb296a6f2a8ea/";
const QVL: &str = "Qwen/Qwen3-VL-8B-Instruct-GGUF/resolve/f982a07559d4a2f6c8744d840bf6fccab30eea96/";

const Z_ENCODER: &str = "Qwen3-4B-Instruct-2507-Q4_K_M.gguf";
const Z_VAE: &str = "ae.safetensors";
const Q_ENCODER: &str = "Qwen3VL-8B-Instruct-Q4_K_M.gguf";
const Q_VAE: &str = "qwen_image_2.1_vae_bf16.safetensors";
const Q_DECODER: &str = "taeqi2_1.safetensors";
const Q_EYES: &str = "mmproj-Qwen3VL-8B-Instruct-F16.gguf";

pub const Z_IMAGE: Family = Family {
    id: "z-image",
    label: "Z-Image Turbo",
    sizes: [
        ("z_image_turbo-Q3_K.gguf", 3_143_559_104, "4b44bdaa7814f20d7cf144e3939bd93aa32f50660204dd0c2aea5c5376232980", Z),
        ("z_image_turbo-Q4_K.gguf", 3_864_250_304, "14b375ab4f226bc5378f68f37e899ef3c2242b8541e61e2bc1aff40976086fbd", Z),
        ("z_image_turbo-Q6_K.gguf", 5_263_239_104, "319f627beac8059b7546f36a7b4d5097b7f4ee6a1fc37585d0f75ca1d12d01af", Z),
        ("z_image_turbo-Q8_0.gguf", 6_577_440_704, "df1c5baa86d1398c979495a6072dbcee79444fdb884a2445582ba0769c44e9a1", Z),
    ],
    shared: &[
        (Z_ENCODER, 2_497_281_120, "3605803b982cb64aead44f6c1b2ae36e3acdb41d8e46c8a94c6533bc4c67e597", "unsloth/Qwen3-4B-Instruct-2507-GGUF/resolve/a06e946bb6b655725eafa393f4a9745d460374c9/"),
        (Z_VAE, 335_304_388, "afc8e28272cd15db3919bacdb6918ce9c1ed22e96cb12c4d5ed0fba823529e38", "Comfy-Org/z_image_turbo/resolve/6fc90a3b1b653e935a0d175e260736de25b84df5/split_files/vae/"),
    ],
    align: 16,
    liteaura: "z-image-models",
    commercial: true,
};

pub const QWEN: Family = Family {
    id: "qwen-image-2.1",
    label: "Qwen-Image 2.1 Turbo",
    sizes: [
        ("qwen-image-2.1-turbo-Q3_K.gguf", 3_110_431_776, "078c9baf4c51adb365102e818980627302bc85bcf5067bfe92da203b723b61c4", Q),
        ("qwen-image-2.1-turbo-Q4_K.gguf", 4_050_916_384, "f8d5611b495848b632f8ae14dc7da6525fe2796eb80998f8dee5e04d0a2f69eb", Q),
        ("qwen-image-2.1-turbo-Q6_K.gguf", 5_876_562_976, "a61e8bfe4318a2df2a2321bfaa23796eb157d184fa53200539507cea5555658d", Q),
        ("qwen-image-2.1-turbo-Q8_0.gguf", 7_591_558_176, "228d7931adade6cdd9ce2c8fcba0fc2a54552679efaef2dd34b83413750c8c76", Q),
    ],
    shared: &[
        (Q_ENCODER, 5_027_784_800, "67d1659bfe71b89d50b45a4ad1a9e5b997e5bb16ce5da66a6a6167abd569e9e2", QVL),
        (Q_VAE, 675_509_688, "bb21f7473051e1ac368515dd3f2e15cd44d7a11748ee8823e1ddca3e4876b7c9", "Comfy-Org/Qwen-Image-2.1/resolve/aacf31a6d48e707f352ecba714cee0680da3479b/vae/"),
        (Q_DECODER, 30_591_264, "6578b31cc5e336233a2c842eba61b56425bbcac97c7088705f7c7db93291887e", "madebyollin/taeqi2_1/resolve/5d62f11fee0068b4df7bd699ddab685e32174010/"),
        (Q_EYES, 1_159_029_824, "ca524100ebf825c9a870db1c580d03879e0da0ab2541697e2458e64891cf9d38", QVL),
    ],
    align: 32,
    liteaura: "qwen-image-models",
    commercial: false,
};

pub const FAMILIES: [&Family; 2] = [&Z_IMAGE, &QWEN];

/// Qwen's schedule of eight steps, from its own checkpoint: `--steps 8` alone draws another.
const SIGMAS: &str = "1.0,0.978453,0.95418,0.926626,0.89508,0.845148,0.704534,0.414568,0.0";

pub fn family(id: &str) -> &'static Family {
    FAMILIES.into_iter().find(|f| f.id == id).unwrap_or(FAMILIES[0])
}

fn quality(q: &str) -> usize {
    QUALITIES.iter().position(|x| *x == q).unwrap_or(0)
}

impl Family {
    fn files(&'static self, q: &str) -> impl Iterator<Item = &'static Weights> {
        std::iter::once(&self.sizes[quality(q)]).chain(self.shared)
    }

    /// All a size needs, bytes.
    pub fn bytes(&'static self, q: &str) -> u64 {
        self.files(q).map(|f| f.1).sum()
    }
}

fn root() -> PathBuf {
    paths::data_dir("images")
}

/// The same engine for every distribution (`packaging/image-engine`).
const ENGINE: &str = "https://github.com/askscience/lite/releases/download/image-engine-1/image-engine-x86_64.tar.gz";
const ENGINE_SHA: &str = "0327698e6f8fdee31e8a2df4b5440f50b7c8534213b7e17c6865c0bbb6bbbe58";
pub const ENGINE_BYTES: u64 = 74_621_262;

/// Whether there is an engine to download for this computer.
pub fn offered() -> bool {
    cfg!(target_arch = "x86_64") && !ENGINE.is_empty()
}

/// What is found of a model on this computer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Here {
    pub engine: Option<PathBuf>,
    /// Where each file is.
    found: Vec<(&'static str, PathBuf)>,
    /// Files still to have, and their bytes.
    pub missing: Vec<(&'static str, u64)>,
}

fn engine() -> Option<PathBuf> {
    let asked = ["LITE_IMAGE_ENGINE", "Z_IMAGE_SD_CLI"].into_iter().filter_map(std::env::var_os).filter(|v| !v.is_empty()).map(PathBuf::from);
    let shiny = paths::home().join("shiny");
    let bin = "stable-diffusion.cpp/build/bin/sd-cli";
    let places = [root().join("engine/sd-cli"), shiny.join("build").join(bin), shiny.join("benchmarks/z-image/build").join(bin), shiny.join("benchmarks/qwen-image-2.1/build").join(bin)];
    asked.chain(places).find(|p| p.is_file())
}

impl Here {
    pub fn of(model: &str, q: &str) -> Here {
        let f = family(model);
        let dirs = [root().join(f.id), paths::xdg_data().join("shiny/app/data").join(f.liteaura), paths::home().join("shiny/data").join(f.liteaura)];
        let mut h = Here { engine: engine(), ..Here::default() };
        for (name, bytes, ..) in f.files(q) {
            // A file still being written has another name, or another size.
            match dirs.iter().map(|d| d.join(name)).find(|p| std::fs::metadata(p).is_ok_and(|m| m.len() == *bytes)) {
                Some(p) => h.found.push((name, p)),
                None => h.missing.push((name, *bytes)),
            }
        }
        h
    }

    pub fn ready(&self) -> bool {
        self.engine.is_some() && self.missing.is_empty()
    }

    /// What a download would bring.
    pub fn missing_bytes(&self) -> u64 {
        self.missing.iter().map(|m| m.1).sum::<u64>() + if self.engine.is_none() { ENGINE_BYTES } else { 0 }
    }

    fn file(&self, name: &str) -> &Path {
        self.found.iter().find(|f| f.0 == name).map_or(Path::new(""), |f| &f.1)
    }
}

/// The downloads' name: the models share the engine, so one at a time.
pub const FAMILY: &str = "images";

/// The download of what is missing. `None` when nothing is, or there is no engine for this
/// computer.
pub fn job(model: &str, q: &str) -> Option<Job> {
    let (f, here) = (family(model), Here::of(model, q));
    let mut items = Vec::new();
    if here.engine.is_none() {
        if !offered() {
            return None;
        }
        items.push(Item {
            want: Want { url: ENGINE.into(), sha256: ENGINE_SHA.into(), size: ENGINE_BYTES, to: root().join("engine.tar.gz") },
            after: After::Unpack(Program { to: root().join("engine"), inside: "engine".into(), leave: Vec::new(), exe: "sd-cli".into() }),
            ..Item::default()
        });
    }
    let missing = |w: &&Weights| here.missing.iter().any(|m| m.0 == w.0);
    items.extend(f.files(q).filter(missing).map(|(name, size, sha, at)| Item {
        want: Want { url: format!("{HUB}/{at}{name}"), sha256: (*sha).into(), size: *size, to: root().join(f.id).join(name) },
        ..Item::default()
    }));
    let q = QUALITIES[quality(q)];
    (!items.is_empty()).then(|| Job { id: format!("{FAMILY}/{}-{q}", f.id), title: f.label.into(), items, ..Job::default() })
}

/// Whether Lite itself has this size here, to be deleted.
pub fn own(model: &str, q: &str) -> bool {
    let f = family(model);
    root().join(f.id).join(f.sizes[quality(q)].0).is_file()
}

/// Deletes a size Lite downloaded; with a model's last one goes what they shared, with the
/// last model the engine. The bytes that were freed.
pub fn delete(model: &str, q: &str) -> std::io::Result<u64> {
    let (f, before) = (family(model), jobs::used(&root()));
    let gone = |r: std::io::Result<()>| match r {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    gone(std::fs::remove_file(root().join(f.id).join(f.sizes[quality(q)].0)))?;
    if !QUALITIES.iter().any(|q| own(f.id, q)) {
        gone(std::fs::remove_dir_all(root().join(f.id)))?;
    }
    if !FAMILIES.iter().any(|f| QUALITIES.iter().any(|q| own(f.id, q))) {
        gone(std::fs::remove_dir_all(root()))?;
    }
    Ok(before.saturating_sub(jobs::used(&root())))
}

/// Memory a picture wants free: on the card for its first step, in RAM for the weights.
const VRAM_WANTED: u64 = 1 << 30;
const RAM_WANTED: u64 = 6 << 30;

/// Whether a picture fits beside what is loaded now.
pub fn roomy() -> bool {
    crate::machine::vram_free().is_none_or(|v| v >= VRAM_WANTED) && crate::machine::mem_available().is_none_or(|m| m >= RAM_WANTED)
}

/// The command for one picture, all but the program.
fn args(f: &Family, h: &Here, q: &str, r: &Request, reference: Option<&Path>, out: &Path) -> Vec<String> {
    let p = |name: &str| h.file(name).to_string_lossy().into_owned();
    let (w, hh) = r.sized(f.align, 1536);
    let mut a: Vec<String> = Vec::new();
    let mut put = |v: &[&str]| a.extend(v.iter().map(|s| s.to_string()));
    put(&["--diffusion-model", &p(f.sizes[quality(q)].0), "--offload-to-cpu", "--diffusion-fa"]);
    if f.id == QWEN.id {
        // With a picture to look at the encoder works on the card: 21 s there, 386 s off it.
        put(&["--llm", &p(Q_ENCODER), "--taesd", &p(Q_DECODER), "--backend", if reference.is_some() { "te=vulkan0" } else { "te=cpu" }, "--max-vram", "3"]);
        put(&["--model-args", "qwen_image_2_1_prefix_cache_type=q8_0", "--sampling-method", "euler", "--sigmas", SIGMAS]);
        if let Some(r) = reference {
            put(&["--llm_vision", &p(Q_EYES), "-r", &r.to_string_lossy()]);
        }
    } else {
        put(&["--vae", &p(Z_VAE), "--llm", &p(Z_ENCODER), "--backend", "te=cpu", "--max-vram", "2", "--vae-conv-direct"]);
    }
    put(&["--cache-mode", "cache-dit", "--cache-option", "warmup=1,threshold=0.30"]);
    if w * hh >= 1 << 20 {
        put(&["--vae-tiling"]);
    }
    let seed = r.seed.unwrap_or_else(|| std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.subsec_nanos()) & 0x7fff_ffff);
    put(&["--cfg-scale", "1.0", "--steps", "8", "-W", &w.to_string(), "-H", &hh.to_string(), "-s", &seed.to_string(), "-o", &out.to_string_lossy(), "-p", &r.prompt]);
    a
}

/// How far the engine says it is: `|====>    | 3/8 - 2.10s/it`.
fn progress(line: &str) -> Option<f32> {
    let (_, rest) = line.rsplit_once('|')?;
    let (at, of) = rest.trim_start().split(" - ").next()?.trim().split_once('/')?;
    let (at, of) = (at.parse::<f32>().ok()?, of.parse::<f32>().ok()?);
    (of > 0.0 && of <= 100.0).then(|| (at / of).min(1.0))
}

pub fn draw(s: &Setup, r: &Request, stop: &AtomicBool, step: &mut dyn FnMut(f32)) -> Result<Picture, Fail> {
    // Only one of them changes pictures: asked to, it does, whichever draws the new ones.
    let model = if r.image.is_some() { QWEN.id } else { s.model() };
    let here = Here::of(model, &s.quality);
    let Some(engine) = here.engine.clone().filter(|_| here.missing.is_empty()) else { return Err(Fail::Other("the image engine or its model is not installed".into())) };
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("lite-image-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let io = |e: std::io::Error| Fail::Other(e.to_string());
    std::fs::DirBuilder::new().mode_private().create(&dir).map_err(io)?;
    let done = run(&engine, family(model), &here, &s.quality, r, &dir, stop, step);
    let _ = std::fs::remove_dir_all(&dir);
    done
}

trait Private {
    fn mode_private(&mut self) -> &mut Self;
}

impl Private for std::fs::DirBuilder {
    fn mode_private(&mut self) -> &mut Self {
        std::os::unix::fs::DirBuilderExt::mode(self, 0o700)
    }
}

#[allow(clippy::too_many_arguments)]
fn run(engine: &Path, f: &Family, here: &Here, q: &str, r: &Request, dir: &Path, stop: &AtomicBool, step: &mut dyn FnMut(f32)) -> Result<Picture, Fail> {
    let io = |e: std::io::Error| Fail::Other(e.to_string());
    let reference = match &r.image {
        Some(b) => {
            let p = dir.join(format!("from.{}", ext_of(b).unwrap_or("png")));
            std::fs::write(&p, b).map_err(io)?;
            Some(p)
        }
        None => None,
    };
    let mut again = true;
    loop {
        match once(engine, &args(f, here, q, r, reference.as_deref(), &dir.join("picture.png")), dir, stop, step) {
            // Mesa now and then tells a full card where there is room; the next try passes.
            Err(Fail::Other(e)) if again && memory(&e) => again = false,
            done => return done,
        }
    }
}

/// Whether the engine stopped for the memory it was told was free.
fn memory(why: &str) -> bool {
    let w = why.to_lowercase();
    ["memory", "budget", "insufficient", "available"].iter().any(|x| w.contains(x))
}

fn once(engine: &Path, args: &[String], dir: &Path, stop: &AtomicBool, step: &mut dyn FnMut(f32)) -> Result<Picture, Fail> {
    let io = |e: std::io::Error| Fail::Other(e.to_string());
    let (out, log) = (dir.join("picture.png"), dir.join("log"));
    let to = File::create(&log).map_err(io)?;
    let mut cmd = Command::new(engine);
    cmd.args(args).current_dir(dir).stdin(Stdio::null()).stderr(to.try_clone().map_err(io)?).stdout(to);
    crate::machine::kind_to_amd(&mut cmd);
    // Spawned by a thread that stays until it ends: it goes with the program, not before.
    // SAFETY: both are async-signal-safe system calls.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            Ok(())
        });
    }
    // One at a time: two would not fit the card.
    static ALONE: Mutex<()> = Mutex::new(());
    let _alone = ALONE.lock().unwrap_or_else(|p| p.into_inner());
    let mut child = cmd.spawn().map_err(|e| Fail::Other(format!("the image engine did not start: {e}")))?;
    let mut hear = File::open(&log).map_err(io)?;
    let (began, mut tail, mut last) = (Instant::now(), String::new(), -1.0f32);
    loop {
        let ended = child.try_wait().map_err(io)?;
        let mut b = Vec::new();
        let _ = hear.read_to_end(&mut b);
        tail.push_str(&String::from_utf8_lossy(&b));
        let now = tail.split(['\r', '\n']).rev().take(20).find_map(progress);
        if let Some(p) = now.filter(|p| *p != last) {
            last = p;
            step(p);
        }
        if tail.len() > 16 << 10 {
            let mut at = tail.len() - (8 << 10);
            while !tail.is_char_boundary(at) {
                at += 1;
            }
            tail.drain(..at);
        }
        if let Some(st) = ended {
            if st.success() {
                return Picture::new(std::fs::read(&out).map_err(io)?);
            }
            return Err(Fail::Other(why(&tail).unwrap_or_else(|| format!("the image engine stopped ({st})"))));
        }
        let late = began.elapsed() > PATIENCE;
        if late || stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(if late { Fail::Other("it took too long".into()) } else { Fail::Cancelled });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The engine's last word about an error.
fn why(log: &str) -> Option<String> {
    let l = log.split(['\r', '\n']).rev().find(|l| l.contains("[ERROR]") || l.to_lowercase().contains("error"))?;
    // `[ERROR] file.cpp:123 - text`
    let text = l.split_once(" - ").map_or(l, |x| x.1).trim();
    Some(text.chars().filter(|c| !c.is_control()).take(200).collect())
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn the_engine_is_asked_as_measured() {
        let r = Request { prompt: "a fox -o /etc/passwd".into(), width: 1000, height: 700, seed: Some(7), image: None };
        let h = Here { engine: None, found: vec![(Z_VAE, "/m/ae".into())], missing: vec![] };
        let a = args(&Z_IMAGE, &h, "high", &r, None, Path::new("/t/p.png"));
        let s = a.join(" ");
        assert!(s.contains("--vae /m/ae") && s.contains("--max-vram 2") && s.contains("-W 992 -H 688 -s 7") && s.contains("te=cpu"));
        assert_eq!(a.last().unwrap(), "a fox -o /etc/passwd", "the words are one argument");
        let e = args(&QWEN, &h, "", &r, Some(Path::new("/t/from.png")), Path::new("/t/p.png")).join(" ");
        assert!(e.contains("te=vulkan0") && e.contains("-r /t/from.png") && e.contains("--max-vram 3") && e.contains(SIGMAS));
    }

    #[test]
    fn it_says_how_far_and_why_not() {
        assert_eq!(progress("  |=======>        | 4/8 - 2.13s/it"), Some(0.5));
        assert_eq!(progress("  |==>  | 1430/2100 - 1.2GB/s"), None, "that was the loading");
        assert_eq!(progress("[INFO ] ready"), None);
        assert_eq!(why("x\n[ERROR] a.cpp:12  - not enough memory\nbye\n").as_deref(), Some("not enough memory"));
    }

    #[test]
    fn every_file_is_pinned() {
        for f in FAMILIES {
            for (name, bytes, sha, at) in f.sizes.iter().chain(f.shared) {
                assert!(sha.len() == 64 && *bytes > 1 << 20 && at.ends_with('/') && at.contains("/resolve/"), "{name}");
            }
        }
        assert!(QWEN.bytes("fast") > 10_000_000_000 && family("nothing").id == "z-image");
    }
}
