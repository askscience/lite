//! Languages: Lite's 26 interface languages, the Vosk model of each (where
//! alphacephei publishes one) and the eSpeak NG voice.
//!
//! Every model is pinned by URL, size and SHA-256 (computed once from the
//! published archive). A `small` model (40-140 MB, about 250 MB of RAM
//! loaded) is what minimal and mid machines use; a `large` one (an `lgraph`
//! model of 100-350 MB, or a full model of 1-2 GB that wants 3-6 GB of RAM)
//! is offered on strong machines. Languages without a model listen through
//! a remote engine and say so.

/// One downloadable Vosk model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoskModel {
    /// Archive and folder name, `vosk-model-small-it-0.22`.
    pub name: &'static str,
    /// Bytes of the zip archive.
    pub size: u64,
    pub sha256: &'static str,
    /// About how much RAM it takes loaded, in MiB.
    pub ram_mib: u32,
}

impl VoskModel {
    pub fn url(&self) -> String {
        format!("https://alphacephei.com/vosk/models/{}.zip", self.name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lang {
    /// Lite's code, `it`.
    pub code: &'static str,
    /// The eSpeak NG voice for it.
    pub espeak: &'static str,
    /// The OpenAI-compatible `language` (ISO 639-1).
    pub iso: &'static str,
    pub small: Option<VoskModel>,
    pub large: Option<VoskModel>,
}

const fn m(name: &'static str, size: u64, sha256: &'static str, ram_mib: u32) -> Option<VoskModel> {
    Some(VoskModel { name, size, sha256, ram_mib })
}

const fn l(code: &'static str, espeak: &'static str, small: Option<VoskModel>, large: Option<VoskModel>) -> Lang {
    Lang { code, espeak, iso: code, small, large }
}

/// Lite's languages, in the order of its catalogs.
pub const LANGS: [Lang; 26] = [
    l("bg", "bg", None, None),
    l("cs", "cs", m("vosk-model-small-cs-0.4-rhasspy", 46088666, "287c3bbefc8ad67b4ab9636eecef3d62acc3719990777d03e226db5a7f19fbda", 300), None),
    l("da", "da", None, None),
    l("de", "de", m("vosk-model-small-de-0.15", 46499967, "b7e53c90b1f0a38456f4cd62b366ecd58803cd97cd42b06438e2c131713d5e43", 300), m("vosk-model-de-0.21", 2031717803, "245060756f8d8394fc5b13639cf220b7620205795f30f37b6823878d4f603b2a", 4000)),
    l("el", "el", None, m("vosk-model-el-gr-0.7", 1115076503, "59684f024e1db4ab63587c3cd5cc7ea3096b69a086cb275dbe017d7732e148e4", 3000)),
    l("en", "en-us", m("vosk-model-small-en-us-0.15", 41205931, "30f26242c4eb449f948e42cb302dd7a686cb29a3423a8367f99ff41780942498", 300), m("vosk-model-en-us-0.22-lgraph", 130557655, "d9838b4aaa82a75c4a17f5aca300eaca129aaab2a7cbf951bafbb500eb9c4334", 1000)),
    l("es", "es", m("vosk-model-small-es-0.42", 39817833, "09b239888f633ef2f0b4e09736e3d9936acfd810bc65d53fad45261762c6511f", 300), m("vosk-model-es-0.42", 1484681703, "bbbfaf9239bed5dcb0d140886b5834fcc13c13c7fb2f2799ae790f03ff20bfce", 3500)),
    l("et", "et", None, None),
    l("fi", "fi", None, None),
    l("fr", "fr", m("vosk-model-small-fr-0.22", 42233323, "cabf6180e177eb9b3a9a9d43a437bd5e549f3a7d09525e5d69a3fed787be12ad", 300), m("vosk-model-fr-0.22", 1523026348, "b26c34e5ea1b9f9dee6cef5e910a1d93e9adb60f1a0a3f85c069976aec481e46", 3500)),
    l("ga", "ga", None, None),
    l("hr", "hr", None, None),
    l("hu", "hu", None, None),
    l("it", "it", m("vosk-model-small-it-0.22", 49665141, "9ec65e75861d1c6c2e457cccd932705340dcdf233f5b239f00733b4de0bf3267", 300), m("vosk-model-it-0.22", 1306765292, "5cdc9f0f596e3db270b92fc4c1fd0f1a3e3d5d19ae0d30b69fc008639257de09", 3500)),
    l("lt", "lt", None, None),
    l("lv", "lv", None, None),
    l("mt", "mt", None, None),
    l("nl", "nl", m("vosk-model-small-nl-0.22", 40441176, "039811c3b829de64e4f123a9f684a53784005b212a346ac0b899dc7efce2ed0a", 300), m("vosk-model-nl-spraakherkenning-0.6-lgraph", 105951663, "ad3bdd17d19c99b6b9235669346fe79e871ecf0163b0b1efbe6d6b1ea88d9b5d", 1000)),
    l("pl", "pl", m("vosk-model-small-pl-0.22", 52979372, "c4cd16498ea544f446f9e9a55cbd602b71cfe5a2b6f2b0834d81e1b6fce15f0d", 300), None),
    l("pt", "pt", m("vosk-model-small-pt-0.3", 32453112, "6e1ce909032e1afa7a88e68a3d628ecafff302bdf195befab308826c395e93b7", 300), m("vosk-model-pt-fb-v0.1.1-pruned", 1223922169, "f197db8d66a53e1ae4332dc599b4c035271a0ffe0c6ac0636f341184cea8d830", 3000)),
    l("ro", "ro", None, None),
    l("ru", "ru", m("vosk-model-small-ru-0.22", 46236750, "961d5ff98a17f4aa6de69864d0aa71fa5bac682301d2b5d17a3f24c5c99a46d4", 300), m("vosk-model-ru-0.42", 1937602113, "00eb9e5ed8230492da1acf702cd3548e1282256a5fdde8f188253e77217e9429", 5000)),
    l("sk", "sk", None, None),
    l("sl", "sl", None, None),
    l("sv", "sv", m("vosk-model-small-sv-rhasspy-0.15", 303504931, "5b54f2ca8cacf9766588d05f6c8ca7e8921f054f050726e29d3516e78aefe054", 600), None),
    l("uk", "uk", m("vosk-model-small-uk-v3-small", 143914407, "ee05b6a8c796c53c61cd1c821d38e897e5bd67b4d691d8797ec8f9e5100d4247", 400), m("vosk-model-uk-v3-lgraph", 340762018, "01aae714d1d2d392f73841c2dfcb18f486925ecab79b9ad4850a42070da64f6d", 1200)),
];

/// The entry for `code` (`it`, `pt-BR`, `en_US.UTF-8` all work).
/// The language's own name (`Italiano`), for pickers in every interface language.
pub fn endonym(code: &str) -> &'static str {
    match code {
        "bg" => "Български",
        "cs" => "Čeština",
        "da" => "Dansk",
        "de" => "Deutsch",
        "el" => "Ελληνικά",
        "en" => "English",
        "es" => "Español",
        "et" => "Eesti",
        "fi" => "Suomi",
        "fr" => "Français",
        "ga" => "Gaeilge",
        "hr" => "Hrvatski",
        "hu" => "Magyar",
        "it" => "Italiano",
        "lt" => "Lietuvių",
        "lv" => "Latviešu",
        "mt" => "Malti",
        "nl" => "Nederlands",
        "pl" => "Polski",
        "pt" => "Português",
        "ro" => "Română",
        "ru" => "Русский",
        "sk" => "Slovenčina",
        "sl" => "Slovenščina",
        "sv" => "Svenska",
        "uk" => "Українська",
        _ => "",
    }
}

pub fn find(code: &str) -> Option<&'static Lang> {
    let base: String = code.chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase();
    LANGS.iter().find(|l| l.code == base)
}

/// Every pinned model, small and large.
pub fn all_models() -> impl Iterator<Item = &'static VoskModel> {
    LANGS.iter().flat_map(|l| l.small.iter().chain(l.large.iter()))
}

