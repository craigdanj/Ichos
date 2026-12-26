//! Skins: how every control is drawn.
//!
//! Widgets own **behaviour and layout** (hit-testing, dragging, value
//! mapping, where labels go). A [`Skin`] owns **appearance**: each widget
//! describes what it needs drawn with a small `*Look` struct and hands it to
//! the theme's skin. Swapping the skin restyles every control.
//!
//! To write your own, implement [`Skin`]. Delegate any method to a built-in
//! skin and override only what you care about:
//!
//! ```
//! use ichos_vello::skin::*;
//! use ichos_vello::{Color32, Painter, Palette};
//!
//! struct ChunkyKnobs(SkeuoSkin);
//!
//! impl Skin for ChunkyKnobs {
//!     fn name(&self) -> &'static str { "chunky" }
//!     fn surface(&self, p: &mut Painter<'_>, s: &SurfaceLook, pal: &Palette) { self.0.surface(p, s, pal) }
//!     fn knob(&self, p: &mut Painter<'_>, k: &KnobLook, pal: &Palette) {
//!         // draw something completely different here…
//!         self.0.knob(p, k, pal)
//!     }
//!     fn fader(&self, p: &mut Painter<'_>, f: &FaderLook, pal: &Palette) { self.0.fader(p, f, pal) }
//!     fn button(&self, p: &mut Painter<'_>, b: &ButtonLook, pal: &Palette) -> Color32 { self.0.button(p, b, pal) }
//!     fn display(&self, p: &mut Painter<'_>, d: &DisplayLook, pal: &Palette) { self.0.display(p, d, pal) }
//!     fn meter(&self, p: &mut Painter<'_>, m: &MeterLook, pal: &Palette) { self.0.meter(p, m, pal) }
//! }
//! ```

pub mod basic;
mod chroma_metallic;
mod field_radio;
mod flat;
mod frost;
mod scifi;
mod skeuo;
mod vintage;

pub use chroma_metallic::ChromaMetallicSkin;
pub use field_radio::FieldRadioSkin;
pub use flat::FlatSkin;
pub use frost::FrostSkin;
pub use scifi::SciFiSkin;
pub use skeuo::SkeuoSkin;
pub use vintage::VintageSkin;

use crate::paint::{Painter, Stroke};
use crate::text::TextStyle;
use crate::theme::Palette;
use ecolor::Color32;
use emath::{Pos2, Rect};

/// Pointer / keyboard state of a widget at paint time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Interaction {
    pub hovered: bool,
    /// Being dragged or pressed.
    pub active: bool,
    pub focused: bool,
    pub enabled: bool,
}

impl Interaction {
    /// Idle and enabled.
    pub fn idle() -> Self {
        Self {
            enabled: true,
            ..Default::default()
        }
    }
}

/// Kinds of static surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceKind {
    /// The outer body of a device / plugin window.
    Chassis,
    /// A raised module ("pod") that groups related controls.
    Module,
    /// A deep recessed screen (analysers, scopes).
    Screen,
    /// A shallow recess (sockets, small inset strips).
    Well,
}

#[derive(Clone, Copy, Debug)]
pub struct SurfaceLook {
    pub rect: Rect,
    pub radius: f32,
    pub kind: SurfaceKind,
    /// A colour the surface is tinted with ([`Module::tint`](crate::Module::tint)).
    /// Skins may ignore it.
    pub tint: Option<Color32>,
}

/// Size class of a knob, so skins can simplify detail on small knobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnobSize {
    Small,
    Medium,
    Large,
}

/// Which kind of cap a knob asks for. A hint: skins without matching artwork
/// draw their usual knob. The vintage skin draws all three.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KnobStyle {
    /// The skin's own default knob.
    #[default]
    Default,
    /// Scalloped black grip around a spun-silver cap.
    Black,
    /// Scalloped silver grip around a spun-silver cap.
    Silver,
    /// Chrome skirt, knurled collar and a spun-brass cap.
    Brass,
}

#[derive(Clone, Copy, Debug)]
pub struct KnobLook {
    pub center: Pos2,
    pub radius: f32,
    /// Normalised value, 0..=1.
    pub value: f32,
    /// Normalised position where the value arc starts (0 = unipolar, 0.5 = bipolar).
    pub origin: f32,
    /// Angle of value 0, radians, screen space (0 = right, clockwise positive).
    pub start_angle: f32,
    /// Total rotation from value 0 to value 1, radians.
    pub sweep: f32,
    pub accent: Color32,
    pub size: KnobSize,
    /// Cap style requested by the widget.
    pub style: KnobStyle,
    /// Draw a value arc around the knob.
    pub arc: bool,
    /// Draw dots at the ends (and the origin, if bipolar) of the travel.
    pub end_dots: bool,
    /// Number of scale dots spaced around the travel (0 = none).
    pub ticks: u16,
    /// Draw a segmented "LED" ring that lights up to the value.
    pub led_ring: bool,
    /// Modulation span as absolute normalised `(low, high)` positions.
    pub mod_range: Option<(f32, f32)>,
    /// Live modulated position (normalised), drawn as a dot riding the ring.
    pub mod_live: Option<f32>,
    /// Colour of the modulation ring.
    pub mod_color: Color32,
    pub state: Interaction,
}

