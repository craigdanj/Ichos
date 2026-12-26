#![allow(unsafe_code)] // NonNull pointers into an Arc the table owns; see SAFETY below.

use ichos_params::{BoolParam, Param, Params, stable_hash};
use std::ptr::NonNull;
use std::sync::Arc;

use crate::{BYPASS_ID, MidiMap, PresetSync};

/// A plugin's parameters plus the bypass parameter every wrapper adds.
pub struct WrapperParams<P: Params> {
    pub user: Arc<P>,
    pub bypass: BoolParam,
}

impl<P: Params> std::fmt::Debug for WrapperParams<P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WrapperParams")
            .field("bypass", &self.bypass)
            .finish_non_exhaustive()
    }
}

impl<P: Params> Params for WrapperParams<P> {
    fn list(&self) -> Vec<&dyn Param> {
        let mut list = self.user.list();
        list.push(&self.bypass);
        list
    }

    fn version(&self) -> u32 {
        self.user.version()
    }
}

/// Every parameter of a plugin, indexable and findable by hash without
/// allocating, so wrappers can apply host changes on the audio thread.
pub struct ParamTable {
    // Keeps the parameters alive. Never replaced, so the pointers stay valid.
    owner: Arc<dyn Params>,
    entries: Vec<NonNull<dyn Param>>,
    /// `(hash, index)` sorted by hash.
    by_hash: Vec<(u32, usize)>,
    bypass_index: Option<usize>,
    midi: Arc<MidiMap>,
    presets: Arc<PresetSync>,
    load: Arc<crate::ProcessLoad>,
    marks: Arc<crate::ParamMarks>,
}

// SAFETY: the pointers refer to data owned by `owner`, which is `Send + Sync`
// (`Params: Send + Sync`), and the table never hands out `&mut`.
unsafe impl Send for ParamTable {}
unsafe impl Sync for ParamTable {}

impl std::fmt::Debug for ParamTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParamTable")
            .field("len", &self.entries.len())
            .finish()
    }
}

impl ParamTable {
    /// Builds the table for a plugin's parameters plus a bypass parameter.
    pub fn for_plugin<P: Params>(user: Arc<P>) -> (Self, Arc<WrapperParams<P>>) {
        let params = Arc::new(WrapperParams {
            user,
            bypass: BoolParam::new(BYPASS_ID, "Bypass", false),
        });
        (Self::new(params.clone()), params)
    }

    pub fn new(owner: Arc<dyn Params>) -> Self {
        // SAFETY of later derefs: the `&dyn Param`s point into `owner`'s
        // allocation, which lives as long as `self` and doesn't move.
        let entries: Vec<NonNull<dyn Param>> = owner
            .list()
            .into_iter()
            .map(|p| {
                // Erase the borrow lifetime; validity is tied to `owner`.
                let ptr: *const (dyn Param + '_) = p;
                let ptr: *const (dyn Param + 'static) = unsafe { std::mem::transmute(ptr) };
                NonNull::new(ptr.cast_mut()).expect("references are never null")
            })
            .collect();
        let mut by_hash: Vec<(u32, usize)> = entries
            .iter()
            .enumerate()
            .map(|(i, p)| (unsafe { p.as_ref() }.hash(), i))
            .collect();
        by_hash.sort_unstable();
        let bypass_hash = stable_hash(BYPASS_ID);
        let bypass_index = by_hash
            .binary_search_by_key(&bypass_hash, |e| e.0)
            .ok()
            .map(|i| by_hash[i].1);
        Self {
            owner,
            entries,
            by_hash,
            bypass_index,
            midi: Arc::new(MidiMap::new()),
            presets: Arc::new(PresetSync::new()),
            load: Arc::new(crate::ProcessLoad::new()),
            marks: Arc::default(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&dyn Param> {
        // SAFETY: see `new`; `owner` outlives the returned borrow of `self`.
        self.entries.get(index).map(|p| unsafe { p.as_ref() })
    }

    pub fn index_of(&self, hash: u32) -> Option<usize> {
        self.by_hash
            .binary_search_by_key(&hash, |e| e.0)
            .ok()
            .map(|i| self.by_hash[i].1)
    }

    pub fn by_hash(&self, hash: u32) -> Option<&dyn Param> {
        self.index_of(hash).and_then(|i| self.get(i))
    }

    pub fn iter(&self) -> impl Iterator<Item = &dyn Param> {
        (0..self.len()).filter_map(|i| self.get(i))
    }

    /// Whether the wrapper's bypass parameter is on.
    pub fn bypassed(&self) -> bool {
        self.bypass_index
            .and_then(|i| self.get(i))
            .is_some_and(|p| p.normalized() >= 0.5)
    }

    pub fn is_bypass(&self, hash: u32) -> bool {
        self.bypass_index.is_some() && hash == stable_hash(BYPASS_ID)
    }

    /// The instance's MIDI controller links, applied by [`super::Shell`] and
    /// saved with the state.
    pub fn midi_map(&self) -> &Arc<MidiMap> {
        &self.midi
    }

    /// Which preset is loaded, shared by the DAW's preset browser and the
    /// editor's preset bar.
    pub fn preset_sync(&self) -> &Arc<PresetSync> {
        &self.presets
    }

    /// How much of the audio thread the instance uses, recorded by
    /// [`super::Shell`] each block and shown by the editor.
    pub fn process_load(&self) -> &Arc<crate::ProcessLoad> {
        &self.load
    }

    /// What the DAW does with each parameter, set by the wrapper and shown by
    /// the editor.
    pub fn param_marks(&self) -> &Arc<crate::ParamMarks> {
        &self.marks
    }

    /// The whole parameter set, for state saving.
    pub fn params(&self) -> &dyn Params {
        &*self.owner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_params::{FloatParam, FloatRange};

    struct P {
        a: FloatParam,
        b: FloatParam,
    }
    impl Params for P {
        fn list(&self) -> Vec<&dyn Param> {
            vec![&self.a, &self.b]
        }
    }

    #[test]
    fn lookups_and_bypass() {
        let user = Arc::new(P {
            a: FloatParam::new("a", "A", 0.0, FloatRange::Linear { min: 0.0, max: 1.0 }),
            b: FloatParam::new("b", "B", 0.0, FloatRange::Linear { min: 0.0, max: 1.0 }),
        });
        let (table, params) = ParamTable::for_plugin(user.clone());
        assert_eq!(table.len(), 3);
        assert_eq!(table.get(1).unwrap().id(), "b");
        table
            .by_hash(stable_hash("a"))
            .unwrap()
            .set_normalized(0.25);
        assert_eq!(user.a.value(), 0.25);
        assert!(!table.bypassed());
        params.bypass.set(true);
        assert!(table.bypassed());
        assert!(table.is_bypass(stable_hash(BYPASS_ID)));
        assert_eq!(table.index_of(12345), None);
    }
}
