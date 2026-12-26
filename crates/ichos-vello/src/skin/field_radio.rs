//! Field-radio skin: a military set built to be dropped.
//!
//! * hammertone olive chassis, its paint worn to primer along the edges;
//! * smooth olive modules held by slotted steel screws, their titles on
//!   riveted black plates;
//! * bakelite knobs with a bar pointer, turning over a skirt whose luminous
//!   ticks light orange up to the value;
//! * steel bat-handle toggles in hex nuts, bakelite keys and ribbed faders;
//! * green phosphor screens, lamp-column meters and an orange VU needle.
//!
//! [`Theme::field_radio`](crate::Theme::field_radio) pairs it with
//! [`Palette::field_radio`](crate::Palette::field_radio).

use super::*;
use crate::image::Image;
use crate::paint::*;
use crate::text::TextStyle;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;
use vello::kurbo::{self, Affine, BezPath, Shape};
use vello::peniko::{self, Fill, Gradient};

/// The field-radio skin. Tune it with its fields.
#[derive(Clone, Debug)]
pub struct FieldRadioSkin {
    /// Knobs, buttons, bezels and black keys.
    pub bakelite: Color32,
    /// Luminous paint: ticks, pointers, stripes and lamps below the red zone.
    pub lume: Color32,
    /// Signal lamps, the VU needle and the hazard stripes.
    pub signal: Color32,
    /// The screens' light.
    pub phosphor: Color32,
    /// Hammered texture in the chassis paint.
    pub hammertone: bool,
    /// Paint chipped to primer along the chassis's top and bottom edges.
    pub wear: bool,
    /// Steel screws in the corners of modules.
    pub screws: bool,
    /// How strongly lamps and lit parts glow (0 = not at all).
    pub glow_strength: f32,
}

impl Default for FieldRadioSkin {
    fn default() -> Self {
        Self {
            bakelite: Color32::from_rgb(0x2B, 0x2C, 0x25),
            lume: Color32::from_rgb(0xE9, 0xDF, 0xBE),
            signal: Color32::from_rgb(0xFF, 0x6A, 0x1F),
            phosphor: Color32::from_rgb(0x8D, 0xFF, 0x9A),
            hammertone: true,
            wear: true,
            screws: true,
            glow_strength: 1.0,
        }
    }
}

/// Black enamel behind scales, sockets and plates.
const PLATE: Color32 = Color32::from_rgb(0x1A, 0x1B, 0x13);
const SOCKET: Color32 = Color32::from_rgb(0x17, 0x18, 0x0F);
/// The olive hairline around a socket.
const EDGE: Color32 = Color32::from_rgb(0x8B, 0x92, 0x62);
/// A screw's slot.
const SLOT: Color32 = Color32::from_rgb(0x22, 0x23, 0x1A);

const STEEL: [(f32, Color32); 5] = [
    (0.0, Color32::from_rgb(0xF2, 0xF1, 0xEA)),
    (0.35, Color32::from_rgb(0xA3, 0xA3, 0x99)),
    (0.55, Color32::from_rgb(0x5C, 0x5C, 0x55)),
    (0.8, Color32::from_rgb(0xB8, 0xB7, 0xAB)),
    (1.0, Color32::from_rgb(0x62, 0x62, 0x5A)),
];
/// Steel turned on its side: a bar lit along its length.
const STEEL_BAR: [(f32, Color32); 4] = [
    (0.0, Color32::from_rgb(0x6B, 0x6A, 0x62)),
    (0.35, Color32::from_rgb(0xF4, 0xF3, 0xEC)),
    (0.6, Color32::from_rgb(0x9C, 0x9B, 0x90)),
    (1.0, Color32::from_rgb(0x45, 0x45, 0x3E)),
];

// ---- the hammered paint ----------------------------------------------------

/// The hammertone tile's side in logical pixels, drawn at twice that.
const TILE: f32 = 392.0;
/// Dimples across the tile.
const CELLS: i32 = 28;

/// A unit gradient for a lattice point of octave `k`, wrapping at `period`
/// so the tile's edges meet.
fn gradient_at(x: i32, y: i32, period: i32, k: u32) -> (f32, f32) {
    let (x, y) = (x.rem_euclid(period) as u32, y.rem_euclid(period) as u32);
    let mut h =
        x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77) ^ k.wrapping_mul(0xC2B2_AE3D);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    let a = h as f32 / u32::MAX as f32 * TAU;
    (a.cos(), a.sin())
}

fn noise(x: f32, y: f32, period: i32, k: u32) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let at = |dx: i32, dy: i32| {
        let g = gradient_at(x0 as i32 + dx, y0 as i32 + dy, period, k);
        g.0 * (fx - dx as f32) + g.1 * (fy - dy as f32)
    };
    let ease = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (u, v) = (ease(fx), ease(fy));
    let top = at(0, 0) + (at(1, 0) - at(0, 0)) * u;
    let bottom = at(0, 1) + (at(1, 1) - at(0, 1)) * u;
    top + (bottom - top) * v
}

/// Dimpled paint lit from the upper left, as light and dark to lay over any
/// colour. It repeats seamlessly.
fn hammertone() -> Option<&'static Image> {
    static IMG: OnceLock<Option<Image>> = OnceLock::new();
    IMG.get_or_init(|| {
        let n = (TILE * 2.0) as usize;
        let scale = CELLS as f32 / n as f32;
        let height: Vec<f32> = (0..n * n)
            .map(|i| {
                let (x, y) = ((i % n) as f32 * scale, (i / n) as f32 * scale);
                noise(x, y, CELLS, 1) + 0.5 * noise(x * 2.0, y * 2.0, CELLS * 2, 2)
            })
            .collect();
        let mut rgba = Vec::with_capacity(n * n * 4);
        for y in 0..n {
            for x in 0..n {
                let h = |x: usize, y: usize| height[(y % n) * n + x % n];
                // Slopes per logical pixel: neighbours are one pixel apart.
                let dx = (h(x + 1, y) - h(x + n - 1, y)) * 1.6;
                let dy = (h(x, y + 1) - h(x, y + n - 1)) * 1.6;
                let light = (0.353 * dx + 0.504 * dy + 0.788) / (1.0 + dx * dx + dy * dy).sqrt();
                let d = (light - 0.788) * 0.95;
                let tone = if d > 0.0 { 255 } else { 0 };
                let a = (d.abs().min(0.6) * 255.0) as u8;
                rgba.extend_from_slice(&[tone, tone, tone, a]);
            }
        }
        Image::from_rgba(n as u32, n as u32, rgba)
    })
    .as_ref()
}

// ---- shapes ----------------------------------------------------------------

fn hash(x: f32) -> f32 {
    let v = (x * 12.9898 + 4.1414).sin() * 43758.547;
    v - v.floor()
}

fn circle(c: Pos2, r: f32) -> kurbo::Circle {
    kurbo::Circle::new(kpt(c), r as f64)
}

fn rounded(rect: Rect, r: f32) -> kurbo::RoundedRect {
    kurbo::RoundedRect::from_rect(krect(rect), r as f64)
}

/// Small corner radii, but a pill or circle keeps its shape.
fn corner(rect: Rect, r: f32, max: f32) -> f32 {
    let half = rect.width().min(rect.height()) * 0.5;
    if r >= half - 1.0 { half } else { r.min(max) }
}

fn is_round(rect: Rect, r: f32) -> bool {
    r >= rect.width().min(rect.height()) * 0.5 - 1.0
}

fn stops_of(stops: &[(f32, Color32)]) -> Vec<(f32, peniko::Color)> {
    stops.iter().map(|(t, c)| (*t, color(*c))).collect()
}

/// Fills `shape` with `stops` running from `a` to `b`.
fn linear(p: &mut Painter<'_>, shape: &impl Shape, a: Pos2, b: Pos2, stops: &[(f32, Color32)]) {
    let g = Gradient::new_linear(kpt(a), kpt(b)).with_stops(stops_of(stops).as_slice());
    p.scene()
        .fill(Fill::NonZero, Affine::IDENTITY, &g, None, shape);
}

