//! The pages of the window's top, the categories they are made of and the search index.
//!
//! Every setting a page shows is in [`INDEX`] by the i18n key of its title,
//! so the search finds it in any language and jumps to it: the page records
//! where each title is drawn (`View::marks`), Settings scrolls there and
//! marks the row for a moment (LiteAura's `revealSetting`).

use lite_core::text::fold;
use lite_ui::i18n;

use crate::assistant::web;

/// A category: a part of a page, or a page.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Cat {
    /// The Overview.
    Home,
    Appearance,
    Desktop,
    Display,
    Sound,
    Network,
    Sync,
    Assistant,
    /// The MCP servers: under Assistant, not in [`CATS`].
    Tools,
    Voice,
    /// The mouse and the touchpad.
    Input,
    Keyboard,
    Language,
    Apps,
    Updates,
    About,
}

/// The categories with settings of their own, as the search and the launcher list them.
pub const CATS: [Cat; 14] = [
    Cat::Appearance, Cat::Desktop, Cat::Display, Cat::Sound, Cat::Network, Cat::Sync, Cat::Assistant, Cat::Voice, Cat::Input, Cat::Keyboard, Cat::Language, Cat::Apps, Cat::Updates, Cat::About,
];

/// A page of the strip in the window's top.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Group {
    Home,
    Look,
    Devices,
    Network,
    Assistant,
    System,
}

pub const GROUPS: [Group; 6] = [Group::Home, Group::Look, Group::Devices, Group::Network, Group::Assistant, Group::System];

/// A part of a page that a chip under its title leads to: the name's key, the category it
/// is in and the setting to bring into view.
pub struct Section {
    pub name: &'static str,
    pub cat: Cat,
    pub mark: &'static str,
}

const fn s(name: &'static str, cat: Cat, mark: &'static str) -> Section {
    Section { name, cat, mark }
}

impl Group {
    /// The category it opens on.
    pub fn first(self) -> Cat {
        match self {
            Group::Home => Cat::Home,
            Group::Look => Cat::Appearance,
            Group::Devices => Cat::Display,
            Group::Network => Cat::Network,
            Group::Assistant => Cat::Assistant,
            Group::System => Cat::Updates,
        }
    }

    pub fn title(self) -> &'static str {
        i18n::t(match self {
            Group::Home => "plugin.monitor.overview",
            Group::Look => "settings.section.appearance",
            Group::Devices => "plugin.scanprint.section.devices",
            Group::Network => "hud.network",
            Group::Assistant => "settings.section.assistant",
            Group::System => "lite.settings.about.system",
        })
    }

    pub fn icon(self) -> &'static str {
        match self {
            Group::Home => "ui/home",
            Group::Look => "ui/palette",
            Group::Devices => "ui/monitor",
            Group::Network => "ui/network",
            Group::Assistant => "ui/brain",
            Group::System => "ui/settings",
        }
    }

    pub fn sections(self) -> &'static [Section] {
        const LOOK: &[Section] = &[
            s("settings.appearance.theme", Cat::Appearance, "settings.appearance.theme"),
            s("settings.desktop.mode.windows", Cat::Desktop, "settings.desktop.layout"),
            s("lite.settings.dock", Cat::Desktop, "lite.settings.show_dock"),
            s("hud.clipboardHistory", Cat::Desktop, "hud.clipboardHistory"),
            s("widgets.title", Cat::Desktop, "lite.settings.widgets_edit"),
        ];
        const DEVICES: &[Section] = &[
            s("common.display", Cat::Display, "lite.settings.screens"),
            s("hud.sound", Cat::Sound, "touchbar.volume"),
            s("settings.section.pointer", Cat::Input, "settings.pointer.speed"),
            s("settings.section.keyboard", Cat::Keyboard, "settings.keyboard.hwLayout"),
            s("settings.lock.title", Cat::Display, "settings.lock.after"),
        ];
        const NETWORK: &[Section] = &[
            s("net.wifi", Cat::Network, "net.wifi"),
            s("settings.remote.ts.program", Cat::Network, "settings.remote.ts.program"),
            s("lite.settings.section.sync", Cat::Sync, "lite.settings.sync.on"),
        ];
        const ASSISTANT: &[Section] = &[
            s("settings.assistant.model", Cat::Assistant, "settings.assistant.enabled"),
            s("settings.section.voice", Cat::Voice, "settings.voice.language"),
            s("settings.section.images", Cat::Assistant, "settings.section.images"),
            s("lite.settings.music.title", Cat::Assistant, "lite.settings.music.title"),
            s("lite.settings.section.tools", Cat::Tools, "lite.settings.tools.add"),
            s(web::TITLE, Cat::Assistant, web::TITLE),
        ];
        const SYSTEM: &[Section] = &[
            s("plugins.tabUpdates", Cat::Updates, "lite.settings.updates_check"),
            s("settings.voice.language", Cat::Language, "settings.system.interfaceLanguage"),
            s("lite.settings.section.apps", Cat::Apps, "lite.settings.apps.web"),
            s("plugins.about", Cat::About, "lite.settings.about.tier"),
        ];
        match self {
            Group::Home => &[],
            Group::Look => LOOK,
            Group::Devices => DEVICES,
            Group::Network => NETWORK,
            // The last one only where the assistant searches the web.
            Group::Assistant => &ASSISTANT[..ASSISTANT.len() - usize::from(!web::here())],
            Group::System => SYSTEM,
        }
    }
}

