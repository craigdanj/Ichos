//! Accessibility: screen readers and keyboard control for Vello editors.
//!
//! Each frame, widgets describe themselves (what they are, their label and
//! value) with [`Ui::describe`]. The editor turns that into an
//! [AccessKit](https://accesskit.dev) tree for the system's screen reader:
//! VoiceOver on macOS, Narrator and NVDA on Windows, Orca on Linux. A
//! screen reader can then read every control and change it.
//!
//! The same descriptions give the editor keyboard control. Tab and
//! Shift-Tab move between controls and outline the one in focus; the arrow
//! keys nudge it (Shift for fine steps), Page Up and Page Down move it
//! further, Home and End go to its ends, Space or Return presses or toggles
//! it, and Escape leaves it. Keys go to the editor only while it has a
//! control in focus (Tab always does), so the host's shortcuts keep working
//! otherwise.
//!
//! The built-in parameter widgets (knobs, faders, switches, buttons, choice
//! selectors, value displays) describe themselves. A widget of your own
//! describes itself and handles what comes back:
//!
//! ```no_run
//! use ichos_vello::{AccessAction, AccessRole, Description, Id, Rect, Ui};
//!
//! fn pad(ui: &mut Ui, rect: Rect, on: &mut bool) {
//!     let id = Id::new("pad");
//!     let desc = Description::new(AccessRole::Switch, "Hold").toggled(*on);
//!     for action in ui.describe(id, rect, desc) {
//!         if action == AccessAction::Activate {
//!             *on = !*on;
//!         }
//!     }
//!     // …draw it
//! }
//! ```

#[cfg(feature = "accessibility")]
pub(crate) mod platform;

use crate::paint::Stroke;
use crate::ui::{Id, Ui};
use crate::value::{Binding, Choice, Flag};
use emath::Rect;

/// What kind of control a widget is, to a screen reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AccessRole {
    /// A continuous or stepped value: knobs, faders, sliders.
    Slider,
    /// Something on or off.
    Switch,
    /// Something on or off that reads as a box to tick.
    CheckBox,
    /// Something to press.
    Button,
    /// One of several options.
    Choice,
    /// A level that can't be changed here.
    Meter,
    /// Text: a label or a readout.
    Text,
    /// A group of other controls (a panel, a module).
    Group,
}

/// A value on a scale, for sliders and meters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Numeric {
    pub value: f64,
    pub min: f64,
    pub max: f64,
    /// The distance between allowed values, for stepped values.
    pub step: Option<f64>,
}

/// How a widget appears to screen readers: see [`Ui::describe`].
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Description {
    pub role: AccessRole,
    /// What it's called: "Cutoff", "Bypass".
    pub label: String,
    /// Its value as a person would read it: "1.2 kHz", "Saw".
    pub value: Option<String>,
    pub numeric: Option<Numeric>,
    /// For switches and check boxes.
    pub toggled: Option<bool>,
    /// Whether Tab stops on it and a screen reader can act on it. On for
    /// everything but meters, text and groups.
    pub focusable: bool,
}

impl Description {
    pub fn new(role: AccessRole, label: impl Into<String>) -> Self {
        Self {
            role,
            label: label.into(),
            value: None,
            numeric: None,
            toggled: None,
            focusable: !matches!(
                role,
                AccessRole::Meter | AccessRole::Text | AccessRole::Group
            ),
        }
    }

    pub fn value(mut self, text: impl Into<String>) -> Self {
        self.value = Some(text.into());
        self
    }

    pub fn numeric(mut self, value: f64, min: f64, max: f64) -> Self {
        self.numeric = Some(Numeric {
            value,
            min,
            max,
            step: None,
        });
        self
    }

    /// The distance between allowed values, after [`numeric`](Self::numeric).
    pub fn step(mut self, step: f64) -> Self {
        if let Some(n) = &mut self.numeric {
            n.step = Some(step);
        }
        self
    }

    pub fn toggled(mut self, on: bool) -> Self {
        self.toggled = Some(on);
        self
    }

    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }
}

