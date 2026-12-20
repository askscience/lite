//! Processes from `/proc/<pid>`: name, owner, CPU time, memory, parent.

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::sync::OnceLock;

use serde::Serialize;

/// The fields of `/proc/<pid>/stat` the monitor uses.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcStat {
    pub pid: i32,
    pub comm: String,
    pub state: char,
    pub ppid: i32,
    pub session: i32,
    /// utime + stime, in clock ticks.
    pub cpu_ticks: u64,
    pub threads: u64,
    /// Start time after boot in clock ticks: with the pid, it names one
    /// process for good (a pid can be reused, this pair cannot).
    pub start: u64,
    pub rss_pages: u64,
}

/// Parse `/proc/<pid>/stat`. The name sits in parentheses and may itself
/// contain spaces and parentheses, so the fields start after the last `)`.
pub fn parse_stat(text: &str) -> Option<ProcStat> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let pid = text[..open].trim().parse().ok()?;
    let comm = text[open + 1..close].to_string();
    let f: Vec<&str> = text[close + 1..].split_whitespace().collect();
    // f[0] is field 3 (state); field n is f[n - 3].
    let get = |n: usize| -> u64 { f.get(n - 3).and_then(|v| v.parse().ok()).unwrap_or(0) };
    Some(ProcStat {
        pid,
        comm,
        state: f.first()?.chars().next()?,
        ppid: f.get(1)?.parse().ok()?,
        session: f.get(3).and_then(|v| v.parse().ok()).unwrap_or(0),
        cpu_ticks: get(14) + get(15),
        threads: get(20),
        start: get(22),
        rss_pages: get(24),
    })
}

pub fn read_stat(pid: i32) -> Option<ProcStat> {
    parse_stat(&fs::read_to_string(format!("/proc/{pid}/stat")).ok()?)
}

pub fn read_uid(pid: i32) -> Option<u32> {
    fs::metadata(format!("/proc/{pid}")).ok().map(|m| m.uid())
}

/// The command line with NULs as spaces; empty for kernel threads.
pub fn read_cmdline(pid: i32) -> String {
    let raw = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let mut s = String::from_utf8_lossy(&raw).replace('\0', " ");
    s.truncate(s.trim_end().len());
    s
}

pub fn read_exe(pid: i32) -> Option<String> {
    fs::read_link(format!("/proc/{pid}/exe")).ok().map(|p| p.to_string_lossy().to_string())
}

pub fn list_pids() -> Vec<i32> {
    fs::read_dir("/proc")
        .map(|it| it.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect())
        .unwrap_or_default()
}

/// A readable name: the kernel's 15-character `comm`, or the program's own
/// file name when `comm` is its truncated start.
pub fn display_name(comm: &str, cmdline: &str) -> String {
    let argv0 = cmdline.split_whitespace().next().unwrap_or("");
    let base = argv0.rsplit('/').next().unwrap_or("");
    if comm.len() >= 15 && base.starts_with(comm) && !base.is_empty() {
        base.to_string()
    } else {
        comm.to_string()
    }
}

pub fn clock_ticks() -> u64 {
    static TICKS: OnceLock<u64> = OnceLock::new();
    *TICKS.get_or_init(|| {
        // SAFETY: sysconf has no preconditions.
        let v = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        if v > 0 { v as u64 } else { 100 }
    })
}

pub fn page_size() -> u64 {
    static PAGE: OnceLock<u64> = OnceLock::new();
    *PAGE.get_or_init(|| {
        // SAFETY: sysconf has no preconditions.
        let v = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if v > 0 { v as u64 } else { 4096 }
    })
}

/// `/etc/passwd` as uid → name.
pub fn parse_passwd(text: &str) -> HashMap<u32, String> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            Some((f.get(2)?.parse().ok()?, f.first()?.to_string()))
        })
        .collect()
}

pub fn user_name(uid: u32) -> String {
    static USERS: OnceLock<HashMap<u32, String>> = OnceLock::new();
    USERS
        .get_or_init(|| parse_passwd(&fs::read_to_string("/etc/passwd").unwrap_or_default()))
        .get(&uid)
        .cloned()
        .unwrap_or_else(|| uid.to_string())
}