impl Cat {
    pub fn group(self) -> Group {
        match self {
            Cat::Home => Group::Home,
            Cat::Appearance | Cat::Desktop => Group::Look,
            Cat::Display | Cat::Sound | Cat::Input | Cat::Keyboard => Group::Devices,
            Cat::Network | Cat::Sync => Group::Network,
            Cat::Assistant | Cat::Voice | Cat::Tools => Group::Assistant,
            Cat::Updates | Cat::Language | Cat::Apps | Cat::About => Group::System,
        }
    }

    /// The categories that show together with this one, itself included.
    pub fn page(self) -> &'static [Cat] {
        match self {
            Cat::Home => &[Cat::Home],
            Cat::Appearance | Cat::Desktop => &[Cat::Appearance, Cat::Desktop],
            Cat::Display | Cat::Sound | Cat::Input | Cat::Keyboard => &[Cat::Display, Cat::Sound, Cat::Input, Cat::Keyboard],
            Cat::Network | Cat::Sync => &[Cat::Network, Cat::Sync],
            Cat::Assistant => &[Cat::Assistant],
            Cat::Voice => &[Cat::Voice],
            Cat::Tools => &[Cat::Tools],
            Cat::Updates | Cat::Language | Cat::Apps | Cat::About => &[Cat::Updates, Cat::Language, Cat::Apps, Cat::About],
        }
    }

    /// The word used on the command line and in messages (`lite-settings open sound`).
    pub fn id(self) -> &'static str {
        match self {
            Cat::Home => "home",
            Cat::Appearance => "appearance",
            Cat::Desktop => "desktop",
            Cat::Input => "input",
            Cat::Keyboard => "keyboard",
            Cat::Display => "display",
            Cat::Sound => "sound",
            Cat::Network => "network",
            Cat::Sync => "sync",
            Cat::Assistant => "assistant",
            Cat::Tools => "tools",
            Cat::Voice => "voice",
            Cat::Apps => "apps",
            Cat::Language => "language",
            Cat::Updates => "updates",
            Cat::About => "about",
        }
    }

    pub fn from_id(id: &str) -> Option<Cat> {
        CATS.into_iter().chain([Cat::Home, Cat::Tools]).find(|c| c.id() == id.trim())
    }

    /// Its icon in the icon library.
    pub fn icon(self) -> &'static str {
        match self {
            Cat::Home => "ui/home",
            Cat::Appearance => "ui/palette",
            Cat::Desktop => "ui/window",
            Cat::Input => "ui/mouse",
            Cat::Keyboard => "ui/keyboard",
            Cat::Display => "ui/monitor",
            Cat::Sound => "ui/volume",
            Cat::Network => "ui/network",
            Cat::Sync => "ui/refresh",
            Cat::Assistant => "ui/brain",
            Cat::Tools => "ui/plugins",
            Cat::Voice => "ui/mic",
            Cat::Apps => "ui/launcher",
            Cat::Language => "ui/globe",
            Cat::Updates => "ui/download",
            Cat::About => "ui/info",
        }
    }

    /// The i18n key of its name (LiteAura's where it has one).
    pub fn title_key(self) -> &'static str {
        match self {
            Cat::Home => "plugin.monitor.overview",
            Cat::Appearance => "settings.section.appearance",
            Cat::Desktop => "settings.section.desktop",
            Cat::Input => "settings.section.pointer",
            Cat::Keyboard => "settings.section.keyboard",
            Cat::Display => "common.display",
            Cat::Sound => "hud.sound",
            Cat::Network => "hud.network",
            Cat::Sync => "lite.settings.section.sync",
            Cat::Assistant => "settings.section.assistant",
            Cat::Tools => "lite.settings.section.tools",
            Cat::Voice => "settings.section.voice",
            Cat::Apps => "lite.settings.section.apps",
            Cat::Language => "settings.voice.language",
            Cat::Updates => "plugins.tabUpdates",
            Cat::About => "plugins.about",
        }
    }

    pub fn desc_key(self) -> &'static str {
        match self {
            Cat::Home => "lite.settings.section.about.desc",
            Cat::Appearance => "settings.section.appearance.desc",
            Cat::Desktop => "lite.settings.section.desktop.desc",
            Cat::Input => "settings.section.pointer.desc",
            Cat::Keyboard => "settings.keyboard.physical",
            Cat::Display => "lite.settings.section.display.desc",
            Cat::Sound => "lite.settings.section.sound.desc",
            Cat::Network => "lite.settings.section.network.desc",
            Cat::Sync => "lite.settings.section.sync.desc",
            Cat::Assistant => "settings.section.assistant.desc",
            Cat::Tools => "lite.settings.section.tools.desc",
            Cat::Voice => "settings.section.voice.desc",
            Cat::Apps => "lite.settings.section.apps.desc",
            Cat::Language => "lite.settings.section.language.desc",
            Cat::Updates => "lite.settings.section.updates.desc",
            Cat::About => "lite.settings.section.about.desc",
        }
    }

    pub fn title(self) -> &'static str {
        i18n::t(self.title_key())
    }

    pub fn desc(self) -> &'static str {
        i18n::t(self.desc_key())
    }
}