/// Something a screen reader or the keyboard asks a widget to do.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum AccessAction {
    /// One step up: an arrow key or the screen reader's increment.
    /// `large` is Page Up; `fine` is Shift held.
    Increment { large: bool, fine: bool },
    /// One step down.
    Decrement { large: bool, fine: bool },
    /// Home: the lowest value.
    ToMin,
    /// End: the highest value.
    ToMax,
    /// Press, toggle or open it: Space, Return or the screen reader's click.
    Activate,
    /// Set a numeric value, in the units [`Numeric`] uses.
    SetNumber(f64),
    /// Set a value from text the screen reader typed.
    SetText(String),
}

/// A key that moves focus or acts on the focused control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NavKey {
    /// Tab: the next control, or the previous with Shift.
    Tab,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    /// Space or Return.
    Activate,
    /// Leaves the focused control.
    Escape,
}

/// One press of a [`NavKey`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NavPress {
    pub key: NavKey,
    pub shift: bool,
}

#[derive(Debug, Clone)]
struct Entry {
    id: Id,
    #[cfg_attr(not(feature = "accessibility"), allow(dead_code))]
    rect: Rect,
    desc: Description,
}

/// What accessibility remembers from frame to frame.
#[derive(Debug, Default)]
pub(crate) struct AccessState {
    /// What widgets described this frame, in drawing order.
    entries: Vec<Entry>,
    /// Last frame's focusable widgets, in order, for Tab.
    order: Vec<Id>,
    pub(crate) focus: Option<Id>,
    /// The focus came from the keyboard or a screen reader, so it's
    /// outlined. A mouse press hides the outline.
    pub(crate) focus_visible: bool,
    /// Waiting for the widget they're for to be drawn.
    pending: Vec<(Id, AccessAction)>,
    /// A press this frame that no widget has taken focus for yet.
    press_unclaimed: bool,
    /// The tree last sent, to send only changes.
    #[cfg(feature = "accessibility")]
    sent: Option<accesskit::TreeUpdate>,
}

impl AccessState {
    /// Starts a frame: forgets last frame's widgets, and turns this frame's
    /// keys into focus moves and actions.
    pub(crate) fn begin(&mut self, keys: &[NavPress], pressed: bool) {
        if !self.entries.is_empty() {
            self.order = self
                .entries
                .iter()
                .filter(|e| e.desc.focusable)
                .map(|e| e.id)
                .collect();
            if self.focus.is_some_and(|f| !self.order.contains(&f)) {
                self.focus = None;
            }
        }
        self.entries.clear();
        self.press_unclaimed = pressed;
        if pressed {
            self.focus_visible = false;
        }
        for press in keys {
            self.key(*press);
        }
    }

    fn key(&mut self, press: NavPress) {
        let action = match press.key {
            NavKey::Tab => {
                self.tab(press.shift);
                return;
            }
            NavKey::Escape => {
                self.focus = None;
                return;
            }
            NavKey::Up | NavKey::Right => AccessAction::Increment {
                large: false,
                fine: press.shift,
            },
            NavKey::Down | NavKey::Left => AccessAction::Decrement {
                large: false,
                fine: press.shift,
            },
            NavKey::PageUp => AccessAction::Increment {
                large: true,
                fine: false,
            },
            NavKey::PageDown => AccessAction::Decrement {
                large: true,
                fine: false,
            },
            NavKey::Home => AccessAction::ToMin,
            NavKey::End => AccessAction::ToMax,
            NavKey::Activate => AccessAction::Activate,
        };
        if let Some(focus) = self.focus {
            self.focus_visible = true;
            self.pending.push((focus, action));
        }
    }

