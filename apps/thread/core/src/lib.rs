//! The core of lite-thread, without any UI.
//!
//! The thread is one line of [`Moment`]s: what happened, what is live, what comes.
//! Nothing is copied out of the apps: [`sources`] reads their own files, read only,
//! and each moment knows how to open the very thing it stands for. [`group`] keeps a
//! level short whatever the number of things, [`level`] names days, months and years,
//! [`ask`] understands short requests, and [`store`] keeps what belongs to the thread
//! alone: the index of files, what was put off, subjects, boards, and what was taken off.
//! [`board`] is what the assistant builds for a request.

pub mod ask;
pub mod board;
pub mod files;
pub mod group;
pub mod lay;
pub mod level;
pub mod moment;
pub mod place;
pub mod sources;
pub mod store;
pub mod talk;
pub mod words;

pub use moment::{Moment, Open, When};
