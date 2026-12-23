//! What Lite's games share: see README.md.

pub mod graphics;
pub mod notice;

/// Set for a game started with "Play anyway": it runs on the processor and
/// does not ask again.
pub const SOFTWARE_OK: &str = "LITE_GAME_SOFTWARE";

/// Whether an adapter's name is one of Mesa's (or Chrome's) software renderers.
pub fn is_software(adapter: &str) -> bool {
    let a = adapter.to_ascii_lowercase();
    ["llvmpipe", "softpipe", "swrast", "swiftshader", "lavapipe"].iter().any(|s| a.contains(s))
}
