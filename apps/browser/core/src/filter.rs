//! Ad blocking: the lists fetched and compiled once into a cache, and the
//! per-request verdict the page engine's request interceptor asks for.
//!
//! LiteAura split this in two processes (the server compiled the lists, the
//! kiosk shell restored the cache and answered its
//! `QWebEngineUrlRequestInterceptor`). Lite's browser is one process, so both
//! halves live here: [`load`] restores `engine.dat` + `engine.json` from the
//! cache or fetches EasyList and EasyPrivacy and compiles them (on a worker
//! thread, never the UI's), then [`install`] makes the engine live and
//! [`is_blocked`] answers the interceptor. The engine is `shiny-filter-core`,
//! the same crate and cache format as LiteAura's.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;

use parking_lot::RwLock;
use shiny_filter_core::classify::build_adblock_request;
use shiny_filter_core::{AdFilter, CacheMeta, FilterConfig, RequestKind, Verdict};

/// The live engine (`None` until a load finished), the user's switch and the
/// count of blocked requests for the shield.
struct State {
    engine: RwLock<Option<AdFilter>>,
    enabled: AtomicBool,
    blocked: AtomicU64,
}

fn state() -> &'static State {
    static S: OnceLock<State> = OnceLock::new();
    S.get_or_init(|| State { engine: RwLock::new(None), enabled: AtomicBool::new(true), blocked: AtomicU64::new(0) })
}

/// Where the compiled cache lives: `ADFILTER_DIR`, else `<data>/adfilter`.
pub fn cache_dir(data_dir: &Path) -> PathBuf {
    match std::env::var("ADFILTER_DIR") {
        Ok(dir) if !dir.trim().is_empty() => PathBuf::from(dir),
        _ => data_dir.join("adfilter"),
    }
}

/// Rules appended after the downloaded lists: YouTube's player endpoints,
/// which the community lists cover only now and then (LiteAura's set).
pub fn extra_filters() -> Vec<String> {
    ["||youtube.com/api/stats/ads", "||youtube.com/pagead/", "||youtube.com/ptracking", "||youtube.com/get_midroll_info"]
        .iter()
        .map(|rule| (*rule).to_string())
        .collect()
}

/// The config every load starts from.
pub fn config_for(dir: &Path) -> FilterConfig {
    let mut config = FilterConfig::new(dir);
    config.extra_filters = extra_filters();
    config
}

/// Restores the engine from the cache when its signature matches `config`.
pub fn from_cache(config: &FilterConfig) -> Option<AdFilter> {
    let dir = &config.cache_dir;
    let meta: CacheMeta = serde_json::from_str(&std::fs::read_to_string(dir.join("engine.json")).ok()?).ok()?;
    if meta.signature != shiny_filter_core::engine::signature_of(config) {
        return None;
    }
    let bytes = std::fs::read(dir.join("engine.dat")).ok()?;
    AdFilter::from_serialized(&bytes, meta.rules).ok()
}

/// Loads the engine: the cache when it is valid, else the lists from the
/// network, compiled and written to the cache. Never fails: with no network
/// and no cache the engine is empty and pages load unfiltered. Blocking: call
/// it on a worker thread. `refresh` ignores the cache.
pub fn load(config: FilterConfig, refresh: bool) -> AdFilter {
    if !refresh {
        if let Some(filter) = from_cache(&config) {
            return filter;
        }
    }
    let mut lists: Vec<String> = Vec::new();
    if !config.offline {
        if let Ok(client) = reqwest::blocking::Client::builder()
            .timeout(config.fetch_timeout)
            .user_agent(concat!("lite-browser/", env!("CARGO_PKG_VERSION")))
            .build()
        {
            for url in &config.list_urls {
                match client.get(url).send().and_then(|r| r.error_for_status()).and_then(|r| r.text()) {
                    Ok(text) => lists.push(text),
                    Err(e) => tracing::warn!("adfilter: {url}: {e}"),
                }
            }
        }
    }
    if lists.is_empty() {
        // Nothing fetched: an old cache (any signature) is better than none.
        let stale = config.cache_dir.join("engine.dat");
        if let (Ok(bytes), Ok(meta)) = (std::fs::read(&stale), std::fs::read_to_string(config.cache_dir.join("engine.json"))) {
            if let Ok(meta) = serde_json::from_str::<CacheMeta>(&meta) {
                if let Ok(f) = AdFilter::from_serialized(&bytes, meta.rules) {
                    return f;
                }
            }
        }
        return AdFilter::empty();
    }
    lists.extend(config.extra_filters.iter().cloned());
    let filter = AdFilter::from_lists(lists, config.debug);
    if let Ok(bytes) = filter.serialize() {
        if std::fs::create_dir_all(&config.cache_dir).is_ok() {
            let meta = CacheMeta {
                signature: shiny_filter_core::engine::signature_of(&config),
                rules: filter.rule_count(),
                compiled_at: shiny_filter_core::engine::chrono_stamp(),
            };
            let dat = config.cache_dir.join("engine.dat");
            let tmp = dat.with_extension("dat.tmp");
            if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, &dat).is_ok() {
                if let Ok(raw) = serde_json::to_string(&meta) {
                    let _ = std::fs::write(config.cache_dir.join("engine.json"), raw);
                }
            }
        }
    }
    filter
}

/// Makes `filter` the live engine.
pub fn install(filter: AdFilter) {
    *state().engine.write() = Some(filter);
}

