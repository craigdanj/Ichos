//! Frost skin: controls set in glass that has been left out in the cold.
//!
//! * panes with frost growing in from their edges, ferns in the corners and
//!   icicles along the top;
//! * brushed metal knobs with a milled edge, in a ring of cold light;
//! * round buttons cut like crystals, and text buttons with round ends;
//! * faders and switches of brushed metal, and keys and pads of ice;
//! * meters in fine bars, from blue to white.
//!
//! [`Theme::frost`](crate::Theme::frost) pairs it with
//! [`Palette::frost`](crate::Palette::frost).

use super::*;
use crate::paint::*;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use std::cell::RefCell;
use std::collections::HashMap;
use std::f32::consts::{FRAC_PI_3, PI, TAU};
use std::sync::Arc;
use vello::Scene;
use vello::kurbo::{Affine, BezPath, Circle, Shape};
use vello::peniko::{Brush, Gradient};

/// The frost skin. Tune it with its fields.
#[derive(Clone, Debug)]
pub struct FrostSkin {
    /// The frost itself: ferns, icicles and the glint on ice.
    pub ice: Color32,
    /// The red end of meters and VU scales.
    pub warm: Color32,
    /// How thick the frost along the edges is (0 = none at all).
    pub frost: f32,
    /// Icicles along the top of modules.
    pub icicles: bool,
    /// How strongly lit parts glow (0 = not at all).
    pub glow_strength: f32,
}

impl Default for FrostSkin {
    fn default() -> Self {
        Self {
            ice: Color32::from_rgb(214, 244, 255),
            warm: Color32::from_rgb(255, 134, 122),
            frost: 1.0,
            icicles: true,
            glow_strength: 1.0,
        }
    }
}

/// Lettering on lit ice.
const INK: Color32 = Color32::from_rgb(10, 40, 58);
/// The light comes from the top left.
const LIGHT: f32 = -0.75 * PI;
/// How light each side of a crystal is, clockwise from the top right.
const FACETS: [f32; 6] = [0.76, 0.52, 0.14, -0.26, 0.04, 0.62];

// ---- shapes ----------------------------------------------------------------

/// A number from 0 to 1 that's always the same for `i`.
fn chance(i: usize, salt: u32) -> f32 {
    let mut x = (i as u32).wrapping_mul(0x9E37_79B9) ^ salt.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65_535.0
}

/// Uneven from 0 to 1, without jumps.
fn uneven(x: f32, salt: u32) -> f32 {
    let (i, t) = (x.max(0.0) as usize, x.max(0.0).fract());
    chance(i, salt) * (1.0 - t) + chance(i + 1, salt) * t
}

/// Which frost a pane grows: neighbours differ, and it stays the same from
/// one frame to the next.
fn salt_of(rect: Rect) -> u32 {
    let at = (rect.left() / 7.0) as i32 + (rect.top() / 11.0) as i32 * 5;
    at.rem_euclid(13) as u32
}

/// Round ends stay round; other corners are kept small.
fn corner(rect: Rect, r: f32, max: f32) -> f32 {
    let half = rect.width().min(rect.height()) * 0.5;
    if r >= half - 1.0 { half } else { r.min(max) }
}

/// Fills `shape` with `stops` running from `a` to `b`.
fn fade(p: &mut Painter<'_>, shape: &impl Shape, a: Pos2, b: Pos2, stops: &[(f32, Color32)]) {
    let stops: Vec<_> = stops.iter().map(|(t, c)| (*t, color(*c))).collect();
    let gradient = Gradient::new_linear(kpt(a), kpt(b)).with_stops(stops.as_slice());
    p.fill_brush(shape, &Brush::Gradient(gradient));
}

/// Light that fades away evenly out to `r`.
fn halo(p: &mut Painter<'_>, c: Pos2, r: f32, tint: Color32) {
    p.disc_radial(c, r, tint, alpha(tint, 0.0));
}

/// Turned metal, brighter where the light catches it.
fn metal(p: &mut Painter<'_>, c: Pos2, r: f32, dark: Color32, bright: Color32) {
    p.fill_sweep(&Circle::new(kpt(c), f64::from(r)), c, |a| {
        let streak = 0.5 + 0.5 * (2.0 * (a - LIGHT)).cos();
        let fine = 0.06 * (9.0 * a).sin() * (5.0 * a).cos();
        let light = 0.12 + 0.72 * streak.powf(1.6) + 0.16 * (a - LIGHT).cos() + fine;
        mix(dark, bright, light.clamp(0.0, 1.0))
    });
}

/// Frost creeping over glass: a stem and its feathers, in one line.
fn fern(path: &mut BezPath, from: Pos2, angle: f32, length: f32, feathers: bool) {
    let dir = angled(angle);
    path.move_to(kpt(from));
    path.line_to(kpt(from + dir * length));
    let steps = (length / 6.0) as usize;
    for i in 1..steps {
        let t = i as f32 / steps as f32;
        let at = from + dir * (length * t);
        for turn in [-0.8, 0.8] {
            let long = length * 0.42 * (1.0 - t);
            if feathers && long > 7.0 {
                fern(path, at, angle + turn, long, false);
            } else {
                path.move_to(kpt(at));
                path.line_to(kpt(at + angled(angle + turn) * long));
            }
        }
    }
}

/// Whether a pane has room for ferns and icicles.
fn roomy(rect: Rect) -> bool {
    rect.width() > 120.0 && rect.height() > 80.0
}

// ---- frost that stays put --------------------------------------------------

/// What a pane's frost depends on: its size, corners, thickness, colour and
/// which of the patterns it is, and whether it's the icicles.
type Key = ([i32; 4], Color32, u32, bool);

/// How many panes' frost is kept. A window has a few dozen; the rest is for
/// panes that are being resized.
const KEPT: usize = 128;

thread_local! {
    /// Growing frost takes hundreds of shapes and it never moves, so each
    /// pane's is worked out once.
    static GROWN: RefCell<HashMap<Key, Arc<Scene>>> = RefCell::new(HashMap::new());
}

/// Draws what `grow` draws for a pane at the origin at `at`, keeping it for
/// the next frame.
fn kept(p: &mut Painter<'_>, key: Key, at: Pos2, grow: impl FnOnce(&mut Painter<'_>)) {
    let found = GROWN.with_borrow(|all| all.get(&key).cloned());
    let frost = found.unwrap_or_else(|| {
        let frame = std::mem::replace(p.scene(), Scene::new());
        grow(p);
        let frost = Arc::new(std::mem::replace(p.scene(), frame));
        GROWN.with_borrow_mut(|all| {
            if all.len() >= KEPT {
                all.clear();
            }
            all.insert(key, frost.clone());
        });
        frost
    });
    let place = Affine::translate((f64::from(at.x), f64::from(at.y)));
    p.scene().append(&frost, Some(place));
}

/// How a pane has frosted over.
#[derive(Clone, Copy)]
struct Growth {
    /// How far the frost reaches in from the edges, at the corners.
    thick: f32,
    /// The length of the ferns in the corners (0 = none).
    ferns: f32,
}

/// A button's face: whether it's lit or pointed at, and its colour.
struct Face {
    lit: bool,
    hot: bool,
    tint: Color32,
}

