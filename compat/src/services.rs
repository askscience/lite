//! The account flags of LiteAura's `services` that a core reads. Lite runs one
//! local user with no family settings, so nothing here is ever on.

/// Is this a child's account? LiteAura hides explicit content then; Lite has no
/// child accounts.
pub fn is_family_child() -> bool {
    false
}