/// Known local AI runtimes and model servers. Returns a short kind for
/// the window and the assistant ("ollama", "llama.cpp", "python model").
pub fn ai_kind(name: &str, cmdline: &str) -> Option<&'static str> {
    let n = name.to_ascii_lowercase();
    let c = cmdline.to_ascii_lowercase();
    const NAMED: &[(&str, &str)] = &[
        ("ollama", "ollama"),
        ("llama-server", "llama.cpp"),
        ("llama-cli", "llama.cpp"),
        ("llama-run", "llama.cpp"),
        ("llamafile", "llamafile"),
        ("koboldcpp", "koboldcpp"),
        ("lm studio", "LM Studio"),
        ("lmstudio", "LM Studio"),
        ("lms", "LM Studio"),
        ("localai", "LocalAI"),
        ("local-ai", "LocalAI"),
        ("vllm", "vLLM"),
        ("whisper", "whisper"),
        ("tts-server", "TTS"),
        ("piper", "TTS"),
        ("sd-server", "stable diffusion"),
        ("stable-diffusion", "stable diffusion"),
        ("comfyui", "ComfyUI"),
        ("invokeai", "InvokeAI"),
        ("text-generation", "text generation"),
        ("gpt4all", "GPT4All"),
        ("jan", "Jan"),
        ("mlc_llm", "MLC LLM"),
        ("bitty", "bitty"),
        ("supertonic", "TTS"),
    ];
    for (needle, kind) in NAMED {
        if n == *needle || n.starts_with(&format!("{needle}-")) || (needle.len() > 4 && n.contains(needle)) {
            return Some(kind);
        }
    }
    if [".gguf", ".safetensors", ".ggml", ".onnx"].iter().any(|ext| c.contains(ext)) {
        return Some("model");
    }
    if n.starts_with("python") || n.starts_with("uvicorn") || n.starts_with("gunicorn") {
        const MODEL_HINTS: &[&str] = &[
            "comfyui", "comfy", "vllm", "transformers", "diffusers", "torch", "whisper", "llama", "ollama",
            "stable-diffusion", "stable_diffusion", "sd-webui", "webui.py", "text-generation", "kokoro", "tts",
            "musicgen", "audiocraft", "supertonic", "piper", "invokeai", "exllama", "huggingface", "model_server", "faster_whisper",
        ];
        if MODEL_HINTS.iter().any(|h| c.contains(h)) {
            return Some("python model");
        }
    }
    None
}

/// One row of the process list.
#[derive(Debug, Clone, Serialize)]
pub struct ProcInfo {
    pub pid: i32,
    pub ppid: i32,
    pub name: String,
    pub cmd: String,
    pub user: String,
    pub uid: u32,
    pub state: String,
    /// Share of one core (top's convention: a busy four-thread process can
    /// show 400).
    pub cpu: f64,
    pub mem: u64,
    pub mem_pct: f64,
    pub threads: u64,
    pub start: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ai: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_mem: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_busy: Option<f64>,
    /// Why it cannot be ended from here (the window disables the actions).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protected: Option<&'static str>,
    #[serde(skip)]
    pub session: i32,
    #[serde(skip)]
    pub exe: Option<String>,
    #[serde(skip)]
    pub cpu_ticks: u64,
}

pub fn state_name(c: char) -> &'static str {
    match c {
        'R' => "running",
        'S' => "sleeping",
        'D' => "waiting",
        'Z' => "zombie",
        'T' | 't' => "stopped",
        'I' => "idle",
        _ => "other",
    }
}

/// What does not change during a process's life (its uid, command line and
/// what follows from them), read once per process instead of every second.
struct Fixed {
    comm: String,
    uid: u32,
    user: String,
    cmd: String,
    name: String,
    ai: Option<&'static str>,
    seen: u64,
}

/// A scanner that remembers each process's fixed parts between scans, so a
/// scan reads only `/proc/<pid>/stat` for processes it already knows (one
/// read instead of three: about half the cost on the Atom).
#[derive(Default)]
pub struct Scanner {
    fixed: HashMap<(i32, u64), Fixed>,
    round: u64,
    buf: String,
}