impl KnobLook {
    /// Angle for a normalised value.
    pub fn angle(&self, v: f32) -> f32 {
        self.start_angle + v.clamp(0.0, 1.0) * self.sweep
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Vertical,
    Horizontal,
}

#[derive(Clone, Copy, Debug)]
pub struct FaderLook {
    /// The full widget rect (slot + thumb travel).
    pub rect: Rect,
    pub orientation: Orientation,
    pub value: f32,
    /// Optional signal level (0..=1) shown inside the slot.
    pub meter: Option<f32>,
    pub accent: Color32,
    pub state: Interaction,
}

impl FaderLook {
    /// Thumb centre for the current value. Shared by widget + skins so hit-testing agrees with paint.
    pub fn thumb_center(&self) -> Pos2 {
        let (a, b) = self.travel();
        a + (b - a) * self.value.clamp(0.0, 1.0)
    }
    /// Start (value 0) and end (value 1) points of the thumb travel.
    pub fn travel(&self) -> (Pos2, Pos2) {
        let r = self.rect;
        match self.orientation {
            Orientation::Vertical => {
                let m = (r.width() * 0.35).min(10.0) + 2.0;
                (
                    Pos2::new(r.center().x, r.bottom() - m),
                    Pos2::new(r.center().x, r.top() + m),
                )
            }
            Orientation::Horizontal => {
                let m = (r.height() * 0.35).min(10.0) + 2.0;
                (
                    Pos2::new(r.left() + m, r.center().y),
                    Pos2::new(r.right() - m, r.center().y),
                )
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonShape {
    /// Small circular icon button (power, solo, phase…).
    Round,
    /// Text pill (BYPASS).
    Pill,
    /// Flush button with no socket (arrows, small inline actions).
    Ghost,
}

#[derive(Clone, Copy, Debug)]
pub struct ButtonLook {
    pub rect: Rect,
    pub shape: ButtonShape,
    /// Latched / lit.
    pub on: bool,
    pub accent: Color32,
    pub state: Interaction,
}

#[derive(Clone, Copy, Debug)]
pub struct DisplayLook {
    pub rect: Rect,
    pub radius: f32,
    /// Backlight colour.
    pub tint: Color32,
    /// Backlight on?
    pub lit: bool,
    pub state: Interaction,
}

#[derive(Clone, Copy, Debug)]
pub struct MeterLook {
    pub rect: Rect,
    pub orientation: Orientation,
    /// 0..=1
    pub level: f32,
    /// Peak-hold position, 0..=1.
    pub peak: Option<f32>,
    /// Gradient stops along the meter, 0 = bottom/left.
    pub stops: [(f32, Color32); 3],
    pub segments: Option<u16>,
    /// Fill from the top/right instead (gain-reduction style).
    pub inverted: bool,
}

/// Draggable point on an editor (EQ node, envelope point, XY puck…).
#[derive(Clone, Copy, Debug)]
pub struct HandleLook {
    pub center: Pos2,
    pub radius: f32,
    pub color: Color32,
    pub selected: bool,
    pub state: Interaction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadKind {
    /// Small grid cell (step sequencer, matrix).
    Cell,
    /// Large rubber performance pad.
    Pad,
    /// Small square latch ("S", "M").
    Chip,
}

#[derive(Clone, Copy, Debug)]
pub struct PadLook {
    pub rect: Rect,
    pub radius: f32,
    pub on: bool,
    /// Brightness / velocity, 0..=1.
    pub level: f32,
    pub accent: Color32,
    pub kind: PadKind,
    pub state: Interaction,
}

#[derive(Clone, Copy, Debug)]
pub struct KeyLook {
    pub rect: Rect,
    pub black: bool,
    pub pressed: bool,
    /// Tint for highlighted keys (scale notes, MIDI input…).
    pub highlight: Option<Color32>,
    pub state: Interaction,
}

#[derive(Clone, Copy, Debug)]
pub struct SegmentedLook {
    /// Whole control.
    pub rect: Rect,
    /// The selected segment.
    pub selected: Rect,
    /// How many segments share the width, inset 3 points at each end.
    pub segments: usize,
    pub accent: Color32,
    pub state: Interaction,
}

/// One row's value bar in a [`ParameterList`](crate::ParameterList). The list draws
/// the name and value text; the skin draws the bar and anything between.
#[derive(Clone, Copy, Debug)]
pub struct ListBarLook {
    /// The whole row.
    pub row: Rect,
    pub bar: Rect,
    /// Where the name's text ends, and where the value's text starts.
    pub name_end: f32,
    pub text_start: f32,
    /// 0..=1.
    pub value: f32,
    pub default: f32,
    pub accent: Color32,
    pub read_only: bool,
}

#[derive(Clone, Debug)]
pub struct RailLook<'a> {
    /// The rail itself as a polyline.
    pub path: &'a [Pos2],
    /// Positions of each stop, in order along the rail.
    pub stops: &'a [Pos2],
    pub selected: usize,
    pub hovered: Option<usize>,
    pub accent: Color32,
}

#[derive(Clone, Copy, Debug)]
pub struct LedLook {
    pub center: Pos2,
    pub radius: f32,
    pub color: Color32,
    /// 0 = off, 1 = fully lit.
    pub level: f32,
}

/// Two-position switch ([`Switch`](crate::Switch)).
#[derive(Clone, Copy, Debug)]
pub struct SwitchLook {
    pub rect: Rect,
    pub on: bool,
    /// Animated position, 0 = off … 1 = on.
    pub t: f32,
    pub accent: Color32,
    pub state: Interaction,
}

/// Analogue needle meter ([`VuMeter`](crate::VuMeter)).
#[derive(Clone, Debug)]
pub struct VuLook<'a> {
    pub rect: Rect,
    /// Needle position, normalised along the scale (may overshoot slightly).
    pub needle: f32,
    /// Position of 0 VU on the scale; everything above it is the red zone.
    pub zero: f32,
    /// Scale marks: position and label (empty for a plain tick).
    pub marks: &'a [(f32, &'a str)],
    pub label: &'a str,
    /// Backlight colour.
    pub tint: Color32,
    /// Peak lamp lit.
    pub peak: bool,
    pub scale_font: TextStyle,
    pub label_font: TextStyle,
}

/// How every crug control is drawn. See the [module docs](self).
pub trait Skin: Send + Sync + 'static {
    /// Human-readable name ("skeuomorphic", "flat", …).
    fn name(&self) -> &'static str;

