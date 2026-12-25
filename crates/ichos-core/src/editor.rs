use crate::{MidiMap, ParamMarks, PresetSync, ProcessLoad};
use ichos_params::Param;
use ichos_params::ParamHash;
use std::sync::{Arc, Mutex};

/// A plugin's GUI, independent of the GUI library that draws it.
///
/// Each GUI adapter (`ichos-egui` today) implements this. The plugin creates
/// it once; wrappers then open and close it as often as the host asks.
pub trait Editor: Send {
    /// Initial window size in logical pixels.
    fn size(&self) -> (u32, u32);

    /// Opens the editor as a top-level window and blocks until it closes.
    /// Used by standalone apps. Must be called on the main thread.
    fn run_window(&mut self, title: &str, host: Arc<dyn GuiHost>) -> Result<(), EditorError>;

    /// Opens the editor inside a host-provided window (a plugin editor).
    /// `scale` is the host's suggested content scale (1.0 = 100%). The
    /// returned handle closes the editor when dropped. Main thread only.
    fn attach(
        &mut self,
        parent: ParentWindow,
        host: Arc<dyn GuiHost>,
        scale: f64,
    ) -> Result<Box<dyn EditorWindow>, EditorError> {
        let _ = (parent, host, scale);
        Err(EditorError("this editor can't be embedded".into()))
    }

    /// Whether the user may resize the editor.
    fn resizable(&self) -> bool {
        false
    }

    /// The smallest size, in logical pixels, a resizable editor accepts.
    /// Wrappers clamp host resizes to it.
    fn min_size(&self) -> (u32, u32) {
        (1, 1)
    }

    /// The width-to-height ratio a resizable editor keeps, as `(width,
    /// height)`, for an editor that scales its whole panel rather than
    /// rearranging it. Wrappers tell hosts to keep it and fit size requests
    /// to it with [`fit_editor_size`]. `None`, the default, takes any shape.
    fn aspect_ratio(&self) -> Option<(u32, u32)> {
        None
    }
}

/// Clamps a requested editor size to an editor's minimum.
pub fn clamp_editor_size(size: (u32, u32), min: (u32, u32)) -> (u32, u32) {
    (size.0.max(min.0), size.1.max(min.1))
}

/// The size an editor takes when asked for `size`: no smaller than `min`
/// and, if it keeps an `aspect` ratio, the largest size of that shape that
/// fits in the request (then grown to `min`, which should share the shape).
pub fn fit_editor_size(
    size: (u32, u32),
    min: (u32, u32),
    aspect: Option<(u32, u32)>,
) -> (u32, u32) {
    let (w, h) = clamp_editor_size(size, min);
    let Some((aw, ah)) = aspect.filter(|&(aw, ah)| aw > 0 && ah > 0) else {
        return (w, h);
    };
    let s = (w as f64 / aw as f64).min(h as f64 / ah as f64);
    let fitted = (
        ((aw as f64 * s).round() as u32).max(1),
        ((ah as f64 * s).round() as u32).max(1),
    );
    clamp_editor_size(fitted, min)
}

#[cfg(test)]
mod size_tests {
    use super::fit_editor_size;

    #[test]
    fn free_editors_only_clamp() {
        assert_eq!(fit_editor_size((300, 900), (400, 200), None), (400, 900));
    }

    #[test]
    fn aspect_editors_fit_inside_the_request() {
        let aspect = Some((1180, 660));
        assert_eq!(
            fit_editor_size((2360, 1320), (590, 330), aspect),
            (2360, 1320)
        );
        // too tall: the width decides
        assert_eq!(
            fit_editor_size((1180, 1000), (590, 330), aspect),
            (1180, 660)
        );
        // too wide: the height decides
        assert_eq!(
            fit_editor_size((3000, 990), (590, 330), aspect),
            (1770, 990)
        );
        // never below the minimum
        assert_eq!(fit_editor_size((100, 100), (590, 330), aspect), (590, 330));
    }
}