    fn tab(&mut self, back: bool) {
        self.focus_visible = true;
        let n = self.order.len();
        if n == 0 {
            self.focus = None;
            return;
        }
        let at = self
            .focus
            .and_then(|f| self.order.iter().position(|&o| o == f));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => n - 1,
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
        };
        self.focus = Some(self.order[next]);
    }

    /// Whether keys should go to the editor rather than the host.
    pub(crate) fn wants_key(&self, key: NavKey) -> bool {
        key == NavKey::Tab || self.focus.is_some()
    }

    /// A request from the screen reader.
    #[cfg(feature = "accessibility")]
    pub(crate) fn request(&mut self, request: accesskit::ActionRequest) {
        use accesskit::{Action, ActionData};
        let id = Id::from_raw(request.target_node.0);
        let action = match (request.action, request.data) {
            (Action::Focus, _) => {
                self.focus = Some(id);
                self.focus_visible = true;
                return;
            }
            (Action::Blur, _) => {
                self.focus = None;
                return;
            }
            (Action::Click, _) => AccessAction::Activate,
            (Action::Increment, _) => AccessAction::Increment {
                large: false,
                fine: false,
            },
            (Action::Decrement, _) => AccessAction::Decrement {
                large: false,
                fine: false,
            },
            (Action::SetValue, Some(ActionData::NumericValue(v))) => AccessAction::SetNumber(v),
            (Action::SetValue, Some(ActionData::Value(s))) => AccessAction::SetText(s.into()),
            _ => return,
        };
        self.pending.push((id, action));
    }

    /// Records a widget and hands it what's been asked of it.
    pub(crate) fn describe(&mut self, id: Id, rect: Rect, desc: Description) -> Vec<AccessAction> {
        self.entries.push(Entry { id, rect, desc });
        let mut out = Vec::new();
        self.pending.retain(|(target, action)| {
            if *target == id {
                out.push(action.clone());
                false
            } else {
                true
            }
        });
        out
    }

    /// A widget was pressed with the mouse: it takes the focus, unoutlined.
    pub(crate) fn pressed(&mut self, id: Id) {
        self.focus = Some(id);
        self.press_unclaimed = false;
    }

    /// Ends the frame: a press that landed on no widget drops the focus.
    pub(crate) fn end(&mut self) {
        // Actions for widgets that weren't drawn are dropped.
        self.pending.clear();
        if self.press_unclaimed {
            self.focus = None;
            self.press_unclaimed = false;
        }
    }

    /// Whether `id` is focused and outlined.
    pub(crate) fn shows_focus(&self, id: Id) -> bool {
        self.focus_visible && self.focus == Some(id)
    }

    /// The tree for this frame, if it differs from the last one sent.
    /// `transform` takes panel pixels to the window's physical pixels;
    /// `size` is the panel's size.
    #[cfg(feature = "accessibility")]
    pub(crate) fn tree(
        &mut self,
        transform: [f64; 6],
        size: (f32, f32),
    ) -> Option<accesskit::TreeUpdate> {
        let update = build_tree(&self.entries, self.focus, transform, size);
        if self.sent.as_ref() == Some(&update) {
            return None;
        }
        self.sent = Some(update.clone());
        Some(update)
    }
}

/// The root's id: [`Id`]s never use it.
#[cfg(feature = "accessibility")]
const ROOT: accesskit::NodeId = accesskit::NodeId(u64::MAX);

#[cfg(feature = "accessibility")]
fn build_tree(
    entries: &[Entry],
    focus: Option<Id>,
    transform: [f64; 6],
    size: (f32, f32),
) -> accesskit::TreeUpdate {
    use accesskit::{Action, Affine, Node, NodeId, Role, Toggled, TreeId, TreeInfo, TreeUpdate};
    let mut nodes = Vec::with_capacity(entries.len() + 1);
    let mut root = Node::new(Role::Pane);
    root.set_transform(Affine::new(transform));
    root.set_bounds(accesskit::Rect::new(0.0, 0.0, size.0 as f64, size.1 as f64));
    let mut seen = std::collections::HashSet::new();
    let mut children = Vec::new();
    for e in entries {
        // a widget drawn twice in a frame is described once
        if !seen.insert(e.id) {
            continue;
        }
        let d = &e.desc;
        let mut node = Node::new(match d.role {
            AccessRole::Slider => Role::Slider,
            AccessRole::Switch => Role::Switch,
            AccessRole::CheckBox => Role::CheckBox,
            AccessRole::Button => Role::Button,
            AccessRole::Choice => Role::RadioGroup,
            AccessRole::Meter => Role::Meter,
            AccessRole::Text => Role::Label,
            AccessRole::Group => Role::Group,
        });
        node.set_bounds(accesskit::Rect::new(
            e.rect.min.x as f64,
            e.rect.min.y as f64,
            e.rect.max.x as f64,
            e.rect.max.y as f64,
        ));
        if !d.label.is_empty() {
            node.set_label(d.label.as_str());
        }
        if let Some(v) = &d.value {
            node.set_value(v.as_str());
        }
        if let Some(n) = d.numeric {
            node.set_numeric_value(n.value);
            node.set_min_numeric_value(n.min);
            node.set_max_numeric_value(n.max);
            if let Some(step) = n.step {
                node.set_numeric_value_step(step);
            }
        }
        if let Some(on) = d.toggled {
            node.set_toggled(if on { Toggled::True } else { Toggled::False });
        }
        if d.focusable {
            node.add_action(Action::Focus);
            match d.role {
                AccessRole::Slider | AccessRole::Choice => {
                    node.add_action(Action::Increment);
                    node.add_action(Action::Decrement);
                    node.add_action(Action::SetValue);
                }
                _ => node.add_action(Action::Click),
            }
        }
        let id = NodeId(e.id.raw());
        children.push(id);
        nodes.push((id, node));
    }
    root.set_children(children);
    nodes.insert(0, (ROOT, root));
    let focus = focus
        .map(|f| NodeId(f.raw()))
        .filter(|f| seen.contains(&Id::from_raw(f.0)))
        .unwrap_or(ROOT);
    TreeUpdate {
        nodes,
        tree: Some(TreeInfo {
            root: ROOT,
            toolkit_name: Some("Ichos".into()),
            toolkit_version: Some(env!("CARGO_PKG_VERSION").into()),
        }),
        tree_id: TreeId::ROOT,
        focus,
    }
}

