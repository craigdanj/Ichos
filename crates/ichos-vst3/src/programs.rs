//! Presets as a VST3 program list: one root unit whose program list holds the
//! factory presets then the user's saved ones, picked with a program-change
//! parameter. Hosts show this in their own preset menus.

use crate::component::{Component, Shared};
use crate::util::copy_wstr;
use ichos_core::Plugin;
use ichos_core::wrapper::{apply_preset, host_presets};
use vst3::ComPtr;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;

/// The one program list's ID.
pub(crate) const PROGRAM_LIST_ID: ProgramListID = 1;

impl<P: Plugin> Component<P> {
    /// The program a normalized program-change value selects.
    pub(crate) fn program_of(&self, value: f64) -> usize {
        let n = self.shared.presets().len();
        if n < 2 {
            return 0;
        }
        (value.clamp(0.0, 1.0) * (n - 1) as f64).round() as usize
    }

    /// The normalized program-change value of program `index`.
    pub(crate) fn program_value(&self, index: usize) -> f64 {
        let n = self.shared.presets().len();
        if n < 2 {
            0.0
        } else {
            index as f64 / (n - 1) as f64
        }
    }

    /// Loads program `index` if it isn't already the current one, then asks
    /// the host to re-read every value. Main thread.
    pub(crate) fn select_program(&self, value: f64) -> tresult {
        let index = self.program_of(value);
        let Some(entry) = self.shared.presets().get(index).cloned() else {
            return kInvalidArgument;
        };
        {
            let mut current = self
                .shared
                .program
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if *current == index {
                return kResultOk;
            }
            *current = index;
        }
        if apply_preset(
            &self.shared.table,
            self.shared.state.as_deref(),
            &entry.preset,
        )
        .is_err()
        {
            return kResultFalse;
        }
        // so the editor's preset bar shows it
        let seen = self
            .shared
            .table
            .preset_sync()
            .set_current(Some(entry.key()));
        *self
            .shared
            .program_seen
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = seen;
        let handler = self
            .shared
            .handler
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(handler) = handler.as_ref() {
            unsafe {
                handler
                    .0
                    .restartComponent(RestartFlags_::kParamValuesChanged as int32)
            };
        }
        kResultOk
    }
}

impl<P: Plugin> Shared<P> {
    /// Follows the editor's preset bar: re-reads the program list after a
    /// user preset was saved or deleted, and makes the preset the editor
    /// loaded the current program. Tells the host, if there is one, to read
    /// the list and the program-change parameter again. Main thread.
    pub(crate) fn sync_programs(&self, handler: Option<&ComPtr<IComponentHandler>>) {
        if self.ids.program_id().is_none() {
            return; // no presets when the instance was made, so no program parameter
        }
        let sync = self.table.preset_sync();
        let mut flags = 0;
        let mut list_changed = false;
        let mut presets = self.presets();
        let mut program = self.program.lock().unwrap_or_else(|e| e.into_inner());
        if sync.take_list_changed() {
            let current = presets.get(*program).map(|e| e.key());
            let fresh = host_presets::<P>();
            if !fresh.is_empty() {
                *presets = fresh;
                *program = current.and_then(|k| k.find(&presets)).unwrap_or(0);
                list_changed = true;
                // the program parameter's step count and value
                flags |= RestartFlags_::kParamTitlesChanged | RestartFlags_::kParamValuesChanged;
            }
        }
        let mut seen = self.program_seen.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(Some(key)) = sync.changed_since(&mut seen) {
            if let Some(index) = key.find(&presets).filter(|&i| i != *program) {
                *program = index;
                flags |= RestartFlags_::kParamValuesChanged;
            }
        }
        drop((seen, program, presets));
        let Some(handler) = handler else {
            return;
        };
        if flags != 0 {
            unsafe { handler.restartComponent(flags as int32) };
        }
        if list_changed {
            if let Some(units) = handler.cast::<IUnitHandler>() {
                unsafe { units.notifyProgramListChange(PROGRAM_LIST_ID, -1) };
            }
        }
    }
}

impl<P: Plugin> IUnitInfoTrait for Component<P> {
    unsafe fn getUnitCount(&self) -> int32 {
        1
    }

    unsafe fn getUnitInfo(&self, unit_index: int32, info: *mut UnitInfo) -> tresult {
        if unit_index != 0 || info.is_null() {
            return kInvalidArgument;
        }
        let info = unsafe { &mut *info };
        info.id = kRootUnitId;
        info.parentUnitId = kNoParentUnitId;
        copy_wstr("Root", &mut info.name);
        info.programListId = if self.shared.presets().is_empty() {
            kNoProgramListId
        } else {
            PROGRAM_LIST_ID
        };
        kResultOk
    }

