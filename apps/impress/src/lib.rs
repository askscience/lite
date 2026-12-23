//! What lite-impress shares with the other office apps: slides and the objects on them,
//! read from the files of other programs, painted, and written again.
//!
//! - [`deck`]: the slides as they are edited;
//! - [`stage`]: slides on a canvas;
//! - [`foreign`]: .pptx and .odp of other programs;
//! - [`floats`]: the pictures and shapes that lie on the sheets of a workbook, by the same
//!   means (lite-calc).

pub mod deck;
pub mod floats;
pub mod foreign;
pub mod stage;

pub fn t(key: &str) -> &str {
    lite_ui::i18n::t(key)
}
