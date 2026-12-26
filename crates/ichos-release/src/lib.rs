//! For plugins that are given out or sold.
//!
//! - [`Updates`]: tells the user when there's a new version.
//! - [`Licensing`]: license keys that the plugin checks by itself, and trials.

mod ed25519;
mod license;
mod text;
mod updates;

pub use license::{
    License, LicenseError, LicenseStatus, LicenseTerms, Licensing, PublicKey, SecretKey,
};
pub use updates::{Update, Updates};
