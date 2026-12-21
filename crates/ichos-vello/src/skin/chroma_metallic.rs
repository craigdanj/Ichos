//! Chroma-metallic skin: dark brushed-metal hardware where each module glows in its
//! own colour.
//!
//! Visual language:
//! * modules are tinted, brushed panels (see [`Module::tint`](crate::Module::tint))
//!   with a coloured rim and glowing corner brackets;
//! * knobs are dark spun-metal caps (copper for [`KnobStyle::Brass`]) inside a
//!   glowing value arc;
//! * switches, segments and buttons are dark recesses that light up in their
//!   accent; meters are LED ladders; displays are black glass.
//!
//! Anything this skin doesn't draw itself (faders, VU meters, pads, keys)
//! comes from the skeuomorphic skin.

use super::*;
use crate::paint::*;
use ecolor::Color32;
use emath::{Pos2, Rect, Vec2};
use std::f32::consts::PI;
use vello::kurbo;

/// The chroma-metallic skin. Tunable via its fields.
#[derive(Clone, Debug)]
pub struct ChromaMetallicSkin {
    /// Multiplier for glows around lit elements (0 = none).
    pub glow_strength: f32,
    /// How strongly a module takes its tint (0 = plain dark metal).
    pub tint_strength: f32,
    /// Draw the glowing corner brackets on tinted modules.
    pub brackets: bool,
    /// Parts this skin borrows.
    pub base: SkeuoSkin,
}

impl Default for ChromaMetallicSkin {
    fn default() -> Self {
        Self {
            glow_strength: 1.0,
            tint_strength: 1.0,
            brackets: true,
            base: SkeuoSkin::default(),
        }
    }
}

/// The light comes from the top left.
const LIGHT: f32 = -0.75 * PI;

/// A cheap, repeatable 0..1 noise for brushed-metal streaks.
fn hash(i: u32) -> f32 {
    let mut x = i.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
    x ^= x >> 15;
    x = x.wrapping_mul(0x2C1B_3C6D);
    x ^= x >> 12;
    (x & 0xFFFF) as f32 / 65535.0
}

impl ChromaMetallicSkin {
    /// Fine horizontal streaks over `rect`, as on brushed metal.
    fn brushed(&self, p: &mut Painter<'_>, rect: Rect, radius: f32, strength: f32) {
        let mut y = rect.top() + 3.0;
        let mut i = (rect.left() as u32).wrapping_mul(31) ^ (rect.top() as u32);
        while y < rect.bottom() - 3.0 {
            i = i.wrapping_add(1);
            let n = hash(i);
            let a = (n - 0.5) * 0.09 * strength;
            let c = if a > 0.0 {
                alpha(Color32::WHITE, a)
            } else {
                alpha(Color32::BLACK, -a * 1.4)
            };
            // stay inside the rounded corners
            let dy = (y - rect.top()).min(rect.bottom() - y);
            let inset = if dy < radius {
                radius
                    - (radius * radius - (radius - dy) * (radius - dy))
                        .max(0.0)
                        .sqrt()
            } else {
                0.0
            } + 1.0;
            let x0 = rect.left() + inset + hash(i ^ 0xA5A5) * rect.width() * 0.3;
            let x1 = rect.right() - inset - hash(i ^ 0x5A5A) * rect.width() * 0.3;
            p.line_segment([Pos2::new(x0, y), Pos2::new(x1, y)], Stroke::new(1.0, c));
            y += 1.5 + n * 1.5;
        }
    }

    /// Glowing L-shaped brackets hugging the four corners of `rect`.
    fn brackets(&self, p: &mut Painter<'_>, rect: Rect, radius: f32, color: Color32) {
        let len = (rect.width().min(rect.height()) * 0.12).clamp(14.0, 48.0);
        let rr = radius.max(4.0);
        let (l, r, t, b) = (rect.left(), rect.right(), rect.top(), rect.bottom());
        let corner = |c: Pos2, a0: f32, start: Pos2, end: Pos2| {
            let mut pts = vec![start];
            pts.extend(arc_points(c, rr, a0, a0 + PI * 0.5));
            pts.push(end);
            pts
        };
        let corners = [
            corner(
                Pos2::new(l + rr, t + rr),
                PI,
                Pos2::new(l, t + rr + len),
                Pos2::new(l + rr + len, t),
            ),
            corner(
                Pos2::new(r - rr, t + rr),
                1.5 * PI,
                Pos2::new(r - rr - len, t),
                Pos2::new(r, t + rr + len),
            ),
            corner(
                Pos2::new(r - rr, b - rr),
                0.0,
                Pos2::new(r, b - rr - len),
                Pos2::new(r - rr - len, b),
            ),
            corner(
                Pos2::new(l + rr, b - rr),
                0.5 * PI,
                Pos2::new(l + rr + len, b),
                Pos2::new(l, b - rr - len),
            ),
        ];
        let g = self.glow_strength;
        for pts in &corners {
            if g > 0.0 {
                p.line_rounded(pts, Stroke::new(10.0, alpha(color, 0.07 * g)));
                p.line_rounded(pts, Stroke::new(5.5, alpha(color, 0.16 * g)));
            }
            p.line_rounded(pts, Stroke::new(2.4, color));
            p.line_rounded(pts, Stroke::new(0.9, mix(color, Color32::WHITE, 0.55)));
        }
    }