/// A native window handle supplied by a plugin host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParentWindow {
    /// An X11 window ID (Linux).
    X11(u64),
    /// An `NSView*` (macOS).
    AppKit(*mut std::ffi::c_void),
    /// An `HWND` (Windows).
    Win32(*mut std::ffi::c_void),
}

/// An open, embedded editor. Dropping it closes the editor.
pub trait EditorWindow {
    /// Current size in logical pixels.
    fn size(&self) -> (u32, u32);
    /// Asks the editor to take a new size. Returns `false` if refused.
    fn set_size(&mut self, width: u32, height: u32) -> bool {
        let _ = (width, height);
        false
    }
}

/// Why an editor couldn't be opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorError(pub String);

impl std::fmt::Display for EditorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "editor error: {}", self.0)
    }
}

impl std::error::Error for EditorError {}

/// How an editor changes parameters, so the host can record automation.
///
/// Wrap every user edit in `begin_edit` … `set_param` … `end_edit`: one
/// gesture per drag, or all three at once for a click or typed value. The
/// `ichos-egui` widgets already do this, and each such edit is one undo step
/// (see [`crate::undo`]).
pub trait GuiHost: Send + Sync {
    fn begin_edit(&self, param: &dyn Param);
    /// Sets the value (in `0.0..=1.0`) and tells the host.
    fn set_param(&self, param: &dyn Param, normalized: f32);
    fn end_edit(&self, param: &dyn Param);

    /// Starts a group of edits that belong together, such as a preset load,
    /// so an undo history treats them as one step. Groups may nest; every
    /// `begin_group` needs an `end_group`.
    fn begin_group(&self, label: &str) {
        let _ = label;
    }

    /// Ends the group [`GuiHost::begin_group`] started.
    fn end_group(&self) {}

    /// Asks the host to resize the editor window. Returns `false` if refused.
    fn request_resize(&self, width: u32, height: u32) -> bool {
        let _ = (width, height);
        false
    }

    /// The instance's MIDI controller links, for MIDI learn. `None` where
    /// there's no MIDI input to learn from.
    fn midi_map(&self) -> Option<&MidiMap> {
        None
    }

    /// Which preset the instance has loaded, shared with the DAW's preset
    /// browser. `None` where nothing else loads presets.
    fn presets(&self) -> Option<&PresetSync> {
        None
    }

    /// How much of the audio thread the plugin uses, timed by the wrapper
    /// each block, for a CPU meter.
    fn process_load(&self) -> Option<&ProcessLoad> {
        None
    }

    /// Which parameters the DAW has on a hardware control or automates, for
    /// widgets to show. `None` where the DAW can't say.
    fn param_marks(&self) -> Option<&ParamMarks> {
        None
    }

    /// The editor changed [`presets`](Self::presets) (loaded, saved or
    /// deleted a preset), so the wrapper can tell the DAW.
    fn preset_changed(&self) {}

    /// The editor is in a standalone app, with no DAW behind it. An editor
    /// keeps every key press for itself there: passed on, a key nobody
    /// handles makes the system play its alert.
    fn is_standalone(&self) -> bool {
        false
    }
}

/// A [`GuiHost`] with no host behind it: edits just set the parameter.
/// Used by standalone apps.
#[derive(Debug, Default, Clone, Copy)]
pub struct DirectHost;

impl GuiHost for DirectHost {
    fn is_standalone(&self) -> bool {
        true
    }
    fn begin_edit(&self, _: &dyn Param) {}
    fn set_param(&self, param: &dyn Param, normalized: f32) {
        param.set_normalized(normalized);
    }
    fn end_edit(&self, _: &dyn Param) {}
}

/// One step of a GUI edit, identified by the parameter's hash.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamEdit {
    Begin(ParamHash),
    Set(ParamHash, f32),
    End(ParamHash),
}

/// A [`GuiHost`] for plugin wrappers. Edits set the parameter immediately and
/// are queued so the wrapper can report them to the DAW, from the audio thread
/// (non-blocking) or the main thread.
pub struct QueuedHost {
    queue: Mutex<Vec<ParamEdit>>,
    notify: Box<dyn Fn() + Send + Sync>,
    midi_map: Option<Arc<MidiMap>>,
    presets: Option<Arc<PresetSync>>,
    load: Option<Arc<ProcessLoad>>,
    marks: Option<Arc<ParamMarks>>,
}