/// Turns blocking on or off (the shield).
pub fn set_enabled(on: bool) {
    state().enabled.store(on, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    state().enabled.load(Ordering::Relaxed)
}

/// `(enabled, blocked so far, rules loaded)`.
pub fn stats() -> (bool, u64, usize) {
    let s = state();
    let rules = s.engine.read().as_ref().map(AdFilter::rule_count).unwrap_or(0);
    (s.enabled.load(Ordering::Relaxed), s.blocked.load(Ordering::Relaxed), rules)
}

/// The verdict for one request of the page engine: `resource_type` is Qt's
/// `QWebEngineUrlRequestInfo::ResourceType`, `first_party` the page's address.
/// Fails open: no engine, the shield off or an address it cannot parse allow.
pub fn is_blocked(url: &str, first_party: &str, resource_type: i32, method: &str) -> bool {
    let s = state();
    if !s.enabled.load(Ordering::Relaxed) {
        return false;
    }
    let guard = s.engine.read();
    let Some(engine) = guard.as_ref() else { return false };
    let Some(request) = build_adblock_request(url, first_party, kind_from_qt(resource_type), method) else {
        return false;
    };
    let blocked = matches!(engine.check(&request), Verdict::Block);
    if blocked {
        s.blocked.fetch_add(1, Ordering::Relaxed);
    }
    blocked
}

/// The cosmetic CSS (element hiding) for a document, empty when off.
pub fn cosmetic_css(document_url: &str) -> String {
    let s = state();
    if !s.enabled.load(Ordering::Relaxed) {
        return String::new();
    }
    s.engine.read().as_ref().map(|e| e.cosmetic_css(document_url)).unwrap_or_default()
}

/// Cosmetic CSS with the generic rules (`##.ad`) that match the classes and
/// ids found in the page.
pub fn cosmetic_css_for(document_url: &str, classes: &[String], ids: &[String]) -> String {
    let s = state();
    if !s.enabled.load(Ordering::Relaxed) {
        return String::new();
    }
    s.engine.read().as_ref().map(|e| e.cosmetic_css_for_classes(document_url, classes, ids)).unwrap_or_default()
}

/// Qt's `QWebEngineUrlRequestInfo::ResourceType` (stable Qt 6 ordinals) in the
/// adblock vocabulary.
pub fn kind_from_qt(value: i32) -> RequestKind {
    match value {
        0 | 19 | 20 => RequestKind::Document,
        1 => RequestKind::Subdocument,
        2 => RequestKind::Stylesheet,
        3 => RequestKind::Script,
        4 | 12 => RequestKind::Image,
        5 => RequestKind::Font,
        7 => RequestKind::Object,
        8 => RequestKind::Media,
        9 | 10 | 15 => RequestKind::Script,
        13 | 21 => RequestKind::Xhr,
        14 => RequestKind::Ping,
        _ => RequestKind::Other,
    }
}

/// Google refuses sign-in in "embedded" Chromium browsers; a desktop Firefox
/// User-Agent on its account hosts only (LiteAura's list).
pub const FIREFOX_UA: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:131.0) Gecko/20100101 Firefox/131.0";
const GOOGLE_SIGNIN_HOSTS: &[&str] = &["accounts.google.com", "accounts.youtube.com", "myaccount.google.com", "oauth2.googleapis.com"];

/// The User-Agent override for `host`, if any.
pub fn user_agent_override(host: &str) -> Option<&'static str> {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    GOOGLE_SIGNIN_HOSTS.iter().any(|h| host == *h).then_some(FIREFOX_UA)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_dir_honours_the_env_override() {
        std::env::set_var("ADFILTER_DIR", "/srv/lite/adfilter");
        assert_eq!(cache_dir(Path::new("/x")), PathBuf::from("/srv/lite/adfilter"));
        std::env::remove_var("ADFILTER_DIR");
        assert_eq!(cache_dir(Path::new("/x")), PathBuf::from("/x/adfilter"));
    }

    #[test]
    fn the_youtube_rules_block_the_ad_endpoints_only() {
        let filter = AdFilter::from_lists(extra_filters(), false);
        let watch = "https://www.youtube.com/watch?v=abc";
        for url in ["https://www.youtube.com/api/stats/ads?ver=2", "https://www.youtube.com/pagead/id", "https://www.youtube.com/ptracking?v=a", "https://www.youtube.com/get_midroll_info?c=a"] {
            assert_eq!(filter.check_url(url, watch, "xhr", "GET"), Verdict::Block, "{url}");
        }
        for url in ["https://www.youtube.com/youtubei/v1/player?key=x", watch, "https://rr1---sn-x.googlevideo.com/videoplayback?e=1"] {
            assert_eq!(filter.check_url(url, watch, "xhr", "GET"), Verdict::Allow, "{url}");
        }
    }

    #[test]
    fn the_interceptor_blocks_through_the_installed_engine_and_the_shield() {
        let dir = std::env::temp_dir().join(format!("lite-browser-filter-{}", std::process::id()));
        let mut config = FilterConfig::offline(&dir);
        config.extra_filters = vec!["||ads.example.com^".into()];
        // Offline with no cache: empty, nothing blocked.
        assert_eq!(load(config.clone(), false).rule_count(), 0);
        install(AdFilter::from_lists(vec!["||ads.example.com^"], false));
        let page = "https://news.example.org/";
        assert!(is_blocked("https://ads.example.com/x.png", page, 4, "GET"));
        assert!(!is_blocked("https://cdn.example.org/a.png", page, 4, "GET"));
        set_enabled(false);
        assert!(!is_blocked("https://ads.example.com/x.png", page, 4, "GET"));
        set_enabled(true);
        assert!(stats().1 >= 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn google_sign_in_hosts_get_firefox_only() {
        assert_eq!(user_agent_override("ACCOUNTS.GOOGLE.COM."), Some(FIREFOX_UA));
        assert_eq!(user_agent_override("www.google.com"), None);
        assert_eq!(kind_from_qt(3), RequestKind::Script);
        assert_eq!(kind_from_qt(999), RequestKind::Other);
    }
}