/// Fills `shape` with `stops` running outwards from `c` to `r`.
fn radial(p: &mut Painter<'_>, shape: &impl Shape, c: Pos2, r: f32, stops: &[(f32, Color32)]) {
    let g = Gradient::new_radial(kpt(c), r).with_stops(stops_of(stops).as_slice());
    p.scene()
        .fill(Fill::NonZero, Affine::IDENTITY, &g, None, shape);
}

fn steel_disc(p: &mut Painter<'_>, c: Pos2, r: f32) {
    let v = Vec2::new(0.0, r);
    linear(p, &circle(c, r), c - v, c + v, &STEEL);
}

/// The outline of a bar pointer along +x from the origin, for a knob of
/// radius `r`; `side` is -1 or 1 for one bevelled half, 0 for the whole.
fn pointer(r: f64, side: i32) -> BezPath {
    let mut b = BezPath::new();
    let at = |x: f64, y: f64| kurbo::Point::new(x * r, y * r);
    if side == 0 {
        b.move_to(at(-0.70, -0.20));
        b.quad_to(at(-0.82, 0.0), at(-0.70, 0.20));
        b.line_to(at(0.35, 0.23));
        b.line_to(at(0.93, 0.075));
        b.quad_to(at(0.98, 0.0), at(0.93, -0.075));
        b.line_to(at(0.35, -0.23));
    } else {
        let s = side as f64;
        b.move_to(at(-0.70, 0.20 * s));
        b.quad_to(at(-0.79, 0.08 * s), at(-0.77, 0.0));
        b.line_to(at(0.96, 0.0));
        b.line_to(at(0.93, 0.075 * s));
        b.line_to(at(0.35, 0.23 * s));
    }
    b.close_path();
    b
}

/// The pointer's flat top, inside its bevels.
fn pointer_top(r: f64) -> BezPath {
    let at = |x: f64, y: f64| kurbo::Point::new(x * r, y * r);
    let mut b = BezPath::new();
    b.move_to(at(-0.64, -0.115));
    b.quad_to(at(-0.70, 0.0), at(-0.64, 0.115));
    b.line_to(at(0.36, 0.135));
    b.line_to(at(0.90, 0.035));
    b.line_to(at(0.90, -0.035));
    b.line_to(at(0.36, -0.135));
    b.close_path();
    b
}

impl FieldRadioSkin {
    fn shadow(&self, pal: &Palette, a: f32) -> Color32 {
        alpha(pal.shadow, a)
    }

    /// Moulded bakelite's shade from top to bottom.
    fn moulded(&self) -> [(f32, Color32); 3] {
        let b = self.bakelite;
        [(0.0, shade(b, 0.15)), (0.12, b), (1.0, shade(b, -0.72))]
    }

    fn bakelite_rect(&self, p: &mut Painter<'_>, rect: Rect, r: f32) {
        linear(
            p,
            &rounded(rect, r),
            rect.center_top(),
            rect.center_bottom(),
            &self.moulded(),
        );
    }

    /// A key cap: moulded bakelite with light along its top edge.
    fn cap(&self, p: &mut Painter<'_>, rect: Rect, r: f32, lit_edge: f32) {
        self.bakelite_rect(p, rect, r);
        let edge = Rect::from_min_size(
            rect.min + Vec2::new(r * 0.5, 0.8),
            Vec2::new(rect.width() - r, 1.3),
        );
        p.rect_filled(
            edge,
            0.6,
            alpha(Color32::from_rgb(0x8A, 0x8B, 0x7C), lit_edge),
        );
    }

    /// The black recess a control sits in, with an olive hairline.
    fn socket(&self, p: &mut Painter<'_>, rect: Rect, r: f32) {
        p.rect_filled(rect, r, SOCKET);
        p.rect_stroke(
            rect.shrink(0.5),
            (r - 0.5).max(0.0),
            Stroke::new(0.9, alpha(EDGE, 0.9)),
        );
    }

    /// A slotted steel screw.
    fn screw(&self, p: &mut Painter<'_>, c: Pos2, r: f32, angle: f32, pal: &Palette) {
        p.soft_circle(
            c + Vec2::new(r * 0.1, r * 0.25),
            r + 0.6,
            self.shadow(pal, 0.75),
            r * 0.5,
        );
        steel_disc(p, c, r);
        p.circle_stroke(
            c,
            r * 0.84,
            Stroke::new(0.6, Color32::from_white_alpha(110)),
        );
        let d = angled(angle);
        let n = Vec2::new(-d.y, d.x) * r * 0.24;
        let l = d * r * 0.82;
        p.line_segment(
            [c - l + n, c + l + n],
            Stroke::new(r * 0.09, Color32::from_white_alpha(140)),
        );
        p.line_segment([c - l, c + l], Stroke::new(r * 0.38, SLOT));
    }

    /// A lamp behind orange glass: hot in the middle.
    fn lamp(&self, p: &mut Painter<'_>, c: Pos2, r: f32, tint: Color32, level: f32) {
        let hot = mix(tint, Color32::WHITE, 0.75);
        let off = shade(tint, -0.72);
        radial(
            p,
            &circle(c, r),
            c + Vec2::new(0.0, -r * 0.1),
            r * 1.05,
            &[
                (0.0, mix(shade(off, 0.08), hot, level)),
                (0.4, mix(off, tint, level)),
                (1.0, mix(shade(off, -0.3), shade(tint, -0.38), level)),
            ],
        );
    }

    /// Phosphor glass in a thick bakelite bezel. Returns the glass.
    fn screen(&self, p: &mut Painter<'_>, rect: Rect, radius: f32, pal: &Palette) -> Rect {
        let small = rect.width().min(rect.height());
        let r = corner(rect, radius, 10.0);
        let bezel = (small * 0.045).clamp(2.5, 4.5);
        p.soft_rect(
            rect.translate(Vec2::new(0.0, 2.5)),
            r,
            self.shadow(pal, 0.75),
            6.0,
        );
        self.bakelite_rect(p, rect, r);
        p.rect_stroke(
            rect.shrink(0.6),
            (r - 0.6).max(0.0),
            Stroke::new(1.0, Color32::from_rgb(0x7D, 0x7E, 0x70)),
        );
        let glass = rect.shrink(bezel);
        let gr = (r - bezel * 0.5).max(2.0);
        p.rect_filled(
            glass.expand(1.0),
            gr + 1.0,
            Color32::from_rgb(0x05, 0x06, 0x03),
        );
        let reach = glass.width().max(glass.height()) * 0.72;
        radial(
            p,
            &rounded(glass, gr),
            glass.center() - Vec2::new(0.0, glass.height() * 0.05),
            reach,
            &[
                (0.0, shade(pal.screen, 0.07)),
                (0.7, shade(pal.screen, -0.35)),
                (1.0, shade(pal.screen, -0.7)),
            ],
        );
        // Scan lines, then the room's reflection across the upper glass.
        p.clipped_rounded(glass, gr, |p| {
            let mut lines = BezPath::new();
            let mut y = glass.top() + 3.0;
            while y < glass.bottom() {
                lines.move_to(kpt(Pos2::new(glass.left(), y)));
                lines.line_to(kpt(Pos2::new(glass.right(), y)));
                y += 4.0;
            }
            p.stroke_shape(&lines, Stroke::new(1.0, Color32::from_black_alpha(52)));
            let (w, h) = (glass.width(), glass.height());
            let mut sheen = BezPath::new();
            sheen.move_to(kpt(glass.min));
            sheen.line_to(kpt(glass.right_top()));
            sheen.quad_to(
                kpt(glass.min + Vec2::new(w * 0.6, h * 0.18)),
                kpt(glass.min + Vec2::new(0.0, h * 0.34)),
            );
            sheen.close_path();
            p.fill_shape(&sheen, Color32::from_white_alpha(14));
        });
        glass
    }

