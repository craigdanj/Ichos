//! News from the audio thread reaches the host on the main thread, through
//! the system's event loop. Run without the test harness, which would put
//! this on another thread.

#![allow(
    unsafe_code,
    non_snake_case,
    clippy::missing_safety_doc,
    clippy::unnecessary_cast
)]

use ichos_core::{Buffer, Plugin, PluginInfo, ProcessContext, ProcessStatus};
use ichos_params::{IntParam, Params};
use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::ThreadId;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComWrapper};

#[derive(ichos_derive::Params)]
#[params(crate = "ichos_params")]
struct NoControls {
    unused: IntParam,
}

/// As late as [`LATENCY`] says.
struct Late(Arc<NoControls>);
static LATENCY: AtomicU32 = AtomicU32::new(0);

impl Default for Late {
    fn default() -> Self {
        Self(Arc::new(NoControls {
            unused: IntParam::new("unused", "Unused", 0, 0..=1),
        }))
    }
}

impl Plugin for Late {
    const INFO: PluginInfo = PluginInfo {
        name: "Late",
        vendor: "Ichos",
        id: "dev.ichos.test.late",
        ..PluginInfo::instrument()
    };
    type Params = NoControls;
    fn params(&self) -> Arc<NoControls> {
        self.0.clone()
    }
    fn latency_samples(&self) -> u32 {
        LATENCY.load(Ordering::Relaxed)
    }
    fn process(&mut self, _: &mut Buffer<'_, '_>, _: &mut ProcessContext<'_>) -> ProcessStatus {
        let _ = <NoControls as Params>::list;
        ProcessStatus::Normal
    }
}

ichos_vst3::export_vst3!(Late);

/// Records each `restartComponent`, and the thread it came on.
struct Handler(RefCell<Vec<(i32, ThreadId)>>);
impl Class for Handler {
    type Interfaces = (IComponentHandler,);
}
impl IComponentHandlerTrait for Handler {
    unsafe fn beginEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn performEdit(&self, _: ParamID, _: ParamValue) -> tresult {
        kResultOk
    }
    unsafe fn endEdit(&self, _: ParamID) -> tresult {
        kResultOk
    }
    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        self.0
            .borrow_mut()
            .push((flags, std::thread::current().id()));
        kResultOk
    }
}

/// Handles whatever the system has waiting for the main thread.
#[cfg(target_os = "macos")]
fn run_event_loop(_: Option<&ComPtr<IEditController>>) {
    use std::ffi::c_void;
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFRunLoopDefaultMode: *const c_void;
        fn CFRunLoopRunInMode(mode: *const c_void, seconds: f64, once: u8) -> i32;
    }
    unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.2, 0) };
}

#[cfg(windows)]
fn run_event_loop(_: Option<&ComPtr<IEditController>>) {
    use std::ffi::c_void;
    #[repr(C)]
    struct Msg {
        window: *mut c_void,
        message: u32,
        w: usize,
        l: isize,
        time: u32,
        point: [i32; 2],
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn PeekMessageW(msg: *mut Msg, window: *mut c_void, min: u32, max: u32, remove: u32)
        -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
    }
    let mut msg: Msg = unsafe { std::mem::zeroed() };
    while unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, 1) } != 0 {
        unsafe { DispatchMessageW(&msg) };
    }
}

/// Elsewhere the news waits for the host's next call.
#[cfg(not(any(target_os = "macos", windows)))]
fn run_event_loop(controller: Option<&ComPtr<IEditController>>) {
    let Some(controller) = controller else { return };
    let mut info: ParameterInfo = unsafe { std::mem::zeroed() };
    unsafe {
        assert_eq!(controller.getParameterInfo(0, &mut info), kResultOk);
        assert_eq!(controller.setParamNormalized(info.id, 1.0), kResultOk);
    }
}

struct SendProcessor(ComPtr<IAudioProcessor>);
unsafe impl Send for SendProcessor {}

impl SendProcessor {
    /// A block on a thread of its own, as a host's audio engine would.
    fn block(&self) {
        std::thread::scope(|s| {
            let this = Self(self.0.clone());
            s.spawn(move || {
                let this = this;
                let mut data: ProcessData = unsafe { std::mem::zeroed() };
                data.symbolicSampleSize = SymbolicSampleSizes_::kSample32 as i32;
                data.numSamples = 16;
                assert_eq!(unsafe { this.0.process(&mut data) }, kResultOk);
            });
        });
    }
}

fn main() {
    unsafe {
        let factory = ComPtr::from_raw(GetPluginFactory()).expect("factory");
        let mut class: PClassInfo = std::mem::zeroed();
        assert_eq!(factory.getClassInfo(0, &mut class), kResultOk);
        let mut obj = std::ptr::null_mut();
        assert_eq!(
            factory.createInstance(
                class.cid.as_ptr(),
                IComponent_iid.as_ptr() as FIDString,
                &mut obj
            ),
            kResultOk
        );
        let component = ComPtr::<IComponent>::from_raw(obj as *mut IComponent).unwrap();
        assert_eq!(component.initialize(std::ptr::null_mut()), kResultOk);
        let processor = SendProcessor(component.cast::<IAudioProcessor>().unwrap());
        let controller = component.cast::<IEditController>().unwrap();
        let handler = ComWrapper::new(Handler(RefCell::default()));
        let handler_ptr = handler.to_com_ptr::<IComponentHandler>().unwrap();
        assert_eq!(
            controller.setComponentHandler(handler_ptr.as_ptr()),
            kResultOk
        );
        assert_eq!(component.setActive(1), kResultOk);

        processor.block();
        run_event_loop(Some(&controller));
        assert!(handler.0.borrow().is_empty(), "nothing to say yet");

        // the audio thread notices; the host hears on the main thread, once
        LATENCY.store(256, Ordering::Relaxed);
        processor.block();
        processor.block();
        assert!(handler.0.borrow().is_empty(), "not on the audio thread");
        run_event_loop(Some(&controller));
        run_event_loop(Some(&controller));
        let changed = (RestartFlags_::kLatencyChanged, std::thread::current().id());
        assert_eq!(*handler.0.borrow(), [changed]);
        assert_eq!(processor.0.getLatencySamples(), 256);

        // news still waiting when the plugin goes away is dropped with it
        LATENCY.store(0, Ordering::Relaxed);
        processor.block();
        assert_eq!(component.setActive(0), kResultOk);
        assert_eq!(component.terminate(), kResultOk);
        drop((processor, controller, component));
        run_event_loop(None);
        assert_eq!(handler.0.borrow().len(), 1);
    }
    println!("ok");
}
