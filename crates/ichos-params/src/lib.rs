//! Parameters shared between the GUI, the host and the audio thread.
//!
//! Every parameter stores its current value in an atomic, so any thread can read
//! or write it without locks. The audio thread reads with [`FloatParam::value`]
//! and friends; the GUI and host work with *normalized* values in `0.0..=1.0`
//! through the object-safe [`Param`] trait.
//!
//! A plugin groups its parameters in one struct and implements [`Params`] for it:
//!
//! ```
//! use ichos_params::{FloatParam, FloatRange, Param, Params};
//!
//! struct GainParams {
//!     gain: FloatParam,
//! }
//!
//! impl Params for GainParams {
//!     fn list(&self) -> Vec<&dyn Param> {
//!         vec![&self.gain]
//!     }
//! }
//!
//! let params = GainParams {
//!     gain: FloatParam::new("gain", "Gain", 0.0, FloatRange::Linear { min: -60.0, max: 12.0 })
//!         .with_unit(" dB"),
//! };
//! params.gain.set_normalized(1.0);
//! assert_eq!(params.gain.value(), 12.0);
//! ```

mod atomic;
mod float;
mod int;
mod state;

/// `#[derive(Params)]`: see [`ichos_derive::Params`].
pub use ichos_derive::Params;

pub use atomic::AtomicF32;
pub use float::{FloatParam, FloatRange};
pub use int::{BoolParam, EnumParam, IntParam, ParamEnum};
pub use state::{StateError, load_state, parse_state, save_state, saved_values};

/// The object-safe view of a parameter, used by hosts, GUIs and state saving.
///
/// All methods take `&self` and are safe to call from any thread.
pub trait Param: Send + Sync {
    /// Stable string ID, which saved projects use. Changing it after release
    /// needs a `renamed_from` with the old one.
    fn id(&self) -> &str;
    /// Stable 32-bit hash of the ID the parameter was first released with
    /// ([`first_id`](Self::first_id)), used where hosts need numeric IDs.
    fn hash(&self) -> ParamHash;
    /// Display name.
    fn name(&self) -> &str;
    /// Unit suffix shown after the value, for example `" dB"`.
    fn unit(&self) -> &str;

    /// Current value in `0.0..=1.0`.
    fn normalized(&self) -> f32;
    /// Sets the value from `0.0..=1.0`. Out-of-range input is clamped.
    fn set_normalized(&self, normalized: f32);
    /// Default value in `0.0..=1.0`.
    fn default_normalized(&self) -> f32;
    /// Number of discrete steps, or `None` for a continuous parameter.
    fn step_count(&self) -> Option<u32>;

    /// Current value in plain units (Hz, dB, an enum index…).
    fn plain(&self) -> f32;
    /// Sets the value in plain units. Out-of-range input is clamped.
    fn set_plain(&self, plain: f32);

    /// Formats a normalized value for display, without the unit.
    fn format_normalized(&self, normalized: f32) -> String;
    /// Parses user text (unit optional) into a normalized value.
    fn parse(&self, text: &str) -> Option<f32>;

    /// Converts a normalized value to plain units without changing the parameter.
    fn plain_of(&self, normalized: f32) -> f32;
    /// Converts a plain value to `0.0..=1.0` without changing the parameter.
    fn normalized_of(&self, plain: f32) -> f32;

    /// The IDs it had in earlier versions of the plugin, oldest first.
    fn old_ids(&self) -> &[&'static str] {
        &[]
    }

    /// The ID it was first released with, which hosts go on using.
    fn first_id(&self) -> &str {
        self.old_ids().first().copied().unwrap_or(self.id())
    }

    /// Turns a plain value saved by version `version` of the parameters into
    /// today's units.
    fn upgrade(&self, _version: u32, plain: f32) -> f32 {
        plain
    }

    /// The first version of the parameters whose plain values are in today's
    /// units.
    fn units_since(&self) -> u32 {
        1
    }

    /// A normalized value as hosts see it. It's the same one, except for a
    /// parameter that has been [rescaled](FloatParam::rescaled_in): hosts keep
    /// the scale it was released with, so automation still fits.
    fn host_of(&self, normalized: f32) -> f32 {
        normalized
    }
    /// The other way round.
    fn normalized_of_host(&self, host: f32) -> f32 {
        host
    }
    /// A normalized value in the plain units the parameter was released with,
    /// for formats whose hosts save those (LV2).
    fn host_plain_of(&self, normalized: f32) -> f32 {
        self.plain_of(normalized)
    }
    /// The other way round.
    fn normalized_of_host_plain(&self, plain: f32) -> f32 {
        self.normalized_of(plain)
    }

    /// Whether hosts may modulate it per voice (CLAP polyphonic modulation).
    /// Modulation arrives as `ParamMod` events offsetting the value without
    /// changing it; see `ichos_core::voices::NoteState::modulate`.
    fn is_poly_modulatable(&self) -> bool {
        false
    }

    /// Resets to the default value.
    fn reset(&self) {
        self.set_normalized(self.default_normalized());
    }
}

/// A plugin's full set of parameters.
pub trait Params: Send + Sync + 'static {
    /// Every parameter, in display order. Called off the audio thread only.
    fn list(&self) -> Vec<&dyn Param>;

    /// Which version of the parameters this is, saved with projects and
    /// presets so that [`Param::upgrade`] can tell what their values mean.
    /// Raise it when a parameter's units change:
    /// `#[params(version = 2)]` on the struct.
    fn version(&self) -> u32 {
        1
    }

    /// Finds a parameter by its string ID, or by one it used to have.
    fn find(&self, id: &str) -> Option<&dyn Param> {
        let list = self.list();
        let old = |p: &&&dyn Param| p.old_ids().contains(&id);
        let named = list.iter().find(|p| p.id() == id);
        named.or_else(|| list.iter().find(old)).copied()
    }

    /// Finds a parameter by its numeric hash.
    fn find_hash(&self, hash: ParamHash) -> Option<&dyn Param> {
        self.list().into_iter().find(|p| p.hash() == hash)
    }
}

