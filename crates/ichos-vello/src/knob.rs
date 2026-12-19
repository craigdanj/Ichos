//! A rotary knob bound to a parameter.

use crate::ui::{Drag, Id, Response, Ui};
use ichos_params::Param;
use ichos_wgpu_baseview::baseview::MouseCursor;
use std::f64::consts::PI;
use vello::kurbo::{Affine, Arc, Cap, Circle, Line, Point, Rect, Stroke, Vec2};
use vello::peniko::{Color, Fill, Gradient};

/// Logical pixels of vertical drag that sweep the whole range.
const DRAG_PIXELS: f32 = 200.0;
/// How much slower a drag or scroll goes with Shift held.
const FINE: f32 = 0.1;
/// How much of the range one line of scrolling moves, for continuous values.
const SCROLL_STEP: f32 = 0.02;

/// Where the knob's range starts: 135 degrees anticlockwise from straight up.
const START: f64 = 0.75 * PI;
/// How far the range sweeps, clockwise: 270 degrees.
const SWEEP: f64 = 1.5 * PI;

/// The colours and proportions of a [`Knob`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KnobStyle {
    /// The ring behind the value arc.
    pub track: Color,
    /// The value arc.
    pub fill: Color,
    /// The body's highlight, top left.
    pub body_light: Color,
    /// The body's shadow, bottom right.
    pub body_dark: Color,
    /// The line around the body.
    pub outline: Color,
    /// The pointer line.
    pub pointer: Color,
    /// The arc's width as a fraction of the knob's radius.
    pub arc_width: f64,
}

impl Default for KnobStyle {
    fn default() -> Self {
        Self {
            track: Color::from_rgb8(0x2b, 0x2f, 0x36),
            fill: Color::from_rgb8(0xf0, 0x8a, 0x2c),
            body_light: Color::from_rgb8(0x5c, 0x63, 0x70),
            body_dark: Color::from_rgb8(0x1b, 0x1d, 0x22),
            outline: Color::from_rgb8(0x12, 0x13, 0x16),
            pointer: Color::from_rgb8(0xec, 0xec, 0xec),
            arc_width: 0.12,
        }
    }
}

/// A knob controlling a parameter.
///
/// Drag up or down to turn it (hold Shift for fine control), scroll over it,
/// and double-click or Alt-click to reset it to the default. A drag is one
/// automation gesture and one undo step. Stepped parameters snap to their
/// steps.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, gain: &ichos_params::FloatParam) {
/// use ichos_vello::{Knob, KnobStyle};
/// ui.knob(gain, (80.0, 80.0), 40.0);
/// Knob::new(gain)
///     .radius(24.0)
///     .style(KnobStyle { fill: ichos_vello::peniko::Color::from_rgb8(0x40, 0xa0, 0xf0), ..Default::default() })
///     .show(ui, (200.0, 80.0));
/// # }
/// ```
#[derive(Clone, Copy)]
pub struct Knob<'p> {
    param: &'p dyn Param,
    radius: f64,
    style: KnobStyle,
    id: Option<Id>,
}

impl std::fmt::Debug for Knob<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Knob")
            .field("param", &self.param.id())
            .field("radius", &self.radius)
            .finish_non_exhaustive()
    }
}

impl<'p> Knob<'p> {
    /// A knob of radius 32 for `param`.
    pub fn new(param: &'p dyn Param) -> Self {
        Self {
            param,
            radius: 32.0,
            style: KnobStyle::default(),
            id: None,
        }
    }

    /// The knob's radius in logical pixels, value arc included.
    pub fn radius(mut self, radius: f64) -> Self {
        self.radius = radius.max(4.0);
        self
    }

    /// How the knob looks.
    pub fn style(mut self, style: KnobStyle) -> Self {
        self.style = style;
        self
    }

