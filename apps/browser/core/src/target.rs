//! The address bar's input as a place to go: a web address or a search
//! (LiteAura's `routes::normalize_input` and `Target`, moved out of the routes).

use crate::settings;

/// Normalize whatever the address bar gave us into an absolute http(s) URL.
///
/// A bare word is a search, not a hostname: that is the behaviour every
/// address bar has, and guessing a TLD would be worse than searching.
pub fn normalize_input(raw: &str) -> Target {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Target::Search(String::new());
    }

    if let Ok(url) = url::Url::parse(trimmed) {
        if matches!(url.scheme(), "http" | "https") {
            return Target::Url(trimmed.to_string());
        }
    }

    // Note: `127.0.0.1:8080/x` parses "successfully" with scheme `127.0.0.1`
    // — `Url::parse` validates scheme *syntax*, not that the scheme is one a
    // browser can load. Nothing to do here: the http(s) case returned above,
    // so control falls through to the host heuristic below, which is exactly
    // what an IPv4 address with a port needs.

    // Looks like a host: single token, with a dot (a domain) or a port, or the
    // literal `localhost`. Everything else is a search phrase.
    let single_token = !trimmed.contains(char::is_whitespace);
    let looks_like_host = single_token
        && (trimmed.starts_with("localhost")
            || trimmed.contains('.')
            || trimmed.contains(':'));

    if looks_like_host {
        // `https://` for the open web. Defaulting to `http://` is not merely
        // outdated: most of the web now answers a plain-HTTP request with a
        // CDN error page (speedtest.net returns a Fastly "unknown domain"),
        // so the user would see an error for a site that works fine.
        //
        // Loopback is the exception — a local server has no certificate, so
        // `https://localhost:8080` would simply fail to connect.
        let host = trimmed.split(['/', ':']).next().unwrap_or(trimmed);
        let scheme = if is_loopback(host) { "http" } else { "https" };
        Target::Url(format!("{scheme}://{trimmed}"))
    } else {
        Target::Search(trimmed.to_string())
    }
}

/// True for addresses that are this machine.
fn is_loopback(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host == "127.0.0.1"
        || host == "[::1]"
        || host == "::1"
        || host.ends_with(".localhost")
}

#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    Url(String),
    Search(String),
}

impl Target {
    /// Turn a parsed target into the URL the webview should load.
    ///
    /// `searxng` is the `SEARXNG_URL` override: a self-hosted instance wins
    /// over any named engine, because it keeps the query off a third party.
    /// `engine` is the user's setting (see [`settings::SEARCH_ENGINES`]).
    pub fn into_url(self, searxng: Option<&str>, engine: &str) -> String {
        match self {
            Target::Url(url) => url,
            Target::Search(query) => match searxng {
                Some(base) if !base.trim().is_empty() => {
                    let encoded =
                        url::form_urlencoded::byte_serialize(query.as_bytes()).collect::<String>();
                    let base = base.trim_end_matches('/');
                    format!("{base}/search?q={encoded}")
                }
                // The user's chosen keyless engine, DuckDuckGo by default.
                _ => settings::search_url(engine, &query),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_word_becomes_a_search() {
        assert_eq!(
            normalize_input("rust webview"),
            Target::Search("rust webview".into())
        );
    }

    #[test]
    fn hostname_defaults_to_https() {
        assert_eq!(
            normalize_input("example.com"),
            Target::Url("https://example.com".into())
        );
        assert_eq!(
            normalize_input("example.com:8080/x"),
            Target::Url("https://example.com:8080/x".into())
        );
    }

    #[test]
    fn localhost_defaults_to_http() {
        // A local dev server has no certificate; https would simply fail.
        assert_eq!(
            normalize_input("localhost:8080"),
            Target::Url("http://localhost:8080".into())
        );
        assert_eq!(
            normalize_input("127.0.0.1:8080/x"),
            Target::Url("http://127.0.0.1:8080/x".into())
        );
    }

    #[test]
    fn explicit_scheme_wins_over_the_default() {
        assert_eq!(
            normalize_input("http://example.com/a"),
            Target::Url("http://example.com/a".into())
        );
    }

    #[test]
    fn explicit_scheme_is_respected() {
        assert_eq!(
            normalize_input("https://example.com/a?b=1"),
            Target::Url("https://example.com/a?b=1".into())
        );
    }

    #[test]
    fn search_url_is_encoded() {
        // A self-hosted SearXNG instance still wins over the named engine.
        let url = Target::Search("a b&c".into()).into_url(Some("http://searx.local/"), "google");
        assert_eq!(url, "http://searx.local/search?q=a+b%26c");
    }

    #[test]
    fn each_engine_builds_its_search_url() {
        for (engine, expected) in [
            ("duckduckgo", "https://duckduckgo.com/?q=rust+webview"),
            ("brave", "https://search.brave.com/search?q=rust+webview"),
            ("google", "https://www.google.com/search?q=rust+webview"),
            ("bing", "https://www.bing.com/search?q=rust+webview"),
        ] {
            assert_eq!(
                Target::Search("rust webview".into()).into_url(None, engine),
                expected,
                "engine {engine}"
            );
        }
    }

}