impl std::fmt::Debug for QueuedHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QueuedHost").finish_non_exhaustive()
    }
}

impl QueuedHost {
    /// `notify` is called after each queued edit, for example to ask the host
    /// for a parameter flush.
    pub fn new(notify: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            queue: Mutex::new(Vec::with_capacity(1024)),
            notify: Box::new(notify),
            midi_map: None,
            presets: None,
            load: None,
            marks: None,
        }
    }

    /// Offers `map` to the editor through [`GuiHost::midi_map`].
    pub fn with_midi_map(mut self, map: Arc<MidiMap>) -> Self {
        self.midi_map = Some(map);
        self
    }

    /// Offers `presets` to the editor through [`GuiHost::presets`].
    pub fn with_presets(mut self, presets: Arc<PresetSync>) -> Self {
        self.presets = Some(presets);
        self
    }

    /// Offers `load` to the editor through [`GuiHost::process_load`].
    pub fn with_process_load(mut self, load: Arc<ProcessLoad>) -> Self {
        self.load = Some(load);
        self
    }

    /// Offers `marks` to the editor through [`GuiHost::param_marks`].
    pub fn with_param_marks(mut self, marks: Arc<ParamMarks>) -> Self {
        self.marks = Some(marks);
        self
    }

    fn push(&self, edit: ParamEdit) {
        crate::audio_thread::check("queued a parameter edit (a GUI call)");
        if let Ok(mut q) = self.queue.lock() {
            q.push(edit);
        }
        (self.notify)();
    }

    /// Hands every queued edit to `f`, in order. Never blocks: if another
    /// thread holds the queue, nothing is drained this time. Real-time safe.
    pub fn drain(&self, mut f: impl FnMut(ParamEdit)) {
        if let Ok(mut q) = self.queue.try_lock() {
            q.drain(..).for_each(&mut f);
        }
    }

    pub fn is_empty(&self) -> bool {
        crate::audio_thread::check("locked the parameter edit queue");
        self.queue.lock().map_or(true, |q| q.is_empty())
    }
}

impl GuiHost for QueuedHost {
    fn begin_edit(&self, param: &dyn Param) {
        self.push(ParamEdit::Begin(param.hash()));
    }
    fn set_param(&self, param: &dyn Param, normalized: f32) {
        param.set_normalized(normalized);
        self.push(ParamEdit::Set(param.hash(), param.normalized()));
    }
    fn end_edit(&self, param: &dyn Param) {
        self.push(ParamEdit::End(param.hash()));
    }
    fn midi_map(&self) -> Option<&MidiMap> {
        self.midi_map.as_deref()
    }
    fn presets(&self) -> Option<&PresetSync> {
        self.presets.as_deref()
    }
    fn process_load(&self) -> Option<&ProcessLoad> {
        self.load.as_deref()
    }
    fn param_marks(&self) -> Option<&ParamMarks> {
        self.marks.as_deref()
    }
    fn preset_changed(&self) {
        (self.notify)();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_params::{FloatParam, FloatRange};
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn queued_host_sets_and_records_gestures() {
        let notified = Arc::new(AtomicUsize::new(0));
        let n = notified.clone();
        let host = QueuedHost::new(move || {
            n.fetch_add(1, Ordering::Relaxed);
        });
        let p = FloatParam::new(
            "g",
            "G",
            0.0,
            FloatRange::Linear {
                min: 0.0,
                max: 10.0,
            },
        );
        host.begin_edit(&p);
        host.set_param(&p, 0.5);
        host.end_edit(&p);
        assert_eq!(p.value(), 5.0);
        assert_eq!(notified.load(Ordering::Relaxed), 3);
        let mut edits = Vec::new();
        host.drain(|e| edits.push(e));
        assert_eq!(
            edits,
            vec![
                ParamEdit::Begin(p.hash()),
                ParamEdit::Set(p.hash(), 0.5),
                ParamEdit::End(p.hash())
            ]
        );
        assert!(host.is_empty());
    }
}