/// One searchable setting: its category and the i18n key of its title (the
/// mark the page records where it draws it).
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub cat: Cat,
    pub key: &'static str,
    /// An i18n key of more words the search matches (not shown), or "".
    pub also: &'static str,
}

const fn e(cat: Cat, key: &'static str) -> Entry {
    Entry { cat, key, also: "" }
}

const fn ea(cat: Cat, key: &'static str, also: &'static str) -> Entry {
    Entry { cat, key, also }
}

/// Every setting, in page order.
pub const INDEX: &[Entry] = &[
    e(Cat::Appearance, "lite.settings.content_color"),
    ea(Cat::Appearance, "lite.settings.animations", "lite.settings.reduced_motion"),
    ea(Cat::Appearance, "lite.settings.blur", "settings.appearance.glassBlur"),
    e(Cat::Appearance, "lite.settings.text_size"),
    e(Cat::Appearance, "settings.appearance.theme"),
    e(Cat::Appearance, "lite.settings.theme_editor"),
    e(Cat::Appearance, "lite.settings.icon_set"),
    e(Cat::Appearance, "lite.settings.tinted_icons"),
    e(Cat::Appearance, "settings.appearance.windowOpacity"),
    ea(Cat::Appearance, "settings.appearance.background.heading", "lite.settings.search.wallpaper"),
    ea(Cat::Appearance, "settings.appearance.background.animated", "settings.appearance.background.heading"),
    e(Cat::Desktop, "settings.desktop.layout"),
    e(Cat::Desktop, "settings.desktop.gap"),
    e(Cat::Desktop, "hud.windowMenu"),
    e(Cat::Desktop, "lite.settings.show_dock"),
    e(Cat::Desktop, "lite.settings.intellihide"),
    e(Cat::Desktop, "lite.settings.icon_size"),
    e(Cat::Desktop, "lite.settings.dock_apps"),
    e(Cat::Desktop, "hud.clipboardHistory"),
    e(Cat::Desktop, "lite.settings.clipboard.keep"),
    e(Cat::Desktop, "lite.settings.clipboard.size"),
    e(Cat::Desktop, "lite.settings.widgets_edit"),
    e(Cat::Desktop, "lite.settings.widgets_add"),
    e(Cat::Display, "settings.power.screenBrightness"),
    e(Cat::Display, "lite.settings.screens"),
    e(Cat::Display, "lite.settings.screens.scale"),
    e(Cat::Display, "lite.settings.screens.resolution"),
    e(Cat::Display, "lite.settings.screens.rate"),
    e(Cat::Display, "settings.lock.after"),
    e(Cat::Display, "lite.settings.lock.screen_off"),
    e(Cat::Display, "lite.settings.lock.on_suspend"),
    e(Cat::Display, "lite.settings.lock.music"),
    e(Cat::Display, "lite.settings.lock.notifications"),
    e(Cat::Sound, "touchbar.volume"),
    e(Cat::Sound, "touchbar.mute.label"),
    e(Cat::Sound, "lite.settings.sound_devices"),
    e(Cat::Network, "net.wifi"),
    e(Cat::Network, "hud.bluetooth"),
    e(Cat::Network, "settings.remote.ts.program"),
    e(Cat::Network, "settings.remote.publicUrl"),
    e(Cat::Sync, "lite.settings.sync.on"),
    e(Cat::Sync, "lite.settings.sync.name"),
    ea(Cat::Sync, "lite.settings.sync.add", "lite.settings.sync.computers"),
    e(Cat::Sync, "lite.settings.sync.settings"),
    e(Cat::Sync, "lite.settings.sync.themes"),
    e(Cat::Sync, "lite.settings.sync.ai"),
    ea(Cat::Sync, "lite.settings.sync.keys", "lite.settings.sync.ai"),
    ea(Cat::Sync, "lite.settings.sync.bookmarks", "lite.settings.sync.browser"),
    ea(Cat::Sync, "lite.settings.sync.history", "lite.settings.sync.browser"),
    ea(Cat::Sync, "lite.settings.sync.passwords", "lite.settings.sync.browser"),
    ea(Cat::Sync, "lite.settings.sync.hand", "lite.settings.sync.browser"),
    ea(Cat::Sync, "lite.settings.sync.paper", "lite.settings.sync.servers"),
    ea(Cat::Sync, "lite.settings.sync.net.local", "lite.settings.sync.way"),
    ea(Cat::Sync, "lite.settings.sync.net.public", "lite.settings.sync.way"),
    ea(Cat::Sync, "lite.settings.sync.net.own", "lite.settings.sync.way"),
    e(Cat::Assistant, "settings.assistant.enabled"),
    e(Cat::Assistant, "settings.assistant.name"),
    e(Cat::Assistant, "settings.assistant.savedSetups"),
    e(Cat::Assistant, "settings.assistant.summaryModel"),
    e(Cat::Assistant, "chat.thinking"),
    e(Cat::Assistant, "settings.assistant.provider"),
    e(Cat::Assistant, "settings.assistant.apiKey"),
    e(Cat::Assistant, "settings.assistant.model"),
    e(Cat::Assistant, "settings.assistant.aiModel"),
    e(Cat::Assistant, "settings.assistant.local.title"),
    e(Cat::Assistant, "lite.settings.music.title"),
    e(Cat::Assistant, "lite.settings.music.who"),
    e(Cat::Assistant, "settings.section.images"),
    e(Cat::Assistant, "lite.settings.images.who"),
    e(Cat::Assistant, web::TITLE),
    ea(Cat::Assistant, "lite.settings.section.tools", "lite.settings.tools.words"),
    ea(Cat::Tools, "lite.settings.tools.add", "lite.settings.tools.words"),
    ea(Cat::Tools, "lite.settings.tools.apps", "lite.settings.tools.words"),
    e(Cat::Voice, "settings.voice.language"),
    ea(Cat::Input, "settings.pointer.speed", "settings.section.pointer"),
    ea(Cat::Input, "settings.pointer.tapToClick", "settings.pointer.touchpad"),
    ea(Cat::Input, "settings.pointer.naturalScroll", "settings.section.pointer"),
    ea(Cat::Input, "settings.pointer.disableWhileTyping", "settings.pointer.touchpad"),
    ea(Cat::Input, "settings.pointer.leftHanded", "settings.section.pointer"),
    ea(Cat::Keyboard, "settings.keyboard.hwLayout", "settings.section.keyboard"),
    ea(Cat::Keyboard, "settings.keyboard.repeatDelay", "settings.section.keyboard"),
    ea(Cat::Keyboard, "settings.keyboard.repeatRate", "settings.section.keyboard"),
    e(Cat::Language, "settings.system.interfaceLanguage"),
    e(Cat::Language, "lite.settings.weather_place"),
    e(Cat::Apps, "lite.settings.apps.web"),
    e(Cat::Apps, "lite.settings.apps.mail"),
    e(Cat::Apps, "lite.settings.apps.photos"),
    e(Cat::Apps, "lite.settings.apps.video"),
    e(Cat::Apps, "lite.settings.apps.music"),
    e(Cat::Apps, "lite.settings.apps.documents"),
    e(Cat::Apps, "lite.settings.apps.spreadsheets"),
    e(Cat::Apps, "lite.settings.apps.presentations"),
    e(Cat::Apps, "lite.settings.apps.pdf"),
    e(Cat::Apps, "lite.settings.apps.text"),
    e(Cat::Apps, "lite.settings.apps.folders"),
    e(Cat::Apps, "lite.settings.apps.archives"),
    e(Cat::Updates, "lite.settings.updates_check"),
    e(Cat::Updates, "lite.settings.store"),
    e(Cat::About, "lite.settings.about.tier"),
    e(Cat::About, "lite.settings.about.processor"),
    e(Cat::About, "lite.settings.about.memory"),
    e(Cat::About, "lite.settings.about.graphics"),
    e(Cat::About, "lite.settings.about.system"),
];

