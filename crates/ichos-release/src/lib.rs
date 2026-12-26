//! For plugins that are given out or sold.
//!
//! - [`Updates`]: tells the user when there's a new version.

mod text;
mod updates;

pub use updates::{Update, Updates};