    /// The bar pointer, turned to `angle`, standing on a cap of radius `r`.
    fn bar_pointer(&self, p: &mut Painter<'_>, c: Pos2, r: f32, angle: f32, line: Color32) {
        let turn = Affine::translate((c.x as f64, c.y as f64)) * Affine::rotate(angle as f64);
        let k = r as f64;
        let body = pointer(k, 0);
        let drop = Affine::translate((k * 0.05, k * 0.10)) * turn;
        for (w, a) in [(0.16, 22), (0.09, 34), (0.0, 80)] {
            if w > 0.0 {
                p.stroke_shape(
                    &(drop * &body),
                    Stroke::new(r * w, Color32::from_black_alpha(a)),
                );
            } else {
                p.fill_shape(&(drop * &body), Color32::from_black_alpha(a));
            }
        }
        p.fill_shape(&(turn * &body), shade(self.bakelite, -0.2));
        // The bevel that faces the light is bright, the other dark. The light
        // is above and to the left.
        for side in [-1, 1] {
            let n = angle + side as f32 * PI * 0.5;
            let facing = (n + PI * 0.65).cos() * 0.5 + 0.5;
            let tone = mix(
                shade(self.bakelite, -0.75),
                mix(self.bakelite, Color32::WHITE, 0.3),
                facing,
            );
            p.fill_shape(&(turn * pointer(k, side)), alpha(tone, 0.8));
        }
        let top = turn * pointer_top(k);
        p.fill_shape(&top, shade(self.bakelite, 0.03));
        p.stroke_shape(
            &top,
            Stroke::new((r * 0.012).max(0.5), Color32::from_rgb(0x5C, 0x5D, 0x50)),
        );
        let d = angled(angle);
        let w = (r * 0.075).max(1.6);
        p.line_round([c + d * r * 0.12, c + d * r * 0.85], Stroke::new(w, line));
        if r > 24.0 {
            let up = Vec2::new(0.0, -w * 0.2);
            p.line_round(
                [c + d * r * 0.12 + up, c + d * r * 0.85 + up],
                Stroke::new(w * 0.3, Color32::from_white_alpha(140)),
            );
        }
        // The grub screw behind the shaft.
        let s = c - d * r * 0.32;
        steel_disc(p, s, r * 0.09);
        if r > 14.0 {
            let q = angled(0.5) * r * 0.06;
            p.line_segment([s - q, s + q], Stroke::new(r * 0.03, SLOT));
        }
    }
}

