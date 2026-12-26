//! A rotary knob, drawn by the theme's skin.

use crate::drag::{Act, Axis, Place, drag_value};
use crate::skin::{self, Interaction, KnobLook, KnobSize};
use crate::svg::Svg;
use crate::ui::{Id, Response, Ui};
use crate::value::{Binding, Scale};
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use std::f32::consts::TAU;
use std::ops::RangeInclusive;
use vello::kurbo::Affine;

pub use crate::skin::KnobStyle;

/// Logical pixels of vertical drag that sweep the whole range.
const DRAG_PIXELS: f32 = 200.0;
/// Where the range starts: 7:30 on a clock.
const START: f32 = 0.375 * TAU;
/// How far it sweeps, clockwise: 270 degrees.
const SWEEP: f32 = 0.75 * TAU;

/// A rotary knob for a parameter or a number of your own.
///
/// Drag up or down to turn it (hold Shift for fine control), scroll over it,
/// and double-click or Alt-click to reset it. Bound to a parameter, a drag
/// is one automation gesture and one undo step, stepped parameters snap,
/// and right-clicking opens its menu (type a value, reset, MIDI learn).
///
/// The theme's skin draws it; options add a value arc, end dots, scale
/// ticks, an LED ring, the value printed on the cap, a modulation ring and
/// range labels. [`svg`](Self::svg) draws it from artwork instead.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, gain: &ichos_params::FloatParam, mut zoom: f32) {
/// use ichos_vello::{Accent, Knob, KnobStyle, Pos2, Rect};
/// ui.knob(gain, Pos2::new(80.0, 80.0), 28.0);
/// Knob::new(gain)
///     .diameter(48.0)
///     .arc(true)
///     .accent(Accent::GREEN)
///     .show(ui, Pos2::new(200.0, 80.0));
/// // As big as fits the rectangle, its label underneath.
/// Knob::new(gain).style(KnobStyle::Brass).show_labelled(ui, Rect::from_min_size(Pos2::new(260.0, 20.0), (80.0, 120.0).into()));
/// // Bound to your own number rather than a parameter.
/// Knob::value(&mut zoom, 1.0..=8.0).logarithmic().show(ui, Pos2::new(380.0, 80.0));
/// # }
/// ```
pub struct Knob<'a> {
    tooltip: Option<String>,
    value: Binding<'a>,
    diameter: Option<f32>,
    size: Option<KnobSize>,
    style: KnobStyle,
    label: Option<String>,
    range_labels: Option<(String, String)>,
    accent: Option<Color32>,
    bipolar: bool,
    arc: bool,
    end_dots: bool,
    show_value: bool,
    ticks: u16,
    led_ring: bool,
    inside: Option<String>,
    mod_offsets: Option<(f32, f32)>,
    mod_live: Option<f32>,
    mod_color: Option<Color32>,
    id: Option<Id>,
    svg: Option<(&'a Svg, &'a Svg)>,
    formatter: Option<Box<dyn Fn(f32) -> String + 'a>>,
}

impl std::fmt::Debug for Knob<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Knob")
            .field("value", &self.value)
            .field("diameter", &self.diameter)
            .finish_non_exhaustive()
    }
}

impl<'a> Knob<'a> {
    /// Help shown in a box by the pointer once it rests on the control
    /// for a moment.
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// A knob for a parameter (or any [`Binding`]), labelled with its name.
    pub fn new(value: impl Into<Binding<'a>>) -> Self {
        let value = value.into();
        let label = value.param().map(|p| p.name().to_uppercase());
        Self {
            tooltip: None,
            value,
            diameter: None,
            size: None,
            style: KnobStyle::Default,
            label,
            range_labels: None,
            accent: None,
            bipolar: false,
            arc: false,
            end_dots: false,
            show_value: true,
            ticks: 0,
            led_ring: false,
            inside: None,
            mod_offsets: None,
            mod_live: None,
            mod_color: None,
            id: None,
            svg: None,
            formatter: None,
        }
    }

    /// A knob for a number of your own in `range`.
    pub fn value(value: &'a mut f32, range: RangeInclusive<f32>) -> Self {
        Self::new(Binding::value(value, range))
    }