/// The interface language: `LITE_LANG`, else the one chosen in Settings
/// (`~/.config/lite/language`), else the POSIX locale, else `en` (the rule of
/// `lite_ui::i18n::language`).
pub fn interface() -> String {
    let chosen = std::fs::read_to_string(crate::paths::config_dir().join("language")).ok();
    pick(|var| std::env::var(var).ok(), chosen)
}

fn pick(env: impl Fn(&str) -> Option<String>, chosen: Option<String>) -> String {
    let code = |v: String| {
        let code: String = v.trim().chars().take_while(|c| c.is_ascii_alphabetic()).collect::<String>().to_ascii_lowercase();
        (code.len() >= 2 && code != "posix").then_some(code)
    };
    env("LITE_LANG")
        .and_then(code)
        .or_else(|| chosen.and_then(code))
        .or_else(|| ["LITE_SYSTEM_LANG", "LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|v| env(v).and_then(code)))
        .unwrap_or_else(|| "en".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_chosen_in_settings_wins_over_the_system_one() {
        let system = |v: &str| (v == "LANG").then(|| "en_US.UTF-8".to_string());
        assert_eq!(pick(system, Some("it\n".into())), "it");
        assert_eq!(pick(system, Some(String::new())), "en");
        assert_eq!(pick(system, None), "en");
        assert_eq!(pick(|v| (v == "LITE_LANG").then(|| "fr".into()), Some("it".into())), "fr");
        assert_eq!(pick(|v| Some(if v == "LANG" { "de_DE" } else { "C" }.into()), None), "de");
    }

    #[test]
    fn every_model_is_pinned() {
        for m in all_models() {
            assert_eq!(m.sha256.len(), 64, "{}", m.name);
            assert!(m.sha256.bytes().all(|b| b.is_ascii_hexdigit()), "{}", m.name);
            assert!(m.size > 1_000_000);
            assert!(m.url().starts_with("https://alphacephei.com/vosk/models/vosk-model-"));
        }
    }

    #[test]
    fn every_language_has_its_name() {
        assert!(LANGS.iter().all(|l| !endonym(l.code).is_empty()));
    }

    #[test]
    fn codes() {
        assert_eq!(find("it_IT.UTF-8").unwrap().code, "it");
        assert_eq!(find("pt-BR").unwrap().code, "pt");
        assert!(find("xx").is_none());
        assert!(find("fi").unwrap().small.is_none());
        assert_eq!(LANGS.len(), 26);
        let mut codes: Vec<_> = LANGS.iter().map(|l| l.code).collect();
        codes.dedup();
        assert_eq!(codes.len(), 26);
    }
}
