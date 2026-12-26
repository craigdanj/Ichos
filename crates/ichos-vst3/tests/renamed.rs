//! A parameter that has been renamed and rescaled since the first version,
//! seen by a VST3 host that knows it from then.

#![allow(unsafe_code)]

use ichos_core::{Buffer, Plugin, PluginInfo, ProcessContext, ProcessStatus};
use ichos_params::{FloatParam, FloatRange, stable_hash};
use std::sync::Arc;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComWrapper};

#[derive(ichos_derive::Params)]
#[params(crate = "ichos_params", version = 2)]
struct MixParams {
    mix: FloatParam,
}

struct Mixer(Arc<MixParams>);

impl Default for Mixer {
    fn default() -> Self {
        let linear = |max| FloatRange::Linear { min: 0.0, max };
        // "wet" up to 2 in version 1, percent and at most 100 % now
        let mix = FloatParam::new("mix", "Mix", 50.0, linear(100.0))
            .with_unit(" %")
            .renamed_from(&["wet"])
            .rescaled_in(2, linear(2.0), |v| v * 100.0, |v| v / 100.0);
        Self(Arc::new(MixParams { mix }))
    }
}

impl Plugin for Mixer {
    const INFO: PluginInfo = PluginInfo {
        name: "Mixer",
        id: "dev.ichos.test.mixer",
        ..PluginInfo::effect()
    };
    type Params = MixParams;
    fn params(&self) -> Arc<MixParams> {
        self.0.clone()
    }
    fn process(&mut self, _: &mut Buffer<'_, '_>, _: &mut ProcessContext<'_>) -> ProcessStatus {
        ProcessStatus::Normal
    }
}

ichos_vst3::export_vst3!(Mixer);

/// A project saved by version 1.
struct Project(std::cell::Cell<bool>);
impl Class for Project {
    type Interfaces = (IBStream,);
}
impl IBStreamTrait for Project {
    unsafe fn read(&self, buffer: *mut std::ffi::c_void, n: int32, read: *mut int32) -> tresult {
        let text = b"ichos-state 1\nwet = 0.25\n";
        let count = if self.0.replace(true) { 0 } else { text.len() };
        assert!(n as usize >= count);
        unsafe {
            std::ptr::copy_nonoverlapping(text.as_ptr(), buffer.cast(), count);
            if !read.is_null() {
                *read = count as i32;
            }
        }
        kResultOk
    }
    unsafe fn write(&self, _: *mut std::ffi::c_void, _: int32, _: *mut int32) -> tresult {
        kNotImplemented
    }
    unsafe fn seek(&self, _: int64, _: int32, _: *mut int64) -> tresult {
        kNotImplemented
    }
    unsafe fn tell(&self, _: *mut int64) -> tresult {
        kNotImplemented
    }
}

#[test]
fn a_host_that_knows_the_first_version_still_fits() {
    unsafe {
        let factory = ComPtr::from_raw(GetPluginFactory()).expect("factory");
        let mut class: PClassInfo = std::mem::zeroed();
        assert_eq!(factory.getClassInfo(0, &mut class), kResultOk);
        let mut obj = std::ptr::null_mut();
        let iid = IComponent_iid.as_ptr() as FIDString;
        assert_eq!(
            factory.createInstance(class.cid.as_ptr(), iid, &mut obj),
            kResultOk
        );
        let component = ComPtr::<IComponent>::from_raw(obj.cast()).unwrap();
        assert_eq!(component.initialize(std::ptr::null_mut()), kResultOk);
        let controller = component.cast::<IEditController>().unwrap();

        let mut info: ParameterInfo = std::mem::zeroed();
        assert_eq!(controller.getParameterInfo(0, &mut info), kResultOk);
        assert_eq!(info.id, stable_hash("wet"), "the number it had");
        assert_eq!(info.defaultNormalizedValue, 0.25, "50 % of 0 to 2");

        let project = ComWrapper::new(Project(false.into()));
        let project = project.to_com_ptr::<IBStream>().unwrap();
        assert_eq!(component.setState(project.as_ptr()), kResultOk);
        assert_eq!(controller.getParamNormalized(info.id), 0.125);

        // automation at 0.25 was 0.5, which is now 50 %
        let mut text: String128 = [0; 128];
        assert_eq!(
            controller.getParamStringByValue(info.id, 0.25, &mut text),
            kResultOk
        );
        let end = text.iter().position(|&c| c == 0).unwrap();
        let shown: Vec<u16> = text[..end].to_vec();
        assert_eq!(String::from_utf16(&shown).unwrap(), "50.00 %");
        let mut back = 0.0;
        let typed = text.as_mut_ptr();
        assert_eq!(
            controller.getParamValueByString(info.id, typed, &mut back),
            kResultOk
        );
        assert_eq!(back, 0.25);
        assert_eq!(controller.setParamNormalized(info.id, 0.4), kResultOk);
        assert!((controller.getParamNormalized(info.id) - 0.4).abs() < 1e-6);
        assert_eq!(component.terminate(), kResultOk);
    }
}