impl Scanner {
    /// Every readable process, without CPU% (the sampler fills it from the
    /// previous reading).
    pub fn scan(&mut self, mem_total: u64) -> Vec<ProcInfo> {
        use std::io::Read;
        self.round += 1;
        let page = page_size();
        let mut out = Vec::new();
        let mut path = String::with_capacity(24);
        for pid in list_pids() {
            path.clear();
            {
                use std::fmt::Write;
                let _ = write!(path, "/proc/{pid}/stat");
            }
            self.buf.clear();
            let ok = fs::File::open(&path).and_then(|mut f| f.read_to_string(&mut self.buf)).is_ok();
            let Some(st) = ok.then(|| parse_stat(&self.buf)).flatten() else { continue };
            let round = self.round;
            let f = self.fixed.entry((pid, st.start)).or_insert_with(|| {
                let uid = read_uid(pid).unwrap_or(u32::MAX);
                let cmd = read_cmdline(pid);
                let name = display_name(&st.comm, &cmd);
                let ai = ai_kind(&name, &cmd);
                let mut cmd = cmd;
                if cmd.len() > 300 {
                    let mut cut = 300;
                    while !cmd.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    cmd.truncate(cut);
                }
                Fixed { comm: st.comm.clone(), uid, user: user_name(uid), cmd, name, ai, seen: round }
            });
            // A program that execs keeps its pid and start: follow its new name.
            if f.comm != st.comm {
                f.comm.clone_from(&st.comm);
                let cmd = read_cmdline(pid);
                f.name = display_name(&st.comm, &cmd);
                f.ai = ai_kind(&f.name, &cmd);
                f.cmd = cmd;
            }
            f.seen = round;
            let mem = st.rss_pages * page;
            out.push(ProcInfo {
                ai: f.ai,
                pid,
                ppid: st.ppid,
                user: f.user.clone(),
                uid: f.uid,
                state: state_name(st.state).to_string(),
                cpu: 0.0,
                mem,
                mem_pct: if mem_total > 0 { mem as f64 / mem_total as f64 * 100.0 } else { 0.0 },
                threads: st.threads,
                start: st.start,
                gpu_mem: None,
                gpu_busy: None,
                protected: None,
                session: st.session,
                exe: None,
                cpu_ticks: st.cpu_ticks,
                cmd: f.cmd.clone(),
                name: f.name.clone(),
            });
        }
        let round = self.round;
        self.fixed.retain(|_, f| f.seen == round);
        out
    }
}

/// Every readable process, without CPU% (the sampler fills it from the
/// previous reading). One-off: a [`Scanner`] is cheaper for repeated scans.
pub fn scan(mem_total: u64) -> Vec<ProcInfo> {
    let page = page_size();
    let mut out = Vec::new();
    for pid in list_pids() {
        let Some(st) = read_stat(pid) else { continue };
        let uid = read_uid(pid).unwrap_or(u32::MAX);
        let cmd = read_cmdline(pid);
        let name = display_name(&st.comm, &cmd);
        let mem = st.rss_pages * page;
        let mut cmd_short = cmd.clone();
        if cmd_short.len() > 300 {
            let mut cut = 300;
            while !cmd_short.is_char_boundary(cut) {
                cut -= 1;
            }
            cmd_short.truncate(cut);
        }
        out.push(ProcInfo {
            ai: ai_kind(&name, &cmd),
            pid,
            ppid: st.ppid,
            user: user_name(uid),
            uid,
            state: state_name(st.state).to_string(),
            cpu: 0.0,
            mem,
            mem_pct: if mem_total > 0 { mem as f64 / mem_total as f64 * 100.0 } else { 0.0 },
            threads: st.threads,
            start: st.start,
            gpu_mem: None,
            gpu_busy: None,
            protected: None,
            session: st.session,
            exe: None,
            cpu_ticks: st.cpu_ticks,
            cmd: cmd_short,
            name,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_with_odd_names() {
        let s = parse_stat("1234 (Web (Content) x) S 1000 1234 1234 0 -1 4194560 100 0 0 0 250 50 0 0 20 0 7 0 98765 1000000 2500 18446744073709551615").unwrap();
        assert_eq!(s.pid, 1234);
        assert_eq!(s.comm, "Web (Content) x");
        assert_eq!(s.state, 'S');
        assert_eq!(s.ppid, 1000);
        assert_eq!(s.session, 1234);
        assert_eq!(s.cpu_ticks, 300);
        assert_eq!(s.threads, 7);
        assert_eq!(s.start, 98765);
        assert_eq!(s.rss_pages, 2500);
    }

    #[test]
    fn names_and_users() {
        assert_eq!(display_name("tts-server", "/opt/x/tts-server --port 1"), "tts-server");
        assert_eq!(display_name("shiny-plugin-mo", "/usr/lib/shiny-plugin-monitor"), "shiny-plugin-monitor");
        assert_eq!(display_name("bash", ""), "bash");
        let u = parse_passwd("root:x:0:0:root:/root:/bin/bash\neev:x:1000:1000::/home/eev:/bin/bash\n");
        assert_eq!(u.get(&1000).map(String::as_str), Some("eev"));
    }

    #[test]
    fn ai_runtimes_are_recognised() {
        assert_eq!(ai_kind("ollama", "/usr/bin/ollama serve"), Some("ollama"));
        assert_eq!(ai_kind("llama-server", "llama-server -m x.gguf"), Some("llama.cpp"));
        assert_eq!(ai_kind("python3", "python3 main.py --listen # ComfyUI"), Some("python model"));
        assert_eq!(ai_kind("python3", "python3 -m http.server"), None);
        assert_eq!(ai_kind("bash", "bash"), None);
        assert_eq!(ai_kind("bitty-stage", "bitty-stage -m model.gguf"), Some("bitty"));
        assert_eq!(ai_kind("server", "./server -m /models/x.gguf"), Some("model"));
        assert_eq!(ai_kind("janus", "janus"), None);
    }
}