/// The settings as lines for another program's search (the launcher's): category, key,
/// title, the category's name and more words, with tabs between.
pub fn index() -> String {
    let mut out = String::new();
    for c in CATS {
        out += &format!("{}\t\t{}\t{}\t\n", c.id(), c.title(), c.desc());
    }
    for en in INDEX.iter().filter(|e| e.key != web::TITLE || web::here()) {
        let also = if en.also.is_empty() { "" } else { i18n::t(en.also) };
        out += &format!("{}\t{}\t{}\t{}\t{also}\n", en.cat.id(), en.key, i18n::t(en.key), en.cat.title());
    }
    out
}

/// A search result: a whole category, or one setting of [`INDEX`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    Cat(Cat),
    Setting(usize),
}

/// Everything matching `query` (every word in the name, or in the
/// category's name and description): categories first, then settings.
pub fn search(query: &str, out: &mut Vec<Found>) {
    out.clear();
    let words: Vec<String> = fold(query).split_whitespace().map(str::to_string).collect();
    if words.is_empty() {
        return;
    }
    let all = |hay: &str| {
        let hay = fold(hay);
        words.iter().all(|w| hay.contains(w.as_str()))
    };
    for c in CATS {
        if all(c.title()) {
            out.push(Found::Cat(c));
        }
    }
    for (i, en) in INDEX.iter().enumerate().filter(|e| e.1.key != web::TITLE || web::here()) {
        let also = if en.also.is_empty() { "" } else { i18n::t(en.also) };
        if all(&format!("{} {} {also}", i18n::t(en.key), en.cat.title())) {
            out.push(Found::Setting(i));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load() {
        lite_ui::i18n::load("lite-settings", include_str!("../i18n/en.json"));
    }

    #[test]
    fn every_key_has_a_message() {
        load();
        let en: serde_json::Value = serde_json::from_str(include_str!("../i18n/en.json")).unwrap();
        for c in CATS.into_iter().chain([Cat::Home, Cat::Tools]) {
            assert!(en.get(c.title_key()).is_some(), "{}", c.title_key());
            assert!(en.get(c.desc_key()).is_some(), "{}", c.desc_key());
            assert_eq!(Cat::from_id(c.id()), Some(c));
        }
        for e in INDEX {
            assert!(en.get(e.key).is_some(), "{}", e.key);
            assert!(e.also.is_empty() || en.get(e.also).is_some(), "{}", e.also);
        }
    }

    /// Every literal key the sources hand to `t`, `tf` or `tp` is in the
    /// English catalog (plural keys count through their `.one`/`.other`).
    #[test]
    fn every_literal_key_is_in_the_catalog() {
        let en: serde_json::Value = serde_json::from_str(include_str!("../i18n/en.json")).unwrap();
        let en = en.as_object().unwrap();
        let sources = [
            include_str!("main.rs"),
            include_str!("home.rs"),
            include_str!("defaults.rs"),
            include_str!("pages.rs"),
            include_str!("sync.rs"),
            include_str!("tools.rs"),
            include_str!("nav.rs"),
            include_str!("display.rs"),
            include_str!("lock.rs"),
            include_str!("input.rs"),
            include_str!("assistant.rs"),
            include_str!("voice.rs"),
            include_str!("tailscale.rs"),
        ];
        for src in sources {
            for call in ["t(\"", "tf(\"", "tp(\""] {
                for (at, _) in src.match_indices(call) {
                    let before = src[..at].chars().last();
                    if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                        continue;
                    }
                    let rest = &src[at + call.len()..];
                    let key = &rest[..rest.find('"').unwrap()];
                    let known = en.contains_key(key) || en.keys().any(|k| k.strip_prefix(key).is_some_and(|r| r.starts_with('.')));
                    assert!(known, "{key}");
                }
            }
        }
    }

    #[test]
    fn every_key_of_the_sync_page_is_in_the_catalog() {
        let en: serde_json::Value = serde_json::from_str(include_str!("../i18n/en.json")).unwrap();
        let src = include_str!("sync.rs");
        for call in ["tr(\"", "\"lite.settings.sync."] {
            for part in src.split(call).skip(1) {
                let key = format!("lite.settings.sync.{}", part.split('"').next().unwrap());
                assert!(en.get(&key).is_some(), "{key}");
            }
        }
    }

    #[test]
    fn every_key_of_the_tools_page_is_in_the_catalog() {
        let en: serde_json::Value = serde_json::from_str(include_str!("../i18n/en.json")).unwrap();
        let src = include_str!("tools.rs").split("#[cfg(test)]").next().unwrap();
        for call in ["tr(\"", "named(\"", "\"lite.settings.tools."] {
            for part in src.split(call).skip(1) {
                let key = format!("lite.settings.tools.{}", part.split('"').next().unwrap());
                assert!(key.contains('{') || en.get(&key).is_some() || en.get(format!("{key}.other")).is_some(), "{key}");
            }
        }
    }

    #[test]
    fn the_index_has_a_line_for_every_setting() {
        load();
        let text = index();
        assert_eq!(text.lines().count(), CATS.len() + INDEX.len() - usize::from(!web::here()));
        assert!(text.lines().all(|l| l.split('\t').count() == 5), "{text}");
        assert!(text.contains("desktop\tlite.settings.show_dock\t"));
    }

    #[test]
    fn every_category_is_on_a_page_and_every_chip_leads_somewhere() {
        let en: serde_json::Value = serde_json::from_str(include_str!("../i18n/en.json")).unwrap();
        for c in CATS.into_iter().chain([Cat::Home, Cat::Tools]) {
            assert!(c.page().contains(&c) && c.page().iter().all(|o| o.group() == c.group()), "{c:?}");
            assert!(GROUPS.contains(&c.group()));
        }
        for g in GROUPS {
            assert_eq!(g.first().group(), g);
            for s in g.sections() {
                assert_eq!(s.cat.group(), g, "{}", s.name);
                assert!(en.get(s.name).is_some(), "{}", s.name);
                assert!(INDEX.iter().any(|e| e.key == s.mark && e.cat == s.cat), "{}", s.mark);
            }
        }
    }

    #[test]
    fn search_finds_settings_by_any_word() {
        load();
        let mut out = Vec::new();
        search("dock", &mut out);
        assert!(out.iter().any(|f| matches!(f, Found::Setting(i) if INDEX[*i].key == "lite.settings.show_dock")));
        search("api KEY", &mut out);
        assert_eq!(out.iter().filter(|f| matches!(f, Found::Setting(_))).count(), 1);
        search("sound", &mut out);
        assert_eq!(out.first(), Some(&Found::Cat(Cat::Sound)));
        search("wall", &mut out);
        assert!(out.iter().any(|f| matches!(f, Found::Setting(i) if INDEX[*i].key == "settings.appearance.background.heading")));
        search("   ", &mut out);
        assert!(out.is_empty());
        assert_eq!(fold("Luminosità ÉCRAN"), "luminosita ecran");
    }
}