    unsafe fn getProgramListCount(&self) -> int32 {
        !self.shared.presets().is_empty() as int32
    }

    unsafe fn getProgramListInfo(&self, list_index: int32, info: *mut ProgramListInfo) -> tresult {
        let count = self.shared.presets().len();
        if list_index != 0 || info.is_null() || count == 0 {
            return kInvalidArgument;
        }
        let info = unsafe { &mut *info };
        info.id = PROGRAM_LIST_ID;
        copy_wstr("Presets", &mut info.name);
        info.programCount = count as int32;
        kResultOk
    }

    unsafe fn getProgramName(
        &self,
        list_id: ProgramListID,
        program_index: int32,
        name: *mut String128,
    ) -> tresult {
        let presets = self.shared.presets();
        let entry = usize::try_from(program_index)
            .ok()
            .and_then(|i| presets.get(i));
        match (list_id == PROGRAM_LIST_ID, entry, name.is_null()) {
            (true, Some(entry), false) => {
                copy_wstr(&entry.preset.name, unsafe { &mut *name });
                kResultOk
            }
            _ => kInvalidArgument,
        }
    }

    unsafe fn getProgramInfo(
        &self,
        _list_id: ProgramListID,
        _program_index: int32,
        _attribute_id: *const std::ffi::c_char,
        _attribute_value: *mut String128,
    ) -> tresult {
        kResultFalse
    }

    unsafe fn hasProgramPitchNames(
        &self,
        _list_id: ProgramListID,
        _program_index: int32,
    ) -> tresult {
        kResultFalse
    }

    unsafe fn getProgramPitchName(
        &self,
        _list_id: ProgramListID,
        _program_index: int32,
        _midi_pitch: int16,
        _name: *mut String128,
    ) -> tresult {
        kResultFalse
    }

    unsafe fn getSelectedUnit(&self) -> UnitID {
        kRootUnitId
    }

    unsafe fn selectUnit(&self, _unit_id: UnitID) -> tresult {
        kResultOk
    }

    unsafe fn getUnitByBus(
        &self,
        _type: MediaType,
        _dir: BusDirection,
        _bus_index: int32,
        _channel: int32,
        _unit_id: *mut UnitID,
    ) -> tresult {
        kResultFalse
    }