    /// Its id, needed only for a second widget on the same parameter.
    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// Handles the mouse and draws the knob centred on `center`.
    pub fn show(self, ui: &mut Ui<'_>, center: impl Into<Point>) -> Response {
        let center = center.into();
        let param = self.param;
        let radius = self.radius;
        let id = self.id.unwrap_or_else(|| Id::param(param));
        let (scene, input, memory, host) = ui.parts();

        let hovered = input.pointer.is_some_and(|p| p.distance(center) <= radius);
        let steps = param.step_count().filter(|&n| n > 0);
        let snap = |v: f32| match steps {
            Some(n) => (v * n as f32).round() / n as f32,
            None => v,
        };
        let edit_once = |value: f32| {
            host.begin_edit(param);
            host.set_param(param, value);
            host.end_edit(param);
        };
        let mut changed = false;

        let free = memory.drag.is_none_or(|d| d.id == id);
        if let Some(at) = input
            .pressed
            .filter(|at| at.distance(center) <= radius && free)
        {
            if input.double_clicked || input.alt {
                memory.drag = None;
                edit_once(param.default_normalized());
                changed = true;
            } else {
                memory.drag = Some(Drag {
                    id,
                    last_y: at.y,
                    raw: param.normalized(),
                    begun: false,
                });
            }
        }

        if let Some(drag) = memory.drag.as_mut().filter(|d| d.id == id) {
            if let Some(pointer) = input.pointer {
                let speed = if input.shift { FINE } else { 1.0 } / DRAG_PIXELS;
                drag.raw = (drag.raw - (pointer.y - drag.last_y) as f32 * speed).clamp(0.0, 1.0);
                drag.last_y = pointer.y;
                let value = snap(drag.raw);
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
            let delta = match steps {
                Some(n) => lines.signum() / n as f32,
                None => lines * SCROLL_STEP * if input.shift { FINE } else { 1.0 },
            };
            let value = snap((param.normalized() + delta).clamp(0.0, 1.0));
            if value != param.normalized() {
                edit_once(value);
                changed = true;
            }
        }

        let dragged = memory.drag.is_some_and(|d| d.id == id);
        draw(
            scene,
            center,
            radius,
            param.normalized() as f64,
            &self.style,
            hovered || dragged,
        );
        if hovered || dragged {
            ui.set_cursor(MouseCursor::NsResize);
        }
        Response {
            rect: Rect::from_center_size(center, (radius * 2.0, radius * 2.0)),
            hovered,
            dragged,
            changed,
        }
    }
}

impl Ui<'_> {
    /// A [`Knob`] for `param` of `radius`, centred on `center`, in the
    /// default style.
    pub fn knob(&mut self, param: &dyn Param, center: impl Into<Point>, radius: f64) -> Response {
        Knob::new(param).radius(radius).show(self, center)
    }
}

/// Lightens a colour towards white by `amount` (0 to 1).
fn lighten(color: Color, amount: f32) -> Color {
    let [r, g, b, a] = color.components;
    Color::new([
        r + (1.0 - r) * amount,
        g + (1.0 - g) * amount,
        b + (1.0 - b) * amount,
        a,
    ])
}

