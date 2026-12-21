//! The window tools' arguments (LiteAura's `view_tools.rs`): what the MCP
//! server checks before it hands a request to the window.

/// The pane actions the window understands.
pub const PANE_ACTIONS: [&str; 5] = ["split_right", "split_down", "close", "focus_next", "focus_previous"];

/// A pane action, normalized (`split right`, `down`, `prev`), or None.
pub fn pane_action(raw: &str) -> Option<&'static str> {
    let key = raw.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    let key = match key.as_str() {
        "right" | "vertical" | "split_vertical" | "side_by_side" => "split_right",
        "down" | "below" | "horizontal" | "split_horizontal" => "split_down",
        "next" => "focus_next",
        "previous" | "prev" | "focus_prev" => "focus_previous",
        other => other,
    }
    .to_string();
    PANE_ACTIONS.iter().copied().find(|a| *a == key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pane_actions_normalize() {
        assert_eq!(pane_action("split right"), Some("split_right"));
        assert_eq!(pane_action("down"), Some("split_down"));
        assert_eq!(pane_action("close"), Some("close"));
        assert_eq!(pane_action("prev"), Some("focus_previous"));
        assert_eq!(pane_action("explode"), None);
    }
}