    unsafe fn setUnitProgramData(
        &self,
        _list_or_unit_id: int32,
        _program_index: int32,
        _data: *mut IBStream,
    ) -> tresult {
        kNotImplemented
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::PROGRAM_ID;
    use ichos_core::{Buffer, PluginInfo, Preset, ProcessContext, ProcessStatus};
    use ichos_params::{FloatParam, FloatRange, Param, Params};
    use std::sync::Arc;

    struct TestParams {
        level: FloatParam,
    }
    impl Params for TestParams {
        fn list(&self) -> Vec<&dyn Param> {
            vec![&self.level]
        }
    }

    struct WithPresets(Arc<TestParams>);
    impl Default for WithPresets {
        fn default() -> Self {
            let range = FloatRange::Linear {
                min: 0.0,
                max: 10.0,
            };
            Self(Arc::new(TestParams {
                level: FloatParam::new("level", "Level", 5.0, range),
            }))
        }
    }
    impl Plugin for WithPresets {
        const INFO: PluginInfo = PluginInfo {
            name: "Ichos VST3 Program Test",
            vendor: "Ichos Tests",
            id: "dev.ichos.test.vst3-programs",
            ..PluginInfo::effect()
        };
        type Params = TestParams;
        fn params(&self) -> Arc<TestParams> {
            self.0.clone()
        }
        fn process(&mut self, _: &mut Buffer<'_, '_>, _: &mut ProcessContext<'_>) -> ProcessStatus {
            ProcessStatus::Normal
        }
        fn factory_presets() -> Vec<Preset> {
            ["Low = 1", "High = 9"]
                .iter()
                .map(|s| {
                    let (name, v) = s.split_once(" = ").unwrap();
                    Preset::parse(&format!(
                        "ichos-preset 1\nname = {name}\nichos-state 1\nlevel = {v}\n"
                    ))
                    .unwrap()
                })
                .collect()
        }
    }

    #[test]
    fn the_program_parameter_loads_presets() {
        let c = Component::<WithPresets>::new();
        let level = || c.shared.table.get(0).unwrap().plain();
        unsafe {
            assert_eq!(c.getProgramListCount(), 1);
            // sorted by name: High, Low
            let mut name = [0u16; 128];
            assert_eq!(c.getProgramName(PROGRAM_LIST_ID, 1, &mut name), kResultOk);
            assert_eq!(crate::util::read_wstr(name.as_ptr()).unwrap(), "Low");

            assert_eq!(c.setParamNormalized(PROGRAM_ID, 1.0), kResultOk);
            assert_eq!(level(), 1.0);
            assert_eq!(c.getParamNormalized(PROGRAM_ID), 1.0);
            assert_eq!(c.setParamNormalized(PROGRAM_ID, 0.0), kResultOk);
            assert_eq!(level(), 9.0);

            // the same program again leaves edits alone
            c.shared.table.get(0).unwrap().set_plain(4.0);
            assert_eq!(c.setParamNormalized(PROGRAM_ID, 0.0), kResultOk);
            assert_eq!(level(), 4.0);

            let mut text = [0u16; 128];
            assert_eq!(
                c.getParamStringByValue(PROGRAM_ID, 1.0, &mut text),
                kResultOk
            );
            assert_eq!(crate::util::read_wstr(text.as_ptr()).unwrap(), "Low");
            assert_eq!(c.normalizedParamToPlain(PROGRAM_ID, 1.0), 1.0);
        }
    }

    #[test]
    fn programs_follow_the_editor() {
        let c = Component::<WithPresets>::new();
        let sync = c.shared.table.preset_sync().clone();
        unsafe {
            // the DAW picks Low: the editor's preset bar will show it
            assert_eq!(c.setParamNormalized(PROGRAM_ID, 1.0), kResultOk);
            assert_eq!(sync.current().map(|k| k.name).as_deref(), Some("Low"));
            // the editor loads High: the program follows at the next flush
            let high = c.shared.presets()[0].key();
            sync.set_current(Some(high));
            c.shared.flush_gui_edits();
            assert_eq!(c.getParamNormalized(PROGRAM_ID), 0.0);
        }
    }

    struct Refreshing(Arc<TestParams>);
    impl Default for Refreshing {
        fn default() -> Self {
            Self(WithPresets::default().0)
        }
    }
    impl Plugin for Refreshing {
        const INFO: PluginInfo = PluginInfo {
            name: "Ichos VST3 Program Refresh Test",
            vendor: "Ichos Tests",
            id: "dev.ichos.test.vst3-program-refresh",
            ..PluginInfo::effect()
        };
        type Params = TestParams;
        fn params(&self) -> Arc<TestParams> {
            self.0.clone()
        }
        fn process(&mut self, _: &mut Buffer<'_, '_>, _: &mut ProcessContext<'_>) -> ProcessStatus {
            ProcessStatus::Normal
        }
        fn factory_presets() -> Vec<Preset> {
            WithPresets::factory_presets()
        }
    }

    #[test]
    fn saving_a_user_preset_refreshes_the_program_list() {
        let home = std::env::temp_dir().join(format!("ichos-vst3-programs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        // SAFETY: the other tests here only read these through `user_preset_dir`,
        // and find no presets for their plugins in this folder either
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("APPDATA", &home);
            std::env::set_var("XDG_DATA_HOME", &home);
        }
        let c = Component::<Refreshing>::new();
        let sync = c.shared.table.preset_sync().clone();
        unsafe {
            assert_eq!(c.setParamNormalized(PROGRAM_ID, 1.0), kResultOk); // Low
        }
        // the editor saves "Mine" and selects it
        let mut lib =
            ichos_core::PresetLibrary::new(&Refreshing::INFO, Refreshing::factory_presets());
        lib.save("Mine", "", c.shared.table.params(), None).unwrap();
        let mine = lib.entries()[lib.current().unwrap()].key();
        sync.mark_list_changed();
        sync.set_current(Some(mine));
        c.shared.flush_gui_edits();
        unsafe {
            let mut info = std::mem::zeroed::<ProgramListInfo>();
            assert_eq!(c.getProgramListInfo(0, &mut info), kResultOk);
            assert_eq!(info.programCount, 3);
            let mut name = [0u16; 128];
            assert_eq!(c.getProgramName(PROGRAM_LIST_ID, 2, &mut name), kResultOk);
            assert_eq!(crate::util::read_wstr(name.as_ptr()).unwrap(), "Mine");
            assert_eq!(
                c.getParamNormalized(PROGRAM_ID),
                1.0,
                "Mine, the last of three"
            );
        }
        let _ = std::fs::remove_dir_all(&home);
    }
}
