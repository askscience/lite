//! What Lite keeps of LiteAura's Radio routes. The station search, the
//! favourites and the recent stations are `radio_browser` and `store`
//! calls the app makes directly; the in-stream titles ("now playing") come
//! from the player itself (lite-audio reads the `icy-metaint` blocks of the
//! stream it plays), so the polling proxy and its address guard, which kept
//! LiteAura's server from fetching private addresses for a browser, are not
//! needed in a desktop app. This parser stays for one-off reads of a block.

/// The `StreamTitle` of an ICY block found `metaint` bytes into `buf`.
pub fn parse_stream_title(buf: &[u8], metaint: usize) -> Option<String> {
    if buf.len() <= metaint {
        return None;
    }
    let len_byte = *buf.get(metaint)? as usize;
    let len = len_byte * 16;
    if len == 0 || buf.len() < metaint + 1 + len {
        return None;
    }
    let block = &buf[metaint + 1..metaint + 1 + len];
    let text = String::from_utf8_lossy(block);

    let key = "StreamTitle='";
    let start = text.find(key)? + key.len();
    let end = text[start..].find("';")? + start;
    let title = text[start..end].trim().to_string();
    if title.is_empty() || title == "-" {
        None
    } else {
        Some(title)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_after_metaint() {
        let mut buf = vec![0u8; 8];
        let meta = b"StreamTitle='A - B';";
        buf.push(2);
        buf.extend_from_slice(meta);
        buf.resize(8 + 1 + 32, 0);
        assert_eq!(parse_stream_title(&buf, 8).as_deref(), Some("A - B"));
        assert_eq!(parse_stream_title(&buf, 40), None);
    }
}