impl FrostSkin {
    fn shadow(&self, pal: &Palette, a: f32) -> Color32 {
        alpha(pal.shadow, a)
    }

    /// The hairline around glass.
    fn edge(&self, pal: &Palette) -> Color32 {
        mix(pal.highlight, self.ice, 0.42)
    }

    /// Frost over `rect`: along its edges and in its corners.
    fn grow(&self, p: &mut Painter<'_>, rect: Rect, radius: f32, growth: Growth) {
        let growth = Growth {
            thick: growth.thick * self.frost,
            ferns: growth.ferns * self.frost.min(1.5),
        };
        if self.frost <= 0.0 || rect.width() < 4.0 || rect.height() < 4.0 {
            return;
        }
        let size = rect.size();
        let salt = salt_of(rect);
        let whole = |v: f32| (v * 4.0).round() as i32;
        let key = (
            [
                whole(size.x),
                whole(size.y),
                whole(growth.thick * 8.0),
                whole(growth.ferns),
            ],
            self.ice,
            salt,
            false,
        );
        p.clipped_rounded(rect, radius, |p| {
            kept(p, key, rect.min, |p| {
                let pane = Rect::from_min_size(Pos2::ZERO, size);
                if growth.ferns > 0.0 {
                    self.tufts(p, pane, growth.ferns, salt);
                }
                self.rime(p, pane, growth.thick, salt);
            });
        });
    }

    /// Rime along the inside of the edges, thickest in the corners.
    fn rime(&self, p: &mut Painter<'_>, rect: Rect, thick: f32, salt: u32) {
        let snow = mix(self.ice, Color32::from_rgb(120, 170, 190), 0.35);
        let corners = [
            rect.left_top(),
            rect.right_top(),
            rect.right_bottom(),
            rect.left_bottom(),
        ];
        // Small parts get a thinner film.
        let film = (thick / 8.0).clamp(0.3, 1.0);
        let step = (rect.width() + rect.height()).clamp(200.0, 700.0) / 200.0;
        for side in 0..4 {
            let (a, b) = (corners[side], corners[(side + 1) % 4]);
            let along = (b - a).normalized();
            let into = Vec2::new(-along.y, along.x);
            let length = (b - a).length();
            let salt = salt * 8 + side as u32;
            let reach = (length * 0.16).clamp(8.0, 120.0);
            let depth = |s: f32| {
                let near = (-s / reach).exp() * (0.6 + 0.8 * chance(side, salt))
                    + (-(length - s) / reach).exp();
                film * (1.6 + 1.8 * uneven(s / 9.0, salt))
                    + thick
                        * near
                        * (0.35
                            + 0.45 * uneven(s / 14.0, salt + 77)
                            + 0.30 * uneven(s / 3.5, salt + 99))
            };
            let steps = ((length / step) as usize).max(2);
            let places = (0..=steps).map(|i| length * i as f32 / steps as f32);
            for (part, ink) in [(1.0, 0.20), (0.62, 0.22), (0.30, 0.34)] {
                let mut band = vec![a, b];
                band.extend(
                    places
                        .clone()
                        .rev()
                        .map(|s| a + along * s + into * (depth(s) * part)),
                );
                p.polygon(&band, alpha(snow, ink));
            }
            let crest: Vec<Pos2> = places.map(|s| a + along * s + into * depth(s)).collect();
            p.line(&crest, Stroke::new(0.8 * film, alpha(self.ice, 0.55)));
            // Grains of snow in it.
            for i in 0..(length / 9.0) as usize {
                let s = length * chance(i, salt + 11);
                let at = a + along * s + into * (depth(s) * chance(i, salt + 12));
                let ink = alpha(Color32::WHITE, 0.5 * chance(i, salt + 14));
                p.circle_filled(at, film * (0.4 + 0.8 * chance(i, salt + 13)), ink);
            }
        }
    }

    /// Ferns in every corner but the top left, where titles go.
    fn tufts(&self, p: &mut Painter<'_>, rect: Rect, size: f32, salt: u32) {
        let mut path = BezPath::new();
        for (k, (at, turn)) in [
            (rect.right_top(), PI - 0.75),
            (rect.left_bottom(), -0.8),
            (rect.right_bottom(), PI + 0.8),
        ]
        .into_iter()
        .enumerate()
        {
            let salt = 31 * salt + 5 * k as u32;
            for i in 0..7 {
                let t = (i as f32 - 3.0) / 3.0;
                let long = size * (0.62 + 0.5 * chance(i, salt)) * (1.0 - 0.25 * t.abs());
                // The corner itself is outside the pane for the ones to the side.
                let from = at + angled(turn + PI / 2.0) * (t * size * 0.75);
                let lean = 0.35 * t + 0.3 * (chance(i, salt + 1) - 0.5);
                fern(&mut path, from, turn + lean, long, true);
            }
        }
        p.stroke_shape(&path, Stroke::new(0.8, alpha(self.ice, 0.18)));
    }

    /// A cluster of icicles towards the right of a pane `across` wide.
    fn hang(&self, p: &mut Painter<'_>, across: f32, longest: f32, salt: u32) {
        let count = if across > 180.0 { 5 } else { 4 };
        let mid = across - across.min(500.0) * (0.13 + 0.10 * chance(1, salt + 400));
        let main = count / 2;
        for i in 0..count {
            let off = i as f32 - main as f32;
            let long = if i == main {
                1.0
            } else {
                (0.26 + 0.34 * chance(i, salt + 401)) / off.abs().sqrt()
            };
            let x = mid + off * (longest * 0.18 + 4.5) + 3.0 * (chance(i, salt + 402) - 0.5);
            let width = 2.6 + longest * if i == main { 0.10 } else { 0.05 };
            self.icicle(p, Pos2::new(x, 2.5), width, longest * long);
        }
    }

    fn icicle(&self, p: &mut Painter<'_>, top: Pos2, width: f32, length: f32) {
        let (x, y) = (f64::from(top.x), f64::from(top.y));
        let (w, l) = (f64::from(width), f64::from(length));
        let mut b = BezPath::new();
        b.move_to((x - w, y - 1.0));
        b.quad_to((x - 0.32 * w, y + 0.18 * l), (x - 0.22 * w, y + 0.55 * l));
        b.line_to((x, y + l));
        b.line_to((x + 0.26 * w, y + 0.5 * l));
        b.quad_to((x + 0.36 * w, y + 0.18 * l), (x + w, y - 1.0));
        b.close_path();
        let tip = top + Vec2::new(0.0, length);
        fade(
            p,
            &b,
            top,
            tip,
            &[
                (0.0, alpha(shade(self.ice, -0.14), 0.75)),
                (0.6, alpha(shade(self.ice, -0.34), 0.6)),
                (1.0, alpha(self.ice, 0.85)),
            ],
        );
        p.stroke_shape(&b, Stroke::new(0.6, alpha(self.ice, 0.45)));
        p.line_segment(
            [top + Vec2::new(-0.12 * width, 0.1 * length), tip],
            Stroke::new(0.8, alpha(Color32::WHITE, 0.75)),
        );
    }

