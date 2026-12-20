//! A rotary knob bound to a parameter.

use crate::drag::{Axis, drag_value};
use crate::svg::Svg;
use crate::text::{Align, TextStyle};
use crate::ui::{Id, Response, Ui};
use ichos_params::Param;
use std::f64::consts::PI;
use vello::kurbo::{Affine, Arc, Cap, Circle, Line, Point, Rect, Stroke, Vec2};
use vello::peniko::{Color, Fill, Gradient};

/// Logical pixels of vertical drag that sweep the whole range.
const DRAG_PIXELS: f32 = 200.0;

/// Where the knob's range starts: 135 degrees anticlockwise from straight up.
const START: f64 = 0.75 * PI;
/// How far the range sweeps, clockwise: 270 degrees.
const SWEEP: f64 = 1.5 * PI;
/// Straight up, the angle an SVG pointer is drawn at.
const UP: f64 = 1.5 * PI;
/// The space between a knob and its labels.
const LABEL_GAP: f64 = 4.0;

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
    /// The arc's width as a fraction of the knob's radius. 0 leaves the arc
    /// out (for an SVG skin with its own).
    pub arc_width: f64,
    /// The parameter's name, above the knob, in [`Knob::show_labelled`].
    pub label: TextStyle,
    /// The parameter's value, below the knob, in [`Knob::show_labelled`].
    pub value: TextStyle,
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
            label: TextStyle {
                size: 11.0,
                weight: 600.0,
                color: Color::from_rgb8(0x9a, 0xa1, 0xac),
                ..TextStyle::default()
            },
            value: TextStyle {
                size: 12.0,
                weight: 500.0,
                color: Color::from_rgb8(0xe2, 0xe5, 0xe9),
                ..TextStyle::default()
            },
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
/// It's drawn in code in a [`KnobStyle`], or from SVG artwork with
/// [`svg`](Self::svg).
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, gain: &ichos_params::FloatParam) {
/// use ichos_vello::{Knob, KnobStyle, kurbo::Rect};
/// ui.knob(gain, (80.0, 80.0), 40.0);
/// Knob::new(gain)
///     .radius(24.0)
///     .style(KnobStyle { fill: ichos_vello::peniko::Color::from_rgb8(0x40, 0xa0, 0xf0), ..Default::default() })
///     .show(ui, (200.0, 80.0));
/// // With its name above and value below, as big as fits the rectangle.
/// Knob::new(gain).show_labelled(ui, Rect::new(260.0, 20.0, 340.0, 140.0));
/// # }
/// ```
#[derive(Clone, Copy)]
pub struct Knob<'p> {
    param: &'p dyn Param,
    radius: f64,
    style: KnobStyle,
    id: Option<Id>,
    skin: Option<(&'p Svg, &'p Svg)>,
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
            skin: None,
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

    /// Draws the knob from SVG artwork instead: `body`, which stays still,
    /// and `pointer`, drawn pointing straight up and turned to the value.
    /// Both are fitted to the same square inside the value arc (leave the
    /// arc out with a [`KnobStyle::arc_width`] of 0), so draw them at the
    /// same size, centred on the point they turn about.
    pub fn svg(mut self, body: &'p Svg, pointer: &'p Svg) -> Self {
        self.skin = Some((body, pointer));
        self
    }

    /// Its id, needed only for a second widget on the same parameter.
    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// Handles the mouse and draws the knob centred on `center`.
    ///
    /// With the `egui` feature, right-clicking it opens its menu: type a
    /// value, reset, MIDI learn.
    pub fn show(self, ui: &mut Ui<'_>, center: impl Into<Point>) -> Response {
        self.show_with(ui, center.into(), None)
    }

    /// [`show`](Self::show), where a click in `value_rect` types a value in.
    fn show_with(self, ui: &mut Ui<'_>, center: Point, value_rect: Option<Rect>) -> Response {
        let (param, radius) = (self.param, self.radius);
        let id = self.id.unwrap_or_else(|| Id::param(param));
        let hit = |p: Point| p.distance(center) <= radius;
        let act = drag_value(ui, param, id, hit, Axis::Vertical, DRAG_PIXELS);
        let lit = act.hovered || act.dragged;
        let value = param.normalized() as f64;
        match self.skin {
            None => draw(ui.scene(), center, radius, value, &self.style, lit),
            Some((body, pointer)) => {
                let inner = draw_arc(ui.scene(), center, radius, value, &self.style, lit);
                let square = Rect::from_center_size(center, (inner * 2.0, inner * 2.0));
                ui.svg(body, square);
                let turn = Affine::rotate_about(START + SWEEP * value - UP, center);
                ui.svg_with(pointer, turn * pointer.fit(square));
            }
        }
        let rect = Rect::from_center_size(center, (radius * 2.0, radius * 2.0));
        #[cfg(feature = "egui")]
        crate::overlay::param_popup(ui, param, id, rect, value_rect);
        #[cfg(not(feature = "egui"))]
        let _ = value_rect;
        Response {
            rect,
            hovered: act.hovered,
            dragged: act.dragged,
            changed: act.changed,
            clicked: act.clicked,
        }
    }

    /// Shows the knob as big as fits in `cell` with the parameter's name
    /// above it and its value (with unit) below, centred. The knob's
    /// [`radius`](Self::radius) is ignored. With the `egui` feature, clicking
    /// the value lets you type one in.
    pub fn show_labelled(self, ui: &mut Ui<'_>, cell: Rect) -> Response {
        let style = self.style;
        let name_height = ui.text_size("Ag", &style.label).height;
        let value_height = ui.text_size("Ag", &style.value).height;
        let room = cell.height() - name_height - value_height - 2.0 * LABEL_GAP;
        let radius = (cell.width() / 2.0).min(room / 2.0).max(4.0);
        let center = Point::new(
            cell.center().x,
            cell.y0 + name_height + LABEL_GAP + room / 2.0,
        );
        let text = crate::value_text(self.param);
        let below = center.y + radius + LABEL_GAP;
        let value_size = ui.text_size(&text, &style.value);
        let value_rect =
            Rect::from_origin_size((center.x - value_size.width / 2.0, below), value_size);
        let response = self.radius(radius).show_with(ui, center, Some(value_rect));

        let top = center.y - radius - LABEL_GAP - name_height;
        let name = ui.text(
            self.param.name(),
            (center.x, top),
            Align::Center,
            &style.label,
        );
        let value_style = if response.hovered || response.dragged {
            style.value.color(lighten(style.value.color, 0.6))
        } else {
            style.value
        };
        let value = ui.text(&text, (center.x, below), Align::Center, &value_style);
        Response {
            rect: response.rect.union(name).union(value),
            ..response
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
pub(crate) fn lighten(color: Color, amount: f32) -> Color {
    let [r, g, b, a] = color.components;
    Color::new([
        r + (1.0 - r) * amount,
        g + (1.0 - g) * amount,
        b + (1.0 - b) * amount,
        a,
    ])
}

/// Draws the track and value arc. Returns the radius left inside them for
/// the body.
fn draw_arc(
    scene: &mut vello::Scene,
    center: Point,
    radius: f64,
    value: f64,
    style: &KnobStyle,
    lit: bool,
) -> f64 {
    if style.arc_width <= 0.0 {
        return radius;
    }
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
    radius - arc_width - (radius * 0.08).max(2.0)
}

fn draw(
    scene: &mut vello::Scene,
    center: Point,
    radius: f64,
    value: f64,
    style: &KnobStyle,
    lit: bool,
) {
    let body_radius = draw_arc(scene, center, radius, value, style, lit);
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
    use crate::testing::{Bench, at, bipolar, drag_to, press, release};
    use ichos_params::IntParam;

    const CENTRE: Point = Point::new(100.0, 100.0);

    /// Runs one frame with `input` and returns the knob's response.
    fn frame(bench: &mut Bench, param: &dyn Param, input: Input) -> Response {
        bench.frame(input, |ui| ui.knob(param, CENTRE, 40.0))
    }

    #[test]
    fn dragging_up_turns_it_up_in_one_gesture() {
        let (param, mut b) = (bipolar("gain"), Bench::new());
        assert_eq!(param.normalized(), 0.5);

        let r = frame(&mut b, &param, press(100.0, 100.0));
        assert!(r.dragged && r.clicked && !r.changed);
        let r = frame(&mut b, &param, drag_to(100.0, 60.0));
        assert!(r.changed && !r.clicked);
        // 40 px of a 200 px sweep.
        assert!((param.normalized() - 0.7).abs() < 1e-5);
        let r = frame(&mut b, &param, release(100.0, 60.0));
        assert!(!r.dragged);
        assert_eq!(b.host.take(), ["begin", "set 0.700", "end"]);
    }

    #[test]
    fn shift_drags_finely_and_the_range_clamps() {
        let (param, mut b) = (bipolar("gain"), Bench::new());
        frame(&mut b, &param, press(100.0, 100.0));
        let fine = Input {
            shift: true,
            ..drag_to(100.0, 60.0)
        };
        frame(&mut b, &param, fine);
        assert!((param.normalized() - 0.52).abs() < 1e-5);
        frame(&mut b, &param, drag_to(100.0, -1000.0));
        assert_eq!(param.normalized(), 1.0);
        frame(&mut b, &param, release(100.0, -1000.0));
        assert_eq!(b.host.take(), ["begin", "set 0.520", "set 1.000", "end"]);
    }

    #[test]
    fn a_click_that_moves_nothing_sends_nothing() {
        let (param, mut b) = (bipolar("gain"), Bench::new());
        let r = frame(&mut b, &param, press(100.0, 100.0));
        assert!(r.dragged);
        frame(&mut b, &param, release(100.0, 100.0));
        assert!(b.host.take().is_empty());
    }

    #[test]
    fn a_press_outside_does_nothing() {
        let (param, mut b) = (bipolar("gain"), Bench::new());
        let r = frame(&mut b, &param, press(10.0, 10.0));
        assert!(!r.clicked);
        frame(&mut b, &param, drag_to(10.0, -100.0));
        frame(&mut b, &param, release(10.0, -100.0));
        assert_eq!(param.normalized(), 0.5);
        assert!(b.host.take().is_empty());
    }

    #[test]
    fn double_click_and_alt_click_reset() {
        let (param, mut b) = (bipolar("gain"), Bench::new());
        param.set_normalized(0.9);
        let double = Input {
            double_clicked: true,
            ..press(100.0, 100.0)
        };
        let r = frame(&mut b, &param, double);
        assert!(r.changed && !r.dragged);
        assert_eq!(param.normalized(), 0.5);
        frame(&mut b, &param, release(100.0, 100.0));
        assert_eq!(b.host.take(), ["begin", "set 0.500", "end"]);

        param.set_normalized(0.1);
        let alt = Input {
            alt: true,
            ..press(100.0, 100.0)
        };
        frame(&mut b, &param, alt);
        assert_eq!(param.normalized(), 0.5);
        assert_eq!(b.host.take(), ["begin", "set 0.500", "end"]);
        // Resetting what's already the default sends nothing.
        let alt = Input {
            alt: true,
            ..press(100.0, 100.0)
        };
        frame(&mut b, &param, alt);
        assert!(b.host.take().is_empty());
    }

    #[test]
    fn scrolling_over_it_nudges_the_value() {
        let (param, mut b) = (bipolar("gain"), Bench::new());
        let scroll = Input {
            scroll: 2.0,
            ..at(100.0, 100.0)
        };
        let r = frame(&mut b, &param, scroll.clone());
        assert!(r.hovered && r.changed);
        assert!((param.normalized() - 0.54).abs() < 1e-5);
        // Not when the pointer is elsewhere.
        let elsewhere = Input {
            pointer: Some(Point::ORIGIN),
            ..scroll
        };
        frame(&mut b, &param, elsewhere);
        assert_eq!(b.host.take(), ["begin", "set 0.540", "end"]);
    }

    #[test]
    fn stepped_parameters_snap() {
        let mut b = Bench::new();
        let param = IntParam::new("voices", "Voices", 1, 1..=5);
        assert_eq!(param.normalized(), 0.0);
        frame(&mut b, &param, press(100.0, 100.0));
        // 20 px is 0.1 of the range, 0.4 of a step: still the first value.
        frame(&mut b, &param, drag_to(100.0, 80.0));
        assert_eq!(param.normalized(), 0.0);
        // 60 px is 0.3, 1.2 steps: rounds to the second value.
        frame(&mut b, &param, drag_to(100.0, 40.0));
        assert_eq!(param.normalized(), 0.25);
        frame(&mut b, &param, release(100.0, 40.0));
        assert_eq!(b.host.take(), ["begin", "set 0.250", "end"]);

        let scroll = Input {
            scroll: -1.0,
            ..at(100.0, 100.0)
        };
        frame(&mut b, &param, scroll);
        assert_eq!(param.normalized(), 0.0);
    }

    #[test]
    fn a_drag_stays_with_its_knob() {
        let mut b = Bench::new();
        let (gain, pan) = (bipolar("gain"), bipolar("pan"));
        let mut both = |input: Input| {
            b.frame(input, |ui| {
                ui.knob(&gain, CENTRE, 40.0);
                // The second knob sits where the drag passes over.
                ui.knob(&pan, (100.0, 40.0), 40.0);
            })
        };
        both(press(100.0, 100.0));
        both(drag_to(100.0, 40.0));
        both(release(100.0, 40.0));
        assert!((gain.normalized() - 0.8).abs() < 1e-5);
        assert_eq!(pan.normalized(), 0.5);
    }

    #[test]
    fn a_labelled_knob_fits_its_cell_and_drags_like_any_other() {
        let (param, mut b) = (bipolar("gain"), Bench::new());
        let cell = Rect::new(20.0, 20.0, 120.0, 180.0);
        let r = b.frame(at(0.0, 0.0), |ui| Knob::new(&param).show_labelled(ui, cell));
        assert!(
            cell.contains(r.rect.origin()) && r.rect.x1 <= cell.x1 && r.rect.y1 <= cell.y1 + 1.0
        );
        // Its name is above the knob and its value below: the response
        // covers more height than width.
        assert!(r.rect.height() > r.rect.width());
        let centre = cell.center();
        b.frame(press(centre.x, centre.y), |ui| {
            Knob::new(&param).show_labelled(ui, cell)
        });
        b.frame(drag_to(centre.x, centre.y - 20.0), |ui| {
            Knob::new(&param).show_labelled(ui, cell)
        });
        assert!(param.normalized() > 0.5);
    }
}