    /// A raised, tinted module panel.
    fn module(&self, p: &mut Painter<'_>, s: &SurfaceLook, pal: &Palette) {
        let (rect, radius) = (s.rect, s.radius);
        p.soft_rect(
            rect.translate(Vec2::new(0.0, 6.0)),
            radius,
            alpha(Color32::BLACK, 0.55),
            14.0,
        );
        let tint = s.tint;
        let k = self.tint_strength;
        let (top, bottom) = match tint {
            Some(t) => (
                mix(pal.module, mix(t, Color32::BLACK, 0.46), 0.84 * k),
                mix(pal.well, mix(t, Color32::BLACK, 0.72), 0.85 * k),
            ),
            None => (shade(pal.module, 0.06), shade(pal.module, -0.15)),
        };
        p.rrect_gradient(rect, radius, top, bottom);
        if let Some(t) = tint {
            // light pooling from above the panel's middle, and edges that
            // fall away into shadow
            let glow = vello::peniko::Gradient::new_radial(
                kpt(Pos2::new(rect.center().x, rect.top() - rect.height() * 0.1)),
                rect.width().max(rect.height()) * 0.75,
            )
            .with_stops(
                [
                    (0.0, color(alpha(mix(t, Color32::WHITE, 0.08), 0.28 * k))),
                    (0.55, color(alpha(t, 0.1 * k))),
                    (1.0, color(alpha(t, 0.0))),
                ]
                .as_slice(),
            );
            let shape = kurbo::RoundedRect::from_rect(
                kurbo::Rect::new(
                    rect.left() as f64,
                    rect.top() as f64,
                    rect.right() as f64,
                    rect.bottom() as f64,
                ),
                radius as f64,
            );
            p.fill_brush(&shape, &glow.into());
            p.rect_stops(
                rect,
                radius,
                &[
                    (0.0, alpha(Color32::BLACK, 0.28)),
                    (0.16, alpha(Color32::BLACK, 0.0)),
                    (0.84, alpha(Color32::BLACK, 0.0)),
                    (1.0, alpha(Color32::BLACK, 0.28)),
                ],
                false,
            );
        }
        self.brushed(p, rect, radius, 1.0);
        // a soft sheen across the top, darker towards the bottom
        p.rect_stops(
            rect,
            radius,
            &[
                (0.0, alpha(Color32::BLACK, 0.22)),
                (0.55, alpha(Color32::BLACK, 0.0)),
                (1.0, alpha(Color32::WHITE, 0.06)),
            ],
            true,
        );
        let rim = tint.map_or(alpha(Color32::WHITE, 0.08), |t| alpha(t, 0.55));
        p.rect_stroke(rect, radius, Stroke::new(1.5, rim));
        p.rect_stroke(
            rect.shrink(1.5),
            radius - 1.5,
            Stroke::new(1.0, alpha(Color32::WHITE, 0.05)),
        );
        if let Some(t) = tint
            && self.brackets
        {
            let glow = mix(t, Color32::WHITE, 0.2);
            self.brackets(p, rect.shrink(9.0), (radius - 9.0).max(6.0), glow);
        }
    }

