//! Which engine listens and which speaks, by the machine's tier
//! ([`lite_hw::Tier`]), the settings and what is installed.
//!
//! | Tier | Listening (auto) | Speaking (auto) |
//! |---|---|---|
//! | minimal | remote when set up, Vosk small | remote when set up, eSpeak NG |
//! | mid | Faster Whisper when a model is downloaded, Vosk small, remote when set up | Piper when a voice is downloaded, eSpeak NG |
//! | strong, gpu | Faster Whisper when a model is downloaded, Vosk large when downloaded (else small), remote when set up | Piper when a voice is downloaded, eSpeak NG |
//!
//! A setting other than `auto` puts its engine first and keeps the others
//! as fallbacks (`off` turns the direction off). A language without a Vosk
//! model listens with Faster Whisper or remotely, and says so when neither is
//! there. On the netbook Faster Whisper is slow: only when the setting says
//! `whisper`.
//! eSpeak NG speaks every language of Lite and is always the last resort.
//! Piper is never chosen automatically on the netbook (about real time
//! there): only when the setting says `piper`. Qwen3-TTS is never chosen
//! automatically: only when the setting says `qwen`, its engine is there and
//! it speaks the language; what `auto` would choose takes over otherwise.

use lite_hw::Tier;

use crate::config::Config;
use crate::lang::{Lang, VoskModel};
use crate::piper::PiperVoice;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stt {
    Vosk(VoskModel),
    /// With this model.
    Whisper(&'static str),
    Remote,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tts {
    Espeak,
    Piper(&'static PiperVoice),
    /// With this size of the model.
    Qwen(&'static str),
    Remote,
}

impl Stt {
    pub fn name(&self) -> String {
        match self {
            Stt::Vosk(m) => format!("vosk {}", m.name),
            Stt::Whisper(m) => format!("whisper {m}"),
            Stt::Remote => "remote".into(),
        }
    }
}

impl Tts {
    pub fn name(&self) -> String {
        match self {
            Tts::Espeak => "espeak".into(),
            Tts::Piper(v) => format!("piper {}", v.key),
            Tts::Qwen(m) => format!("qwen {m}"),
            Tts::Remote => "remote".into(),
        }
    }
}

/// What the plan needs to know about this machine.
#[derive(Clone, Copy, Debug)]
pub struct Facts {
    pub tier: Tier,
    /// A remote speech-to-text endpoint is set up.
    pub remote_stt: bool,
    pub remote_tts: bool,
    /// The language's large model is downloaded.
    pub large_installed: bool,
    /// Vosk and eSpeak NG are built into this binary.
    pub offline: bool,
    /// The Piper voice for the language, downloaded, with its helper there.
    pub piper: Option<&'static PiperVoice>,
    /// The size of Qwen3-TTS that would speak the language.
    pub qwen: Option<&'static str>,
    /// The model of Faster Whisper that would hear the language.
    pub whisper: Option<&'static str>,
}

/// The Vosk model to use for `lang`, if any.
pub fn vosk_model(cfg: &Config, lang: &Lang, f: &Facts) -> Option<VoskModel> {
    match cfg.vosk_size.as_str() {
        "large" => lang.large.or(lang.small),
        "small" => lang.small.or(lang.large),
        _ => {
            let strong = f.tier >= Tier::Strong;
            if strong && f.large_installed {
                lang.large.or(lang.small)
            } else if lang.small.is_some() {
                lang.small
            } else if strong {
                // Greek: only a large model exists.
                lang.large
            } else {
                None
            }
        }
    }
}

/// Listening engines, best first. Empty: nothing can listen in this language.
pub fn stt(cfg: &Config, lang: &Lang, f: &Facts) -> Vec<Stt> {
    let vosk = if f.offline { vosk_model(cfg, lang, f).map(Stt::Vosk) } else { None };
    let remote = f.remote_stt.then_some(Stt::Remote);
    let whisper = f.whisper.map(Stt::Whisper);
    // On the netbook it takes over only where Vosk cannot.
    let quick = whisper.filter(|_| f.tier != Tier::Minimal || vosk.is_none());
    let order: [Option<Stt>; 3] = match cfg.stt.as_str() {
        "off" => [None, None, None],
        "whisper" => [whisper, vosk, remote],
        "vosk" => [vosk, remote, None],
        "remote" => [remote, quick, vosk],
        _ if f.tier == Tier::Minimal => [remote, vosk, quick],
        _ => [whisper, vosk, remote],
    };
    order.into_iter().flatten().collect()
}

/// Speaking engines, best first.
pub fn tts(cfg: &Config, f: &Facts) -> Vec<Tts> {
    let espeak = f.offline.then_some(Tts::Espeak);
    // Piper's phonemes come from eSpeak NG: no offline engines, no Piper.
    let piper = f.piper.filter(|_| f.offline).map(Tts::Piper);
    let remote = f.remote_tts.then_some(Tts::Remote);
    let order: [Option<Tts>; 3] = match cfg.tts.as_str() {
        "off" => [None, None, None],
        "espeak" => [espeak, remote, None],
        "piper" => [piper, espeak, remote],
        "qwen" => [f.qwen.map(Tts::Qwen), piper.filter(|_| f.tier != Tier::Minimal), espeak.or(remote)],
        "remote" => [remote, espeak, None],
        _ if f.tier == Tier::Minimal => [remote, espeak, None],
        // Remote speech is optional above the netbook: only when nothing local speaks.
        _ => [piper, espeak, if espeak.is_none() { remote } else { None }],
    };
    order.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::find;

    fn facts(tier: Tier, remote: bool) -> Facts {
        Facts { tier, remote_stt: remote, remote_tts: remote, large_installed: false, offline: true, piper: None, qwen: None, whisper: None }
    }

    #[test]
    fn the_netbook_prefers_remote_when_set_up() {
        let c = Config::default();
        let it = find("it").unwrap();
        assert_eq!(stt(&c, it, &facts(Tier::Minimal, true)), vec![Stt::Remote, Stt::Vosk(it.small.unwrap())]);
        assert_eq!(stt(&c, it, &facts(Tier::Minimal, false)), vec![Stt::Vosk(it.small.unwrap())]);
        assert_eq!(tts(&c, &facts(Tier::Minimal, true)), vec![Tts::Remote, Tts::Espeak]);
        assert_eq!(tts(&c, &facts(Tier::Minimal, false)), vec![Tts::Espeak]);
    }

    #[test]
    fn mid_machines_stay_local() {
        let c = Config::default();
        let it = find("it").unwrap();
        assert_eq!(stt(&c, it, &facts(Tier::Mid, true)), vec![Stt::Vosk(it.small.unwrap()), Stt::Remote]);
        assert_eq!(tts(&c, &facts(Tier::Mid, true)), vec![Tts::Espeak]);
    }

    #[test]
    fn strong_machines_use_the_large_model_once_downloaded() {
        let c = Config::default();
        let en = find("en").unwrap();
        let mut f = facts(Tier::Strong, false);
        assert_eq!(stt(&c, en, &f), vec![Stt::Vosk(en.small.unwrap())]);
        f.large_installed = true;
        assert_eq!(stt(&c, en, &f), vec![Stt::Vosk(en.large.unwrap())]);
        // Greek has only a large model: strong machines can use it, others cannot.
        let el = find("el").unwrap();
        assert_eq!(stt(&c, el, &f), vec![Stt::Vosk(el.large.unwrap())]);
        assert!(stt(&c, el, &facts(Tier::Mid, false)).is_empty());
    }

    #[test]
    fn languages_without_a_model_listen_remotely_only() {
        let c = Config::default();
        let fi = find("fi").unwrap();
        assert_eq!(stt(&c, fi, &facts(Tier::Mid, true)), vec![Stt::Remote]);
        assert!(stt(&c, fi, &facts(Tier::Mid, false)).is_empty());
    }

    #[test]
    fn whisper_listens_first_once_downloaded() {
        let (it, fi) = (find("it").unwrap(), find("fi").unwrap());
        let vosk = Stt::Vosk(it.small.unwrap());
        let whisper = Stt::Whisper("tiny");
        let on = |tier| Facts { whisper: Some("tiny"), ..facts(tier, true) };
        let set = |s: &str| Config { stt: s.into(), ..Config::default() };
        assert_eq!(stt(&set("auto"), it, &on(Tier::Mid)), vec![whisper, vosk, Stt::Remote]);
        assert_eq!(stt(&set("vosk"), it, &on(Tier::Mid)), vec![vosk, Stt::Remote]);
        assert_eq!(stt(&set("remote"), it, &on(Tier::Mid)), vec![Stt::Remote, whisper, vosk]);
        // The netbook: only when asked for, or where Vosk has no model.
        assert_eq!(stt(&set("auto"), it, &on(Tier::Minimal)), vec![Stt::Remote, vosk]);
        assert_eq!(stt(&set("whisper"), it, &on(Tier::Minimal)), vec![whisper, vosk, Stt::Remote]);
        assert_eq!(stt(&set("auto"), fi, &on(Tier::Minimal)), vec![Stt::Remote, whisper]);
        // Asked for and not downloaded: Vosk listens.
        assert_eq!(stt(&set("whisper"), it, &facts(Tier::Mid, false)), vec![vosk]);
        assert_eq!(whisper.name(), "whisper tiny");
    }

    #[test]
    fn settings_override_the_tier() {
        let it = find("it").unwrap();
        let c = Config { stt: "remote".into(), tts: "remote".into(), ..Config::default() };
        assert_eq!(stt(&c, it, &facts(Tier::Strong, true))[0], Stt::Remote);
        assert_eq!(tts(&c, &facts(Tier::Strong, true)), vec![Tts::Remote, Tts::Espeak]);
        let c = Config { stt: "off".into(), tts: "off".into(), ..Config::default() };
        assert!(stt(&c, it, &facts(Tier::Mid, true)).is_empty());
        assert!(tts(&c, &facts(Tier::Mid, true)).is_empty());
        let c = Config { vosk_size: "large".into(), ..Config::default() };
        assert_eq!(stt(&c, it, &facts(Tier::Minimal, false)), vec![Stt::Vosk(it.large.unwrap())]);
    }

    #[test]
    fn piper_speaks_first_above_the_netbook_once_downloaded() {
        let c = Config::default();
        let v = crate::piper::find("it_IT-riccardo-x_low").unwrap();
        let f = Facts { piper: Some(v), ..facts(Tier::Mid, true) };
        assert_eq!(tts(&c, &f), vec![Tts::Piper(v), Tts::Espeak]);
        // The netbook keeps eSpeak NG unless Piper is asked for.
        let f = Facts { piper: Some(v), ..facts(Tier::Minimal, false) };
        assert_eq!(tts(&c, &f), vec![Tts::Espeak]);
        let p = Config { tts: "piper".into(), ..Config::default() };
        assert_eq!(tts(&p, &f), vec![Tts::Piper(v), Tts::Espeak]);
        // Asked for but not downloaded: eSpeak NG speaks.
        assert_eq!(tts(&p, &facts(Tier::Mid, false)), vec![Tts::Espeak]);
        let e = Config { tts: "espeak".into(), ..Config::default() };
        assert_eq!(tts(&e, &Facts { piper: Some(v), ..facts(Tier::Strong, false) }), vec![Tts::Espeak]);
        assert_eq!(Tts::Piper(v).name(), "piper it_IT-riccardo-x_low");
    }

    #[test]
    fn qwen_speaks_only_when_asked_and_ready() {
        let v = crate::piper::find("it_IT-riccardo-x_low").unwrap();
        let f = Facts { qwen: Some("0.6b"), piper: Some(v), ..facts(Tier::Gpu, false) };
        assert_eq!(tts(&Config::default(), &f), vec![Tts::Piper(v), Tts::Espeak]);
        let q = Config { tts: "qwen".into(), ..Config::default() };
        assert_eq!(tts(&q, &f), vec![Tts::Qwen("0.6b"), Tts::Piper(v), Tts::Espeak]);
        assert_eq!(tts(&q, &Facts { tier: Tier::Minimal, ..f }), vec![Tts::Qwen("0.6b"), Tts::Espeak]);
        // No engine, no model, or a language it does not speak.
        assert_eq!(tts(&q, &Facts { qwen: None, ..f }), vec![Tts::Piper(v), Tts::Espeak]);
        assert_eq!(Tts::Qwen("1.7b").name(), "qwen 1.7b");
    }

    #[test]
    fn a_build_without_offline_engines_uses_remote_only() {
        let c = Config::default();
        let it = find("it").unwrap();
        let f = Facts { offline: false, ..facts(Tier::Mid, true) };
        assert_eq!(stt(&c, it, &f), vec![Stt::Remote]);
        assert_eq!(tts(&c, &f), vec![Tts::Remote]);
    }
}
