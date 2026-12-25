//! Undo and redo for parameter changes made in an editor.
//!
//! [`UndoHost`] wraps the [`GuiHost`] a wrapper gives the editor and records
//! every complete edit (one drag, click or typed value) as one step in an
//! [`UndoHistory`]. A preset load, or anything else between
//! [`GuiHost::begin_group`] and [`GuiHost::end_group`], is one step too.
//! Undoing replays the old values through the wrapped host, so the DAW sees
//! (and records) them like any other edit.
//!
//! Changes that don't come from the editor (host automation, MIDI) aren't
//! recorded: undo is for what the user did in the plugin's window.

use crate::GuiHost;
use ichos_params::{Param, Params};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Steps kept by [`UndoHistory::new`].
pub const DEFAULT_UNDO_LIMIT: usize = 200;
/// One-shot edits of the same parameter closer together than this merge into
/// one step (mouse-wheel ticks, arrow keys, typing several values).
const MERGE_WINDOW: Duration = Duration::from_millis(700);
/// An edit whose gesture lasted less than this counts as one-shot.
const ONE_SHOT: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy)]
struct Change {
    hash: u32,
    before: f32,
    after: f32,
}

#[derive(Debug)]
struct Action {
    label: String,
    changes: Vec<Change>,
    /// When a mergeable one-shot edit was recorded.
    merge_until: Option<Instant>,
}

#[derive(Debug)]
struct Gesture {
    hash: u32,
    before: f32,
    started: Instant,
}

#[derive(Debug, Default)]
struct State {
    undo: Vec<Action>,
    redo: Vec<Action>,
    gestures: Vec<Gesture>,
    /// An open group: label, nesting depth, changes so far.
    group: Option<(String, usize, Vec<Change>)>,
    limit: usize,
}

impl State {
    fn push(&mut self, action: Action) {
        self.redo.clear();
        self.undo.push(action);
        if self.undo.len() > self.limit {
            let extra = self.undo.len() - self.limit;
            self.undo.drain(..extra);
        }
    }
}

/// Recorded edits to undo and redo. Shared between the editor's open windows;
/// main thread only in practice, but `Send + Sync` so it can live in an `Arc`.
#[derive(Debug)]
pub struct UndoHistory {
    state: Mutex<State>,
}

impl Default for UndoHistory {
    fn default() -> Self {
        Self::with_limit(DEFAULT_UNDO_LIMIT)
    }
}