    /// Dark spun metal: bright streaks where the light catches the grooves.
    fn spun_cap(&self, p: &mut Painter<'_>, c: Pos2, r: f32, base: Color32, lit: Color32) {
        let circle = kurbo::Circle::new(kpt(c), r as f64);
        p.fill_sweep(&circle, c, |a| {
            let d = (a - LIGHT).cos();
            let streak = (2.0 * (a - LIGHT)).cos() * 0.5 + 0.5;
            mix(
                base,
                lit,
                (0.25 + 0.45 * streak * streak + 0.15 * d).clamp(0.0, 1.0),
            )
        });
        // concentric turning rings
        let mut rr = r * 0.18;
        let mut i = 0u32;
        while rr < r * 0.96 {
            let a = 0.02 + hash(i) * 0.05;
            p.circle_stroke(c, rr, Stroke::new(0.7, alpha(Color32::BLACK, a)));
            rr += 1.6 + hash(i ^ 77) * 1.4;
            i += 1;
        }
        p.disc_radial(
            c,
            r,
            alpha(Color32::BLACK, 0.0),
            alpha(Color32::BLACK, 0.35),
        );
    }
}

impl Skin for ChromaMetallicSkin {
    fn name(&self) -> &'static str {
        "chroma-metallic"
    }

    fn glow(&self) -> f32 {
        self.glow_strength
    }

    fn surface(&self, p: &mut Painter<'_>, s: &SurfaceLook, pal: &Palette) {
        let (rect, radius) = (s.rect, s.radius);
        match s.kind {
            SurfaceKind::Chassis => {
                p.rrect_gradient(rect, radius, pal.chassis, shade(pal.chassis, -0.35));
                self.brushed(p, rect, radius, 0.5);
                p.rect_stroke(rect, radius, Stroke::new(1.5, pal.chassis_rim));
            }
            SurfaceKind::Module => self.module(p, s, pal),
            SurfaceKind::Screen | SurfaceKind::Well => {
                let deep = s.kind == SurfaceKind::Screen;
                let fill = match s.tint {
                    Some(t) if !deep => mix(pal.well, mix(t, Color32::BLACK, 0.6), 0.35),
                    _ => {
                        if deep {
                            pal.screen
                        } else {
                            pal.well
                        }
                    }
                };
                p.rect_filled(rect, radius, fill);
                p.inner_shadow(rect, radius, if deep { 1.0 } else { 0.6 });
                p.rect_stroke(
                    rect.expand(0.5),
                    radius + 0.5,
                    Stroke::new(1.0, alpha(Color32::WHITE, 0.07)),
                );
            }
        }
    }

    fn knob(&self, p: &mut Painter<'_>, k: &KnobLook, pal: &Palette) {
        let (c, r) = (k.center, k.radius);
        let g = self.glow_strength;
        let accent = if k.state.enabled {
            k.accent
        } else {
            mix(k.accent, pal.text_dim, 0.7)
        };
        let ring_r = r + (r * 0.17).clamp(4.0, 10.0);

        if k.arc {
            let w = (r * 0.08).clamp(2.2, 4.0);
            p.arc(
                c,
                ring_r,
                k.angle(0.0),
                k.angle(1.0),
                Stroke::new(w + 2.0, alpha(Color32::BLACK, 0.45)),
            );
            let (a0, a1) = (k.angle(k.origin), k.angle(k.value));
            let (a0, a1) = if a0 <= a1 { (a0, a1) } else { (a1, a0) };
            if g > 0.0 {
                p.arc(
                    c,
                    ring_r,
                    a0,
                    a1,
                    Stroke::new(w + 9.0, alpha(accent, 0.08 * g)),
                );
                p.arc(
                    c,
                    ring_r,
                    a0,
                    a1,
                    Stroke::new(w + 4.0, alpha(accent, 0.2 * g)),
                );
            }
            p.arc(c, ring_r, a0, a1, Stroke::new(w, accent));
            p.arc(
                c,
                ring_r,
                a0,
                a1,
                Stroke::new(w * 0.35, mix(accent, Color32::WHITE, 0.6)),
            );
        }
        if k.ticks > 1 {
            let n = k.ticks as usize;
            let tr = ring_r + if k.arc { 7.0 } else { 0.0 };
            for i in 0..n {
                let v = i as f32 / (n - 1) as f32;
                let lit = v <= k.value + 1e-4;
                let dir = Vec2::angled(k.angle(v));
                let col = if lit {
                    accent
                } else {
                    alpha(pal.text_dim, 0.55)
                };
                p.line_round([c + dir * tr, c + dir * (tr + 4.0)], Stroke::new(1.6, col));
            }
        }
        if k.end_dots {
            let dr = ring_r + if k.arc { 6.0 } else { 0.0 };
            for v in [0.0, 1.0] {
                p.circle_filled(
                    c + dr * Vec2::angled(k.angle(v)),
                    (r * 0.045).clamp(1.4, 2.2),
                    alpha(pal.text_dim, 0.8),
                );
            }
        }
        super::basic::knob_ring(p, k, pal, g);
        super::basic::knob_mod(p, k, pal, g);

        // skirt: a dark ring with a drop shadow
        p.soft_circle(
            c + Vec2::new(0.0, r * 0.12),
            r * 1.02,
            alpha(Color32::BLACK, 0.6),
            r * 0.25,
        );
        let skirt = kurbo::Circle::new(kpt(c), r as f64);
        p.fill_sweep(&skirt, c, |a| {
            let d = (a - LIGHT).cos();
            mix(
                Color32::from_rgb(14, 15, 18),
                Color32::from_rgb(92, 96, 104),
                (0.3 + 0.35 * d).clamp(0.0, 1.0),
            )
        });
        let cap_r = r * if k.size == KnobSize::Small {
            0.84
        } else {
            0.86
        };
        let (base, lit) = match k.style {
            KnobStyle::Brass => (
                Color32::from_rgb(58, 34, 18),
                Color32::from_rgb(214, 150, 96),
            ),
            KnobStyle::Silver => (
                Color32::from_rgb(90, 94, 100),
                Color32::from_rgb(232, 236, 240),
            ),
            _ => (
                Color32::from_rgb(30, 32, 37),
                Color32::from_rgb(150, 156, 166),
            ),
        };
        self.spun_cap(p, c, cap_r, base, lit);
        p.circle_stroke(c, cap_r, Stroke::new(1.0, alpha(Color32::BLACK, 0.6)));
        p.arc(
            c,
            cap_r - 0.8,
            LIGHT - 0.9,
            LIGHT + 0.9,
            Stroke::new(1.0, alpha(Color32::WHITE, 0.35)),
        );
        if k.state.hovered || k.state.active {
            p.circle_filled(
                c,
                cap_r,
                alpha(Color32::WHITE, if k.state.active { 0.06 } else { 0.03 }),
            );
        }

        // the pointer
        let dir = Vec2::angled(k.angle(k.value));
        let w = (r * 0.08).clamp(2.2, 4.4);
        let (r0, r1) = match k.size {
            KnobSize::Small => (0.3, 0.78),
            _ => (0.48, 0.8),
        };
        glow_line(
            p,
            c + dir * r * r0,
            c + dir * r * r1,
            w,
            accent,
            g * if k.state.active { 1.5 } else { 1.0 },
        );
    }

    fn fader(&self, p: &mut Painter<'_>, f: &FaderLook, pal: &Palette) {
        self.base.fader(p, f, pal)
    }

    fn button(&self, p: &mut Painter<'_>, b: &ButtonLook, pal: &Palette) -> Color32 {
        let rect = b.rect;
        let radius = match b.shape {
            ButtonShape::Round => rect.width().min(rect.height()) / 2.0,
            ButtonShape::Pill => rect.height() / 2.0,
            ButtonShape::Ghost => 6.0,
        };
        let g = self.glow_strength;
        if b.shape != ButtonShape::Ghost {
            p.soft_rect(
                rect.translate(Vec2::new(0.0, 2.0)),
                radius,
                alpha(Color32::BLACK, 0.5),
                5.0,
            );
            let lift = if b.state.active {
                -0.05
            } else if b.state.hovered {
                0.06
            } else {
                0.0
            };
            p.rrect_gradient(
                rect,
                radius,
                shade(Color32::from_rgb(44, 47, 53), lift),
                shade(Color32::from_rgb(22, 24, 28), lift),
            );
            p.rect_stroke(
                rect.shrink(0.5),
                radius,
                Stroke::new(1.0, alpha(Color32::WHITE, 0.09)),
            );
        } else if b.state.hovered {
            p.rect_filled(rect, radius, alpha(Color32::WHITE, 0.06));
        }
        if b.on {
            if g > 0.0 {
                p.rect_stroke(
                    rect.expand(1.5),
                    radius + 1.5,
                    Stroke::new(4.0, alpha(b.accent, 0.18 * g)),
                );
            }
            p.rect_stroke(rect, radius, Stroke::new(1.5, b.accent));
            mix(b.accent, Color32::WHITE, 0.25)
        } else if b.state.enabled {
            if b.state.hovered {
                pal.text
            } else {
                mix(pal.text, pal.text_dim, 0.35)
            }
        } else {
            alpha(pal.text_dim, 0.5)
        }
    }

    fn display(&self, p: &mut Painter<'_>, d: &DisplayLook, pal: &Palette) {
        let (rect, radius) = (d.rect, d.radius);
        p.soft_rect(
            rect.translate(Vec2::new(0.0, 2.0)),
            radius,
            alpha(Color32::BLACK, 0.5),
            6.0,
        );
        p.rect_filled(
            rect.expand(2.0),
            radius + 2.0,
            Color32::from_rgb(34, 36, 41),
        );
        p.rrect_gradient(rect, radius, mix(pal.screen, d.tint, 0.04), pal.screen);
        if d.lit {
            p.rect_stops(
                rect,
                radius,
                &[(0.0, alpha(d.tint, 0.16)), (0.6, alpha(d.tint, 0.0))],
                true,
            );
        }
        p.inner_shadow(rect, radius, 0.8);
        // glass sheen
        let sheen = Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.center().y));
        p.rect_stops(
            sheen.shrink(1.0),
            radius,
            &[
                (0.0, alpha(Color32::WHITE, 0.0)),
                (1.0, alpha(Color32::WHITE, 0.04)),
            ],
            true,
        );
        p.rect_stroke(rect, radius, Stroke::new(1.0, alpha(Color32::WHITE, 0.08)));
    }

    fn meter(&self, p: &mut Painter<'_>, m: &MeterLook, pal: &Palette) {
        let rect = m.rect;
        let vertical = m.orientation == Orientation::Vertical;
        let radius = rect.width().min(rect.height()).min(6.0) / 2.0;
        p.rect_filled(rect.expand(2.0), radius + 2.0, Color32::from_rgb(6, 7, 9));
        p.inner_shadow(rect.expand(2.0), radius + 2.0, 0.6);
        let along = if vertical {
            rect.height()
        } else {
            rect.width()
        };
        let cell = |a: f32, b: f32| {
            if vertical {
                Rect::from_min_max(
                    Pos2::new(rect.left(), rect.bottom() - b * along),
                    Pos2::new(rect.right(), rect.bottom() - a * along),
                )
            } else {
                Rect::from_min_max(
                    Pos2::new(rect.left() + a * along, rect.top()),
                    Pos2::new(rect.left() + b * along, rect.bottom()),
                )
            }
        };
        let level = m.level.clamp(0.0, 1.0);
        let lit_at = |t: f32| {
            if m.inverted {
                t >= 1.0 - level
            } else {
                t < level
            }
        };
        let colour_at = |t: f32| {
            let t = if m.inverted { 1.0 - t } else { t };
            gradient_stops(&m.stops, t)
        };
        let n = m
            .segments
            .map_or_else(|| (along / 5.0).max(4.0) as usize, |n| n as usize);
        let gap = (along / n as f32 * 0.28).clamp(0.8, 2.0) / along;
        for i in 0..n {
            let a = i as f32 / n as f32;
            let b = (i + 1) as f32 / n as f32 - gap;
            let mid = (a + b) / 2.0;
            let c = colour_at(mid);
            let r = cell(a, b);
            if lit_at(mid) {
                p.rect_filled(r, 1.0, c);
                p.rect_filled(
                    r.shrink(r.width().min(r.height()) * 0.3),
                    0.5,
                    alpha(Color32::WHITE, 0.25),
                );
            } else {
                p.rect_filled(r, 1.0, alpha(c, 0.1));
            }
        }
        if let Some(peak) = m.peak {
            let t = if m.inverted { 1.0 - peak } else { peak }.clamp(0.0, 1.0);
            let r = cell((t - 0.01).max(0.0), t);
            p.rect_filled(r, 0.0, mix(colour_at(t), Color32::WHITE, 0.3));
        }
        let _ = pal;
    }

    fn segmented(&self, p: &mut Painter<'_>, s: &SegmentedLook, _pal: &Palette) {
        let rect = s.rect;
        let radius = (rect.height() / 2.0).min(10.0);
        p.rect_filled(rect, radius, Color32::from_rgb(12, 13, 16));
        p.inner_shadow(rect, radius, 0.6);
        p.rect_stroke(rect, radius, Stroke::new(1.0, alpha(Color32::WHITE, 0.08)));
        let sel = s.selected.shrink(2.0);
        let g = self.glow_strength;
        p.rrect_gradient(
            sel,
            radius - 2.0,
            alpha(s.accent, 0.42),
            alpha(s.accent, 0.22),
        );
        if g > 0.0 {
            p.rect_stroke(
                sel.expand(1.0),
                radius - 1.0,
                Stroke::new(4.0, alpha(s.accent, 0.15 * g)),
            );
        }
        p.rect_stroke(sel, radius - 2.0, Stroke::new(1.5, s.accent));
    }

    fn switch(&self, p: &mut Painter<'_>, s: &SwitchLook, pal: &Palette) {
        let rect = s.rect;
        let vertical = rect.height() > rect.width();
        let radius = rect.width().min(rect.height()) / 2.0;
        let g = self.glow_strength;
        p.rect_filled(rect, radius, Color32::from_rgb(10, 11, 13));
        p.inner_shadow(rect, radius, 0.7);
        if s.on || s.t > 0.0 {
            p.rect_filled(rect, radius, alpha(s.accent, 0.28 * s.t));
            p.rect_stroke(rect, radius, Stroke::new(1.2, alpha(s.accent, 0.7 * s.t)));
        } else {
            p.rect_stroke(rect, radius, Stroke::new(1.0, alpha(Color32::WHITE, 0.08)));
        }
        let travel = if vertical {
            let (a, b) = (rect.bottom() - radius, rect.top() + radius);
            Pos2::new(rect.center().x, a + (b - a) * s.t)
        } else {
            let (a, b) = (rect.left() + radius, rect.right() - radius);
            Pos2::new(a + (b - a) * s.t, rect.center().y)
        };
        let kr = radius * 0.72;
        p.soft_circle(
            travel + Vec2::new(0.0, 1.5),
            kr,
            alpha(Color32::BLACK, 0.6),
            3.0,
        );
        p.disc_gradient(
            travel,
            kr,
            Color32::from_rgb(70, 74, 82),
            Color32::from_rgb(28, 30, 35),
        );
        let lamp = mix(pal.text_dim, s.accent, s.t);
        if s.t > 0.0 && g > 0.0 {
            p.soft_circle(travel, kr * 0.9, alpha(s.accent, 0.5 * s.t * g), kr * 0.8);
        }
        p.circle_filled(
            travel,
            kr * 0.55,
            if s.t > 0.5 {
                lamp
            } else {
                alpha(pal.text_dim, 0.6)
            },
        );
        if s.t > 0.5 {
            p.circle_filled(travel, kr * 0.25, mix(lamp, Color32::WHITE, 0.7));
        }
        if s.state.hovered {
            p.circle_filled(travel, kr, alpha(Color32::WHITE, 0.05));
        }
    }

    fn led(&self, p: &mut Painter<'_>, l: &LedLook, _pal: &Palette) {
        let (c, r) = (l.center, l.radius);
        let level = l.level.clamp(0.0, 1.0);
        p.circle_filled(c, r + 1.5, Color32::from_rgb(12, 13, 15));
        p.circle_filled(
            c,
            r,
            mix(
                Color32::from_rgb(40, 34, 30),
                mix(l.color, Color32::BLACK, 0.5),
                0.3,
            ),
        );
        if level > 0.0 {
            let g = self.glow_strength;
            if g > 0.0 {
                p.soft_circle(c, r * 1.6, alpha(l.color, 0.45 * level * g), r * 1.6);
            }
            p.circle_filled(c, r, alpha(l.color, level));
            p.circle_filled(
                c,
                r * 0.45,
                alpha(mix(l.color, Color32::WHITE, 0.75), level),
            );
        }
        p.circle_filled(
            c - Vec2::new(r * 0.3, r * 0.35),
            r * 0.28,
            alpha(Color32::WHITE, 0.25),
        );
    }

    fn label_color(&self, on: bool, hovered: bool, accent: Color32, pal: &Palette) -> Color32 {
        if on {
            mix(accent, Color32::WHITE, 0.55)
        } else if hovered {
            pal.text
        } else {
            mix(pal.text, pal.text_dim, 0.4)
        }
    }

    fn handle(&self, p: &mut Painter<'_>, h: &HandleLook, pal: &Palette) {
        self.base.handle(p, h, pal)
    }

    fn pad(&self, p: &mut Painter<'_>, d: &PadLook, pal: &Palette) {
        self.base.pad(p, d, pal)
    }

    fn key(&self, p: &mut Painter<'_>, k: &KeyLook, pal: &Palette) {
        self.base.key(p, k, pal)
    }

    fn rail(&self, p: &mut Painter<'_>, r: &RailLook<'_>, pal: &Palette) {
        self.base.rail(p, r, pal)
    }

    fn vu_meter(&self, p: &mut Painter<'_>, v: &VuLook<'_>, pal: &Palette) {
        self.base.vu_meter(p, v, pal)
    }
}
