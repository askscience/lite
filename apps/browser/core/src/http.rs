//! The HTTP client of every fetch the browser makes itself (tool reads, link
//! previews, the news shelf, site feeds).
//!
//! LiteAura used `shiny-filter`'s Chrome-impersonating client (wreq with
//! BoringSSL). Lite uses reqwest with rustls and a desktop Chrome User-Agent:
//! no second TLS stack in the binary. Redirects are off, as there, so the SSRF
//! guard of `preview::ensure_public_target` cannot be skipped with a 302.

/// A current desktop Chrome on Linux.
pub const BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Safari/537.36";

/// A client builder with the browser's User-Agent and no redirects.
pub fn client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(BROWSER_USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
}