fn draw(
    scene: &mut vello::Scene,
    center: Point,
    radius: f64,
    value: f64,
    style: &KnobStyle,
    lit: bool,
) {
    let arc_width = (radius * style.arc_width).max(1.5);
    let arc_radius = radius - arc_width / 2.0;
    let arc_stroke = Stroke::new(arc_width).with_caps(Cap::Round);
    let track = Arc::new(center, (arc_radius, arc_radius), START, SWEEP, 0.0);
    scene.stroke(&arc_stroke, Affine::IDENTITY, style.track, None, &track);
    if value > 0.001 {
        let fill = if lit {
            lighten(style.fill, 0.15)
        } else {
            style.fill
        };
        let arc = Arc::new(center, (arc_radius, arc_radius), START, SWEEP * value, 0.0);
        scene.stroke(&arc_stroke, Affine::IDENTITY, fill, None, &arc);
    }

    let body_radius = radius - arc_width - (radius * 0.08).max(2.0);
    let body = Circle::new(center, body_radius);
    let light = if lit {
        lighten(style.body_light, 0.08)
    } else {
        style.body_light
    };
    let shade = Gradient::new_radial(
        center - Vec2::new(body_radius * 0.35, body_radius * 0.45),
        (body_radius * 1.5) as f32,
    )
    .with_stops([light, style.body_dark]);
    scene.fill(Fill::NonZero, Affine::IDENTITY, &shade, None, &body);
    scene.stroke(
        &Stroke::new((radius * 0.03).max(1.0)),
        Affine::IDENTITY,
        style.outline,
        None,
        &body,
    );

    let angle = START + SWEEP * value;
    let direction = Vec2::new(angle.cos(), angle.sin());
    let pointer = Line::new(
        center + direction * (body_radius * 0.3),
        center + direction * (body_radius * 0.85),
    );
    scene.stroke(
        &Stroke::new((radius * 0.08).max(2.0)).with_caps(Cap::Round),
        Affine::IDENTITY,
        style.pointer,
        None,
        &pointer,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Input;
    use crate::ui::Memory;
    use ichos_core::GuiHost;
    use ichos_params::{FloatParam, FloatRange, IntParam};
    use std::sync::Mutex;

    /// Records the edits a widget sends, and applies them.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<String>>);

    impl Recorder {
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    impl GuiHost for Recorder {
        fn begin_edit(&self, _: &dyn Param) {
            self.0.lock().unwrap().push("begin".into());
        }
        fn set_param(&self, param: &dyn Param, normalized: f32) {
            param.set_normalized(normalized);
            self.0.lock().unwrap().push(format!("set {normalized:.3}"));
        }
        fn end_edit(&self, _: &dyn Param) {
            self.0.lock().unwrap().push("end".into());
        }
    }

    const CENTRE: Point = Point::new(100.0, 100.0);

    fn gain() -> FloatParam {
        FloatParam::new(
            "gain",
            "Gain",
            0.0,
            FloatRange::Linear {
                min: -1.0,
                max: 1.0,
            },
        )
    }

    /// Runs one frame with `input` and returns the knob's response.
    fn frame(param: &dyn Param, host: &Recorder, memory: &mut Memory, input: Input) -> Response {
        let mut scene = vello::Scene::new();
        let mut ui = Ui::new(&mut scene, &input, memory, host, (200.0, 200.0), 1.0);
        ui.knob(param, CENTRE, 40.0)
    }

    fn at(x: f64, y: f64) -> Input {
        Input {
            pointer: Some(Point::new(x, y)),
            ..Default::default()
        }
    }

    fn press(x: f64, y: f64) -> Input {
        Input {
            pressed: Some(Point::new(x, y)),
            primary_down: true,
            ..at(x, y)
        }
    }

    fn drag_to(x: f64, y: f64) -> Input {
        Input {
            primary_down: true,
            ..at(x, y)
        }
    }

    fn release(x: f64, y: f64) -> Input {
        Input {
            released: true,
            ..at(x, y)
        }
    }

    #[test]
    fn dragging_up_turns_it_up_in_one_gesture() {
        let (param, host, mut memory) = (gain(), Recorder::default(), Memory::default());
        assert_eq!(param.normalized(), 0.5);

        let r = frame(&param, &host, &mut memory, press(100.0, 100.0));
        assert!(r.dragged && !r.changed);
        let r = frame(&param, &host, &mut memory, drag_to(100.0, 60.0));
        assert!(r.changed);
        // 40 px of a 200 px sweep.
        assert!((param.normalized() - 0.7).abs() < 1e-5);
        let r = frame(&param, &host, &mut memory, release(100.0, 60.0));
        assert!(!r.dragged);
        assert_eq!(host.take(), ["begin", "set 0.700", "end"]);
    }

    #[test]
    fn shift_drags_finely_and_the_range_clamps() {
        let (param, host, mut memory) = (gain(), Recorder::default(), Memory::default());
        frame(&param, &host, &mut memory, press(100.0, 100.0));
        let fine = Input {
            shift: true,
            ..drag_to(100.0, 60.0)
        };
        frame(&param, &host, &mut memory, fine);
        assert!((param.normalized() - 0.52).abs() < 1e-5);
        frame(&param, &host, &mut memory, drag_to(100.0, -1000.0));
        assert_eq!(param.normalized(), 1.0);
        frame(&param, &host, &mut memory, release(100.0, -1000.0));
        assert_eq!(host.take(), ["begin", "set 0.520", "set 1.000", "end"]);
    }

    #[test]
    fn a_click_that_moves_nothing_sends_nothing() {
        let (param, host, mut memory) = (gain(), Recorder::default(), Memory::default());
        let r = frame(&param, &host, &mut memory, press(100.0, 100.0));
        assert!(r.dragged);
        frame(&param, &host, &mut memory, release(100.0, 100.0));
        assert!(host.take().is_empty());
    }

    #[test]
    fn a_press_outside_does_nothing() {
        let (param, host, mut memory) = (gain(), Recorder::default(), Memory::default());
        frame(&param, &host, &mut memory, press(10.0, 10.0));
        frame(&param, &host, &mut memory, drag_to(10.0, -100.0));
        frame(&param, &host, &mut memory, release(10.0, -100.0));
        assert_eq!(param.normalized(), 0.5);
        assert!(host.take().is_empty());
    }

    #[test]
    fn double_click_and_alt_click_reset() {
        let (param, host, mut memory) = (gain(), Recorder::default(), Memory::default());
        param.set_normalized(0.9);
        let double = Input {
            double_clicked: true,
            ..press(100.0, 100.0)
        };
        let r = frame(&param, &host, &mut memory, double);
        assert!(r.changed && !r.dragged);
        assert_eq!(param.normalized(), 0.5);
        frame(&param, &host, &mut memory, release(100.0, 100.0));
        assert_eq!(host.take(), ["begin", "set 0.500", "end"]);

        param.set_normalized(0.1);
        let alt = Input {
            alt: true,
            ..press(100.0, 100.0)
        };
        frame(&param, &host, &mut memory, alt);
        assert_eq!(param.normalized(), 0.5);
        assert_eq!(host.take(), ["begin", "set 0.500", "end"]);
    }

    #[test]
    fn scrolling_over_it_nudges_the_value() {
        let (param, host, mut memory) = (gain(), Recorder::default(), Memory::default());
        let scroll = Input {
            scroll: 2.0,
            ..at(100.0, 100.0)
        };
        let r = frame(&param, &host, &mut memory, scroll.clone());
        assert!(r.hovered && r.changed);
        assert!((param.normalized() - 0.54).abs() < 1e-5);
        // Not when the pointer is elsewhere.
        frame(
            &param,
            &host,
            &mut memory,
            Input {
                pointer: Some(Point::ORIGIN),
                ..scroll
            },
        );
        assert_eq!(host.take(), ["begin", "set 0.540", "end"]);
    }

    #[test]
    fn stepped_parameters_snap() {
        let (host, mut memory) = (Recorder::default(), Memory::default());
        let param = IntParam::new("voices", "Voices", 1, 1..=5);
        assert_eq!(param.normalized(), 0.0);
        frame(&param, &host, &mut memory, press(100.0, 100.0));
        // 20 px is 0.1 of the range, 0.4 of a step: still the first value.
        frame(&param, &host, &mut memory, drag_to(100.0, 80.0));
        assert_eq!(param.normalized(), 0.0);
        // 60 px is 0.3, 1.2 steps: rounds to the second value.
        frame(&param, &host, &mut memory, drag_to(100.0, 40.0));
        assert_eq!(param.normalized(), 0.25);
        frame(&param, &host, &mut memory, release(100.0, 40.0));
        assert_eq!(host.take(), ["begin", "set 0.250", "end"]);

        let scroll = Input {
            scroll: -1.0,
            ..at(100.0, 100.0)
        };
        frame(&param, &host, &mut memory, scroll);
        assert_eq!(param.normalized(), 0.0);
    }

    #[test]
    fn a_drag_stays_with_its_knob() {
        let (host, mut memory) = (Recorder::default(), Memory::default());
        let (a, b) = (
            gain(),
            FloatParam::new(
                "pan",
                "Pan",
                0.0,
                FloatRange::Linear {
                    min: -1.0,
                    max: 1.0,
                },
            ),
        );
        let both = |memory: &mut Memory, input: Input| {
            let mut scene = vello::Scene::new();
            let mut ui = Ui::new(&mut scene, &input, memory, &host, (400.0, 200.0), 1.0);
            ui.knob(&a, CENTRE, 40.0);
            // The second knob sits where the drag passes over.
            ui.knob(&b, (100.0, 40.0), 40.0);
        };
        both(&mut memory, press(100.0, 100.0));
        both(&mut memory, drag_to(100.0, 40.0));
        both(&mut memory, release(100.0, 40.0));
        assert!((a.normalized() - 0.8).abs() < 1e-5);
        assert_eq!(b.normalized(), 0.5);
    }
}