    /// Dark glass to read values off, with rime along its edge.
    fn glass(&self, p: &mut Painter<'_>, rect: Rect, radius: f32, pal: &Palette) -> f32 {
        let small = rect.width().min(rect.height());
        let r = corner(rect, radius, 10.0);
        let drop = rect.translate(Vec2::new(0.0, 3.0));
        p.soft_rect(drop, r, self.shadow(pal, 0.7), (small * 0.1).min(10.0));
        p.rrect_gradient(rect, r, shade(pal.screen, 0.05), shade(pal.screen, -0.22));
        let large = small > 90.0;
        if large && self.glow_strength > 0.0 {
            // Light in the middle, wider than it is high.
            let cold = alpha(mix(pal.accent, pal.screen, 0.45), 0.24 * self.glow_strength);
            let reach = rect.height() * 1.1;
            let aside = ((rect.width() - rect.height()) * 0.28).max(0.0);
            p.clipped_rounded(rect, r, |p| {
                for x in [-aside, 0.0, aside] {
                    halo(p, rect.center() + Vec2::new(x, 0.0), reach, cold);
                }
            });
        }
        self.grow(
            p,
            rect,
            r,
            Growth {
                // Thin, as scales are often written close to the edge.
                thick: (small * 0.03).clamp(1.0, 5.0),
                ferns: if large { (small * 0.2).min(52.0) } else { 0.0 },
            },
        );
        p.rect_stroke(rect, r, Stroke::new(1.2, alpha(self.edge(pal), 0.75)));
        r
    }

    /// The face of a text button or chip, lit or not, in a tone that the
    /// palette's text shows up on.
    fn face(&self, p: &mut Painter<'_>, rect: Rect, r: f32, look: Face, pal: &Palette) {
        let (top, low) = match (look.lit, pal.is_light()) {
            (true, true) => (
                mix(look.tint, Color32::WHITE, 0.55),
                mix(look.tint, Color32::WHITE, 0.35),
            ),
            (true, false) => (shade(look.tint, -0.42), shade(look.tint, -0.6)),
            (false, _) => {
                let glass = mix(pal.module, pal.highlight, 0.32);
                (mix(glass, look.tint, 0.03), shade(glass, -0.2))
            }
        };
        let lift = if look.hot { 0.07 } else { 0.0 };
        p.rrect_gradient(rect, r, shade(top, lift), shade(low, lift));
    }

    /// A round button: a crystal seen from above, dark until it's lit. Big
    /// ones have a crust of frost.
    fn crystal(&self, p: &mut Painter<'_>, b: &ButtonLook, pal: &Palette) -> Color32 {
        let (mid, half) = (b.rect.center(), b.rect.width().min(b.rect.height()) * 0.5);
        let r = half * if b.state.active { 1.02 } else { 1.06 };
        let (enabled, big) = (b.state.enabled, half > 28.0);
        let on = b.on && enabled;
        let hot = b.state.hovered && enabled;
        let corner = |r: f32, i: usize| {
            let (s, c) = (FRAC_PI_3 * i as f32).sin_cos();
            mid + Vec2::new(r * s, -r * c)
        };
        let ring = |r: f32| (0..6).map(|i| corner(r, i)).collect::<Vec<_>>();
        p.soft_circle(
            mid + Vec2::new(0.0, half * 0.12),
            half * 0.85,
            self.shadow(pal, 0.6),
            half * 0.3,
        );
        if on && self.glow_strength > 0.0 {
            p.soft_circle(
                mid,
                half * 0.8,
                alpha(b.accent, 0.6 * self.glow_strength),
                half * 0.55,
            );
        }
        // The crust.
        let rough = if big { half * 0.045 } else { half * 0.02 };
        let crust: Vec<Pos2> = (0..60)
            .map(|i| {
                let (side, t) = (i / 10, (i % 10) as f32 / 10.0);
                let flat = corner(r, side) + (corner(r, side + 1) - corner(r, side)) * t;
                flat + (flat - mid).normalized() * (rough * (chance(i, 301) - 0.5))
            })
            .collect();
        if big && self.icicles {
            for (x, width, long) in [
                (-0.30, 0.060, 0.26),
                (-0.40, 0.045, 0.14),
                (0.52, 0.075, 0.38),
                (0.64, 0.060, 0.20),
                (0.40, 0.045, 0.29),
            ] {
                let top = mid + Vec2::new(x, 0.70) * r;
                self.icicle(p, top, width * r, long * r);
            }
        }
        let rind = mix(pal.module, self.ice, if on { 0.5 } else { 0.24 });
        p.polygon(&crust, rind);
        let line = if hot { 1.0 } else { 0.8 };
        p.closed_line(
            &crust,
            Stroke::new((half * 0.022).clamp(0.9, 1.5), alpha(self.ice, line)),
        );
        let light = match (on, hot) {
            (true, _) => 0.92,
            (_, true) => 0.32,
            _ => 0.18,
        };
        let cold = shade(pal.module, -0.35);
        let (outer, inner) = (r * 0.87, r * if big { 0.54 } else { 0.62 });
        for (i, lightness) in FACETS.into_iter().enumerate() {
            let side = [
                corner(outer, i),
                corner(outer, i + 1),
                corner(inner, i + 1),
                corner(inner, i),
            ];
            let mut path = BezPath::new();
            path.move_to(kpt(side[0]));
            side[1..].iter().for_each(|q| path.line_to(kpt(*q)));
            path.close_path();
            let c = mix(cold, shade(b.accent, lightness), light);
            let stops = [(0.0, c), (0.5, mix(c, Color32::WHITE, 0.22 * light))];
            fade(p, &path, side[0].lerp(side[1], 0.5), mid, &stops);
            if big {
                // Scratches and a little frost.
                let mut path = BezPath::new();
                for k in i * 4..i * 4 + 4 {
                    let from = side[0].lerp(side[1], 0.15 + 0.7 * chance(k, 306));
                    let turn = (mid - from).angle() + 0.9 * (chance(k, 307) - 0.5);
                    let long = half * (0.14 + 0.14 * chance(k, 308));
                    fern(&mut path, from, turn, long, false);
                }
                let ink = alpha(Color32::WHITE, 0.30 * light);
                p.stroke_shape(&path, Stroke::new(0.6, ink));
            }
        }
        let heart = mix(b.accent, Color32::WHITE, 0.76);
        p.polygon(&ring(inner), mix(shade(cold, -0.2), heart, light));
        let edge = Stroke::new(
            (half * 0.02).clamp(0.7, 1.3),
            alpha(Color32::WHITE, 0.2 + 0.65 * light),
        );
        p.closed_line(&ring(inner), edge);
        p.closed_line(&ring(outer), edge);
        for i in 0..6 {
            p.line_segment([corner(inner, i), corner(outer, i)], edge);
        }
        if on {
            INK
        } else if enabled {
            mix(pal.text_dim, pal.text, if hot { 1.0 } else { 0.7 })
        } else {
            alpha(pal.text_dim, 0.5)
        }
    }