    /// Static panels: chassis, modules, screens, wells.
    fn surface(&self, p: &mut Painter<'_>, s: &SurfaceLook, pal: &Palette);

    fn knob(&self, p: &mut Painter<'_>, k: &KnobLook, pal: &Palette);

    /// The middle of a knob of `radius` whose value is printed on its cap,
    /// drawn over the knob and under the text, for skins whose pointer
    /// crosses it. Nothing by default.
    fn knob_window(&self, p: &mut Painter<'_>, center: Pos2, radius: f32, pal: &Palette) {
        let _ = (p, center, radius, pal);
    }

    fn fader(&self, p: &mut Painter<'_>, f: &FaderLook, pal: &Palette);

    /// Paint the button body and return the colour the widget should use
    /// for its icon or caption.
    fn button(&self, p: &mut Painter<'_>, b: &ButtonLook, pal: &Palette) -> Color32;

    /// Backlit value screens (LCD-style displays).
    fn display(&self, p: &mut Painter<'_>, d: &DisplayLook, pal: &Palette);

    fn meter(&self, p: &mut Painter<'_>, m: &MeterLook, pal: &Palette);

    /// Extra space the skin draws on each side of a [`Chassis`](crate::Chassis)
    /// (wooden end cheeks, rack ears…). The chassis adds it to its left and right
    /// margins so the decoration never covers the contents.
    fn chassis_inset(&self) -> f32 {
        0.0
    }

    /// Decorate a [`Module`](crate::Module)'s frame, over its surface and
    /// under its contents: `rect` is the whole module. Nothing by default.
    fn module_frame(&self, p: &mut Painter<'_>, rect: Rect, radius: f32, pal: &Palette) {
        let _ = (p, rect, radius, pal);
    }

    /// Decorate the title row of a titled [`Module`](crate::Module): `band`
    /// spans the module's full width from its top edge to just below the title.
    /// Drawn over the module surface, under the title text. Nothing by default.
    fn module_header(&self, p: &mut Painter<'_>, band: Rect, pal: &Palette) {
        let _ = (p, band, pal);
    }

    /// Whether module titles sit centred between engraved rules, rather than
    /// at the left of the header.
    fn centred_titles(&self) -> bool {
        false
    }

    /// Draws a section title across `rect`, returning the rectangle it covers,
    /// for skins that put titles on something of their own (an engraved
    /// plate). `None`, the default, leaves the widget to draw it.
    fn heading(
        &self,
        p: &mut Painter<'_>,
        rect: Rect,
        title: &str,
        style: &TextStyle,
        pal: &Palette,
    ) -> Option<Rect> {
        let _ = (p, rect, title, style, pal);
        None
    }

    /// The colour of curves, readouts and handles on a screen that aren't
    /// given one: the palette's accent by default.
    fn screen_accent(&self, pal: &Palette) -> Color32 {
        pal.accent
    }

    /// The colour of a screen's main curve among other coloured ones (an
    /// equaliser's overall response): near white by default.
    fn screen_curve(&self, pal: &Palette) -> Color32 {
        crate::paint::mix(pal.text, Color32::WHITE, 0.4)
    }

    /// The colours along a meter that isn't given any. `None`, the default,
    /// keeps the widget's own.
    fn meter_stops(&self, pal: &Palette) -> Option<[(f32, Color32); 3]> {
        let _ = pal;
        None
    }

    /// How much glow/bloom widgets should add to curves and lit elements (0 = none).
    fn glow(&self) -> f32 {
        0.0
    }

    /// Draggable editor point.
    fn handle(&self, p: &mut Painter<'_>, h: &HandleLook, pal: &Palette) {
        basic::handle(p, h, pal)
    }

    /// Grid cells, drum pads and small latching chips.
    fn pad(&self, p: &mut Painter<'_>, d: &PadLook, pal: &Palette) {
        basic::pad(p, d, pal)
    }

    /// One piano key.
    fn key(&self, p: &mut Painter<'_>, k: &KeyLook, pal: &Palette) {
        basic::key(p, k, pal)
    }

    /// The strip along the top of a keyboard, over the keys' back ends.
    fn keybed(&self, p: &mut Painter<'_>, strip: Rect, pal: &Palette) {
        basic::keybed(p, strip, pal)
    }

    /// One row's bar in a parameter list.
    fn list_bar(&self, p: &mut Painter<'_>, b: &ListBarLook, pal: &Palette) {
        basic::list_bar(p, b, pal)
    }

    /// Track + selected segment of a segmented switch. The widget draws the labels.
    fn segmented(&self, p: &mut Painter<'_>, s: &SegmentedLook, pal: &Palette) {
        basic::segmented(p, s, pal)
    }

    /// Rail selector (MID / SIDE / STEREO …).
    fn rail(&self, p: &mut Painter<'_>, r: &RailLook<'_>, pal: &Palette) {
        basic::rail(p, r, pal)
    }

    /// Two-position switch.
    fn switch(&self, p: &mut Painter<'_>, s: &SwitchLook, pal: &Palette) {
        basic::switch(self, p, s, pal)
    }

    /// Analogue VU meter: face, scale, needle and peak lamp.
    fn vu_meter(&self, p: &mut Painter<'_>, v: &VuLook<'_>, pal: &Palette) {
        basic::vu_meter(self, p, v, pal)
    }

    /// Indicator LED.
    fn led(&self, p: &mut Painter<'_>, l: &LedLook, pal: &Palette) {
        basic::led(p, l, pal)
    }

    /// Colour for a label on a segmented / rail control.
    fn label_color(&self, on: bool, hovered: bool, accent: Color32, pal: &Palette) -> Color32 {
        if on {
            crate::paint::mix(accent, Color32::WHITE, 0.15)
        } else if hovered {
            pal.text
        } else {
            pal.text_dim
        }
    }

    /// Colour for the label on a segment, which is drawn over the segment's
    /// own surface. The usual label colour by default.
    fn segment_label_color(
        &self,
        on: bool,
        hovered: bool,
        accent: Color32,
        pal: &Palette,
    ) -> Color32 {
        self.label_color(on, hovered, accent, pal)
    }

    /// Colour for the label of a chip or rail stop, which carries its own
    /// colour (a red record arm, an orange mode). The usual label colour by
    /// default.
    fn tinted_label_color(
        &self,
        on: bool,
        hovered: bool,
        accent: Color32,
        pal: &Palette,
    ) -> Color32 {
        self.label_color(on, hovered, accent, pal)
    }

    /// Keyboard-focus indicator. Override for a custom look.
    fn focus_ring(&self, p: &mut Painter<'_>, rect: Rect, radius: f32, pal: &Palette) {
        p.rect_stroke(
            rect.expand(4.5),
            radius + 4.5,
            Stroke::new(1.5, crate::paint::alpha(pal.accent, 0.8)),
        );
    }
}
