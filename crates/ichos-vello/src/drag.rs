//! The mouse handling that knobs and sliders share: drag to change a value
//! (Shift for fine control), scroll over it, double-click or Alt-click to
//! reset, and snapping for stepped parameters.

use crate::ui::{Drag, Id, Ui};
use ichos_core::GuiHost;
use ichos_params::Param;
use ichos_wgpu_baseview::baseview::MouseCursor;
use vello::kurbo::Point;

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
    fn along(self, point: Point) -> f64 {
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
pub(crate) struct Interaction {
    pub(crate) hovered: bool,
    pub(crate) dragged: bool,
    pub(crate) changed: bool,
    pub(crate) clicked: bool,
}

/// `value` snapped to `param`'s steps, if it has any.
pub(crate) fn snap(param: &dyn Param, value: f32) -> f32 {
    match param.step_count().filter(|&n| n > 0) {
        Some(n) => (value * n as f32).round() / n as f32,
        None => value,
    }
}

/// Sets `param` to `value` as one complete gesture, if that changes it.
/// Returns whether it did.
pub(crate) fn set_once(host: &dyn GuiHost, param: &dyn Param, value: f32) -> bool {
    if value == param.normalized() {
        return false;
    }
    host.begin_edit(param);
    host.set_param(param, value);
    host.end_edit(param);
    true
}

/// Handles the mouse for a control that changes `param` when dragged along
/// `axis`, where `pixels` of drag sweep the whole range and `hit` says
/// whether a point is on the control.
pub(crate) fn drag_value(
    ui: &mut Ui<'_>,
    param: &dyn Param,
    id: Id,
    hit: impl Fn(Point) -> bool,
    axis: Axis,
    pixels: f32,
) -> Interaction {
    let (_, input, memory, host) = ui.parts();
    let hovered = input.pointer.is_some_and(&hit);
    let mut changed = false;
    let mut clicked = false;

    let free = memory.drag.is_none_or(|d| d.id == id);
    if let Some(at) = input.pressed.filter(|&at| free && hit(at)) {
        clicked = true;
        if input.double_clicked || input.alt {
            memory.drag = None;
            changed = set_once(host, param, param.default_normalized());
        } else {
            memory.drag = Some(Drag {
                id,
                last: axis.along(at),
                raw: param.normalized(),
                begun: false,
            });
        }
    }

    if let Some(drag) = memory.drag.as_mut().filter(|d| d.id == id) {
        if let Some(pointer) = input.pointer {
            let speed = if input.shift { FINE } else { 1.0 } / pixels.max(1.0);
            let along = axis.along(pointer);
            drag.raw = (drag.raw + (along - drag.last) as f32 * speed).clamp(0.0, 1.0);
            drag.last = along;
            let value = snap(param, drag.raw);
            if value != param.normalized() {
                if !drag.begun {
                    host.begin_edit(param);
                    drag.begun = true;
                }
                host.set_param(param, value);
                changed = true;
            }
        }
        if input.released {
            if drag.begun {
                host.end_edit(param);
            }
            memory.drag = None;
        }
    } else if hovered && input.scroll != 0.0 && memory.drag.is_none() {
        let lines = input.scroll as f32;
        let delta = match param.step_count().filter(|&n| n > 0) {
            Some(n) => lines.signum() / n as f32,
            None => lines * SCROLL_STEP * if input.shift { FINE } else { 1.0 },
        };
        let value = snap(param, (param.normalized() + delta).clamp(0.0, 1.0));
        changed |= set_once(host, param, value);
    }

    let dragged = memory.drag.is_some_and(|d| d.id == id);
    if hovered || dragged {
        ui.set_cursor(axis.cursor());
    }
    Interaction {
        hovered,
        dragged,
        changed,
        clicked,
    }
}