    /// The cap's diameter in logical pixels. [`show_labelled`](Self::show_labelled)
    /// otherwise makes it as big as fits; [`show`](Self::show) makes it 56.
    pub fn diameter(mut self, d: f32) -> Self {
        self.diameter = Some(d.max(8.0));
        self
    }
    /// A large knob (118 px), like a main GAIN control.
    pub fn large(self) -> Self {
        self.diameter(118.0)
    }
    /// A small trim knob (30 px), like ATTACK or DECAY.
    pub fn small(self) -> Self {
        self.diameter(30.0)
    }
    /// The size class the skin draws (by default it follows the diameter).
    pub fn size_class(mut self, s: KnobSize) -> Self {
        self.size = Some(s);
        self
    }
    /// A particular cap: black, silver or brass. Skins without one draw
    /// their default.
    pub fn style(mut self, s: KnobStyle) -> Self {
        self.style = s;
        self
    }
    /// The label under the knob (a parameter's name by default).
    pub fn label(mut self, l: impl Into<String>) -> Self {
        let l = l.into();
        self.label = (!l.is_empty()).then_some(l);
        self
    }
    /// No label.
    pub fn no_label(mut self) -> Self {
        self.label = None;
        self
    }
    /// Text at the two ends of the travel ("-60", "+12").
    pub fn range_labels(mut self, min: impl Into<String>, max: impl Into<String>) -> Self {
        self.range_labels = Some((min.into(), max.into()));
        self
    }
    /// The colour of its arc and lights, in place of the palette's accent.
    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }
    /// The arc starts from the centre (for pan, detune…).
    pub fn bipolar(mut self) -> Self {
        self.bipolar = true;
        self
    }
    /// A value arc around the cap.
    pub fn arc(mut self, on: bool) -> Self {
        self.arc = on;
        self
    }
    /// Dots marking the ends of the travel.
    pub fn end_dots(mut self, on: bool) -> Self {
        self.end_dots = on;
        self
    }
    /// `n` scale dots spaced evenly around the travel.
    pub fn ticks(mut self, n: u16) -> Self {
        self.ticks = n;
        self
    }
    /// A ring of LED segments that fills with the value.
    pub fn led_ring(mut self, on: bool) -> Self {
        self.led_ring = on;
        self
    }
    /// The value printed on the cap, `unit` beneath it.
    pub fn value_inside(mut self, unit: impl Into<String>) -> Self {
        self.inside = Some(unit.into());
        self
    }
    /// A modulation span around the cap, from `below` to `above` the value
    /// (in fractions of the range: `(-0.2, 0.35)`).
    pub fn modulation(mut self, below: f32, above: f32) -> Self {
        self.mod_offsets = Some((below.min(0.0), above.max(0.0)));
        self
    }
    /// The live modulated position (0 to 1), a dot on the modulation ring.
    pub fn mod_live(mut self, position: f32) -> Self {
        self.mod_live = Some(position);
        self
    }
    /// The modulation ring's colour (a lighter accent by default).
    pub fn mod_color(mut self, c: Color32) -> Self {
        self.mod_color = Some(c);
        self
    }
    /// For a number of your own: how the range maps onto the travel.
    pub fn scale(mut self, s: Scale) -> Self {
        if let Some(r) = self.value.range_mut() {
            r.scale = s;
        }
        self
    }
    /// For a number of your own: a logarithmic range, for frequency and time.
    pub fn logarithmic(self) -> Self {
        self.scale(Scale::Log)
    }
    /// For a number of your own: where double-click resets it to.
    pub fn default_value(mut self, v: f32) -> Self {
        if let Some(r) = self.value.range_mut() {
            r.default = Some(v);
        }
        self
    }
    /// For a number of your own: rounds it to multiples of `s`.
    pub fn step(mut self, s: f32) -> Self {
        if let Some(r) = self.value.range_mut() {
            r.step = Some(s);
        }
        self
    }
    /// Shows the value in place of the label while it's hovered or dragged
    /// (on by default).
    pub fn show_value(mut self, on: bool) -> Self {
        self.show_value = on;
        self
    }
    /// How the value reads, given the value in its own units (a parameter's
    /// plain value). A parameter formats itself by default.
    pub fn formatter(mut self, f: impl Fn(f32) -> String + 'a) -> Self {
        self.formatter = Some(Box::new(f));
        self
    }
    /// Draws the knob from SVG artwork instead: `body`, which stays still,
    /// and `pointer`, drawn pointing straight up and turned to the value.
    /// Both are fitted to the cap's square, so draw them at the same size,
    /// centred on the point they turn about.
    pub fn svg(mut self, body: &'a Svg, pointer: &'a Svg) -> Self {
        self.svg = Some((body, pointer));
        self
    }
    /// Its id, needed only for a second widget on the same parameter or for
    /// a number of your own drawn in a loop.
    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    fn class_for(&self, d: f32) -> KnobSize {
        self.size.unwrap_or(if d >= 90.0 {
            KnobSize::Large
        } else if d >= 44.0 {
            KnobSize::Medium
        } else {
            KnobSize::Small
        })
    }

    /// How far the rings reach beyond the cap, for a cap of radius `r`.
    fn ring(&self, r: f32) -> f32 {
        let ring = if self.arc || self.end_dots {
            (r * 0.16).clamp(4.0, 9.0) + 6.0
        } else {
            0.0
        };
        let ring =
            ring.max(skin::basic::knob_ring_extent(r, self.ticks, self.led_ring, self.arc) + 2.0);
        if self.mod_offsets.is_some() || self.mod_live.is_some() {
            ring.max(skin::basic::knob_mod_radius(r) - r + 5.0)
        } else {
            ring
        }
    }

    /// The space a cap of diameter `d` needs with its rings, range labels
    /// and label: (width, height, the rings' reach).
    fn extent(&self, ui: &Ui<'_>, d: f32) -> (f32, f32, f32) {
        let ty = &ui.theme().typography;
        let r = d * 0.5;
        let ring = self.ring(r);
        let side = if self.range_labels.is_some() {
            (r * 0.2).max(10.0)
        } else {
            0.0
        };
        let label_h = if self.label.is_some() || self.show_value {
            ty.label_size + 10.0
        } else {
            0.0
        };
        let range_h = if self.range_labels.is_some() {
            ty.scale_size * 0.6
        } else {
            0.0
        };
        (
            d + 2.0 * (ring + side) + 4.0,
            d + 2.0 * ring + range_h + label_h + 4.0,
            ring,
        )
    }

    /// The size [`show_labelled`](Self::show_labelled) draws the knob at,
    /// label included, for its [`diameter`](Self::diameter) (56 unless set).
    /// Give knobs of different sizes cells this tall, standing on one line,
    /// and their labels share a baseline.
    pub fn labelled_size(&self, ui: &Ui<'_>) -> Vec2 {
        let (w, h, _) = self.extent(ui, self.diameter.unwrap_or(56.0));
        Vec2::new(w, h)
    }

    /// Handles the mouse and draws the knob centred on `center`, without its
    /// label. Its diameter is 56 unless set.
    pub fn show(mut self, ui: &mut Ui<'_>, center: Pos2) -> Response {
        let tip = self.tooltip.take();
        let r = self.show_untipped(ui, center);
        if let Some(t) = tip {
            ui.tooltip(r.rect, t);
        }
        r
    }

    fn show_untipped(self, ui: &mut Ui<'_>, center: Pos2) -> Response {
        let d = self.diameter.unwrap_or(56.0);
        self.draw(ui, center, d, None)
    }

    /// Shows the knob in `cell`, as big as fits (or its
    /// [`diameter`](Self::diameter), centred), with its label underneath.
    /// The value replaces the label while it's hovered or dragged, and
    /// clicking it lets you type a value in.
    pub fn show_labelled(mut self, ui: &mut Ui<'_>, cell: Rect) -> Response {
        let tip = self.tooltip.take();
        let r = self.show_labelled_untipped(ui, cell);
        if let Some(t) = tip {
            ui.tooltip(r.rect, t);
        }
        r
    }

    fn show_labelled_untipped(self, ui: &mut Ui<'_>, cell: Rect) -> Response {
        let d = match self.diameter {
            Some(d) => d,
            None => {
                // The rings and label grow with the cap: fit in two passes.
                let mut d = cell.width().min(cell.height()).max(8.0);
                for _ in 0..3 {
                    let (w, h, _) = self.extent(ui, d);
                    d = (d * (cell.width() / w).min(cell.height() / h)).max(8.0);
                }
                d.floor()
            }
        };
        let (w, h, ring) = self.extent(ui, d);
        let rect = Rect::from_center_size(cell.center(), Vec2::new(w, h));
        let center = Pos2::new(rect.center().x, rect.top() + 2.0 + ring + d * 0.5);
        let label_rect = Rect::from_min_max(
            Pos2::new(
                rect.left(),
                rect.bottom() - ui.theme().typography.label_size - 8.0,
            ),
            rect.max,
        );
        let mut response = self.draw(ui, center, d, Some(label_rect));
        response.rect = response.rect.union(rect);
        response
    }

    fn draw(mut self, ui: &mut Ui<'_>, center: Pos2, d: f32, label_rect: Option<Rect>) -> Response {
        let theme = ui.theme().clone();
        let (pal, ty) = (&theme.palette, &theme.typography);
        let r = d * 0.5;
        let id = self.id.unwrap_or_else(|| match self.value.param() {
            Some(p) => Id::param(p),
            None => Id::new(("knob", center.x as i32, center.y as i32)),
        });
        let act: Act = drag_value(
            ui,
            &mut self.value,
            id,
            |p| p.distance(center) <= r,
            Axis::Vertical,
            DRAG_PIXELS,
            Place::new(
                Rect::from_center_size(center, Vec2::splat(d)),
                self.label.as_deref(),
            ),
        );
        let value = self.value.normalized();
        let accent = self.accent.unwrap_or(pal.accent);
        let size_class = self.class_for(d);
        let look = KnobLook {
            center,
            radius: r,
            value,
            origin: if self.bipolar { 0.5 } else { 0.0 },
            start_angle: START,
            sweep: SWEEP,
            accent,
            size: size_class,
            style: self.style,
            arc: self.arc,
            end_dots: self.end_dots,
            ticks: self.ticks,
            led_ring: self.led_ring,
            mod_range: self.mod_offsets.map(|(a, b)| (value + a, value + b)),
            mod_live: self.mod_live,
            mod_color: self
                .mod_color
                .unwrap_or_else(|| crate::paint::mix(accent, Color32::WHITE, 0.45)),
            state: Interaction {
                hovered: act.hovered,
                active: act.dragged,
                focused: act.focused,
                enabled: true,
            },
        };
        let text = match &self.formatter {
            Some(f) => f(self.value.plain_at(value)),
            None => self.value.text(),
        };
        match self.svg {
            None => theme.skin.knob(&mut ui.painter(), &look, pal),
            Some((body, pointer)) => {
                let square = Rect::from_center_size(center, Vec2::splat(d));
                ui.svg(body, square);
                let turn = Affine::rotate_about(
                    (START + SWEEP * value + 0.25 * TAU) as f64,
                    crate::paint::kpt(center),
                );
                ui.svg_with(pointer, turn * pointer.fit(square));
            }
        }
        let mut p = ui.painter();
        if let Some(unit) = &self.inside {
            let col = if act.dragged { accent } else { pal.text };
            let dy = if unit.is_empty() { 0.0 } else { -r * 0.1 };
            if self.svg.is_none() {
                theme.skin.knob_window(&mut p, center, r, pal);
            }
            p.text(
                center + Vec2::new(0.0, dy),
                Align2::CENTER_CENTER,
                &text,
                &ty.value(r * 0.42).color(col),
            );
            if !unit.is_empty() {
                p.text(
                    center + Vec2::new(0.0, r * 0.28),
                    Align2::CENTER_CENTER,
                    unit,
                    &ty.value(r * 0.22).color(pal.text_dim),
                );
            }
        }
        let side = if self.range_labels.is_some() {
            (r * 0.2).max(10.0)
        } else {
            0.0
        };
        if let Some((lo, hi)) = &self.range_labels {
            // Under the two ends of the travel, clear of any rings.
            let reach = r + self.ring(r) * 0.55;
            let end = Vec2::new(
                std::f32::consts::FRAC_1_SQRT_2,
                std::f32::consts::FRAC_1_SQRT_2,
            );
            let (dx, y) = (
                (reach * end.x).max(r + side * 0.5 + 2.0),
                center.y + (reach * end.y).max(r * 0.78),
            );
            let style = ty.scale().color(pal.text_dim);
            p.text(Pos2::new(center.x - dx, y), Align2::CENTER_TOP, lo, &style);
            p.text(Pos2::new(center.x + dx, y), Align2::CENTER_TOP, hi, &style);
        }
        if let Some(rect) = label_rect {
            let live = (act.hovered || act.dragged) && self.show_value && self.inside.is_none();
            let (txt, color) = if live {
                (text.clone(), accent)
            } else {
                (
                    self.label.clone().unwrap_or_default(),
                    crate::paint::mix(pal.text_dim, pal.text, 0.5),
                )
            };
            if !txt.is_empty() {
                let big = size_class == KnobSize::Large;
                let style = if big { ty.heading(0.68) } else { ty.label() };
                p.engraved_text(
                    Pos2::new(rect.center().x, rect.bottom() - 2.0),
                    Align2::CENTER_BOTTOM,
                    &txt,
                    &style.color(color),
                );
            }
        }
        let rect = Rect::from_center_size(center, Vec2::splat(d));
        #[cfg(feature = "egui")]
        if let Some(param) = self.value.param() {
            let menu = label_rect.map_or(rect, |l| rect.union(l));
            crate::overlay::param_popup(ui, param, id, menu, label_rect);
        }
        #[cfg(not(feature = "egui"))]
        let _ = label_rect;
        Response {
            rect,
            hovered: act.hovered,
            dragged: act.dragged,
            changed: act.changed,
            clicked: act.clicked,
        }
    }
}