// ---------- the built-in widgets' side ----------

/// How far one arrow-key step moves a continuous value.
const STEP: f32 = 0.01;
const FINE_STEP: f32 = 0.001;
const LARGE_STEP: f32 = 0.1;

/// What a screen reader calls a widget: its parameter's name (widgets
/// often show it in capitals, which screen readers spell out), or else its
/// label.
fn name(param: Option<&dyn ichos_params::Param>, label: Option<&str>) -> String {
    param
        .map(|p| p.name())
        .or(label)
        .unwrap_or_default()
        .to_owned()
}

/// Describes a value widget, applies what the keyboard or screen reader
/// asked of it, and outlines it when focused. Returns whether it changed.
pub(crate) fn value(
    ui: &mut Ui<'_>,
    id: Id,
    rect: Rect,
    label: Option<&str>,
    value: &mut Binding<'_>,
    pressed: bool,
) -> bool {
    let label = name(value.param(), label);
    let (lo, hi) = (value.plain_at(0.0), value.plain_at(1.0));
    let steps = value.step_count();
    let mut desc = Description::new(AccessRole::Slider, label)
        .value(value.text())
        .numeric(value.plain() as f64, lo.min(hi) as f64, lo.max(hi) as f64);
    if let Some(n) = steps.filter(|&n| n > 0) {
        desc = desc.step(((hi - lo).abs() / n as f32) as f64);
    }
    let actions = ui.describe(id, rect, desc);
    if pressed {
        ui.memory_mut().access.pressed(id);
    }
    let mut changed = false;
    for action in actions {
        let t = value.normalized();
        let step = |large: bool, fine: bool| match steps.filter(|&n| n > 0) {
            Some(n) => (if large { (n / 10).max(1) } else { 1 }) as f32 / n as f32,
            None if large => LARGE_STEP,
            None if fine => FINE_STEP,
            None => STEP,
        };
        let target = match action {
            AccessAction::Increment { large, fine } => t + step(large, fine),
            AccessAction::Decrement { large, fine } => t - step(large, fine),
            AccessAction::ToMin => 0.0,
            AccessAction::ToMax => 1.0,
            AccessAction::Activate => value.default_normalized(),
            AccessAction::SetNumber(v) => value.normalized_of(v as f32),
            AccessAction::SetText(s) => match value.param().and_then(|p| p.parse(&s)) {
                Some(t) => t,
                None => match s.trim().parse::<f32>() {
                    Ok(v) => value.normalized_of(v),
                    Err(_) => continue,
                },
            },
        };
        let t = value.snap(target.clamp(0.0, 1.0));
        let host = ui.host();
        changed |= value.set_once(host, t);
    }
    outline(ui, id, rect);
    changed
}