    /// Brushed metal to take hold of, with a line of light across it.
    fn grip(&self, p: &mut Painter<'_>, rect: Rect, upright: bool, line: Color32, pal: &Palette) {
        let r = (rect.width().min(rect.height()) * 0.28).min(5.0);
        let drop = rect.translate(Vec2::new(0.0, 3.0));
        p.soft_rect(drop, r, self.shadow(pal, 1.0), 6.0);
        let (dark, bright) = metals(pal, KnobStyle::Default);
        let tone = |t: f32| mix(dark, bright, t);
        let shape = kurbo_rect(rect.shrink(0.5), r);
        let (a, b) = if upright {
            (rect.center_top(), rect.center_bottom())
        } else {
            (rect.left_center(), rect.right_center())
        };
        p.rect_filled(rect, r, shade(pal.well, -0.3));
        fade(
            p,
            &shape,
            a,
            b,
            &[
                (0.0, tone(0.95)),
                (0.30, tone(0.45)),
                (0.48, tone(0.12)),
                (0.52, tone(0.80)),
                (1.0, tone(0.05)),
            ],
        );
        p.rect_stroke(
            rect.shrink(0.5),
            r,
            Stroke::new(0.9, alpha(Color32::WHITE, 0.5)),
        );
        let c = rect.center();
        let half = if upright {
            Vec2::new(rect.width() * 0.5 - 2.5, 0.0)
        } else {
            Vec2::new(0.0, rect.height() * 0.5 - 2.5)
        };
        p.line_segment([c - half, c + half], Stroke::new(3.6, INK));
        p.line_segment([c - half, c + half], Stroke::new(1.6, line));
    }

    /// A bead of light.
    fn bead(&self, p: &mut Painter<'_>, c: Pos2, r: f32, tint: Color32) {
        if self.glow_strength > 0.0 {
            p.soft_circle(c, r, alpha(tint, 0.65 * self.glow_strength), r * 1.3);
        }
        p.circle_filled(c, r, mix(tint, Color32::WHITE, 0.25));
    }
}

fn kurbo_rect(rect: Rect, r: f32) -> vello::kurbo::RoundedRect {
    vello::kurbo::RoundedRect::from_rect(krect(rect), f64::from(r))
}

/// The dark and the bright of a cap's metal.
fn metals(pal: &Palette, style: KnobStyle) -> (Color32, Color32) {
    match style {
        KnobStyle::Black => (
            Color32::from_rgb(16, 26, 35),
            Color32::from_rgb(112, 138, 154),
        ),
        KnobStyle::Brass => (
            Color32::from_rgb(112, 86, 44),
            Color32::from_rgb(255, 238, 196),
        ),
        _ => (shade(pal.knob, -0.38), mix(pal.knob, Color32::WHITE, 0.9)),
    }
}