impl Skin for FieldRadioSkin {
    fn name(&self) -> &'static str {
        "field radio"
    }

    fn glow(&self) -> f32 {
        self.glow_strength * 1.3
    }

    fn centred_titles(&self) -> bool {
        true
    }

    fn screen_accent(&self, _pal: &Palette) -> Color32 {
        self.phosphor
    }

    fn screen_curve(&self, _pal: &Palette) -> Color32 {
        mix(self.phosphor, Color32::WHITE, 0.45)
    }

    fn meter_stops(&self, _pal: &Palette) -> Option<[(f32, Color32); 3]> {
        Some([(0.0, self.lume), (0.78, self.lume), (0.82, self.signal)])
    }

    fn label_color(&self, on: bool, hovered: bool, _accent: Color32, pal: &Palette) -> Color32 {
        if on || hovered {
            pal.text
        } else {
            mix(pal.text_dim, pal.text, 0.5)
        }
    }

    fn segment_label_color(
        &self,
        on: bool,
        hovered: bool,
        accent: Color32,
        pal: &Palette,
    ) -> Color32 {
        if on {
            SLOT
        } else {
            self.label_color(on, hovered, accent, pal)
        }
    }

    fn tinted_label_color(
        &self,
        on: bool,
        hovered: bool,
        accent: Color32,
        pal: &Palette,
    ) -> Color32 {
        if on {
            mix(accent, pal.text, 0.35)
        } else {
            self.label_color(on, hovered, accent, pal)
        }
    }

    /// The title, cream on a black plate held by two rivets.
    fn heading(
        &self,
        p: &mut Painter<'_>,
        rect: Rect,
        title: &str,
        style: &TextStyle,
        pal: &Palette,
    ) -> Option<Rect> {
        let title = title.to_uppercase();
        let size = p.text_size(&title, style);
        let c = rect.center();
        let h = (style.size + 11.0).round();
        // Rivets, where the row has room for them.
        let rivets = size.x + 42.0 <= rect.width();
        let w = size.x + if rivets { 42.0 } else { 16.0 };
        let plate = Rect::from_center_size(c, Vec2::new(w, h));
        p.soft_rect(
            plate.translate(Vec2::new(1.0, 2.5)),
            3.0,
            self.shadow(pal, 0.8),
            3.0,
        );
        p.rect_filled(plate, 3.0, PLATE);
        p.rect_stroke(
            plate.shrink(2.3),
            1.8,
            Stroke::new(0.9, alpha(self.lume, 0.6)),
        );
        if rivets {
            for x in [plate.left() + 10.5, plate.right() - 10.5] {
                steel_disc(p, Pos2::new(x, c.y), 2.5);
            }
        }
        p.text(c, Align2::CENTER_CENTER, &title, &style.color(self.lume));
        Some(plate)
    }

    fn surface(&self, p: &mut Painter<'_>, s: &SurfaceLook, pal: &Palette) {
        let rect = s.rect;
        match s.kind {
            SurfaceKind::Chassis => {
                let r = corner(rect, s.radius, 20.0);
                p.soft_rect(
                    rect.translate(Vec2::new(0.0, 8.0)),
                    r,
                    self.shadow(pal, 0.7),
                    22.0,
                );
                p.rrect_gradient(rect, r, shade(pal.chassis, 0.18), shade(pal.chassis, -0.17));
                if self.hammertone
                    && let Some(tile) = hammertone()
                {
                    let brush = tile.brush(peniko::Extend::Repeat);
                    p.scene().fill(
                        Fill::NonZero,
                        Affine::IDENTITY,
                        &brush,
                        Some(
                            Affine::translate((rect.left() as f64, rect.top() as f64))
                                * Affine::scale(0.5),
                        ),
                        &rounded(rect, r),
                    );
                }
                p.rect_stroke(
                    rect.shrink(1.5),
                    (r - 1.5).max(0.0),
                    Stroke::new(1.8, alpha(pal.chassis_rim, 0.7)),
                );
                p.rect_stroke(
                    rect.shrink(4.0),
                    (r - 4.0).max(0.0),
                    Stroke::new(1.3, alpha(Color32::from_rgb(0x28, 0x2D, 0x18), 0.6)),
                );
                if self.wear {
                    p.clipped_rounded(rect, r, |p| {
                        let n = (rect.width() / 42.0) as i32;
                        for i in 0..n {
                            let k = i as f32;
                            let x = rect.left() + hash(k) * rect.width();
                            let y = if hash(k + 0.37) < 0.5 {
                                rect.top() + 1.0
                            } else {
                                rect.bottom() - 3.2
                            };
                            let chip = Rect::from_min_size(
                                Pos2::new(x, y),
                                Vec2::new(4.0 + hash(k + 0.71) * 30.0, 2.2),
                            );
                            p.rect_filled(
                                chip,
                                1.1,
                                Color32::from_rgba_unmultiplied(0xC9, 0xC7, 0xB4, 150),
                            );
                        }
                    });
                }
            }
            SurfaceKind::Module => {
                let r = corner(rect, s.radius, 8.0);
                let base = match s.tint {
                    Some(t) => mix(pal.module, t, 0.18),
                    None => pal.module,
                };
                p.rrect_gradient(rect, r, shade(base, 0.08), shade(base, -0.12));
                p.rect_stroke(
                    rect.shrink(1.0),
                    (r - 1.0).max(0.0),
                    Stroke::new(2.0, Color32::from_rgb(0x23, 0x27, 0x0F)),
                );
                p.rect_stroke(
                    rect.shrink(2.7),
                    (r - 2.7).max(0.0),
                    Stroke::new(1.0, alpha(pal.highlight, 0.75)),
                );
                if self.screws
                    && !is_round(rect, s.radius)
                    && rect.width() > 126.0
                    && rect.height() > 80.0
                {
                    let i = 10.5;
                    for (k, c) in [
                        Pos2::new(rect.left() + i, rect.top() + i),
                        Pos2::new(rect.right() - i, rect.top() + i),
                        Pos2::new(rect.left() + i, rect.bottom() - i),
                        Pos2::new(rect.right() - i, rect.bottom() - i),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let turn = hash(rect.left() * 0.013 + rect.top() * 0.031 + k as f32) * PI;
                        self.screw(p, c, 4.7, turn, pal);
                    }
                }
            }
            SurfaceKind::Screen => {
                self.screen(p, rect, s.radius, pal);
            }
            SurfaceKind::Well => {
                let r = corner(rect, s.radius, 5.0);
                p.rect_filled(rect, r, pal.well);
                p.inner_shadow(rect, r, 0.8);
                p.rect_stroke(
                    rect.shrink(0.5),
                    (r - 0.5).max(0.0),
                    Stroke::new(0.9, alpha(EDGE, 0.8)),
                );
            }
        }
    }

    fn knob(&self, p: &mut Painter<'_>, k: &KnobLook, pal: &Palette) {
        let (c, enabled) = (k.center, k.state.enabled);
        // The skirt fills the room the widget keeps for a ring, if any.
        let ringed = k.arc || k.end_dots || k.led_ring || k.ticks > 1;
        let d = k.radius
            + if ringed {
                (k.radius * 0.16).clamp(4.0, 9.0)
            } else {
                0.0
            };
        let r = d / 1.33;
        let hot = enabled && (k.state.hovered || k.state.active);

        p.soft_circle(
            c + Vec2::new(r * 0.03, r * 0.12),
            d,
            self.shadow(pal, 0.85),
            (r * 0.22).max(3.0),
        );
        if hot {
            p.circle_filled(c, d, self.signal);
        } else {
            steel_disc(p, c, d);
        }
        let rim = (d * if hot { 0.03 } else { 0.022 }).max(if hot { 1.6 } else { 1.0 });
        p.circle_filled(c, d - rim, PLATE);

        // The luminous scale on the skirt.
        let majors = if k.ticks > 1 {
            (k.ticks - 1) as usize
        } else if d > 50.0 {
            10
        } else {
            4
        };
        let minors = if majors > 12 {
            2
        } else if d < 17.0 {
            3
        } else {
            5
        };
        let n = majors * minors;
        let shows_value = k.arc || k.led_ring;
        let (lo, hi) = (k.origin.min(k.value), k.origin.max(k.value));
        let face = d - rim;
        for i in 0..=n {
            let t = i as f32 / n as f32;
            let major = i % minors == 0;
            let on = enabled && shows_value && t >= lo - 1e-3 && t <= hi + 1e-3;
            let v = angled(k.angle(t));
            let (r0, r1) = (
                r + (face - r) * if major { 0.42 } else { 0.62 },
                r + (face - r) * 0.9,
            );
            let ink = if on {
                k.accent
            } else {
                alpha(
                    self.lume,
                    if !enabled {
                        0.35
                    } else if major {
                        1.0
                    } else {
                        0.65
                    },
                )
            };
            let w = if major {
                (d * 0.022).clamp(1.3, 3.0)
            } else {
                (d * 0.013).clamp(0.8, 1.7)
            };
            if on && k.led_ring && self.glow_strength > 0.0 {
                p.line_segment(
                    [c + v * r0, c + v * r1],
                    Stroke::new(w * 3.0, alpha(k.accent, 0.25 * self.glow_strength)),
                );
            }
            p.line_segment([c + v * r0, c + v * r1], Stroke::new(w, ink));
        }

        // The bakelite cap: a knurled edge around a smooth, domed top.
        for (dy, blur, a) in [(0.13, 0.28, 0.9), (0.05, 0.12, 0.7)] {
            p.soft_circle(
                c + Vec2::new(r * 0.05, r * dy),
                r,
                self.shadow(pal, a),
                (r * blur).max(1.5),
            );
        }
        let light = c + Vec2::new(-r * 0.24, -r * 0.4);
        let dome = match k.style {
            KnobStyle::Silver => [
                (0.0, Color32::from_rgb(0xE4, 0xE3, 0xDA)),
                (0.5, Color32::from_rgb(0x97, 0x97, 0x8C)),
                (1.0, Color32::from_rgb(0x4A, 0x4A, 0x42)),
            ],
            KnobStyle::Brass => [
                (0.0, Color32::from_rgb(0xD9, 0xBE, 0x7A)),
                (0.5, Color32::from_rgb(0x8E, 0x72, 0x37)),
                (1.0, Color32::from_rgb(0x3E, 0x2F, 0x13)),
            ],
            _ => [
                (0.0, mix(self.bakelite, Color32::WHITE, 0.2)),
                (0.5, shade(self.bakelite, -0.1)),
                (1.0, shade(self.bakelite, -0.75)),
            ],
        };
        let body = [
            (0.0, mix(self.bakelite, Color32::WHITE, 0.2)),
            (0.5, shade(self.bakelite, -0.1)),
            (1.0, shade(self.bakelite, -0.75)),
        ];
        radial(p, &circle(c, r), light, r * 1.6, &body);
        let angle = k.angle(k.value);
        let ribs = if r < 14.0 { 20 } else { 30 };
        for i in 0..ribs {
            let b = angle + (i as f32 + 0.5) / ribs as f32 * TAU;
            let l = (0.5 + 0.5 * (b + 0.694 * PI).cos()).powi(2);
            let v = angled(b);
            p.line_round(
                [c + v * r * 0.905, c + v * r * 0.975],
                Stroke::new(
                    r * 0.05,
                    mix(
                        shade(self.bakelite, -0.75),
                        mix(self.bakelite, Color32::WHITE, 0.45),
                        l,
                    ),
                ),
            );
        }
        radial(p, &circle(c, r * 0.86), light, r * 1.45, &dome);
        p.circle_stroke(
            c,
            r * 0.86,
            Stroke::new(
                (r * 0.012).max(0.6),
                Color32::from_rgba_unmultiplied(0x7B, 0x7C, 0x6D, 150),
            ),
        );
        let line = if enabled {
            self.lume
        } else {
            Color32::from_rgb(0x8D, 0x87, 0x6F)
        };
        self.bar_pointer(p, c, r, angle, line);

        // Modulation rides just outside the bezel.
        if k.mod_range.is_some() || k.mod_live.is_some() {
            let w = (k.radius * 0.06).clamp(1.8, 3.0);
            let mr = if ringed {
                d + w * 0.5 + 1.0
            } else {
                basic::knob_mod_radius(k.radius)
            };
            if let Some((a, b)) = k.mod_range {
                let (a, b) = (a.clamp(0.0, 1.0), b.clamp(0.0, 1.0));
                if (a - b).abs() > 0.002 {
                    p.arc(
                        c,
                        mr,
                        k.angle(a.min(b)),
                        k.angle(a.max(b)),
                        Stroke::new(w, alpha(k.mod_color, 0.9)),
                    );
                }
            }
            if let Some(v) = k.mod_live {
                let q = c + angled(k.angle(v)) * mr;
                if self.glow_strength > 0.0 {
                    p.soft_circle(
                        q,
                        w * 1.6,
                        alpha(k.mod_color, 0.5 * self.glow_strength),
                        w * 2.5,
                    );
                }
                p.circle_filled(q, w * 0.95, mix(k.mod_color, Color32::WHITE, 0.55));
            }
        }
    }

    /// A black window in a steel rim; the pointer's tip shows past it.
    fn knob_window(&self, p: &mut Painter<'_>, center: Pos2, radius: f32, _pal: &Palette) {
        let r = radius * 0.7;
        p.soft_circle(center, r, Color32::from_black_alpha(150), r * 0.2);
        steel_disc(p, center, r);
        p.circle_filled(center, r - 1.2, PLATE);
    }

    fn fader(&self, p: &mut Painter<'_>, f: &FaderLook, pal: &Palette) {
        let vertical = f.orientation == Orientation::Vertical;
        let rect = f.rect;
        let (t0, t1) = f.travel();
        // `along` runs with the travel, `n` across it.
        let (along, n) = if vertical {
            (Vec2::Y, Vec2::X)
        } else {
            (Vec2::X, Vec2::Y)
        };
        let size = |across: f32, length: f32| n * across + along * length;
        let cross = if vertical {
            rect.width()
        } else {
            rect.height()
        };
        let length = if vertical {
            rect.height()
        } else {
            rect.width()
        };
        let c = rect.center();

        let plate_w = cross.min(60.0);
        let plate = Rect::from_center_size(c, size(plate_w, length));
        let pr = 4.0_f32.min(plate_w * 0.2);
        p.rect_filled(plate, pr, PLATE);
        p.rect_stroke(
            plate.shrink(1.3),
            (pr - 1.0).max(0.0),
            Stroke::new(0.9, Color32::from_rgb(0x6B, 0x70, 0x50)),
        );

        let slot_w = (plate_w * 0.13).clamp(3.0, 8.0);
        let value = f.value.clamp(0.0, 1.0);
        let enabled = f.state.enabled;
        // A scale either side of the slot, lit up to the value.
        let (inner, outer) = (slot_w * 0.5 + plate_w * 0.08, plate_w * 0.5 - 4.0);
        let travel = (t1 - t0).length();
        if outer - inner > 2.0 {
            let steps = if travel > 170.0 {
                20
            } else if travel > 80.0 {
                10
            } else {
                4
            };
            let every = if steps == 4 { 2 } else { 5 };
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let major = i % every == 0;
                let q = t0 + (t1 - t0) * t;
                let far = inner + (outer - inner) * if major { 1.0 } else { 0.55 };
                let ink = if enabled && t <= value + 1e-3 {
                    f.accent
                } else {
                    alpha(self.lume, if enabled { 1.0 } else { 0.4 })
                };
                let ink = alpha(ink, if major { 1.0 } else { 0.7 });
                for s in [-1.0, 1.0] {
                    p.line_segment(
                        [q + n * inner * s, q + n * far * s],
                        Stroke::new(if major { 1.7 } else { 0.9 }, ink),
                    );
                }
            }
        }
        let slot = Rect::from_center_size(c, size(slot_w, travel + slot_w));
        p.rect_filled(slot, slot_w * 0.5, Color32::BLACK);
        let lip = n * (slot_w * 0.5 + 0.4);
        p.line_segment(
            [t0 + lip, t1 + lip],
            Stroke::new(0.8, Color32::from_rgb(0x5A, 0x5C, 0x46)),
        );
        if let Some(level) = f.meter {
            let lv = t0 + (t1 - t0) * level.clamp(0.0, 1.0);
            p.glow_line(t0, lv, slot_w * 0.45, self.lume, self.glow_strength);
        }

        // The ribbed bakelite cap with its painted stripe.
        let tc = f.thumb_center();
        let tw = (plate_w * 0.8).max(cross.min(16.0));
        let tl = (tw * 0.75).clamp(12.0, 32.0).min(length * 0.3).max(10.0);
        let thumb = Rect::from_center_size(tc, size(tw, tl));
        p.soft_rect(
            thumb.translate(Vec2::new(1.0, 4.0)),
            4.0,
            self.shadow(pal, 1.0),
            6.0,
        );
        self.cap(p, thumb, 3.0_f32.min(tl * 0.2), 0.9);
        let ribs = ((tl * 0.5 - 3.5) / 2.9) as i32;
        for i in 0..ribs {
            for s in [-1.0, 1.0] {
                let m = tc + along * s * (4.6 + i as f32 * 2.9);
                let a = n * (tw * 0.5 - 2.5);
                let tone = if s < 0.0 { 0x6B } else { 0x45 };
                p.line_segment(
                    [m - a, m + a],
                    Stroke::new(1.0, Color32::from_rgb(tone, tone + 1, tone - 13)),
                );
            }
        }
        let hot = enabled && (f.state.hovered || f.state.active);
        // Cream paint, or the control's own colour if it has one.
        let stripe = if hot || f.accent != pal.accent {
            f.accent
        } else {
            self.lume
        };
        p.rect_filled(
            Rect::from_center_size(tc, size(tw, (tl * 0.14).clamp(2.0, 4.5))),
            0.8,
            if enabled { stripe } else { pal.text_dim },
        );
    }

    fn button(&self, p: &mut Painter<'_>, b: &ButtonLook, pal: &Palette) -> Color32 {
        let rect = b.rect;
        let enabled = b.state.enabled;
        let lit = b.on && enabled;
        let down = b.state.active || b.on;
        let glow = self.glow_strength;
        let caption = if !enabled {
            alpha(self.lume, 0.4)
        } else if b.state.hovered || lit {
            mix(self.lume, Color32::WHITE, 0.35)
        } else {
            self.lume
        };
        match b.shape {
            ButtonShape::Ghost => {
                if b.state.hovered {
                    p.rect_filled(rect, 4.0, Color32::from_white_alpha(14));
                }
                if lit {
                    return mix(b.accent, pal.text, 0.2);
                }
            }
            ButtonShape::Round => {
                let c = rect.center();
                let r = rect.width().min(rect.height()) * 0.5;
                p.soft_circle(
                    c + Vec2::new(0.0, r * 0.12),
                    r,
                    self.shadow(pal, 0.8),
                    r * 0.35,
                );
                steel_disc(p, c, r);
                p.circle_filled(c, r * 0.9, SOCKET);
                if lit {
                    if glow > 0.0 {
                        p.soft_circle(c, r, alpha(b.accent, 0.35 * glow), r * 0.7);
                    }
                    p.circle_filled(c, r * 0.9, b.accent);
                    p.circle_filled(c, r * 0.8, SOCKET);
                }
                let cap = r * if down { 0.74 } else { 0.77 };
                radial(
                    p,
                    &circle(c, cap),
                    c + Vec2::new(-r * 0.2, -r * 0.35),
                    r * 1.25,
                    &[
                        (0.0, mix(self.bakelite, Color32::WHITE, 0.18)),
                        (0.5, self.bakelite),
                        (1.0, shade(self.bakelite, -0.65)),
                    ],
                );
                if lit {
                    return mix(b.accent, Color32::WHITE, 0.25);
                }
            }
            ButtonShape::Pill => {
                let r = corner(rect, 5.0, rect.height() * 0.25);
                self.socket(p, rect, r);
                let mut cap = rect.shrink(2.5);
                if down {
                    cap.min.y += 1.5;
                }
                self.cap(p, cap, (r - 2.0).max(1.5), if down { 0.4 } else { 0.9 });
                // The pilot lamp along the top.
                let w = (cap.width() * 0.4).min(40.0);
                let bar = Rect::from_min_size(
                    Pos2::new(cap.center().x - w * 0.5, cap.top() + 1.9),
                    Vec2::new(w, (cap.height() * 0.09).clamp(1.8, 3.6)),
                );
                if lit && glow > 0.0 {
                    p.soft_rect(bar.expand(1.5), 3.0, alpha(b.accent, 0.8 * glow), 7.0);
                }
                p.rect_filled(
                    bar,
                    bar.height() * 0.5,
                    if lit {
                        b.accent
                    } else {
                        shade(b.accent, -0.72)
                    },
                );
            }
        }
        caption
    }

    fn display(&self, p: &mut Painter<'_>, d: &DisplayLook, pal: &Palette) {
        let glass = self.screen(p, d.rect, d.radius, pal);
        if !d.lit {
            p.rect_filled(glass, 4.0, Color32::from_black_alpha(90));
        } else if self.glow_strength > 0.0 {
            p.clipped(glass, |p| {
                p.soft_rect(
                    glass.shrink2(Vec2::new(glass.width() * 0.2, glass.height() * 0.3)),
                    4.0,
                    alpha(d.tint, 0.10 * self.glow_strength),
                    glass.height() * 0.5,
                )
            });
        }
        if d.state.hovered || d.state.active {
            p.rect_stroke(glass, 4.0, Stroke::new(1.0, alpha(d.tint, 0.4)));
        }
    }

    /// A column of round lamps.
    fn meter(&self, p: &mut Painter<'_>, m: &MeterLook, _pal: &Palette) {
        let vertical = m.orientation == Orientation::Vertical;
        let r = m.rect;
        let (cross, length) = if vertical {
            (r.width(), r.height())
        } else {
            (r.height(), r.width())
        };
        self.socket(p, r, 3.0_f32.min(cross * 0.3));
        let pad = (cross * 0.16).clamp(1.2, 3.5);
        let (cross, length) = (cross - pad * 2.0, length - pad * 2.0);
        if cross <= 0.0 || length <= 0.0 {
            return;
        }
        // Lamps as deep as they are wide, up to a point: wide columns get
        // lozenges. Round ones overlap no matter how many are asked for.
        let lamp = cross.min(8.5);
        let most = (length / (lamp * 1.15)).max(3.0) as usize;
        let n = m.segments.map_or(most, |s| (s as usize).clamp(3, most));
        let pitch = length / n as f32;
        let level = m.level.clamp(0.0, 1.0);
        let peak = m
            .peak
            .map(|v| ((v.clamp(0.0, 1.0) * n as f32) as usize).min(n - 1));
        for i in 0..n {
            // `t` along the scale, from the end the meter fills from.
            let t = (i as f32 + 0.5) / n as f32;
            let on = t < level || (peak == Some(i) && m.peak.unwrap_or(0.0) > 0.0);
            let tint = gradient_stops(&m.stops, t);
            let q = match (vertical, m.inverted) {
                (true, false) => {
                    Pos2::new(r.center().x, r.bottom() - pad - (i as f32 + 0.5) * pitch)
                }
                (true, true) => Pos2::new(r.center().x, r.top() + pad + (i as f32 + 0.5) * pitch),
                (false, false) => {
                    Pos2::new(r.left() + pad + (i as f32 + 0.5) * pitch, r.center().y)
                }
                (false, true) => {
                    Pos2::new(r.right() - pad - (i as f32 + 0.5) * pitch, r.center().y)
                }
            };
            let depth = lamp.min(pitch * 0.86);
            let size = if vertical {
                Vec2::new(cross, depth)
            } else {
                Vec2::new(depth, cross)
            };
            let glass = Rect::from_center_size(q, size);
            let gr = depth * 0.5;
            if on {
                if self.glow_strength > 0.0 {
                    p.soft_rect(
                        glass.expand(1.0),
                        gr + 1.0,
                        alpha(tint, 0.4 * self.glow_strength),
                        depth * 0.7,
                    );
                }
                p.rect_filled(glass, gr, tint);
                if depth > 3.5 {
                    p.circle_filled(
                        q + Vec2::new(-depth * 0.12, -depth * 0.14),
                        depth * 0.17,
                        Color32::from_white_alpha(200),
                    );
                }
            } else {
                p.rect_filled(glass, gr, mix(SOCKET, tint, 0.12));
            }
        }
    }

    /// Cross hairs in a ring.
    fn handle(&self, p: &mut Painter<'_>, h: &HandleLook, _pal: &Palette) {
        let hot = h.state.hovered || h.state.active || h.selected;
        let r = h.radius * if h.state.active { 1.12 } else { 1.0 };
        let c = h.center;
        if hot {
            p.circle_filled(c, r * 1.6, alpha(h.color, 0.25));
        }
        p.circle_filled(c, r, Color32::from_rgb(0x08, 0x17, 0x0D));
        p.circle_stroke(c, r, Stroke::new((r * 0.22).clamp(1.2, 2.0), h.color));
        let arm = r * 1.5;
        let hair = Stroke::new((r * 0.16).clamp(0.9, 1.4), h.color);
        // The middle stays open: some handles carry a number.
        for d in [Vec2::X, Vec2::Y] {
            p.line_segment([c + d * r * 0.6, c + d * arm], hair);
            p.line_segment([c - d * r * 0.6, c - d * arm], hair);
        }
    }

    fn pad(&self, p: &mut Painter<'_>, d: &PadLook, _pal: &Palette) {
        let rect = d.rect;
        let small = rect.width().min(rect.height());
        let r = d.radius.min(6.0).min(small * 0.25);
        let level = if d.on { d.level.clamp(0.0, 1.0) } else { 0.0 };
        let glow = self.glow_strength;
        match d.kind {
            PadKind::Cell => {
                if d.on {
                    let c = mix(self.bakelite, d.accent, 0.45 + 0.55 * level);
                    if glow > 0.0 {
                        p.soft_rect(rect, r, alpha(c, 0.35 * glow), 5.0);
                    }
                    p.rrect_gradient(rect, r, shade(c, 0.12), shade(c, -0.12));
                } else {
                    p.rect_filled(rect, r, SOCKET);
                    let face = rect.shrink(1.0);
                    self.bakelite_rect(p, face, (r - 1.0).max(1.0));
                }
                p.rect_filled(
                    Rect::from_min_size(
                        rect.min + Vec2::new(r * 0.6 + 1.0, 1.2),
                        Vec2::new(rect.width() - r * 1.2 - 2.0, 1.0),
                    ),
                    0.5,
                    Color32::from_white_alpha(if d.on || d.state.hovered { 80 } else { 28 }),
                );
            }
            PadKind::Chip | PadKind::Pad => {
                self.socket(p, rect, r + 1.0);
                let mut cap = rect.shrink(2.3);
                if d.state.active {
                    cap.min.y += 1.0;
                }
                let lit = d.on && d.kind == PadKind::Pad;
                if lit {
                    if glow > 0.0 {
                        p.soft_rect(rect, r, alpha(d.accent, 0.6 * level * glow), 12.0);
                    }
                    let c = mix(self.bakelite, d.accent, 0.35 + 0.65 * level);
                    p.rrect_gradient(cap, r, shade(c, 0.08), shade(c, -0.08));
                } else {
                    self.cap(p, cap, r.max(1.5), if d.state.hovered { 1.0 } else { 0.7 });
                }
                if d.kind == PadKind::Chip {
                    let w = cap.width() * 0.45;
                    let bar = Rect::from_min_size(
                        Pos2::new(cap.center().x - w * 0.5, cap.top() + 2.2),
                        Vec2::new(w, 1.9),
                    );
                    if d.on && glow > 0.0 {
                        p.soft_rect(bar.expand(1.5), 2.0, alpha(d.accent, 0.8 * glow), 5.0);
                    }
                    p.rect_filled(
                        bar,
                        0.9,
                        if d.on {
                            d.accent
                        } else {
                            shade(d.accent, -0.72)
                        },
                    );
                } else if small > 34.0 {
                    // A grille of holes at the upper left.
                    let pitch = (small * 0.16).clamp(6.0, 11.0);
                    let cols = (((cap.width() - pitch) / pitch) as i32).min(5);
                    let rows = (((cap.height() - pitch * 1.6) / pitch) as i32).min(3);
                    let ink = if lit {
                        Color32::from_white_alpha(76)
                    } else {
                        Color32::from_black_alpha(140)
                    };
                    for x in 0..cols {
                        for y in 0..rows {
                            let q = cap.min
                                + Vec2::new(pitch * (1.2 + x as f32), pitch * (1.2 + y as f32));
                            p.circle_filled(q, pitch * 0.2, ink);
                        }
                    }
                }
            }
        }
    }

    fn key(&self, p: &mut Painter<'_>, k: &KeyLook, pal: &Palette) {
        let rect = k.rect;
        let tint = k.highlight.unwrap_or(pal.accent);
        let (w, h) = (rect.width(), rect.height());
        if k.black {
            p.soft_rect(
                rect.translate(Vec2::new(2.0, 2.5)),
                3.0,
                self.shadow(pal, 0.85),
                3.0,
            );
            let r = 3.0_f32.min(w * 0.2);
            p.rect_filled(rect, r, Color32::from_rgb(0x0B, 0x0C, 0x07));
            let side = (w * 0.1).clamp(1.0, 3.0);
            let lip = if k.pressed { h * 0.05 } else { h * 0.1 };
            let face = Rect::from_min_max(
                rect.min + Vec2::new(side, 0.0),
                Pos2::new(rect.right() - side, rect.bottom() - lip),
            );
            self.bakelite_rect(p, face, r);
            if k.state.hovered && !k.pressed {
                p.rect_filled(face, r, Color32::from_white_alpha(14));
            }
            let on = k.pressed || k.highlight.is_some();
            // A piano roll's keys lie on their sides, too shallow for a stripe.
            if w > h {
                return;
            }
            let y = face.bottom() - (h * 0.06).max(2.5);
            p.rect_filled(
                Rect::from_min_max(
                    Pos2::new(face.left(), y - (h * 0.014).clamp(0.9, 1.5)),
                    Pos2::new(face.right(), y + (h * 0.014).clamp(0.9, 1.5)),
                ),
                0.8,
                if on { tint } else { alpha(self.lume, 0.7) },
            );
        } else {
            let face = Rect::from_min_max(
                rect.min + Vec2::new(0.6, 0.0),
                Pos2::new(
                    rect.right() - 0.6,
                    rect.bottom() - if k.pressed { 0.0 } else { 1.0 },
                ),
            );
            let r = 4.0_f32.min(w * 0.2);
            if k.pressed {
                p.rrect_gradient(face, r, shade(tint, -0.12), tint);
            } else {
                let lume = match k.highlight {
                    Some(c) => mix(self.lume, c, 0.35),
                    None if k.state.hovered => mix(self.lume, Color32::WHITE, 0.3),
                    None => self.lume,
                };
                linear(
                    p,
                    &rounded(face, r),
                    face.center_top(),
                    face.center_bottom(),
                    &[
                        (0.0, shade(lume, -0.22)),
                        (0.1, shade(lume, 0.2)),
                        (0.85, shade(lume, -0.04)),
                        (1.0, shade(lume, -0.36)),
                    ],
                );
            }
            p.line_segment(
                [
                    face.min + Vec2::new(0.9, 2.0),
                    Pos2::new(face.left() + 0.9, face.bottom() - r),
                ],
                Stroke::new(1.0, Color32::from_white_alpha(150)),
            );
            if w > 9.0 && h > w {
                let y = face.bottom() - (h * 0.05).clamp(4.0, 7.0);
                p.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(face.left() + w * 0.2, y - 1.1),
                        Pos2::new(face.right() - w * 0.2, y + 1.1),
                    ),
                    1.1,
                    alpha(SLOT, 0.5),
                );
            }
        }
    }

    /// Hazard stripes.
    fn keybed(&self, p: &mut Painter<'_>, strip: Rect, _pal: &Palette) {
        let h = strip.height();
        p.rect_filled(strip, 0.0, SOCKET);
        p.clipped(strip, |p| {
            let mut x = strip.left() - h;
            while x < strip.right() {
                p.polygon(
                    &[
                        Pos2::new(x, strip.bottom()),
                        Pos2::new(x + h, strip.top()),
                        Pos2::new(x + h + 11.0, strip.top()),
                        Pos2::new(x + 11.0, strip.bottom()),
                    ],
                    self.signal,
                );
                x += 22.0;
            }
        });
    }

    fn list_bar(&self, p: &mut Painter<'_>, b: &ListBarLook, _pal: &Palette) {
        let bar = b.bar;
        let r = 2.0_f32.min(bar.height() * 0.5);
        let dim = if b.read_only { 0.45 } else { 1.0 };
        p.rect_filled(bar, r, SOCKET);
        let x = bar.left() + bar.width() * b.value.clamp(0.0, 1.0);
        p.rect_filled(
            Rect::from_min_max(bar.min, Pos2::new(x, bar.bottom())),
            r,
            alpha(b.accent, 0.9 * dim),
        );
        p.rect_stroke(bar, r, Stroke::new(0.9, alpha(EDGE, 0.7)));
        let dx = bar.left() + bar.width() * b.default;
        p.line_segment(
            [
                Pos2::new(dx, bar.top() - 1.5),
                Pos2::new(dx, bar.bottom() + 1.5),
            ],
            Stroke::new(1.2, alpha(self.lume, 0.9 * dim)),
        );
    }

    fn segmented(&self, p: &mut Painter<'_>, s: &SegmentedLook, _pal: &Palette) {
        let r = corner(s.rect, 5.0, s.rect.height() * 0.25);
        self.socket(p, s.rect, r);
        let n = s.segments.max(1);
        let inner = s.rect.shrink(3.0);
        let w = inner.width() / n as f32;
        for i in 0..n {
            let mut cap = Rect::from_min_size(
                Pos2::new(inner.left() + w * i as f32, inner.top()),
                Vec2::new(w, inner.height()),
            )
            .shrink2(Vec2::new(0.8, 0.0));
            if s.selected.x_range().contains(cap.center().x) {
                cap.min.y += 1.2;
                p.rrect_gradient(cap, 2.0, self.lume, shade(self.lume, -0.06));
                p.rect_filled(
                    Rect::from_min_size(
                        cap.min + Vec2::splat(1.0),
                        Vec2::new(cap.width() - 2.0, 1.2),
                    ),
                    0.6,
                    Color32::from_white_alpha(170),
                );
            } else {
                self.cap(p, cap, 2.0, 0.7);
            }
        }
    }

    fn rail(&self, p: &mut Painter<'_>, r: &RailLook<'_>, _pal: &Palette) {
        if r.path.len() >= 2 {
            p.line_rounded(r.path, Stroke::new(8.0, EDGE));
            p.line_rounded(r.path, Stroke::new(6.4, SOCKET));
        }
        for (i, s) in r.stops.iter().enumerate() {
            if i == r.selected {
                if self.glow_strength > 0.0 {
                    p.soft_circle(*s, 8.0, alpha(r.accent, 0.6 * self.glow_strength), 8.0);
                }
                steel_disc(p, *s, 7.0);
                self.lamp(p, *s, 5.0, r.accent, 1.0);
            } else {
                let hot = r.hovered == Some(i);
                steel_disc(p, *s, if hot { 5.4 } else { 4.6 });
                p.circle_filled(*s, 2.2, SLOT);
            }
        }
    }

    /// A bat handle through a hex nut.
    fn switch(&self, p: &mut Painter<'_>, s: &SwitchLook, pal: &Palette) {
        let rect = s.rect;
        let vertical = rect.height() > rect.width();
        let (along, n, cross, length) = if vertical {
            (-Vec2::Y, Vec2::X, rect.width(), rect.height())
        } else {
            (Vec2::X, Vec2::Y, rect.height(), rect.width())
        };
        let c = rect.center();
        let u = (cross / 44.0).min(length / 68.0);
        let pr = (5.0 * u).max(2.5);
        p.rect_filled(rect, pr, PLATE);
        p.rect_stroke(
            rect.shrink((1.5 * u).max(0.8)),
            pr * 0.7,
            Stroke::new(
                0.8,
                alpha(self.lume, if s.state.hovered { 0.9 } else { 0.5 }),
            ),
        );

        let mut nut = BezPath::new();
        for i in 0..6 {
            let q = kpt(c + angled(i as f32 * PI / 3.0) * 17.0 * u);
            if i == 0 {
                nut.move_to(q);
            } else {
                nut.line_to(q);
            }
        }
        nut.close_path();
        let up = Vec2::new(0.0, 17.0 * u);
        linear(p, &nut, c - up, c + up, &STEEL);
        p.stroke_shape(
            &nut,
            Stroke::new((u * 1.0).max(0.6), Color32::from_rgb(0x33, 0x34, 0x2A)),
        );
        let side = Vec2::new(11.0 * u, 0.0);
        linear(p, &circle(c, 11.0 * u), c - side, c + side, &STEEL_BAR);
        p.circle_filled(c, 8.0 * u, Color32::from_rgb(0x11, 0x12, 0x09));

        // The handle reaches further on a long plate.
        let reach = (length * 0.5 - 10.0 * u).max(12.0 * u);
        let tip = c + along * reach * (s.t.clamp(0.0, 1.0) * 2.0 - 1.0);
        let bat = |o: Vec2, grow: f32| {
            let (a, b) = ((3.8 + grow) * u, (7.0 + grow) * u);
            let mut path = BezPath::new();
            path.move_to(kpt(c + o - n * a));
            path.line_to(kpt(tip + o - n * b));
            path.line_to(kpt(tip + o + n * b));
            path.line_to(kpt(c + o + n * a));
            path.close_path();
            path
        };
        let drop = Vec2::new(3.0, 4.0) * u;
        p.fill_shape(&bat(drop, 0.5), Color32::from_black_alpha(110));
        p.soft_circle(tip + drop, 8.0 * u, self.shadow(pal, 0.9), 4.0 * u);
        linear(
            p,
            &bat(Vec2::ZERO, 0.0),
            c - n * 7.0 * u,
            c + n * 7.0 * u,
            &STEEL_BAR,
        );
        let ball = 7.6 * u;
        if s.on {
            if self.glow_strength > 0.0 {
                p.soft_circle(
                    tip,
                    ball * 1.2,
                    alpha(s.accent, 0.45 * self.glow_strength),
                    ball * 1.4,
                );
            }
            self.lamp(p, tip, ball, s.accent, 1.0);
        } else {
            linear(
                p,
                &circle(tip, ball),
                tip - n * ball,
                tip + n * ball,
                &STEEL_BAR,
            );
        }
        p.circle_stroke(
            tip,
            ball,
            Stroke::new((0.8 * u).max(0.5), Color32::from_rgb(0x33, 0x34, 0x2A)),
        );
    }

    fn led(&self, p: &mut Painter<'_>, l: &LedLook, _pal: &Palette) {
        let (c, r) = (l.center, l.radius);
        let level = l.level.clamp(0.0, 1.0);
        if level > 0.0 && self.glow_strength > 0.0 {
            p.soft_circle(
                c,
                r * 1.7,
                alpha(l.color, 0.6 * level * self.glow_strength),
                r * 1.4,
            );
        }
        steel_disc(p, c, r + (r * 0.3).clamp(1.2, 2.6));
        p.circle_filled(c, r + 0.4, SLOT);
        self.lamp(p, c, r, l.color, level);
        // The lens's ridges, and a glint.
        if r > 3.5 {
            let ridge = if level > 0.5 {
                Color32::from_white_alpha(80)
            } else {
                Color32::from_black_alpha(90)
            };
            for y in [-0.45, 0.0, 0.45] {
                let w = r * 0.68;
                p.line_segment(
                    [c + Vec2::new(-w, y * r), c + Vec2::new(w, y * r)],
                    Stroke::new(0.7, ridge),
                );
            }
        }
        p.soft_rect(
            Rect::from_center_size(
                c + Vec2::new(-r * 0.25, -r * 0.48),
                Vec2::new(r * 0.8, r * 0.4),
            ),
            r * 0.2,
            Color32::from_white_alpha((60.0 + 140.0 * level) as u8),
            1.0,
        );
    }

    fn vu_meter(&self, p: &mut Painter<'_>, v: &VuLook<'_>, pal: &Palette) {
        let rect = v.rect;
        let small = rect.width().min(rect.height());
        p.soft_rect(
            rect.translate(Vec2::new(0.0, 3.0)),
            9.0,
            self.shadow(pal, 0.85),
            7.0,
        );
        self.bakelite_rect(p, rect, 9.0);
        p.rect_stroke(
            rect.shrink(0.6),
            8.4,
            Stroke::new(1.0, Color32::from_rgb(0x7D, 0x7E, 0x70)),
        );
        let face = rect.shrink((small * 0.05).clamp(4.0, 8.0));
        p.rect_filled(face, 5.0, Color32::from_rgb(0x0D, 0x0E, 0x08));

        let (w, h) = (face.width(), face.height());
        let text = v.scale_font.size;
        // The arc leaves room above for its ticks and at the sides for the
        // end marks: a narrow face takes a shallower sweep, not a shorter
        // needle.
        let rad = h * 0.86;
        let half = ((w * 0.5 - 13.0) / rad).clamp(0.15, 0.667).asin();
        let pivot = Pos2::new(face.center().x, face.top() + h * 0.24 + rad);
        let ang = |t: f32| -0.5 * PI + (t - 0.5) * 2.0 * half;
        let long = (rad * 0.09).clamp(5.0, 13.0);
        let ink = self.lume;
        p.clipped_rounded(face, 5.0, |p| {
            p.arc(pivot, rad, ang(0.0), ang(1.0), Stroke::new(1.6, ink));
            p.arc(
                pivot,
                rad + long * 0.4,
                ang(v.zero),
                ang(1.0),
                Stroke::new(long * 0.8, self.signal),
            );
            let mut covered = f32::NEG_INFINITY;
            for pair in v.marks.windows(2) {
                let apart = (pair[1].0 - pair[0].0) * 2.0 * half * rad;
                let between: &[f32] = if apart > 16.0 {
                    &[0.2, 0.4, 0.6, 0.8]
                } else if apart > 7.0 {
                    &[0.5]
                } else {
                    &[]
                };
                for f in between {
                    let d = angled(ang(pair[0].0 + (pair[1].0 - pair[0].0) * f));
                    p.line_segment(
                        [pivot + d * rad, pivot + d * (rad + long * 0.55)],
                        Stroke::new(0.9, ink),
                    );
                }
            }
            for (t, l) in v.marks {
                let d = angled(ang(*t));
                p.line_segment(
                    [pivot + d * rad, pivot + d * (rad + long)],
                    Stroke::new(2.0, ink),
                );
                if !l.is_empty() {
                    let tone = if *t > v.zero + 1e-3 { self.signal } else { ink };
                    let at = pivot + d * (rad - text * 0.95);
                    let w = p.text_size(l, &v.scale_font.weight(700.0)).x;
                    // Crowded numbers give way to the ones before them.
                    if at.x - w * 0.5 < covered + 2.0 {
                        continue;
                    }
                    covered = at.x + w * 0.5;
                    p.text(
                        at,
                        Align2::CENTER_CENTER,
                        l,
                        &v.scale_font.weight(700.0).color(tone),
                    );
                }
            }
            p.text(
                Pos2::new(face.center().x, face.bottom() - h * 0.3),
                Align2::CENTER_CENTER,
                v.label,
                &v.label_font.color(ink),
            );
            let d = angled(ang(v.needle));
            let (a, b) = (pivot + d * rad * 0.2, pivot + d * (rad + long * 0.7));
            let under = Vec2::new(2.0, 3.0);
            p.line_segment(
                [a + under, b + under],
                Stroke::new(2.4, Color32::from_black_alpha(110)),
            );
            p.line_segment([a, b], Stroke::new(2.4, self.signal));
            p.line_segment(
                [pivot + d * rad * 0.72, b],
                Stroke::new(1.1, Color32::from_rgb(0xFF, 0xF4, 0xD8)),
            );
            // The hub over the needle's foot.
            let (hw, hh) = ((w * 0.16).min(44.0), (h * 0.15).min(26.0));
            let base = face.center_bottom();
            let mut hub = BezPath::new();
            hub.move_to(kpt(base - Vec2::new(hw, 0.0)));
            hub.quad_to(
                kpt(base + Vec2::new(-hw * 0.8, -hh)),
                kpt(base - Vec2::new(0.0, hh)),
            );
            hub.quad_to(
                kpt(base + Vec2::new(hw * 0.8, -hh)),
                kpt(base + Vec2::new(hw, 0.0)),
            );
            hub.close_path();
            linear(p, &hub, base - Vec2::new(0.0, hh), base, &self.moulded());
            self.screw(
                p,
                base - Vec2::new(0.0, hh * 0.45),
                (hh * 0.24).max(2.5),
                1.0,
                pal,
            );
            // A pane of light across the glass.
            let mut sheen = BezPath::new();
            sheen.move_to(kpt(face.min));
            sheen.line_to(kpt(face.min + Vec2::new(w * 0.62, 0.0)));
            sheen.line_to(kpt(face.min + Vec2::new(w * 0.36, h * 0.6)));
            sheen.line_to(kpt(face.min + Vec2::new(0.0, h * 0.6)));
            sheen.close_path();
            p.fill_shape(&sheen, Color32::from_white_alpha(14));
        });
        if w > 170.0 && h > 90.0 {
            for (x, a) in [(face.left() + 11.0, 0.5), (face.right() - 11.0, 1.7)] {
                self.screw(p, Pos2::new(x, face.bottom() - 11.0), 4.5, a, pal);
            }
        }
        if v.peak {
            self.led(
                p,
                &LedLook {
                    center: Pos2::new(face.right() - 11.0, face.top() + 11.0),
                    radius: 3.4,
                    color: self.signal,
                    level: 1.0,
                },
                pal,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hammered_paint_tiles_without_a_seam() {
        for i in 0..40 {
            let y = i as f32 * 0.7;
            let (a, b) = (noise(0.0, y, CELLS, 1), noise(CELLS as f32, y, CELLS, 1));
            assert!((a - b).abs() < 1e-4, "{a} and {b} meet at {y}");
        }
        let tile = hammertone().expect("a tile");
        assert_eq!(tile.width() as f32, TILE * 2.0);
    }
}
