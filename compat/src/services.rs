//! The account flags of LiteAura's `services` that a core reads. Lite runs one
//! local user with no family settings, so nothing here is ever on.

/// Is this a child's account? LiteAura hides explicit content then; Lite has no
/// child accounts.
pub fn is_family_child() -> bool {
    false
}


/// Percent-encodes a URL component: everything but unreserved characters
/// (RFC 3986). Copied from LiteAura's `services::percent_encode`.
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn percent_encode_keeps_unreserved() {
        assert_eq!(super::percent_encode("a b/é~"), "a%20b%2F%C3%A9~");
    }
}
