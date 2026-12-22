//! The mouse handling that knobs and sliders share: drag to change a value
//! (Shift for fine control), scroll over it, double-click or Alt-click to
//! reset, and snapping for stepped parameters.

use crate::ui::{Drag, Id, Ui};
use crate::value::Binding;
use emath::{Pos2, Rect};
use ichos_wgpu_baseview::baseview::MouseCursor;

/// How much slower a drag or scroll goes with Shift held.
pub(crate) const FINE: f32 = 0.1;
/// How much of the range one line of scrolling moves, for continuous values.
const SCROLL_STEP: f32 = 0.02;

/// The direction a drag moves the value in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Axis {
    /// Right turns it up.
    Horizontal,
    /// Up turns it up.
    Vertical,
}

impl Axis {
    /// `point`'s position along the axis, increasing as the value goes up.
    fn along(self, point: Pos2) -> f32 {
        match self {
            Axis::Horizontal => point.x,
            Axis::Vertical => -point.y,
        }
    }

    fn cursor(self) -> MouseCursor {
        match self {
            Axis::Horizontal => MouseCursor::EwResize,
            Axis::Vertical => MouseCursor::NsResize,
        }
    }
}

/// What the mouse did to a value control this frame.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Act {
    pub(crate) hovered: bool,
    pub(crate) dragged: bool,
    pub(crate) changed: bool,
    pub(crate) clicked: bool,
    /// It has keyboard focus, outlined.
    pub(crate) focused: bool,
}

/// Where a value control is and what it's called, for screen readers and
/// keyboard focus.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Place<'a> {
    pub(crate) rect: Rect,
    /// `None` uses the parameter's name.
    pub(crate) label: Option<&'a str>,
}

impl<'a> Place<'a> {
    pub(crate) fn new(rect: Rect, label: Option<&'a str>) -> Self {
        Self { rect, label }
    }
}

/// Handles the mouse for a control that changes `value` when dragged along
/// `axis`, where `pixels` of drag sweep the whole range and `hit` says
/// whether a point is on the control; and the keyboard and screen readers,
/// for the control at `place`.
pub(crate) fn drag_value(
    ui: &mut Ui<'_>,
    value: &mut Binding<'_>,
    id: Id,
    hit: impl Fn(Pos2) -> bool,
    axis: Axis,
    pixels: f32,
    place: Place<'_>,
) -> Act {
    let (_, input, memory, host) = ui.parts();
    let hovered = input.pointer.is_some_and(&hit);
    let mut changed = false;
    let mut clicked = false;

    let free = memory.drag.is_none_or(|d| d.id == id);
    if let Some(at) = input.pressed.filter(|&at| free && hit(at)) {
        clicked = true;
        if input.double_clicked || input.alt {
            memory.drag = None;
            changed = value.set_once(host, value.default_normalized());
        } else {
            memory.drag = Some(Drag {
                id,
                last: axis.along(at),
                raw: value.normalized(),
                begun: false,
                origin: at,
                pos: at,
            });
        }
    }

    if let Some(drag) = memory.drag.as_mut().filter(|d| d.id == id) {
        if let Some(pointer) = input.pointer {
            let speed = if input.shift { FINE } else { 1.0 } / pixels.max(1.0);
            let along = axis.along(pointer);
            drag.raw = (drag.raw + (along - drag.last) * speed).clamp(0.0, 1.0);
            drag.last = along;
            let t = value.snap(drag.raw);
            if t != value.normalized() {
                if !drag.begun {
                    value.begin(host);
                    drag.begun = true;
                }
                changed |= value.set(host, t);
            }
        }
        if input.released {
            if drag.begun {
                value.end(host);
            }
            memory.drag = None;
        }
    } else if hovered && input.scroll != 0.0 && memory.drag.is_none() {
        let lines = input.scroll;
        let delta = match value.step_count() {
            Some(n) => lines.signum() / n as f32,
            None => lines * SCROLL_STEP * if input.shift { FINE } else { 1.0 },
        };
        let t = value.snap((value.normalized() + delta).clamp(0.0, 1.0));
        changed |= value.set_once(host, t);
    }

    let dragged = memory.drag.is_some_and(|d| d.id == id);
    if hovered || dragged {
        ui.set_cursor(axis.cursor());
    }
    changed |= crate::access::value(ui, id, place.rect, place.label, value, clicked);
    Act {
        hovered,
        dragged,
        changed,
        clicked,
        focused: ui.shows_focus(id),
    }
}