impl Skin for FrostSkin {
    fn name(&self) -> &'static str {
        "frost"
    }

    fn glow(&self) -> f32 {
        self.glow_strength * 1.2
    }

    fn meter_stops(&self, pal: &Palette) -> Option<[(f32, Color32); 3]> {
        Some([
            (0.0, shade(pal.accent, -0.16)),
            (0.84, mix(pal.accent, Color32::WHITE, 0.62)),
            (0.90, self.warm),
        ])
    }

    fn surface(&self, p: &mut Painter<'_>, s: &SurfaceLook, pal: &Palette) {
        let rect = s.rect;
        match s.kind {
            SurfaceKind::Chassis => {
                let r = corner(rect, s.radius, 16.0);
                let drop = rect.translate(Vec2::new(0.0, 8.0));
                p.soft_rect(drop, r, self.shadow(pal, 0.7), 22.0);
                p.rrect_gradient(rect, r, shade(pal.chassis, 0.05), shade(pal.chassis, -0.32));
                if self.glow_strength > 0.0 {
                    // Daylight from above.
                    let sky = mix(pal.chassis, mix(pal.accent, self.ice, 0.5), 0.38);
                    p.clipped_rounded(rect, r, |p| {
                        let c = rect.center_top() + Vec2::new(0.0, 10.0);
                        halo(p, c, rect.width() * 0.45, alpha(sky, 0.6));
                    });
                }
                p.rect_stroke(
                    rect.shrink(0.6),
                    r,
                    Stroke::new(1.2, alpha(pal.chassis_rim, 0.6)),
                );
            }
            SurfaceKind::Module => {
                let r = corner(rect, s.radius, 10.0);
                let small = rect.width().min(rect.height());
                let base = s.tint.map_or(pal.module, |t| mix(pal.module, t, 0.18));
                let drop = rect.translate(Vec2::new(0.0, 3.0));
                p.soft_rect(drop, r, self.shadow(pal, 0.8), 10.0);
                p.rrect_gradient(rect, r, shade(base, 0.06), shade(base, -0.28));
                self.grow(
                    p,
                    rect,
                    r,
                    Growth {
                        thick: (small * 0.05).clamp(1.0, 8.0),
                        ferns: if roomy(rect) { 26.0 } else { 0.0 },
                    },
                );
                p.rect_stroke(rect, r, Stroke::new(1.3, alpha(self.edge(pal), 0.75)));
            }
            SurfaceKind::Screen => {
                self.glass(p, rect, s.radius, pal);
            }
            SurfaceKind::Well => {
                let r = corner(rect, s.radius, 8.0);
                p.rect_filled(rect, r, alpha(pal.well, 0.8));
                p.inner_shadow(rect, r, 0.5);
                p.rect_stroke(
                    rect.shrink(0.5),
                    (r - 0.5).max(0.0),
                    Stroke::new(1.0, alpha(self.edge(pal), 0.4)),
                );
            }
        }
    }

    /// Icicles along the top. Only modules have them: on a screen they'd hang
    /// in front of what it shows.
    fn module_frame(&self, p: &mut Painter<'_>, rect: Rect, _radius: f32, _pal: &Palette) {
        if !self.icicles || !roomy(rect) {
            return;
        }
        let salt = salt_of(rect);
        let key = ([rect.width() as i32, 0, 0, 0], self.ice, salt, true);
        kept(p, key, rect.min, |p| {
            self.hang(p, rect.width().floor(), 28.0, salt);
        });
    }

    fn knob(&self, p: &mut Painter<'_>, k: &KnobLook, pal: &Palette) {
        let c = k.center;
        let enabled = k.state.enabled;
        let accent = if enabled { k.accent } else { pal.text_dim };
        let hot = enabled && (k.state.hovered || k.state.active);
        let glow = self.glow_strength * if hot { 1.0 } else { 0.75 };
        let modulated = k.mod_range.is_some() || k.mod_live.is_some();
        // Make room between the lit ring and the marks for the modulation's.
        let r = k.radius * if modulated && k.arc { 0.9 } else { 1.0 };

        if k.led_ring {
            basic::knob_ring(p, k, pal, glow);
        } else if k.ticks > 1 {
            // A line at each step of the travel, the middle one brighter.
            let from = match (k.arc, modulated) {
                (_, true) => basic::knob_mod_radius(k.radius) + 3.5,
                (true, _) => r * 1.12 + 4.0,
                _ => r + 3.5,
            };
            for i in 0..k.ticks {
                let dir = angled(k.angle(f32::from(i) / f32::from(k.ticks - 1)));
                let main = i * 2 == k.ticks - 1;
                let ink = alpha(
                    mix(accent, Color32::WHITE, 0.25),
                    if main { 0.95 } else { 0.45 },
                );
                let long = if main { 6.0 } else { 4.0 };
                p.line_segment(
                    [c + dir * from, c + dir * (from + long)],
                    Stroke::new(1.1, ink),
                );
            }
        }
        let ring = r * 1.12;
        if k.arc && !k.led_ring {
            // The lit part of the travel.
            let (a, b) = (
                k.angle(k.origin.min(k.value)),
                k.angle(k.origin.max(k.value)),
            );
            let track = shade(pal.well, -0.2);
            p.arc(c, ring, k.angle(0.0), k.angle(1.0), Stroke::new(2.0, track));
            if b > a {
                if glow > 0.0 {
                    p.arc(c, ring, a, b, Stroke::new(8.0, alpha(accent, 0.13 * glow)));
                    p.arc(c, ring, a, b, Stroke::new(4.5, alpha(accent, 0.25 * glow)));
                }
                p.arc(
                    c,
                    ring,
                    a,
                    b,
                    Stroke::new(1.9, mix(accent, Color32::WHITE, 0.25)),
                );
            }
        }
        if k.end_dots {
            for v in [0.0, k.origin, 1.0] {
                let at = c + angled(k.angle(v)) * (ring + 5.0);
                p.circle_filled(at, 1.4, alpha(self.ice, 0.75));
            }
        }

        // A dark skirt with a milled edge, then the brushed cap.
        p.soft_circle(
            c + Vec2::new(0.0, r * 0.18),
            r,
            self.shadow(pal, 1.0),
            r * 0.3,
        );
        let skirt = mix(pal.well, pal.knob, 0.36);
        p.disc_gradient(c, r * 1.02, skirt, shade(pal.well, -0.15));
        p.circle_filled(c, r * 0.94, mix(pal.well, pal.knob, 0.06));
        let count = if r < 14.0 { 24 } else { 40 };
        let mut notches = BezPath::new();
        for i in 0..count {
            let dir = angled(TAU * i as f32 / count as f32);
            notches.move_to(kpt(c + dir * (r * 0.84)));
            notches.line_to(kpt(c + dir * (r * 0.99)));
        }
        let notch = Stroke::new((r * 0.048).min(1.4), alpha(pal.knob, 0.40));
        p.stroke_shape(&notches, notch);
        let cap = r * 0.80;
        let (dark, bright) = metals(pal, k.style);
        metal(p, c, cap, dark, bright);
        p.disc_gradient(
            c,
            cap,
            alpha(Color32::WHITE, if hot { 0.2 } else { 0.10 }),
            alpha(INK, 0.30),
        );
        p.circle_stroke(c, cap * 0.72, Stroke::new(0.7, alpha(Color32::WHITE, 0.30)));
        p.circle_stroke(c, cap, Stroke::new(0.9, alpha(Color32::WHITE, 0.55)));
        let dir = angled(k.angle(k.value));
        let line = if k.style == KnobStyle::Black {
            self.ice
        } else {
            shade(INK, -0.25)
        };
        p.line_round(
            [c + dir * (cap * 0.34), c + dir * (cap * 0.92)],
            Stroke::new((r * 0.13).clamp(1.8, 5.0), line),
        );
        if !enabled {
            p.circle_filled(c, r * 1.02, alpha(pal.module, 0.55));
        }
        basic::knob_mod(p, k, pal, self.glow_strength);
    }

    /// A round pane of glass in the cap.
    fn knob_window(&self, p: &mut Painter<'_>, center: Pos2, radius: f32, pal: &Palette) {
        let r = radius * 0.62;
        // The value is in the palette's text colour.
        let glass = if pal.is_light() {
            pal.module
        } else {
            pal.screen
        };
        p.disc_gradient(
            center,
            r,
            shade(glass, if pal.is_light() { -0.06 } else { -0.3 }),
            shade(glass, 0.06),
        );
        p.circle_stroke(center, r, Stroke::new(1.0, alpha(self.ice, 0.6)));
    }

    fn fader(&self, p: &mut Painter<'_>, f: &FaderLook, pal: &Palette) {
        let upright = f.orientation == Orientation::Vertical;
        let (t0, t1) = f.travel();
        let accent = if f.state.enabled {
            f.accent
        } else {
            pal.text_dim
        };
        let (cross, length) = if upright {
            (f.rect.width(), f.rect.height())
        } else {
            (f.rect.height(), f.rect.width())
        };
        let (along, across) = if upright {
            (Vec2::Y, Vec2::X)
        } else {
            (Vec2::X, Vec2::Y)
        };
        let size = |a: f32, l: f32| across * a + along * l;
        let travel = (t1 - t0).length();
        let wide = (cross * 0.16).clamp(3.0, 7.0);

        // Marks either side of the groove.
        let (near, far) = (wide * 0.5 + 3.5, (cross * 0.5).min(18.0));
        if far - near > 2.0 {
            let steps = if travel > 130.0 { 10 } else { 4 };
            for i in 0..=steps {
                let at = t0 + (t1 - t0) * (i as f32 / steps as f32);
                let main = i * 2 == steps || i == 0 || i == steps;
                let to = near + (far - near) * if main { 1.0 } else { 0.55 };
                let ink = alpha(self.ice, if main { 0.6 } else { 0.32 });
                for s in [-1.0, 1.0] {
                    p.line_segment(
                        [at + across * (near * s), at + across * (to * s)],
                        Stroke::new(1.0, ink),
                    );
                }
            }
        }
        let groove = Rect::from_center_size(f.rect.center(), size(wide, travel + wide));
        p.rect_filled(groove, wide * 0.5, shade(pal.well, -0.3));
        p.rect_stroke(
            groove,
            wide * 0.5,
            Stroke::new(0.9, alpha(self.edge(pal), 0.55)),
        );
        // Lit up to the value, or as far as the signal gets.
        let at = f.thumb_center();
        let lit = f.meter.map_or(at, |l| t0 + (t1 - t0) * l.clamp(0.0, 1.0));
        if (lit - t0).length() > 0.5 {
            let tone = mix(accent, Color32::WHITE, 0.25);
            p.glow_line(t0, lit, wide * 0.42, tone, self.glow_strength * 0.8);
        }

        let broad = (cross * 0.72).clamp(12.0, 34.0).min(cross.max(12.0));
        let deep = (broad * 0.62).clamp(10.0, 20.0).min(length * 0.3).max(8.0);
        let hot = f.state.enabled && (f.state.hovered || f.state.active);
        let line = mix(accent, Color32::WHITE, if hot { 0.6 } else { 0.2 });
        let thumb = Rect::from_center_size(at, size(broad, deep));
        self.grip(p, thumb, upright, line, pal);
    }

    fn button(&self, p: &mut Painter<'_>, b: &ButtonLook, pal: &Palette) -> Color32 {
        let lit = b.on && b.state.enabled;
        let hot = b.state.hovered && b.state.enabled;
        match b.shape {
            ButtonShape::Round => self.crystal(p, b, pal),
            ButtonShape::Ghost => {
                if hot {
                    let r = b.rect.height() * 0.5;
                    p.rect_filled(b.rect, r, alpha(self.ice, 0.09));
                }
                match (b.state.enabled, lit) {
                    (false, _) => alpha(pal.text_dim, 0.5),
                    (_, true) => mix(b.accent, Color32::WHITE, 0.2),
                    _ if hot => pal.text,
                    _ => mix(pal.text_dim, pal.text, 0.35),
                }
            }
            ButtonShape::Pill => {
                let r = b.rect.height() * 0.5;
                if lit && self.glow_strength > 0.0 {
                    let light = alpha(b.accent, 0.45 * self.glow_strength);
                    p.soft_rect(b.rect, r, light, 12.0);
                }
                let look = Face {
                    lit,
                    hot,
                    tint: b.accent,
                };
                self.face(p, b.rect, r, look, pal);
                if b.state.active {
                    p.inner_shadow(b.rect, r, 0.7);
                }
                let edge = if lit {
                    Stroke::new(1.7, mix(b.accent, Color32::WHITE, 0.4))
                } else {
                    let ink = alpha(self.edge(pal), if hot { 1.0 } else { 0.55 });
                    Stroke::new(1.1, ink)
                };
                p.rect_stroke(b.rect, r, edge);
                match (b.state.enabled, lit || hot) {
                    (false, _) => alpha(pal.text_dim, 0.5),
                    (_, true) => pal.text,
                    _ => mix(pal.text_dim, pal.text, 0.45),
                }
            }
        }
    }

    fn display(&self, p: &mut Painter<'_>, d: &DisplayLook, pal: &Palette) {
        let r = self.glass(p, d.rect, d.radius, pal);
        let inside = d.rect.shrink(1.5);
        if !d.lit {
            p.rect_filled(inside, (r - 1.5).max(0.0), Color32::from_black_alpha(70));
        } else if self.glow_strength > 0.0 {
            p.clipped_rounded(inside, (r - 1.5).max(0.0), |p| {
                let light = alpha(d.tint, 0.10 * self.glow_strength);
                let core = inside.shrink2(inside.size() * Vec2::new(0.2, 0.3));
                p.soft_rect(core, 4.0, light, inside.height() * 0.5);
            });
        }
        if d.state.hovered || d.state.active {
            p.rect_stroke(d.rect, r, Stroke::new(1.2, alpha(d.tint, 0.8)));
        }
    }

    /// Fine bars.
    fn meter(&self, p: &mut Painter<'_>, m: &MeterLook, pal: &Palette) {
        let r = m.rect;
        let upright = m.orientation == Orientation::Vertical;
        let length = if upright { r.height() } else { r.width() };
        let most = (length / 3.0).max(3.0) as usize;
        let n = m
            .segments
            .map_or(((length / 4.0) as usize).max(3), usize::from)
            .clamp(3, most);
        let step = length / n as f32;
        let gap = (step * 0.3).min(1.8);
        let level = m.level.clamp(0.0, 1.0);
        let held = m
            .peak
            .filter(|v| *v > 0.0)
            .map(|v| ((v.clamp(0.0, 1.0) * n as f32) as usize).min(n - 1));
        // The lit part as one soft light, not one for every bar.
        if self.glow_strength > 0.0 && level > 0.0 {
            let lit = match (upright, m.inverted) {
                (true, false) => r.with_min_y(r.bottom() - r.height() * level),
                (true, true) => r.with_max_y(r.top() + r.height() * level),
                (false, false) => r.with_max_x(r.left() + r.width() * level),
                (false, true) => r.with_min_x(r.right() - r.width() * level),
            };
            let light = alpha(gradient_stops(&m.stops, level), 0.22 * self.glow_strength);
            p.soft_rect(lit, 1.0, light, 6.0);
        }
        for i in 0..n {
            let t = (i as f32 + 0.5) / n as f32;
            let on = t <= level || held == Some(i);
            let tone = gradient_stops(&m.stops, t);
            let fill = if on {
                tone
            } else {
                mix(shade(pal.well, -0.1), tone, 0.07)
            };
            let (a, b) = (i as f32 * step, (i + 1) as f32 * step - gap);
            let bar = match (upright, m.inverted) {
                (true, false) => Rect::from_min_max(
                    Pos2::new(r.left(), r.bottom() - b),
                    Pos2::new(r.right(), r.bottom() - a),
                ),
                (true, true) => Rect::from_min_max(
                    Pos2::new(r.left(), r.top() + a),
                    Pos2::new(r.right(), r.top() + b),
                ),
                (false, false) => Rect::from_min_max(
                    Pos2::new(r.left() + a, r.top()),
                    Pos2::new(r.left() + b, r.bottom()),
                ),
                (false, true) => Rect::from_min_max(
                    Pos2::new(r.right() - b, r.top()),
                    Pos2::new(r.right() - a, r.bottom()),
                ),
            };
            p.rect_filled(bar, 0.8, fill);
        }
    }

    fn handle(&self, p: &mut Painter<'_>, h: &HandleLook, _pal: &Palette) {
        let hot = h.state.hovered || h.state.active;
        let r = h.radius * if hot { 1.12 } else { 1.0 };
        self.bead(p, h.center, r, h.color);
        if h.selected || h.state.active {
            let ring = Stroke::new(1.2, alpha(self.ice, 0.85));
            p.circle_stroke(h.center, r + 3.5, ring);
        }
    }

    /// Blocks of ice, clear until they're lit.
    fn pad(&self, p: &mut Painter<'_>, d: &PadLook, pal: &Palette) {
        let rect = d.rect;
        let small = rect.width().min(rect.height());
        let r = d.radius.min(7.0).min(small * 0.3);
        let level = if d.on { d.level.clamp(0.0, 1.0) } else { 0.0 };
        let hot = d.state.hovered || d.state.active;
        if d.on && self.glow_strength > 0.0 {
            let light = alpha(d.accent, 0.4 * (0.3 + 0.7 * level) * self.glow_strength);
            p.soft_rect(rect, r, light, (small * 0.25).min(12.0));
        }
        if d.kind == PadKind::Chip {
            let look = Face {
                lit: d.on,
                hot,
                tint: d.accent,
            };
            self.face(p, rect, r, look, pal);
        } else {
            let clear = mix(pal.module, self.ice, if hot { 0.14 } else { 0.05 });
            let full = mix(d.accent, Color32::WHITE, 0.30);
            let lit = if d.on { 0.25 + 0.75 * level } else { 0.0 };
            let body = mix(clear, full, lit);
            p.rrect_gradient(rect, r, shade(body, 0.10), shade(body, -0.22));
            if small > 12.0 {
                // One facet catches the light.
                p.clipped_rounded(rect, r, |p| {
                    let (w, h) = (rect.width(), rect.height());
                    let at = |x: f32, y: f32| rect.min + Vec2::new(x * w, y * h);
                    let gleam = alpha(Color32::WHITE, 0.05 + 0.20 * lit);
                    p.polygon(&[at(0.0, 0.0), at(0.72, 0.0), at(0.0, 0.62)], gleam);
                    if d.kind == PadKind::Pad {
                        let dark = alpha(INK, 0.16);
                        p.polygon(&[at(1.0, 0.34), at(1.0, 1.0), at(0.38, 1.0)], dark);
                    }
                });
            }
            if d.kind == PadKind::Pad && small > 30.0 {
                self.grow(
                    p,
                    rect,
                    r,
                    Growth {
                        thick: small * 0.06,
                        ferns: small * 0.28,
                    },
                );
            }
        }
        let edge = if d.on {
            mix(d.accent, Color32::WHITE, 0.45)
        } else {
            alpha(self.edge(pal), if hot { 0.95 } else { 0.5 })
        };
        p.rect_stroke(rect, r, Stroke::new(1.0, edge));
    }

    fn key(&self, p: &mut Painter<'_>, k: &KeyLook, pal: &Palette) {
        let tint = k.highlight.unwrap_or(pal.accent);
        let (w, h) = (k.rect.width(), k.rect.height());
        let hot = k.state.hovered && !k.pressed;
        if k.black {
            let r = (w.min(h) * 0.2).min(3.0);
            let drop = k.rect.translate(Vec2::new(1.5, 2.0));
            p.soft_rect(drop, r, self.shadow(pal, 1.0), 3.0);
            let base = if k.pressed {
                shade(tint, -0.45)
            } else {
                Color32::from_rgb(30, 50, 64)
            };
            let base = match k.highlight {
                Some(c) if !k.pressed => mix(base, c, 0.35),
                _ => base,
            };
            let lift = if hot { 0.14 } else { 0.05 };
            p.rrect_gradient(k.rect, r, shade(base, lift), shade(base, -0.55));
            p.rect_stroke(
                k.rect.shrink(0.4),
                r,
                Stroke::new(0.8, alpha(self.ice, 0.35)),
            );
            // A piano roll's keys lie on their sides: too shallow for a lip.
            if h > w {
                let y = k.rect.bottom() - (h * 0.07).max(2.5);
                let ink = if k.pressed || k.highlight.is_some() {
                    mix(tint, Color32::WHITE, 0.3)
                } else {
                    alpha(self.ice, 0.55)
                };
                p.line_segment(
                    [
                        Pos2::new(k.rect.left() + w * 0.2, y),
                        Pos2::new(k.rect.right() - w * 0.2, y),
                    ],
                    Stroke::new(1.3, ink),
                );
            }
        } else {
            let face = k.rect.shrink2(Vec2::new(0.5, 0.0));
            let r = (w.min(h) * 0.2).min(4.0);
            let mut base = mix(self.ice, Color32::WHITE, if hot { 0.6 } else { 0.2 });
            if let Some(c) = k.highlight {
                base = mix(base, c, 0.35);
            }
            if k.pressed {
                base = mix(base, tint, 0.75);
            }
            fade(
                p,
                &kurbo_rect(face, r),
                face.center_top(),
                face.center_bottom(),
                &[
                    (0.0, shade(base, -0.30)),
                    (0.14, shade(base, -0.05)),
                    (0.86, base),
                    (1.0, shade(base, -0.22)),
                ],
            );
            p.line_segment(
                [
                    face.min + Vec2::new(0.8, 2.0),
                    Pos2::new(face.left() + 0.8, face.bottom() - r),
                ],
                Stroke::new(1.0, alpha(Color32::WHITE, 0.7)),
            );
        }
    }

    /// Rime where the keys go under the case.
    fn keybed(&self, p: &mut Painter<'_>, strip: Rect, pal: &Palette) {
        p.rrect_gradient(strip, 0.0, shade(pal.module, 0.1), shade(pal.module, -0.3));
        let thick = strip.height() * 0.5;
        self.grow(p, strip, 0.0, Growth { thick, ferns: 0.0 });
    }

    fn list_bar(&self, p: &mut Painter<'_>, b: &ListBarLook, pal: &Palette) {
        let bar = b.bar;
        let r = bar.height() * 0.5;
        let dim = if b.read_only { 0.45 } else { 1.0 };
        p.rect_filled(bar, r, shade(pal.well, -0.15));
        let x = bar.left() + bar.width() * b.value.clamp(0.0, 1.0);
        p.clipped_rounded(bar, r, |p| {
            let lit = Rect::from_min_max(bar.min, Pos2::new(x, bar.bottom()));
            let (from, to) = (shade(b.accent, -0.35), mix(b.accent, Color32::WHITE, 0.25));
            p.rrect_h_gradient(lit, 0.0, alpha(from, dim), alpha(to, dim));
        });
        p.rect_stroke(bar, r, Stroke::new(0.9, alpha(self.edge(pal), 0.5)));
        let dx = bar.left() + bar.width() * b.default;
        p.line_segment(
            [
                Pos2::new(dx, bar.top() - 1.5),
                Pos2::new(dx, bar.bottom() + 1.5),
            ],
            Stroke::new(1.1, alpha(self.ice, 0.8 * dim)),
        );
    }

    /// Round-ended, with the chosen part lit.
    fn segmented(&self, p: &mut Painter<'_>, s: &SegmentedLook, pal: &Palette) {
        let r = s.rect.height() * 0.5;
        p.rect_filled(s.rect, r, alpha(pal.well, 0.8));
        p.rect_stroke(s.rect, r, Stroke::new(1.0, alpha(self.edge(pal), 0.55)));
        let on = s
            .selected
            .shrink2(Vec2::new(0.0, 3.0))
            .intersect(s.rect.shrink(3.0));
        let r = on.height() * 0.5;
        if self.glow_strength > 0.0 {
            let light = alpha(s.accent, 0.25 * self.glow_strength);
            p.soft_rect(on, r, light, 6.0);
        }
        let edge = Stroke::new(1.0, alpha(s.accent, 0.75));
        p.rect(on, r, alpha(s.accent, 0.20), edge);
    }

    /// The line under the ice: beads along it, the chosen one lit.
    fn rail(&self, p: &mut Painter<'_>, r: &RailLook<'_>, pal: &Palette) {
        if r.path.len() >= 2 {
            p.line_rounded(r.path, Stroke::new(4.0, shade(pal.well, -0.2)));
            p.line_rounded(r.path, Stroke::new(1.6, alpha(r.accent, 0.35)));
        }
        for (i, at) in r.stops.iter().enumerate() {
            if i == r.selected {
                self.bead(p, *at, 5.5, r.accent);
            } else {
                let hot = r.hovered == Some(i);
                p.circle_filled(*at, if hot { 4.2 } else { 3.4 }, pal.module);
                let ink = alpha(self.ice, if hot { 1.0 } else { 0.6 });
                p.circle_stroke(*at, if hot { 4.2 } else { 3.4 }, Stroke::new(1.0, ink));
            }
        }
    }

    /// A metal bead that slides along a round-ended slot.
    fn switch(&self, p: &mut Painter<'_>, s: &SwitchLook, pal: &Palette) {
        let rect = s.rect;
        let upright = rect.height() > rect.width();
        let r = rect.width().min(rect.height()) * 0.5;
        let t = s.t.clamp(0.0, 1.0);
        if t > 0.0 && self.glow_strength > 0.0 {
            p.soft_rect(rect, r, alpha(s.accent, 0.35 * t * self.glow_strength), 9.0);
        }
        let (off, on) = (alpha(pal.well, 0.9), shade(s.accent, -0.42));
        p.rrect_gradient(
            rect,
            r,
            mix(shade(off, -0.2), shade(on, -0.12), t),
            mix(off, on, t),
        );
        let edge = mix(self.edge(pal), mix(s.accent, Color32::WHITE, 0.4), t);
        let ink = if s.state.hovered { 1.0 } else { 0.6 + 0.4 * t };
        p.rect_stroke(rect, r, Stroke::new(1.1 + 0.4 * t, alpha(edge, ink)));
        let c = if upright {
            Pos2::new(
                rect.center().x,
                emath::lerp(rect.bottom() - r..=rect.top() + r, t),
            )
        } else {
            Pos2::new(
                emath::lerp(rect.left() + r..=rect.right() - r, t),
                rect.center().y,
            )
        };
        let bead = (r - 2.5).max(2.0);
        let drop = c + Vec2::new(0.0, 1.5);
        p.soft_circle(drop, bead, self.shadow(pal, 1.0), bead * 0.4);
        let (dark, bright) = metals(pal, KnobStyle::Default);
        metal(p, c, bead, dark, bright);
        p.circle_stroke(c, bead, Stroke::new(0.8, alpha(Color32::WHITE, 0.6)));
        if t > 0.0 {
            p.circle_filled(c, bead * 0.36, alpha(shade(s.accent, -0.15), t));
        }
    }

    fn led(&self, p: &mut Painter<'_>, l: &LedLook, pal: &Palette) {
        let (c, r) = (l.center, l.radius);
        let level = l.level.clamp(0.0, 1.0);
        if level > 0.0 && self.glow_strength > 0.0 {
            let light = alpha(l.color, 0.65 * level * self.glow_strength);
            p.soft_circle(c, r * 1.3, light, r * 1.4);
        }
        let dark = mix(shade(pal.well, -0.1), l.color, 0.16);
        p.disc_radial(
            c,
            r,
            mix(dark, mix(l.color, Color32::WHITE, 0.65), level),
            mix(dark, l.color, level),
        );
        let rim = alpha(self.ice, 0.45 + 0.4 * level);
        p.circle_stroke(c, r, Stroke::new((r * 0.16).clamp(0.7, 1.2), rim));
    }

    fn vu_meter(&self, p: &mut Painter<'_>, v: &VuLook<'_>, pal: &Palette) {
        let r = self.glass(p, v.rect, 10.0, pal);
        let face = v.rect.shrink(4.0);
        let (w, h) = (face.width(), face.height());
        // A narrow face takes a shallower sweep, so the end marks fit.
        let long = h * 0.86;
        let half = ((w * 0.5 - 13.0) / long).clamp(0.15, 0.667).asin();
        let pivot = Pos2::new(face.center().x, face.top() + h * 0.24 + long);
        let toward = |t: f32| angled(-0.5 * PI + (t - 0.5) * 2.0 * half);
        let turn = |t: f32| -0.5 * PI + (t - 0.5) * 2.0 * half;
        let mark = (long * 0.09).clamp(5.0, 12.0);
        let ink = mix(v.tint, self.ice, 0.75);
        let size = v.scale_font.size;
        p.clipped_rounded(face, (r - 4.0).max(0.0), |p| {
            if self.glow_strength > 0.0 {
                let light = alpha(mix(v.tint, pal.accent, 0.5), 0.16 * self.glow_strength);
                halo(p, Pos2::new(pivot.x, face.bottom()), h * 1.1, light);
            }
            p.arc(
                pivot,
                long,
                turn(0.0),
                turn(v.zero),
                Stroke::new(1.4, alpha(ink, 0.85)),
            );
            p.arc(
                pivot,
                long,
                turn(v.zero),
                turn(1.0),
                Stroke::new(3.4, self.warm),
            );
            let mut covered = f32::NEG_INFINITY;
            for (t, words) in v.marks {
                let over = *t > v.zero + 1e-3;
                let tone = if over { self.warm } else { ink };
                let d = toward(*t);
                p.line_segment(
                    [pivot + d * long, pivot + d * (long + mark)],
                    Stroke::new(1.5, tone),
                );
                if words.is_empty() {
                    continue;
                }
                let style = v.scale_font.weight(650.0).color(tone);
                let at = pivot + d * (long - size * 0.95);
                let wide = p.text_size(words, &style).x;
                // Crowded numbers give way to the ones before them.
                if at.x - wide * 0.5 >= covered + 2.0 {
                    covered = at.x + wide * 0.5;
                    p.text(at, Align2::CENTER_CENTER, words, &style);
                }
            }
            p.text(
                Pos2::new(face.center().x, face.bottom() - h * 0.26),
                Align2::CENTER_CENTER,
                v.label,
                &v.label_font.color(alpha(ink, 0.85)),
            );
            let d = toward(v.needle);
            let (a, b) = (pivot + d * (long * 0.2), pivot + d * (long + mark * 0.8));
            if self.glow_strength > 0.0 {
                let light = alpha(pal.accent, 0.28 * self.glow_strength);
                p.line_segment([a, b], Stroke::new(6.0, light));
            }
            p.line_segment([a, b], Stroke::new(1.8, mix(self.ice, Color32::WHITE, 0.6)));
        });
        if v.peak {
            let lamp = LedLook {
                center: Pos2::new(face.right() - 10.0, face.top() + 10.0),
                radius: 3.6,
                color: self.warm,
                level: 1.0,
            };
            self.led(p, &lamp, pal);
        }
    }

    fn label_color(&self, on: bool, hovered: bool, accent: Color32, pal: &Palette) -> Color32 {
        match (on, hovered) {
            (true, _) => mix(accent, pal.text, 0.6),
            (_, true) => pal.text,
            _ => mix(pal.text_dim, pal.text, 0.25),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frost_is_grown_once_for_each_pane_and_not_kept_forever() {
        let mut fonts = crate::text::Fonts::new(&[]);
        let mut frame = Scene::new();
        let mut p = Painter::new(&mut frame, &mut fonts);
        let (skin, pal) = (FrostSkin::default(), Palette::frost());
        let mut module = |w: f32| {
            let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(w, 200.0));
            let look = SurfaceLook {
                rect,
                radius: 24.0,
                kind: SurfaceKind::Module,
                tint: None,
            };
            skin.surface(&mut p, &look, &pal);
        };
        let kept = || GROWN.with_borrow(HashMap::len);
        for _ in 0..3 {
            module(300.0);
        }
        assert_eq!(kept(), 1, "the same pane reuses its frost");
        // Dragging a window's edge asks for a new size every frame.
        for i in 0..KEPT * 3 {
            module(301.0 + i as f32);
            assert!(kept() <= KEPT);
        }
    }

    #[test]
    fn neighbouring_modules_frost_over_differently() {
        let row: Vec<u32> = (0..5)
            .map(|i| {
                Rect::from_min_size(Pos2::new(26.0 + 207.0 * i as f32, 426.0), Vec2::splat(9.0))
            })
            .map(salt_of)
            .collect();
        assert!(row.windows(2).all(|w| w[0] != w[1]), "{row:?}");
    }
}