impl Ui<'_> {
    /// A [`Knob`] for `param`, its cap `radius` big, centred on `center`.
    pub fn knob(&mut self, param: &dyn ichos_params::Param, center: Pos2, radius: f32) -> Response {
        Knob::new(param).diameter(radius * 2.0).show(self, center)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Input;
    use crate::testing::{Bench, at, bipolar, drag_to, press, release};
    use ichos_params::{IntParam, Param};

    const CENTRE: Pos2 = Pos2::new(100.0, 100.0);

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
            pointer: Some(Pos2::ZERO),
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
                ui.knob(&pan, Pos2::new(100.0, 40.0), 40.0);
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
        let cell = Rect::from_min_max(Pos2::new(20.0, 20.0), Pos2::new(120.0, 180.0));
        let r = b.frame(at(0.0, 0.0), |ui| Knob::new(&param).show_labelled(ui, cell));
        assert!(cell.expand(1.0).contains_rect(r.rect), "{:?}", r.rect);
        // Its label is below the knob: the response is taller than wide.
        assert!(r.rect.height() > r.rect.width());
        let knob = r.rect.center_top() + Vec2::new(0.0, r.rect.width() / 2.0);
        b.frame(press(knob.x, knob.y), |ui| {
            Knob::new(&param).show_labelled(ui, cell)
        });
        b.frame(drag_to(knob.x, knob.y - 20.0), |ui| {
            Knob::new(&param).show_labelled(ui, cell)
        });
        assert!(param.normalized() > 0.5);
    }

    #[test]
    fn a_knob_of_your_own_number_changes_it() {
        let mut b = Bench::new();
        let mut cutoff = 1000.0;
        let frame = |b: &mut Bench, v: &mut f32, input: Input| {
            b.frame(input, |ui| {
                Knob::value(v, 20.0..=20_000.0)
                    .logarithmic()
                    .default_value(1000.0)
                    .show(ui, CENTRE)
            })
        };
        frame(&mut b, &mut cutoff, press(100.0, 100.0));
        frame(&mut b, &mut cutoff, drag_to(100.0, 60.0));
        frame(&mut b, &mut cutoff, release(100.0, 60.0));
        assert!(cutoff > 1000.0);
        // Nothing goes to the host: it isn't a parameter.
        assert!(b.host.take().is_empty());
        let double = Input {
            double_clicked: true,
            ..press(100.0, 100.0)
        };
        frame(&mut b, &mut cutoff, double);
        assert!((cutoff - 1000.0).abs() < 0.5);
    }

    #[test]
    fn every_option_draws_in_every_skin() {
        let param = bipolar("gain");
        for theme in [crate::Theme::skeuomorphic(), crate::Theme::flat()] {
            let mut b = Bench::new();
            b.frame(at(100.0, 100.0), |ui| {
                ui.set_theme(theme.clone());
                for style in [
                    KnobStyle::Default,
                    KnobStyle::Black,
                    KnobStyle::Silver,
                    KnobStyle::Brass,
                ] {
                    Knob::new(&param)
                        .style(style)
                        .arc(true)
                        .end_dots(true)
                        .ticks(11)
                        .led_ring(true)
                        .value_inside("dB")
                        .modulation(-0.2, 0.3)
                        .mod_live(0.6)
                        .bipolar()
                        .range_labels("-1", "+1")
                        .large()
                        .show_labelled(ui, ui.rect());
                }
            });
        }
    }
}