impl UndoHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// A history keeping at most `limit` steps (the oldest are dropped).
    pub fn with_limit(limit: usize) -> Self {
        Self {
            state: Mutex::new(State {
                limit: limit.max(1),
                ..State::default()
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        crate::audio_thread::check("locked the undo history");
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn can_undo(&self) -> bool {
        !self.lock().undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.lock().redo.is_empty()
    }

    /// What [`UndoHost::undo`] would take back, such as `"Cutoff"`.
    pub fn undo_label(&self) -> Option<String> {
        self.lock().undo.last().map(|a| a.label.clone())
    }

    /// What [`UndoHost::redo`] would do again.
    pub fn redo_label(&self) -> Option<String> {
        self.lock().redo.last().map(|a| a.label.clone())
    }

    /// Forgets every step.
    pub fn clear(&self) {
        let mut s = self.lock();
        s.undo.clear();
        s.redo.clear();
    }

    fn begin_edit(&self, param: &dyn Param) {
        let mut s = self.lock();
        let hash = param.hash();
        if !s.gestures.iter().any(|g| g.hash == hash) {
            s.gestures.push(Gesture {
                hash,
                before: param.normalized(),
                started: Instant::now(),
            });
        }
    }

    fn end_edit(&self, param: &dyn Param) {
        let mut s = self.lock();
        let hash = param.hash();
        let Some(i) = s.gestures.iter().position(|g| g.hash == hash) else {
            return;
        };
        let gesture = s.gestures.swap_remove(i);
        let change = Change {
            hash,
            before: gesture.before,
            after: param.normalized(),
        };
        if change.before == change.after {
            return;
        }
        if let Some((_, _, changes)) = &mut s.group {
            match changes.iter_mut().find(|c| c.hash == hash) {
                Some(c) => c.after = change.after,
                None => changes.push(change),
            }
            return;
        }
        let now = Instant::now();
        let one_shot = now.duration_since(gesture.started) < ONE_SHOT;
        // a quick edit right after a quick edit of the same parameter: one step
        if one_shot && s.redo.is_empty() {
            if let Some(top) = s.undo.last_mut() {
                if top.changes.len() == 1
                    && top.changes[0].hash == hash
                    && top.merge_until.is_some_and(|t| now < t)
                {
                    top.changes[0].after = change.after;
                    top.merge_until = Some(now + MERGE_WINDOW);
                    return;
                }
            }
        }
        s.push(Action {
            label: param.name().to_string(),
            changes: vec![change],
            merge_until: one_shot.then(|| now + MERGE_WINDOW),
        });
    }

    fn begin_group(&self, label: &str) {
        let mut s = self.lock();
        match &mut s.group {
            Some((_, depth, _)) => *depth += 1,
            None => s.group = Some((label.to_string(), 1, Vec::new())),
        }
    }

    fn end_group(&self) {
        let mut s = self.lock();
        let Some((_, depth, _)) = &mut s.group else {
            return;
        };
        *depth -= 1;
        if *depth > 0 {
            return;
        }
        let Some((label, _, changes)) = s.group.take() else {
            return;
        };
        let changes: Vec<Change> = changes
            .into_iter()
            .filter(|c| c.before != c.after)
            .collect();
        if !changes.is_empty() {
            s.push(Action {
                label,
                changes,
                merge_until: None,
            });
        }
    }

    /// Takes back the last step through `host` (the host *without* recording:
    /// use [`UndoHost::undo`]). Returns its label.
    fn step(&self, params: &dyn Params, host: &dyn GuiHost, undo: bool) -> Option<String> {
        let action = {
            let mut s = self.lock();
            if undo { s.undo.pop() } else { s.redo.pop() }
        }?;
        let list = params.list();
        let apply = |c: &Change| {
            if let Some(p) = list.iter().find(|p| p.hash() == c.hash) {
                host.begin_edit(*p);
                host.set_param(*p, if undo { c.before } else { c.after });
                host.end_edit(*p);
            }
        };
        if undo {
            action.changes.iter().rev().for_each(apply);
        } else {
            action.changes.iter().for_each(apply);
        }
        let label = action.label.clone();
        let mut s = self.lock();
        let action = Action {
            merge_until: None,
            ..action
        };
        if undo {
            s.redo.push(action)
        } else {
            s.undo.push(action)
        }
        Some(label)
    }
}

/// A [`GuiHost`] that records edits into an [`UndoHistory`] and passes
/// everything on to the host it wraps.
pub struct UndoHost {
    inner: Arc<dyn GuiHost>,
    history: Arc<UndoHistory>,
}

impl std::fmt::Debug for UndoHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UndoHost")
            .field("history", &self.history)
            .finish_non_exhaustive()
    }
}

impl UndoHost {
    pub fn new(inner: Arc<dyn GuiHost>, history: Arc<UndoHistory>) -> Self {
        Self { inner, history }
    }

    pub fn history(&self) -> &Arc<UndoHistory> {
        &self.history
    }

    /// Takes back the last step, telling the host. Returns its label.
    pub fn undo(&self, params: &dyn Params) -> Option<String> {
        self.history.step(params, &*self.inner, true)
    }

    /// Does the last undone step again. Returns its label.
    pub fn redo(&self, params: &dyn Params) -> Option<String> {
        self.history.step(params, &*self.inner, false)
    }
}

impl GuiHost for UndoHost {
    fn begin_edit(&self, param: &dyn Param) {
        self.history.begin_edit(param);
        self.inner.begin_edit(param);
    }

    fn set_param(&self, param: &dyn Param, normalized: f32) {
        self.inner.set_param(param, normalized);
    }

    fn end_edit(&self, param: &dyn Param) {
        self.inner.end_edit(param);
        self.history.end_edit(param);
    }

    fn begin_group(&self, label: &str) {
        self.history.begin_group(label);
        self.inner.begin_group(label);
    }

    fn end_group(&self) {
        self.inner.end_group();
        self.history.end_group();
    }

    fn request_resize(&self, width: u32, height: u32) -> bool {
        self.inner.request_resize(width, height)
    }

    fn midi_map(&self) -> Option<&crate::MidiMap> {
        self.inner.midi_map()
    }

    fn presets(&self) -> Option<&crate::PresetSync> {
        self.inner.presets()
    }

    fn process_load(&self) -> Option<&crate::ProcessLoad> {
        self.inner.process_load()
    }

    fn param_marks(&self) -> Option<&crate::ParamMarks> {
        self.inner.param_marks()
    }

    fn preset_changed(&self) {
        self.inner.preset_changed();
    }

    fn is_standalone(&self) -> bool {
        self.inner.is_standalone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DirectHost, ParamEdit, QueuedHost};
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
    fn params() -> P {
        let r = || FloatRange::Linear { min: 0.0, max: 1.0 };
        P {
            a: FloatParam::new("a", "A", 0.0, r()),
            b: FloatParam::new("b", "B", 0.0, r()),
        }
    }
    fn host() -> UndoHost {
        UndoHost::new(Arc::new(DirectHost), Arc::new(UndoHistory::new()))
    }
    fn drag(h: &UndoHost, p: &dyn Param, values: &[f32]) {
        h.begin_edit(p);
        std::thread::sleep(ONE_SHOT); // a real drag takes a while
        for &v in values {
            h.set_param(p, v);
        }
        h.end_edit(p);
    }
    fn click(h: &UndoHost, p: &dyn Param, v: f32) {
        h.begin_edit(p);
        h.set_param(p, v);
        h.end_edit(p);
    }

    #[test]
    fn a_drag_is_one_step_and_redo_replays_it() {
        let (p, h) = (params(), host());
        drag(&h, &p.a, &[0.1, 0.2, 0.3]);
        drag(&h, &p.b, &[0.9]);
        assert_eq!(h.history().undo_label().as_deref(), Some("B"));
        assert_eq!(h.undo(&p).as_deref(), Some("B"));
        assert_eq!((p.a.value(), p.b.value()), (0.3, 0.0));
        assert_eq!(h.undo(&p).as_deref(), Some("A"));
        assert_eq!(p.a.value(), 0.0);
        assert!(h.undo(&p).is_none());
        assert_eq!(h.redo(&p).as_deref(), Some("A"));
        assert_eq!(h.redo(&p).as_deref(), Some("B"));
        assert_eq!((p.a.value(), p.b.value()), (0.3, 0.9));
        assert!(!h.history().can_redo());
    }

    #[test]
    fn a_new_edit_clears_redo_and_no_change_records_nothing() {
        let (p, h) = (params(), host());
        drag(&h, &p.a, &[0.5]);
        h.undo(&p);
        assert!(h.history().can_redo());
        click(&h, &p.b, 0.0); // no change
        assert!(
            h.history().can_redo(),
            "an edit that changed nothing isn't a step"
        );
        click(&h, &p.b, 0.4);
        assert!(!h.history().can_redo());
    }

    #[test]
    fn quick_edits_of_one_parameter_merge() {
        let (p, h) = (params(), host());
        for v in [0.1, 0.2, 0.3, 0.4] {
            click(&h, &p.a, v);
        }
        click(&h, &p.b, 0.5);
        click(&h, &p.a, 0.6);
        h.undo(&p);
        h.undo(&p);
        assert_eq!((p.a.value(), p.b.value()), (0.4, 0.0));
        h.undo(&p);
        assert_eq!(p.a.value(), 0.0, "the four wheel ticks were one step");
        assert!(!h.history().can_undo());
    }

    #[test]
    fn groups_are_one_step() {
        let (p, h) = (params(), host());
        h.begin_group("Preset: Bright");
        click(&h, &p.a, 0.7);
        h.begin_group("nested");
        click(&h, &p.b, 0.8);
        click(&h, &p.a, 0.9);
        h.end_group();
        h.end_group();
        assert_eq!(h.history().undo_label().as_deref(), Some("Preset: Bright"));
        h.undo(&p);
        assert_eq!((p.a.value(), p.b.value()), (0.0, 0.0));
        h.redo(&p);
        assert_eq!((p.a.value(), p.b.value()), (0.9, 0.8));
    }

    #[test]
    fn undo_goes_through_the_wrapped_host_and_is_not_recorded_again() {
        let p = params();
        let queued = Arc::new(QueuedHost::new(|| {}));
        let h = UndoHost::new(queued.clone(), Arc::new(UndoHistory::new()));
        click(&h, &p.a, 0.25);
        queued.drain(|_| {});
        h.undo(&p);
        let mut edits = Vec::new();
        queued.drain(|e| edits.push(e));
        let id = p.a.hash();
        assert_eq!(
            edits,
            vec![
                ParamEdit::Begin(id),
                ParamEdit::Set(id, 0.0),
                ParamEdit::End(id)
            ]
        );
        assert!(!h.history().can_undo() && h.history().can_redo());
    }

    #[test]
    fn a_preset_load_is_one_step() {
        let (p, h) = (params(), host());
        let preset =
            crate::Preset::parse("ichos-preset 1\nname = Wide\nichos-state 1\na = 0.5\nb = 0.6\n")
                .unwrap();
        preset.apply(&p, &h, None).unwrap();
        assert_eq!(h.history().undo_label().as_deref(), Some("Preset: Wide"));
        h.undo(&p);
        assert_eq!((p.a.value(), p.b.value()), (0.0, 0.0));
        assert!(!h.history().can_undo());
    }

    #[test]
    fn the_history_is_bounded() {
        let p = params();
        let h = UndoHost::new(Arc::new(DirectHost), Arc::new(UndoHistory::with_limit(3)));
        for i in 1..=6 {
            // alternate parameters so the edits don't merge
            click(&h, if i % 2 == 0 { &p.a } else { &p.b }, i as f32 / 10.0);
        }
        let mut steps = 0;
        while h.undo(&p).is_some() {
            steps += 1;
        }
        assert_eq!(steps, 3);
    }
}