/// Parameters for a plugin that has none.
#[derive(Debug, Default)]
pub struct NoParams;

impl Params for NoParams {
    fn list(&self) -> Vec<&dyn Param> {
        Vec::new()
    }
}

/// A parameter's [`hash`](Param::hash): the stable number that stands for
/// its ID in events, MIDI links, modulation routes and the plugin formats.
pub type ParamHash = u32;

/// Hashes a parameter ID to a stable 32-bit number (FNV-1a).
///
/// The result is never `u32::MAX`, which some plugin APIs reserve as "invalid".
pub const fn stable_hash(id: &str) -> ParamHash {
    let bytes = id.as_bytes();
    let mut hash: u32 = 0x811c_9dc5;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u32;
        hash = hash.wrapping_mul(0x0100_0193);
        i += 1;
    }
    if hash == u32::MAX { hash - 1 } else { hash }
}

/// Why [`validate`] rejected a parameter set.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParamsError {
    /// An ID that's empty or uses characters other than `A-Z a-z 0-9 . _ -`.
    BadId(String),
    /// Two parameters with the same ID (one it has now or had before), or IDs
    /// with the same hash.
    Collision(String, String),
    /// A parameter was rescaled in a version later than
    /// [`Params::version`], so projects saved now would be read wrongly.
    Version { id: String, needs: u32 },
}

impl std::fmt::Display for ParamsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadId(id) => write!(
                f,
                "parameter ID {id:?} must be non-empty and use only A-Z a-z 0-9 . _ -"
            ),
            Self::Collision(a, b) => write!(f, "parameter IDs {a:?} and {b:?} collide"),
            Self::Version { id, needs } => write!(
                f,
                "parameter {id:?} changed its units in version {needs}: put \
                 #[params(version = {needs})] on the parameters"
            ),
        }
    }
}

impl std::error::Error for ParamsError {}

/// Checks that every ID is non-empty, uses only `[A-Za-z0-9._-]`, and is unique
/// (by string and by hash, counting the IDs parameters used to have), and that
/// [`Params::version`] is up to date. Call it in a test for each plugin.
pub fn validate(params: &dyn Params) -> Result<(), ParamsError> {
    let list = params.list();
    for (i, p) in list.iter().enumerate() {
        let id = p.id();
        if id.is_empty()
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        {
            return Err(ParamsError::BadId(id.to_string()));
        }
        if let Some(other) = list[..i].iter().find(|o| {
            let theirs = |id: &str| o.id() == id || o.old_ids().contains(&id);
            theirs(id) || p.old_ids().iter().any(|&id| theirs(id)) || o.hash() == p.hash()
        }) {
            return Err(ParamsError::Collision(
                other.id().to_string(),
                id.to_string(),
            ));
        }
        if p.units_since() > params.version() {
            return Err(ParamsError::Version {
                id: id.to_string(),
                needs: p.units_since(),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestParams {
        a: FloatParam,
        b: BoolParam,
    }

    impl Params for TestParams {
        fn list(&self) -> Vec<&dyn Param> {
            vec![&self.a, &self.b]
        }
    }

    #[test]
    fn hash_is_stable_and_never_max() {
        assert_eq!(stable_hash(""), 0x811c_9dc5);
        assert_eq!(stable_hash("gain"), stable_hash("gain"));
        assert_ne!(stable_hash("gain"), stable_hash("gaim"));
    }

    #[test]
    fn renamed_and_rescaled_parameters_are_checked() {
        let unit = FloatRange::Linear { min: 0.0, max: 1.0 };
        let make = |id, old: &'static [&'static str]| TestParams {
            a: FloatParam::new(id, "A", 0.5, unit).renamed_from(old),
            b: BoolParam::new("b", "B", false),
        };
        let p = make("level", &["gain", "volume"]);
        assert!(validate(&p).is_ok());
        assert_eq!(p.a.hash(), stable_hash("gain"), "hosts keep the first");
        for id in ["level", "gain", "volume"] {
            assert_eq!(p.find(id).unwrap().id(), "level");
        }
        assert!(matches!(
            validate(&make("level", &["b"])),
            Err(ParamsError::Collision(..))
        ));
        let percent = FloatRange::Linear {
            min: 0.0,
            max: 100.0,
        };
        let rescaled = TestParams {
            a: FloatParam::new("mix", "A", 50.0, percent).rescaled_in(
                2,
                unit,
                |old| old * 100.0,
                |new| new / 100.0,
            ),
            b: BoolParam::new("b", "B", false),
        };
        // `TestParams` says it's still version 1
        assert!(matches!(
            validate(&rescaled),
            Err(ParamsError::Version { needs: 2, .. })
        ));
    }

    #[test]
    fn find_and_validate() {
        let p = TestParams {
            a: FloatParam::new("a", "A", 0.5, FloatRange::Linear { min: 0.0, max: 1.0 }),
            b: BoolParam::new("b", "B", false),
        };
        assert!(validate(&p).is_ok());
        assert_eq!(p.find("b").unwrap().name(), "B");
        assert_eq!(p.find_hash(stable_hash("a")).unwrap().id(), "a");

        let dup = TestParams {
            a: FloatParam::new("x", "A", 0.5, FloatRange::Linear { min: 0.0, max: 1.0 }),
            b: BoolParam::new("x", "B", false),
        };
        assert!(validate(&dup).is_err());
    }
}
