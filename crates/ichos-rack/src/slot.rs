//! One plugin in the rack, wrapped so the rack can see a sandboxed plugin
//! crash and restart it, while the graph treats it as any plugin.

use ichos_core::{EditorError, Event, ParentWindow, Transport};
use ichos_host::sandbox::Sandboxed;
use ichos_host::{
    HostError, HostParam, HostedPlugin, ParamChange, PluginDescription, ProcessBuffers,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// What the rack's window and the plugin share.
#[derive(Debug, Default)]
pub struct Control {
    /// Set on the audio thread when a sandboxed plugin's block fails.
    failed: AtomicBool,
    /// Why it stopped, read on the main thread.
    reason: Mutex<Option<String>>,
    /// Asks [`RackPlugin::idle`] to restart the plugin.
    restart: AtomicBool,
}

impl Control {
    /// Why the plugin stopped, if it crashed or hung.
    pub fn crashed(&self) -> Option<String> {
        self.reason
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Restarts it at the next idle.
    pub fn request_restart(&self) {
        self.restart.store(true, Ordering::Relaxed);
    }
}

pub(crate) enum Inner {
    Local(Box<dyn HostedPlugin>),
    Sandboxed(Box<Sandboxed>),
}

/// A plugin as the rack runs it.
pub struct RackPlugin {
    inner: Inner,
    control: Arc<Control>,
}

impl std::fmt::Debug for RackPlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RackPlugin")
            .field("plugin", &self.description().name)
            .field("sandboxed", &matches!(self.inner, Inner::Sandboxed(_)))
            .finish_non_exhaustive()
    }
}

impl RackPlugin {
    pub(crate) fn new(inner: Inner) -> (Self, Arc<Control>) {
        let control = Arc::new(Control::default());
        (
            Self {
                inner,
                control: control.clone(),
            },
            control,
        )
    }

    fn p(&self) -> &dyn HostedPlugin {
        match &self.inner {
            Inner::Local(p) => &**p,
            Inner::Sandboxed(p) => &**p,
        }
    }

    fn p_mut(&mut self) -> &mut dyn HostedPlugin {
        match &mut self.inner {
            Inner::Local(p) => &mut **p,
            Inner::Sandboxed(p) => &mut **p,
        }
    }
}

impl HostedPlugin for RackPlugin {
    fn description(&self) -> &PluginDescription {
        self.p().description()
    }
    fn channels(&self) -> (usize, usize, usize) {
        self.p().channels()
    }
    fn params(&self) -> Vec<HostParam> {
        self.p().params()
    }
    fn param(&self, id: u32) -> Option<f64> {
        self.p().param(id)
    }
    fn set_param(&mut self, id: u32, value: f64) {
        self.p_mut().set_param(id, value);
    }
    fn param_text(&self, id: u32, value: f64) -> Option<String> {
        self.p().param_text(id, value)
    }
    fn activate(&mut self, sample_rate: f64, max_frames: usize) -> Result<(), HostError> {
        self.p_mut().activate(sample_rate, max_frames)
    }
    fn deactivate(&mut self) {
        self.p_mut().deactivate();
    }
    fn latency(&self) -> u32 {
        self.p().latency()
    }
    fn process(
        &mut self,
        buffers: ProcessBuffers<'_, '_>,
        events: &[Event],
        transport: Transport,
    ) -> Result<(), HostError> {
        let r = self.p_mut().process(buffers, events, transport);
        if r.is_err() && matches!(self.inner, Inner::Sandboxed(_)) {
            self.control.failed.store(true, Ordering::Relaxed);
        }
        r
    }
    fn output_events(&self) -> &[Event] {
        self.p().output_events()
    }
    fn take_param_changes(&mut self) -> Vec<ParamChange> {
        self.p_mut().take_param_changes()
    }
    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        self.p_mut().save_state()
    }
    fn load_state(&mut self, state: &[u8]) -> Result<(), HostError> {
        self.p_mut().load_state(state)
    }
    fn has_editor(&self) -> bool {
        self.p().has_editor()
    }
    fn open_editor(&mut self, parent: ParentWindow) -> Result<(u32, u32), EditorError> {
        self.p_mut().open_editor(parent)
    }
    fn close_editor(&mut self) {
        self.p_mut().close_editor();
    }
    fn can_resize_editor(&self) -> bool {
        self.p().can_resize_editor()
    }
    fn resize_editor(&mut self, width: u32, height: u32) -> Option<(u32, u32)> {
        self.p_mut().resize_editor(width, height)
    }
    /// Also notices a crash, and restarts the plugin when asked.
    fn idle(&mut self) {
        let control = self.control.clone();
        let Inner::Sandboxed(p) = &mut self.inner else {
            if let Inner::Local(p) = &mut self.inner {
                p.idle();
            }
            return;
        };
        p.idle();
        if control.restart.swap(false, Ordering::Relaxed) {
            if let Err(e) = p.restart() {
                log::warn!("{}: couldn't restart: {e}", p.description().name);
            }
            control.failed.store(false, Ordering::Relaxed);
        }
        if control.failed.load(Ordering::Relaxed) || p.crashed().is_some() {
            *control.reason.lock().unwrap_or_else(|e| e.into_inner()) = p.crashed();
        } else {
            *control.reason.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }
}