/// Describes an on/off widget and toggles it when asked. Returns whether
/// it changed.
pub(crate) fn flag(
    ui: &mut Ui<'_>,
    id: Id,
    rect: Rect,
    label: Option<&str>,
    role: AccessRole,
    flag: &mut Flag<'_>,
    pressed: bool,
) -> bool {
    let label = name(flag.param(), label);
    let on = flag.is_on();
    let actions = ui.describe(id, rect, Description::new(role, label).toggled(on));
    if pressed {
        ui.memory_mut().access.pressed(id);
    }
    let mut changed = false;
    for action in actions {
        let want = match action {
            AccessAction::Activate => !flag.is_on(),
            AccessAction::Increment { .. } | AccessAction::ToMax => true,
            AccessAction::Decrement { .. } | AccessAction::ToMin => false,
            AccessAction::SetNumber(v) => v >= 0.5,
            AccessAction::SetText(_) => continue,
        };
        let host = ui.host();
        changed |= flag.set(host, want);
    }
    outline(ui, id, rect);
    changed
}

/// Describes a choice of options and moves through them when asked.
/// Returns whether it changed.
pub(crate) fn choice(
    ui: &mut Ui<'_>,
    id: Id,
    rect: Rect,
    label: Option<&str>,
    choice: &mut Choice<'_>,
    pressed: bool,
) -> bool {
    let label = name(choice.param(), label);
    let n = choice.len();
    let selected = choice.selected();
    let desc = Description::new(AccessRole::Choice, label)
        .value(choice.label(selected))
        .numeric(selected as f64, 0.0, n.saturating_sub(1) as f64)
        .step(1.0);
    let actions = ui.describe(id, rect, desc);
    if pressed {
        ui.memory_mut().access.pressed(id);
    }
    let mut changed = false;
    for action in actions {
        if n == 0 {
            break;
        }
        let at = choice.selected();
        let to = match action {
            AccessAction::Increment { .. } => (at + 1).min(n - 1),
            AccessAction::Decrement { .. } => at.saturating_sub(1),
            AccessAction::ToMin => 0,
            AccessAction::ToMax => n - 1,
            AccessAction::Activate => (at + 1) % n,
            AccessAction::SetNumber(v) => (v.round().max(0.0) as usize).min(n - 1),
            AccessAction::SetText(s) => {
                match (0..n).find(|&i| choice.label(i).eq_ignore_ascii_case(s.trim())) {
                    Some(i) => i,
                    None => continue,
                }
            }
        };
        if to != at {
            let host = ui.host();
            changed |= choice.select(host, to);
        }
    }
    outline(ui, id, rect);
    changed
}

/// Describes a button. Returns whether the keyboard or screen reader
/// pressed it.
pub(crate) fn button(ui: &mut Ui<'_>, id: Id, rect: Rect, label: &str, pressed: bool) -> bool {
    let actions = ui.describe(id, rect, Description::new(AccessRole::Button, label));
    if pressed {
        ui.memory_mut().access.pressed(id);
    }
    outline(ui, id, rect);
    actions.contains(&AccessAction::Activate)
}

