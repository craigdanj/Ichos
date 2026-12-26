//! Building blocks for plugin-format wrappers (CLAP, VST3, LV2).
//!
//! Plugin authors don't need this module.

mod denormals;
mod oversample;
mod pages;
mod presets;
mod shell;
mod state;
mod table;
mod timing;

pub use crate::crash::{date_time, install as report_crashes};
pub use denormals::DenormalGuard;
pub use oversample::OversampledRunner;
pub use pages::{HostPage, host_pages};
pub use presets::{apply_preset, host_presets, read_preset_file};
pub use shell::Shell;
pub use state::{load_state, save_state};
pub use table::{ParamTable, WrapperParams};
pub use timing::Timing;

/// How a parameter's normalized value is presented to hosts that want
/// discrete steps as whole numbers (CLAP, VST3 step counts).
pub fn stepped_value(normalized: f32, steps: u32) -> f64 {
    (normalized.clamp(0.0, 1.0) as f64 * steps as f64).round()
}

/// Inverse of [`stepped_value`].
pub fn from_stepped(value: f64, steps: u32) -> f32 {
    if steps == 0 {
        value.clamp(0.0, 1.0) as f32
    } else {
        (value.round() / steps as f64).clamp(0.0, 1.0) as f32
    }
}
