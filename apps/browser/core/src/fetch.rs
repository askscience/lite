//! Fetching a document as text, for the AI tools (`browser_read`,
//! `navigate?format=text`).
//!
//! There is no proxy in the way: the URL is checked by the shared SSRF guard
//! (`preview::ensure_public_target`), then fetched directly with the shared
//! Chrome-impersonating client, DNS pinned to the checked addresses and
//! redirects off. The body is size-capped and reduced to plain text by
//! [`html_to_text`]; no ad or tracker filtering is applied to it.

use std::time::Duration;

use futures::StreamExt;
use crate::http::client_builder as impersonated_client_builder;
use lite_compat::errors::AppError;

/// What a browser sends when it is asking for a document.
///
/// Server-side fetches (tool reads, previews, site and news lookups) send it so
/// sites that negotiate on `Accept` answer with the HTML page a browser would
/// get, rather than JSON, a bot page or a bare `*/*` fallback.
pub const ACCEPT_HTML: &str =
    "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";

/// Hard cap on how much of a document a tool read will buffer. A hostile or
/// merely huge page must not be able to balloon the server's memory.
const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;

/// Fetch `url` directly (after the SSRF check) and return its text.
///
/// The client is the shared impersonating one, so the request carries the same
/// Chrome TLS/HTTP2 fingerprint and `User-Agent` as every other browser fetch
/// instead of a `browser/<version>` library string that search engines and WAFs
/// treat as a bot. Redirects are not followed (the shared builder disables
/// them), so the SSRF check cannot be defeated with a 302.
pub async fn text(url: &str) -> Result<String, AppError> {
    // Every caller (the `browser_read` tool, `navigate?format=text`) goes
    // through the shared resolve-and-check guard. It returns the checked
    // addresses so DNS can be pinned below (no rebinding TOCTOU).
    let pin = crate::preview::ensure_public_target(url).await?;

    let mut builder = impersonated_client_builder().timeout(Duration::from_secs(25));
    if let Some((host, addrs)) = pin {
        builder = builder.resolve_to_addrs(&host, &addrs);
    }
    let client = builder
        .build()
        .map_err(|e| AppError::Internal(format!("http client: {e}")))?;

    let response = client
        .get(url)
        // Ask for a document the way a real browser does, so the origin
        // serves its HTML page.
        .header("accept", ACCEPT_HTML)
        .send()
        .await
        .map_err(|e| AppError::BadRequest(format!("could not fetch {url}: {e}")))?;

    if !response.status().is_success() {
        return Err(AppError::BadRequest(format!(
            "{url} returned HTTP {}",
            response.status()
        )));
    }

    let mut body: Vec<u8> = Vec::with_capacity(64 * 1024);
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk
            .map_err(|e| AppError::Internal(format!("could not read {url}: {e}")))?;
        if body.len() + chunk.len() > MAX_TEXT_BYTES {
            let keep = MAX_TEXT_BYTES.saturating_sub(body.len());
            body.extend_from_slice(&chunk[..keep]);
            break;
        }
        body.extend_from_slice(&chunk);
    }
    let body = String::from_utf8_lossy(&body);

    Ok(html_to_text(&body))
}

/// Reduce an HTML document to readable text.
///
/// This is deliberately not a parser. It drops the elements whose contents are
/// never readable (`script`, `style`, `noscript`, `svg`, `head`) and then
/// strips the remaining tags, which is enough for a model to answer questions
/// about a page and stays honest about being an approximation.
pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 3);
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0usize;
    let mut skip_until: Option<usize> = None;

    while i < bytes.len() {
        if let Some(end) = skip_until {
            if i < end {
                i += 1;
                continue;
            }
            skip_until = None;
        }

        if bytes[i] != b'<' {
            // Copy one UTF-8 character at a time from the *original* string.
            let ch = html[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }

        // A tag: find its end.
        let Some(rel_end) = html[i..].find('>') else {
            break;
        };
        let end = i + rel_end + 1;
        let tag = &lower[i..end];

        // Block-level boundaries become newlines so words do not run together.
        if tag.starts_with("<br")
            || tag.starts_with("</p")
            || tag.starts_with("</div")
            || tag.starts_with("</li")
            || tag.starts_with("</h1")
            || tag.starts_with("</h2")
            || tag.starts_with("</h3")
            || tag.starts_with("</tr")
        {
            out.push('\n');
        }

        // Skip the bodies of elements whose text is not content.
        for name in ["script", "style", "noscript", "svg", "head", "template"] {
            if tag.starts_with(&format!("<{name}")) && !tag.starts_with(&format!("<{name}/")) {
                let close = format!("</{name}");
                if let Some(close_rel) = lower[end..].find(&close) {
                    skip_until = Some(end + close_rel);
                } else {
                    // Unclosed: drop the rest of the document.
                    skip_until = Some(bytes.len());
                }
                break;
            }
        }

        i = end;
    }

    collapse_whitespace(&out)
}

/// Collapse runs of whitespace, keeping paragraph breaks.
fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank_lines = 0usize;
    for line in text.lines() {
        let trimmed = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if trimmed.is_empty() {
            blank_lines += 1;
            if blank_lines > 1 {
                continue;
            }
            out.push('\n');
        } else {
            blank_lines = 0;
            out.push_str(&trimmed);
            out.push('\n');
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_tags_and_scripts() {
        let html = r#"<html><head><title>T</title><style>body{}</style></head>
<body><h1>Hello</h1><script>var x = "<b>not text</b>";</script><p>World &amp; co</p></body></html>"#;
        let text = html_to_text(html);
        assert!(text.contains("Hello"), "got {text:?}");
        assert!(text.contains("World &amp; co"), "got {text:?}");
        assert!(!text.contains("var x"), "script body leaked: {text:?}");
        assert!(!text.contains("body{}"), "style body leaked: {text:?}");
        assert!(!text.contains("<h1>"), "tags not stripped: {text:?}");
    }

    #[test]
    fn keeps_paragraph_breaks() {
        let text = html_to_text("<p>one</p><p>two</p>");
        assert_eq!(text, "one\ntwo");
    }

    #[test]
    fn handles_unicode_without_corruption() {
        let text = html_to_text("<p>città — perché 日本語</p>");
        assert!(text.contains("città"), "got {text:?}");
        assert!(text.contains("日本語"), "got {text:?}");
    }

    #[test]
    fn unclosed_document_does_not_panic() {
        let text = html_to_text("<html><body><p>hello");
        assert!(text.contains("hello"));
    }
}