/// Outlines the focused widget, in every skin alike.
pub(crate) fn outline(ui: &mut Ui<'_>, id: Id, rect: Rect) {
    if ui.memory_mut().access.shows_focus(id) {
        let color = ui.theme().palette.accent;
        ui.painter()
            .rect_stroke(rect.expand(3.0), 4.0, Stroke::new(2.0, color));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab() -> NavPress {
        NavPress {
            key: NavKey::Tab,
            shift: false,
        }
    }

    fn frame(state: &mut AccessState, keys: &[NavPress], ids: &[u64]) -> Vec<Vec<AccessAction>> {
        state.begin(keys, false);
        let out = ids
            .iter()
            .map(|&i| {
                state.describe(
                    Id::new(i),
                    Rect::ZERO,
                    Description::new(AccessRole::Slider, "x"),
                )
            })
            .collect();
        state.end();
        out
    }

    #[test]
    fn tab_walks_the_controls_and_keys_reach_the_focused_one() {
        let mut s = AccessState::default();
        frame(&mut s, &[], &[1, 2, 3]);
        frame(&mut s, &[tab()], &[1, 2, 3]);
        assert_eq!(s.focus, Some(Id::new(1u64)));
        frame(&mut s, &[tab(), tab()], &[1, 2, 3]);
        assert_eq!(s.focus, Some(Id::new(3u64)));
        let up = NavPress {
            key: NavKey::Up,
            shift: true,
        };
        let got = frame(&mut s, &[up], &[1, 2, 3]);
        assert!(got[0].is_empty() && got[1].is_empty());
        assert_eq!(
            got[2],
            vec![AccessAction::Increment {
                large: false,
                fine: true
            }]
        );
        assert!(s.shows_focus(Id::new(3u64)));
        // wraps backwards
        frame(
            &mut s,
            &[NavPress {
                key: NavKey::Tab,
                shift: true,
            }],
            &[1, 2, 3],
        );
        assert_eq!(s.focus, Some(Id::new(2u64)));
        frame(
            &mut s,
            &[NavPress {
                key: NavKey::Escape,
                shift: false,
            }],
            &[1, 2, 3],
        );
        assert_eq!(s.focus, None);
        assert!(!s.wants_key(NavKey::Up) && s.wants_key(NavKey::Tab));
    }

    fn keys(keys: &[NavKey]) -> crate::Input {
        crate::Input {
            keys: keys
                .iter()
                .map(|&key| NavPress { key, shift: false })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn the_keyboard_drives_built_in_widgets() {
        use crate::testing::{Bench, bipolar};
        use crate::{Knob, Switch};
        use ichos_params::{BoolParam, Param};
        let (gain, bypass) = (bipolar("gain"), BoolParam::new("bypass", "Bypass", false));
        let mut b = Bench::new();
        let draw = |ui: &mut Ui<'_>| {
            Knob::new(&gain).show(ui, emath::Pos2::new(60.0, 60.0));
            Switch::new(&bypass).show(ui, emath::Pos2::new(200.0, 40.0));
        };
        b.frame(crate::Input::default(), draw);
        b.frame(keys(&[NavKey::Tab]), draw);
        b.frame(keys(&[NavKey::Up, NavKey::Up]), draw);
        assert!((gain.normalized() - 0.52).abs() < 1e-5);
        // each step is one gesture, so hosts record it as an edit
        assert_eq!(
            b.host.take(),
            ["begin", "set 0.510", "end", "begin", "set 0.520", "end"]
        );
        b.frame(keys(&[NavKey::End]), draw);
        assert_eq!(gain.normalized(), 1.0);
        b.frame(keys(&[NavKey::Tab, NavKey::Activate]), draw);
        assert!(bypass.value());
        assert!(!gain.normalized().is_nan());
    }

    #[cfg(feature = "accessibility")]
    #[test]
    fn a_screen_reader_request_reaches_its_widget() {
        let mut s = AccessState::default();
        frame(&mut s, &[], &[1, 2]);
        // requests arrive between frames, before the next one begins
        s.request(accesskit::ActionRequest {
            action: accesskit::Action::Increment,
            target_tree: accesskit::TreeId::ROOT,
            target_node: accesskit::NodeId(Id::new(2u64).raw()),
            data: None,
        });
        let got = frame(&mut s, &[], &[1, 2]);
        assert!(got[0].is_empty());
        assert_eq!(
            got[1],
            vec![AccessAction::Increment {
                large: false,
                fine: false
            }]
        );
        // and are gone after it
        assert!(frame(&mut s, &[], &[1, 2])[1].is_empty());
    }

    #[test]
    fn a_press_elsewhere_drops_the_focus() {
        let mut s = AccessState::default();
        frame(&mut s, &[], &[1, 2]);
        frame(&mut s, &[tab()], &[1, 2]);
        assert!(s.focus.is_some());
        s.begin(&[], true);
        s.end();
        assert_eq!(s.focus, None);
    }

    #[cfg(feature = "accessibility")]
    #[test]
    fn the_tree_lists_each_widget_once_and_is_sent_on_change() {
        let mut s = AccessState::default();
        s.begin(&[], false);
        let desc = Description::new(AccessRole::Slider, "Cutoff")
            .value("1.2 kHz")
            .numeric(1200.0, 20.0, 20000.0);
        s.describe(Id::new("a"), Rect::ZERO, desc.clone());
        s.describe(Id::new("a"), Rect::ZERO, desc);
        s.describe(
            Id::new("b"),
            Rect::ZERO,
            Description::new(AccessRole::Meter, "Level"),
        );
        let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
        let tree = s.tree(identity, (100.0, 100.0)).expect("first tree");
        assert_eq!(tree.nodes.len(), 3);
        let (_, slider) = &tree.nodes[1];
        assert_eq!(slider.label(), Some("Cutoff"));
        assert_eq!(slider.numeric_value(), Some(1200.0));
        assert_eq!(tree.focus, ROOT);
        assert!(s.tree(identity, (100.0, 100.0)).is_none(), "unchanged");
    }
}
