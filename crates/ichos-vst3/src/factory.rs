use crate::component::Component;
use crate::util::copy_cstr;
use ichos_core::{Plugin, PluginKind};
use std::ffi::c_void;
use std::marker::PhantomData;
use vst3::Steinberg::*;
use vst3::{Class, ComWrapper};

pub(crate) struct Factory<P: Plugin>(PhantomData<fn() -> P>);

impl<P: Plugin> Class for Factory<P> {
    type Interfaces = (IPluginFactory, IPluginFactory2);
}

/// The `GetPluginFactory` entry point for `P`. Used by [`crate::export_vst3!`].
pub fn get_plugin_factory<P: Plugin>() -> *mut IPluginFactory {
    ComWrapper::new(Factory::<P>(PhantomData))
        .to_com_ptr::<IPluginFactory>()
        .map_or(std::ptr::null_mut(), |p| p.into_raw())
}

pub(crate) fn cid<P: Plugin>() -> TUID {
    crate::class_id(P::INFO.id).map(|b| b as std::ffi::c_char)
}

fn sub_categories<P: Plugin>() -> &'static str {
    match P::INFO.kind {
        PluginKind::Instrument => "Instrument|Synth",
        PluginKind::Effect => "Fx",
        // VST3 has no MIDI effect category; hosts that take them list them as Fx.
        PluginKind::MidiEffect => "Fx",
        _ => "Fx",
    }
}

impl<P: Plugin> IPluginFactoryTrait for Factory<P> {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        if info.is_null() {
            return kInvalidArgument;
        }
        let info = unsafe { &mut *info };
        copy_cstr(P::INFO.vendor, &mut info.vendor);
        copy_cstr(P::INFO.url, &mut info.url);
        copy_cstr("", &mut info.email);
        info.flags = PFactoryInfo_::FactoryFlags_::kUnicode as int32;
        kResultOk
    }

    unsafe fn countClasses(&self) -> int32 {
        1
    }

    unsafe fn getClassInfo(&self, index: int32, info: *mut PClassInfo) -> tresult {
        if index != 0 || info.is_null() {
            return kInvalidArgument;
        }
        let info = unsafe { &mut *info };
        info.cid = cid::<P>();
        info.cardinality = PClassInfo_::ClassCardinality_::kManyInstances as int32;
        copy_cstr("Audio Module Class", &mut info.category);
        copy_cstr(P::INFO.name, &mut info.name);
        kResultOk
    }

    unsafe fn createInstance(
        &self,
        cid: FIDString,
        iid: FIDString,
        obj: *mut *mut c_void,
    ) -> tresult {
        if cid.is_null() || iid.is_null() || obj.is_null() {
            return kInvalidArgument;
        }
        unsafe { *obj = std::ptr::null_mut() };
        if unsafe { *(cid as *const TUID) } != self::cid::<P>() {
            return kInvalidArgument;
        }
        let created = std::panic::catch_unwind(|| {
            ComWrapper::new(Component::<P>::new()).to_com_ptr::<FUnknown>()
        });
        match created {
            Ok(Some(instance)) => {
                let ptr = instance.as_ptr();
                unsafe { ((*(*ptr).vtbl).queryInterface)(ptr, iid as *mut TUID, obj) }
            }
            _ => kResultFalse,
        }
    }
}

impl<P: Plugin> IPluginFactory2Trait for Factory<P> {
    unsafe fn getClassInfo2(&self, index: int32, info: *mut PClassInfo2) -> tresult {
        if index != 0 || info.is_null() {
            return kInvalidArgument;
        }
        let info = unsafe { &mut *info };
        info.cid = cid::<P>();
        info.cardinality = PClassInfo_::ClassCardinality_::kManyInstances as int32;
        copy_cstr("Audio Module Class", &mut info.category);
        copy_cstr(P::INFO.name, &mut info.name);
        info.classFlags = 0;
        copy_cstr(sub_categories::<P>(), &mut info.subCategories);
        copy_cstr(P::INFO.vendor, &mut info.vendor);
        copy_cstr(P::INFO.version, &mut info.version);
        copy_cstr("VST 3.8.0", &mut info.sdkVersion);
        kResultOk
    }
}
