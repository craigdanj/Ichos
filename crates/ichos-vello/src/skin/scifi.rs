//! Sci-fi skin: deep-navy glass panels with hairline cobalt edges, title
//! strips, luminous cyan value arcs and tick rings, slim glowing rails and
//! segmented meters. Made for [`Palette::scifi`](crate::Palette::scifi);
//! the accents come from the widgets, so any palette works.

use super::*;
use crate::paint::*;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};

/// Deep-space instrument panels: navy glass, cobalt hairlines, cyan light.
#[derive(Clone, Copy, Debug)]
pub struct SciFiSkin {
    /// Bloom around lit arcs, rails, segments and curves (0 for none).
    pub glow_strength: f32,
    /// The largest corner radius a panel gets: the look is tight and
    /// technical.
    pub max_radius: f32,
    /// A fine tick ring around medium and large knobs.
    pub knob_ticks: bool,
}

impl Default for SciFiSkin {
    fn default() -> Self {
        Self {
            glow_strength: 1.0,
            max_radius: 8.0,
            knob_ticks: true,
        }
    }
}

/// A line of light: a soft bloom, then a bright core.
fn lit_line(p: &mut Painter<'_>, pts: &[Pos2], width: f32, color: Color32, glow: f32) {
    if pts.len() < 2 {
        return;
    }
    if glow > 0.0 {
        for (w, a) in [(width + 8.0, 0.05), (width + 4.5, 0.1), (width + 2.0, 0.2)] {
            p.line_rounded(pts, Stroke::new(w, alpha(color, a * glow)));
        }
    }
    p.line_rounded(pts, Stroke::new(width, color));
}

/// An inside stroke: `rect`'s edge, drawn within it.
fn edge(p: &mut Painter<'_>, rect: Rect, r: f32, width: f32, color: Color32) {
    let k = width * 0.5;
    p.rect_stroke(rect.shrink(k), (r - k).max(0.0), Stroke::new(width, color));
}

/// Corner brackets on `rect`: an L of `len` at each corner.
fn brackets(p: &mut Painter<'_>, rect: Rect, len: f32, width: f32, color: Color32) {
    let (l, r, t, b) = (rect.left(), rect.right(), rect.top(), rect.bottom());
    for (x, y, dx, dy) in [
        (l, t, 1.0, 1.0),
        (r, t, -1.0, 1.0),
        (l, b, 1.0, -1.0),
        (r, b, -1.0, -1.0),
    ] {
        p.line_rounded(
            &[
                Pos2::new(x, y + dy * len),
                Pos2::new(x, y),
                Pos2::new(x + dx * len, y),
            ],
            Stroke::new(width, color),
        );
    }
}

/// A raised lip with slanted ends along a panel's top (`down` = 1) or
/// bottom (`down` = -1) edge, from `x0` to `x1`.
fn lip(p: &mut Painter<'_>, y: f32, x0: f32, x1: f32, down: f32, fill: Color32, line: Color32) {
    let d = 4.0 * down;
    p.polygon(
        &[
            Pos2::new(x0, y),
            Pos2::new(x1, y),
            Pos2::new(x1 - 5.0, y + d),
            Pos2::new(x0 + 5.0, y + d),
        ],
        fill,
    );
    p.line_segment(
        [Pos2::new(x0 + 5.0, y + d), Pos2::new(x1 - 5.0, y + d)],
        Stroke::new(1.0, line),
    );
}

impl SciFiSkin {
    /// A module's instrument frame: an inset hairline, corner brackets and
    /// a lip along the top and bottom edges.
    fn frame(&self, p: &mut Painter<'_>, rect: Rect, r: f32, pal: &Palette) {
        let small = rect.width().min(rect.height());
        if small < 70.0 {
            return;
        }
        let inner = rect.shrink(6.0);
        edge(
            p,
            inner,
            (r - 3.0).max(2.0),
            1.0,
            alpha(pal.highlight, 0.45),
        );
        let len = (small * 0.1).clamp(7.0, 14.0);
        brackets(
            p,
            inner,
            len,
            1.4,
            alpha(mix(pal.highlight, pal.text_dim, 0.5), 0.9),
        );
        let fill = alpha(shade(pal.highlight, 0.05), 0.95);
        let line = alpha(mix(pal.highlight, pal.text_dim, 0.35), 0.8);
        let w = rect.width();
        lip(
            p,
            rect.top() + 1.0,
            rect.left() + w * 0.3,
            rect.right() - w * 0.3,
            1.0,
            fill,
            line,
        );
        lip(
            p,
            rect.bottom() - 1.0,
            rect.left() + w * 0.36,
            rect.right() - w * 0.36,
            -1.0,
            fill,
            line,
        );
    }

    /// A tall VU face: a dial over a dark plate, with a domed pivot on the
    /// seam lit from behind in the meter's tint, a steel scale running into
    /// a red zone, a cream needle and an amber peak lamp.
    fn vu_panel(&self, p: &mut Painter<'_>, v: &VuLook<'_>, pal: &Palette) {
        use std::f32::consts::PI;
        let rect = v.rect;
        let w = rect.width();
        let glow = self.glow_strength;
        let red = Color32::from_rgb(255, 84, 104);
        let steel = Color32::from_rgb(0xA6, 0xBE, 0xD6);
        let amber = Color32::from_rgb(255, 176, 48);
        p.rrect_gradient(rect, 6.0, shade(pal.screen, 0.08), shade(pal.screen, -0.1));
        let seam = rect.top() + (rect.height() * 0.6).min(w * 1.05);
        let pivot = Pos2::new(rect.center().x, seam);
        let dial = Rect::from_min_max(rect.min, Pos2::new(rect.right(), seam));
        let hump = (w * 0.15).max(8.0);
        let radius = (w * 0.58).min((seam - rect.top() - 12.0) / 1.28);
        let ang = basic::vu_angle;
        p.clipped(dial.shrink(1.0), |p| {
            // The backlight rising behind the pivot.
            if glow > 0.0 {
                p.soft_circle(pivot, w * 0.3, alpha(v.tint, 0.28 * glow), w * 0.3);
            }
            // The scale: a steel band to 0, a red one past it, a fine inner
            // arc and the marks.
            p.arc(
                pivot,
                radius,
                ang(0.0),
                ang(v.zero),
                Stroke::new(3.0, steel),
            );
            p.arc(pivot, radius, ang(v.zero), ang(1.0), Stroke::new(4.0, red));
            p.arc(
                pivot,
                radius * 0.86,
                ang(0.0),
                ang(1.0),
                Stroke::new(1.0, alpha(pal.text_dim, 0.6)),
            );
            for (t, label) in v.marks {
                let d = angled(ang(*t));
                let major = !label.is_empty();
                let hot = *t > v.zero;
                let col = if hot { red } else { steel };
                let (r0, r1) = if major {
                    (radius * 0.9, radius * 1.08)
                } else {
                    (radius * 0.94, radius * 1.04)
                };
                p.line_segment(
                    [pivot + d * r0, pivot + d * r1],
                    Stroke::new(if major { 1.5 } else { 1.0 }, col),
                );
                if major {
                    let ink = if hot { red } else { pal.text };
                    p.text(
                        pivot + d * radius * 1.2,
                        Align2::CENTER_CENTER,
                        label,
                        &v.scale_font.color(ink),
                    );
                }
            }
            p.text(
                Pos2::new(pivot.x, pivot.y - radius * 0.56),
                Align2::CENTER_CENTER,
                v.label,
                &v.label_font.color(alpha(pal.text, 0.85)),
            );
            // The needle, from the dome to just past the scale.
            let d = angled(ang(v.needle));
            let (base, tip) = (pivot + d * hump * 0.8, pivot + d * radius * 1.06);
            let cream = Color32::from_rgb(255, 238, 205);
            if glow > 0.0 {
                p.line_round([base, tip], Stroke::new(5.0, alpha(amber, 0.18 * glow)));
            }
            p.line_round([base, tip], Stroke::new(1.8, cream));
        });
        // The plate below the seam, with two screws.
        let plate = Rect::from_min_max(Pos2::new(rect.left(), seam), rect.max);
        p.clipped_rounded(rect, 6.0, |p| {
            p.rect_filled(plate, 0.0, shade(pal.screen, -0.12));
        });
        p.line_segment(
            [
                Pos2::new(rect.left() + 1.0, seam),
                Pos2::new(rect.right() - 1.0, seam),
            ],
            Stroke::new(1.0, alpha(pal.highlight, 0.9)),
        );
        for x in [rect.left() + w * 0.15, rect.right() - w * 0.15] {
            let c = Pos2::new(x, seam + (w * 0.11).min(plate.height() * 0.4));
            p.circle_filled(c, (w * 0.035).max(2.5), shade(pal.highlight, 0.1));
        }
        // The dome over the needle's root.
        p.clipped(dial.expand2(Vec2::new(0.0, 0.0)), |p| {
            p.circle_filled(pivot, hump, shade(pal.screen, -0.12));
        });
        p.arc(
            pivot,
            hump,
            -PI,
            0.0,
            Stroke::new(1.5, alpha(pal.highlight, 1.0)),
        );
        p.circle_filled(
            Pos2::new(pivot.x, pivot.y - hump * 0.45),
            (hump * 0.22).max(2.0),
            shade(pal.highlight, 0.2),
        );
        edge(p, rect, 6.0, 1.0, alpha(pal.highlight, 0.9));
        // The peak lamp, always faintly warm.
        let lamp = Pos2::new(rect.right() - 12.0, rect.top() + 12.0);
        let level = if v.peak { 1.0 } else { 0.35 };
        self.led(
            p,
            &LedLook {
                center: lamp,
                radius: 4.0,
                color: amber,
                level,
            },
            pal,
        );
    }

    /// Pills and circles stay round; everything else is squared off.
    fn radius(&self, r: f32, rect: Rect) -> f32 {
        let half = rect.width().min(rect.height()) * 0.5;
        if r >= half - 0.5 {
            half
        } else {
            r.min(self.max_radius)
        }
    }

    /// A navy glass panel: a vertical sheen, a hairline edge and a faint
    /// highlight along the top.
    fn panel(
        &self,
        p: &mut Painter<'_>,
        rect: Rect,
        r: f32,
        top: Color32,
        bottom: Color32,
        rim: Color32,
    ) {
        p.rrect_gradient(rect, r, top, bottom);
        edge(p, rect, r, 1.0, rim);
        let hl = Rect::from_min_max(
            rect.min + Vec2::new(r.max(2.0), 1.0),
            Pos2::new(rect.right() - r.max(2.0), rect.top() + 2.0),
        );
        p.rect_filled(hl, 0.0, Color32::from_rgba_unmultiplied(120, 200, 255, 14));
    }
}

impl Skin for SciFiSkin {
    fn name(&self) -> &'static str {
        "sci-fi"
    }

    fn glow(&self) -> f32 {
        self.glow_strength
    }

    fn surface(&self, p: &mut Painter<'_>, s: &SurfaceLook, pal: &Palette) {
        let rect = s.rect;
        let r = self.radius(s.radius, rect);
        match s.kind {
            SurfaceKind::Chassis => {
                p.soft_rect(
                    rect.translate(Vec2::new(0.0, 10.0)),
                    r,
                    alpha(pal.shadow, 0.9),
                    28.0,
                );
                self.panel(
                    p,
                    rect,
                    r,
                    shade(pal.chassis, 0.06),
                    shade(pal.chassis, -0.12),
                    alpha(pal.chassis_rim, 0.9),
                );
                // A faint cyan edge-light, as if lit from within, and a
                // second bevel line just inside.
                edge(
                    p,
                    rect.shrink(1.0),
                    (r - 1.0).max(0.0),
                    1.0,
                    alpha(pal.accent, 0.06),
                );
                edge(
                    p,
                    rect.shrink(5.0),
                    (r - 5.0).max(2.0),
                    1.0,
                    alpha(pal.highlight, 0.5),
                );
            }
            SurfaceKind::Module => {
                p.soft_rect(
                    rect.translate(Vec2::new(0.0, 4.0)),
                    r,
                    alpha(pal.shadow, 0.55),
                    12.0,
                );
                let module = s.tint.map_or(pal.module, |t| mix(pal.module, t, 0.12));
                self.panel(
                    p,
                    rect,
                    r,
                    shade(module, 0.12),
                    shade(module, -0.1),
                    alpha(pal.highlight, 0.95),
                );
            }
            SurfaceKind::Screen => {
                p.rect_filled(rect, r, pal.screen);
                // A gentle vignette, then a cobalt bezel line.
                p.inner_shadow(rect, r, 0.6);
                edge(p, rect, r, 1.0, alpha(pal.highlight, 0.9));
                edge(
                    p,
                    rect.shrink(1.0),
                    (r - 1.0).max(0.0),
                    1.0,
                    alpha(pal.accent, 0.05),
                );
            }
            SurfaceKind::Well => {
                p.rect_filled(rect, r, pal.well);
                edge(p, rect, r, 1.0, alpha(pal.highlight, 0.7));
            }
        }
    }

    fn module_frame(&self, p: &mut Painter<'_>, rect: Rect, radius: f32, pal: &Palette) {
        self.frame(p, rect, self.radius(radius, rect), pal);
    }

    fn knob(&self, p: &mut Painter<'_>, k: &KnobLook, pal: &Palette) {
        let (c, r) = (k.center, k.radius);
        let enabled = k.state.enabled;
        let accent = if enabled {
            k.accent
        } else {
            mix(k.accent, pal.text_dim, 0.7)
        };
        let small = k.size == KnobSize::Small;
        let glow = self.glow_strength * if enabled { 1.0 } else { 0.3 };
        let lo = k.origin.min(k.value).clamp(0.0, 1.0);
        let hi = k.origin.max(k.value).clamp(0.0, 1.0);

        // A halo behind it.
        p.soft_circle(
            c + Vec2::new(0.0, r * 0.12),
            r * 0.95,
            alpha(pal.shadow, 0.7),
            r * 0.4,
        );

        // A fine tick ring, lit through the value.
        if self.knob_ticks && !small {
            let n = ((r * 0.9) as usize).clamp(24, 48);
            for i in 0..=n {
                let t = i as f32 / n as f32;
                let d = angled(k.angle(t));
                let on = t >= lo - 1e-4 && t <= hi + 1e-4;
                let major = i % (n / 4).max(1) == 0;
                let r0 = r * if major { 0.86 } else { 0.9 };
                let col = if on {
                    alpha(accent, 0.95)
                } else {
                    alpha(pal.text_dim, if major { 0.6 } else { 0.32 })
                };
                let w = if major { 1.4 } else { 1.0 };
                p.line_segment([c + d * r0, c + d * r * 0.99], Stroke::new(w, col));
            }
        }

        // A small knob that asks for its arc shows it like a larger one.
        let dashes = small && !k.arc;
        let small = small && !k.arc;
        // Small knobs get a ring of dashes outside, like a dial's marks.
        if dashes {
            let n = 11;
            for i in 0..n {
                let t = i as f32 / (n - 1) as f32;
                let d = angled(k.angle(t));
                let on = t >= lo - 1e-4 && t <= hi + 1e-4 && hi > lo;
                let col = if on {
                    alpha(accent, 0.9)
                } else {
                    alpha(pal.text_dim, 0.55)
                };
                p.line_segment([c + d * r * 0.94, c + d * r * 1.14], Stroke::new(1.0, col));
            }
        }

        // The value arc: a faintly lit track and the bright span.
        let ar = if small {
            r * 0.84
        } else if self.knob_ticks {
            r * 0.78
        } else {
            r * 0.86
        };
        let aw = if small {
            (r * 0.1).clamp(1.5, 2.5)
        } else {
            (r * 0.09).clamp(2.0, 4.5)
        };
        if !small {
            p.arc(
                c,
                ar,
                k.angle(0.0),
                k.angle(1.0),
                Stroke::new(aw, mix(shade(pal.well, 0.3), accent, 0.18)),
            );
        }
        if hi > lo {
            let pts = arc_points(c, ar, k.angle(lo), k.angle(hi));
            lit_line(p, &pts, aw, accent, glow);
            if !small {
                // A brighter core along the leading half.
                let n = pts.len();
                p.line_rounded(
                    &pts[n / 2..],
                    Stroke::new(aw * 0.45, mix(accent, Color32::WHITE, 0.45)),
                );
            }
        }
        // A bright mark at the origin of a centred knob.
        if !small && k.origin > 0.01 && k.origin < 0.99 {
            let d = angled(k.angle(k.origin));
            p.line_round(
                [c + d * (ar - aw), c + d * (ar + aw * 1.6)],
                Stroke::new(2.0, mix(accent, Color32::WHITE, 0.3)),
            );
        }

        // Ring requests (ticks, an LED ring) and modulation sit outside.
        let rings = KnobLook {
            ticks: if self.knob_ticks && !small {
                0
            } else {
                k.ticks
            },
            ..*k
        };
        basic::knob_ring(p, &rings, pal, glow);
        basic::knob_mod(p, k, pal, glow);

        // The cap: a dark face in a brushed-steel bezel, with a soft sheen.
        let cap = if small {
            r * 0.66
        } else if self.knob_ticks {
            r * 0.6
        } else {
            r * 0.66
        };
        let hover = if k.state.hovered && enabled {
            0.08
        } else {
            0.0
        };
        let bezel = (cap * 0.12).clamp(1.5, 3.5);
        p.soft_circle(
            c + Vec2::new(0.0, cap * 0.15),
            cap + bezel,
            alpha(pal.shadow, 0.8),
            cap * 0.3,
        );
        p.disc_gradient(
            c,
            cap + bezel,
            shade(Color32::from_rgb(0x9A, 0xB0, 0xC8), hover),
            Color32::from_rgb(0x22, 0x2E, 0x3E),
        );
        p.disc_gradient(c, cap, shade(pal.knob, 0.14 + hover), shade(pal.knob, -0.5));
        p.disc_radial(
            c + Vec2::new(0.0, -cap * 0.4),
            cap * 0.7,
            Color32::from_rgba_unmultiplied(160, 215, 255, 26),
            Color32::TRANSPARENT,
        );
        p.circle_stroke(c, cap + bezel, Stroke::new(1.0, alpha(Color32::BLACK, 0.6)));
        if k.state.active {
            p.circle_stroke(c, cap, Stroke::new(1.0, alpha(accent, 0.7)));
        }

        // The pointer: a line of light from near the centre to the rim.
        let dir = angled(k.angle(k.value));
        let pw = (r * 0.075).clamp(1.6, 3.0);
        let (p0, p1) = (c + dir * cap * 0.22, c + dir * cap * 0.9);
        if glow > 0.0 {
            p.line_round([p0, p1], Stroke::new(pw + 3.0, alpha(accent, 0.22 * glow)));
        }
        p.line_round([p0, p1], Stroke::new(pw, mix(accent, Color32::WHITE, 0.35)));
        if k.end_dots {
            for v in [0.0, 1.0] {
                p.circle_filled(c + angled(k.angle(v)) * (r + 4.0), 1.4, pal.text_dim);
            }
        }
    }

    fn fader(&self, p: &mut Painter<'_>, f: &FaderLook, pal: &Palette) {
        let vertical = f.orientation == Orientation::Vertical;
        let (t0, t1) = f.travel();
        let accent = if f.state.enabled {
            f.accent
        } else {
            pal.text_dim
        };
        let cross = if vertical {
            f.rect.width()
        } else {
            f.rect.height()
        };
        // A slim recessed rail with end markers.
        let rail_w = (cross * 0.12).clamp(3.0, 5.0);
        p.line_round(
            [t0, t1],
            Stroke::new(rail_w + 2.0, alpha(pal.highlight, 0.8)),
        );
        p.line_round([t0, t1], Stroke::new(rail_w, pal.well));
        let n = if vertical {
            Vec2::new(1.0, 0.0)
        } else {
            Vec2::new(0.0, 1.0)
        };
        for e in [t0, t1] {
            p.line_segment(
                [e - n * cross * 0.2, e + n * cross * 0.2],
                Stroke::new(1.0, alpha(pal.text_dim, 0.6)),
            );
        }
        // Graduations beside the rail.
        for i in 0..=20 {
            let q = t0 + (t1 - t0) * (i as f32 / 20.0);
            let len = cross * if i % 5 == 0 { 0.16 } else { 0.09 };
            let off = cross * 0.26;
            p.line_segment(
                [q - n * off, q - n * (off + len)],
                Stroke::new(1.0, alpha(pal.text_dim, 0.45)),
            );
        }
        let tc = f.thumb_center();
        // Light runs up to the meter's level if it has one, else the thumb.
        let lv = f.meter.map_or(tc, |l| t0 + (t1 - t0) * l.clamp(0.0, 1.0));
        if (lv - t0).length() > 0.5 {
            lit_line(p, &[t0, lv], rail_w - 1.0, accent, self.glow_strength);
        }
        // The thumb: a steel cap with grip lines and a lit centre line.
        let long = (cross * 0.75).clamp(18.0, 34.0);
        let size = if vertical {
            Vec2::new(long, 14.0)
        } else {
            Vec2::new(14.0, long)
        };
        let thumb = Rect::from_center_size(tc, size);
        p.soft_rect(
            thumb.translate(Vec2::new(0.0, 3.0)),
            3.0,
            alpha(pal.shadow, 0.9),
            6.0,
        );
        let lift = if f.state.hovered || f.state.active {
            0.12
        } else {
            0.0
        };
        p.rrect_gradient(
            thumb,
            3.0,
            shade(Color32::from_rgb(0x9C, 0xB0, 0xC6), lift),
            shade(Color32::from_rgb(0x4A, 0x5E, 0x76), lift),
        );
        edge(p, thumb, 3.0, 1.0, alpha(Color32::BLACK, 0.5));
        let along = if vertical {
            Vec2::new(0.0, 1.0)
        } else {
            Vec2::new(1.0, 0.0)
        };
        let half = if vertical { size.x } else { size.y } * 0.5 - 3.0;
        for j in [-3.5f32, 3.5] {
            let q = tc + along * j;
            p.line_segment(
                [q - n * half, q + n * half],
                Stroke::new(1.0, Color32::from_black_alpha(90)),
            );
        }
        let line = if f.state.active {
            mix(accent, Color32::WHITE, 0.4)
        } else {
            accent
        };
        p.line_segment([tc - n * half, tc + n * half], Stroke::new(1.5, line));
    }

    fn button(&self, p: &mut Painter<'_>, b: &ButtonLook, pal: &Palette) -> Color32 {
        let rect = b.rect;
        let accent = b.accent;
        match b.shape {
            ButtonShape::Ghost => {
                if b.state.hovered {
                    p.rect_filled(rect, 4.0, alpha(accent, 0.08));
                }
            }
            ButtonShape::Round => {
                let c = rect.center();
                let r = rect.width().min(rect.height()) * 0.5 - 1.0;
                let glow = self.glow_strength;
                p.soft_circle(c + Vec2::new(0.0, 2.0), r, alpha(pal.shadow, 0.8), 5.0);
                if b.on {
                    p.soft_circle(c, r + 1.0, alpha(accent, 0.35 * glow), 10.0);
                }
                // A brushed-steel bezel, then a dark glass face inside it.
                let lift = if b.state.hovered { 0.08 } else { 0.0 };
                p.disc_gradient(
                    c,
                    r,
                    shade(Color32::from_rgb(0xAE, 0xC2, 0xD8), lift),
                    Color32::from_rgb(0x2A, 0x38, 0x4A),
                );
                let face = r - (r * 0.17).clamp(3.0, 6.0);
                let (top, bottom) = if b.on {
                    (
                        mix(Color32::from_rgb(0x1E, 0x2C, 0x40), accent, 0.12),
                        Color32::from_rgb(0x0A, 0x12, 0x1E),
                    )
                } else {
                    (
                        shade(Color32::from_rgb(0x22, 0x31, 0x46), lift),
                        Color32::from_rgb(0x0C, 0x14, 0x20),
                    )
                };
                p.disc_gradient(c, face, top, bottom);
                p.circle_stroke(c, r - 0.5, Stroke::new(1.0, alpha(Color32::BLACK, 0.55)));
                if b.on {
                    p.circle_stroke(c, face, Stroke::new(2.0, accent));
                    p.circle_stroke(c, r - 0.5, Stroke::new(1.0, alpha(accent, 0.6)));
                } else {
                    p.circle_stroke(c, face, Stroke::new(1.0, alpha(Color32::BLACK, 0.6)));
                }
            }
            ButtonShape::Pill => {
                let r = 4.0f32.min(rect.height() * 0.5);
                if b.on {
                    p.soft_rect(rect, r, alpha(accent, 0.22 * self.glow_strength), 10.0);
                    p.rrect_gradient(
                        rect,
                        r,
                        mix(pal.module, accent, 0.22),
                        mix(pal.well, accent, 0.12),
                    );
                    edge(p, rect, r, 1.0, accent);
                } else {
                    p.rrect_gradient(rect, r, shade(pal.module, 0.1), shade(pal.module, -0.08));
                    edge(p, rect, r, 1.0, pal.highlight);
                    if b.state.hovered {
                        p.rect_filled(rect, r, alpha(accent, 0.06));
                    }
                }
            }
        }
        let own_colour = accent != pal.accent;
        if b.on {
            mix(accent, Color32::WHITE, 0.2)
        } else if b.shape == ButtonShape::Round && own_colour {
            // A transport's record or play keeps its colour when off.
            mix(accent, pal.text, 0.2)
        } else if b.state.hovered {
            pal.text
        } else {
            mix(pal.text_dim, pal.text, 0.55)
        }
    }

    fn display(&self, p: &mut Painter<'_>, d: &DisplayLook, pal: &Palette) {
        let rect = d.rect;
        let r = self.radius(d.radius, rect);
        let tint = if d.lit { d.tint } else { pal.text_dim };
        p.rect_filled(
            rect,
            r,
            mix(pal.screen, tint, if d.lit { 0.08 } else { 0.02 }),
        );
        // Scan lines.
        p.clipped_rounded(rect.shrink(1.0), (r - 1.0).max(0.0), |p| {
            let mut y = rect.top() + 2.0;
            while y < rect.bottom() {
                p.line_segment(
                    [Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)],
                    Stroke::new(1.0, alpha(tint, 0.035)),
                );
                y += 3.0;
            }
        });
        p.inner_shadow(rect, r, 0.5);
        edge(
            p,
            rect,
            r,
            1.0,
            alpha(tint, if d.lit { 0.55 } else { 0.25 }),
        );
        if d.lit && self.glow_strength > 0.0 {
            p.soft_rect(rect, r, alpha(tint, 0.05 * self.glow_strength), 10.0);
        }
        // A wide readout (a counter, a clock) is bracketed.
        if d.lit && rect.width() > rect.height() * 3.0 {
            let len = (rect.height() * 0.35).clamp(6.0, 14.0);
            brackets(
                p,
                rect.expand(3.0),
                len,
                2.0,
                mix(tint, Color32::WHITE, 0.15),
            );
        }
    }

    fn meter(&self, p: &mut Painter<'_>, m: &MeterLook, pal: &Palette) {
        let vertical = m.orientation == Orientation::Vertical;
        let r = m.rect;
        p.rect_filled(r, 2.0, pal.well);
        edge(p, r, 2.0, 1.0, alpha(pal.highlight, 0.8));
        let inner = r.shrink(2.0);
        let len = if vertical {
            inner.height()
        } else {
            inner.width()
        };
        let n = m
            .segments
            .map_or(((len / 5.0) as usize).max(4), |s| s as usize);
        let gap = 1.5;
        let seg = (len - gap * (n as f32 - 1.0)) / n as f32;
        let level = m.level.clamp(0.0, 1.0);
        let peak = m
            .peak
            .map(|pk| ((pk.clamp(0.0, 1.0) * n as f32).ceil() as usize).clamp(1, n) - 1);
        for i in 0..n {
            let t = (i as f32 + 0.5) / n as f32;
            let lit = if m.inverted {
                1.0 - t < level
            } else {
                t < level
            };
            let a = i as f32 * (seg + gap);
            let cell = match (vertical, m.inverted) {
                (true, false) => Rect::from_min_max(
                    Pos2::new(inner.left(), inner.bottom() - a - seg),
                    Pos2::new(inner.right(), inner.bottom() - a),
                ),
                (true, true) => Rect::from_min_max(
                    Pos2::new(inner.left(), inner.top() + a),
                    Pos2::new(inner.right(), inner.top() + a + seg),
                ),
                (false, false) => Rect::from_min_max(
                    Pos2::new(inner.left() + a, inner.top()),
                    Pos2::new(inner.left() + a + seg, inner.bottom()),
                ),
                (false, true) => Rect::from_min_max(
                    Pos2::new(inner.right() - a - seg, inner.top()),
                    Pos2::new(inner.right() - a, inner.bottom()),
                ),
            };
            let col = gradient_stops(&m.stops, if m.inverted { 1.0 - t } else { t });
            if lit {
                if self.glow_strength > 0.0 {
                    p.soft_rect(cell, 1.0, alpha(col, 0.18 * self.glow_strength), 4.0);
                }
                p.rect_filled(cell, 1.0, col);
            } else if Some(i) == peak && !m.inverted {
                p.rect_filled(cell, 1.0, alpha(col, 0.85));
            } else {
                p.rect_filled(cell, 1.0, alpha(col, 0.09));
            }
        }
    }

    fn handle(&self, p: &mut Painter<'_>, h: &HandleLook, pal: &Palette) {
        let r = h.radius
            + if h.state.hovered || h.selected {
                1.0
            } else {
                0.0
            };
        if self.glow_strength > 0.0 {
            p.soft_circle(
                h.center,
                r + 2.0,
                alpha(h.color, 0.3 * self.glow_strength),
                8.0,
            );
        }
        p.circle_filled(h.center, r, alpha(pal.screen, 0.9));
        p.circle_stroke(h.center, r - 0.8, Stroke::new(1.6, h.color));
        let dot = mix(h.color, Color32::WHITE, if h.selected { 0.6 } else { 0.2 });
        p.circle_filled(h.center, (r * 0.42).max(1.5), dot);
    }

    fn pad(&self, p: &mut Painter<'_>, d: &PadLook, pal: &Palette) {
        let r = self.radius(d.radius, d.rect).min(4.0);
        let lvl = if d.on { d.level.clamp(0.25, 1.0) } else { 0.0 };
        let rect = d.rect;
        if d.on && self.glow_strength > 0.0 && d.kind != PadKind::Cell {
            p.soft_rect(
                rect,
                r,
                alpha(d.accent, 0.3 * lvl * self.glow_strength),
                10.0,
            );
        }
        let raised = d.kind != PadKind::Cell;
        let lift = if d.state.hovered { 0.08 } else { 0.0 };
        if raised {
            p.soft_rect(
                rect.translate(Vec2::new(0.0, 2.0)),
                r,
                alpha(pal.shadow, 0.6),
                4.0,
            );
        }
        let (top, bottom) = match (d.kind, d.on) {
            (PadKind::Pad, false) => {
                // Blue-steel glass.
                let steel = mix(pal.knob, Color32::from_rgb(0x8C, 0xA6, 0xC2), 0.42);
                (shade(steel, 0.08 + lift), shade(steel, -0.3 + lift))
            }
            (PadKind::Chip, false) => (shade(pal.module, 0.3 + lift), shade(pal.module, 0.02)),
            (_, true) if raised => {
                let lit = mix(pal.well, d.accent, 0.35 + 0.55 * lvl);
                (shade(lit, 0.15), shade(lit, -0.15))
            }
            (_, true) => {
                let lit = mix(pal.well, d.accent, 0.25 + 0.5 * lvl);
                (lit, lit)
            }
            (_, false) => {
                let well = if d.state.hovered {
                    shade(pal.well, 0.25)
                } else {
                    pal.well
                };
                (well, well)
            }
        };
        p.rrect_gradient(rect, r, top, bottom);
        if d.kind == PadKind::Pad {
            // A sheen over the upper half of the glass.
            let sheen = Rect::from_min_max(
                rect.min + Vec2::splat(2.0),
                Pos2::new(rect.right() - 2.0, rect.center().y),
            );
            p.rrect_gradient(
                sheen,
                (r - 1.0).max(0.0),
                Color32::from_rgba_unmultiplied(210, 235, 255, if d.on { 50 } else { 26 }),
                Color32::TRANSPARENT,
            );
        }
        if raised {
            // A highlight along the top edge.
            p.line_segment(
                [
                    Pos2::new(rect.left() + r, rect.top() + 1.0),
                    Pos2::new(rect.right() - r, rect.top() + 1.0),
                ],
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(200, 230, 255, 30)),
            );
        }
        let rim = if d.on {
            mix(d.accent, Color32::WHITE, 0.2)
        } else if raised {
            alpha(Color32::BLACK, 0.55)
        } else {
            alpha(pal.highlight, 0.9)
        };
        edge(p, rect, r, 1.0, rim);
    }

    fn key(&self, p: &mut Painter<'_>, k: &KeyLook, pal: &Palette) {
        let rect = k.rect;
        let accent = k.highlight.unwrap_or(pal.accent);
        if k.black {
            let (top, bottom) = if k.pressed {
                (mix(pal.well, accent, 0.6), mix(pal.well, accent, 0.35))
            } else if k.state.hovered {
                (
                    Color32::from_rgb(0x3A, 0x42, 0x4E),
                    Color32::from_rgb(0x16, 0x1B, 0x22),
                )
            } else {
                (
                    Color32::from_rgb(0x2E, 0x35, 0x40),
                    Color32::from_rgb(0x0E, 0x12, 0x18),
                )
            };
            p.soft_rect(
                rect.translate(Vec2::new(1.0, 2.0)),
                2.0,
                alpha(pal.shadow, 0.7),
                4.0,
            );
            p.rrect_gradient(rect, 2.0, top, bottom);
            // A gloss down the middle and a lighter tip.
            let gloss = Rect::from_min_max(
                Pos2::new(rect.left() + rect.width() * 0.3, rect.top() + 2.0),
                Pos2::new(rect.right() - rect.width() * 0.3, rect.bottom() - 6.0),
            );
            p.rect_filled(
                gloss,
                1.0,
                Color32::from_rgba_unmultiplied(200, 220, 240, 14),
            );
            let tip = Rect::from_min_max(
                Pos2::new(rect.left() + 2.0, rect.bottom() - 6.0),
                Pos2::new(rect.right() - 2.0, rect.bottom() - 2.0),
            );
            p.rect_filled(tip, 1.0, Color32::from_rgba_unmultiplied(200, 220, 240, 22));
            edge(p, rect, 2.0, 1.0, alpha(Color32::BLACK, 0.8));
        } else {
            let (top, bottom) = if k.pressed {
                (
                    mix(Color32::from_rgb(0x66, 0x74, 0x84), accent, 0.55),
                    mix(Color32::from_rgb(0x48, 0x54, 0x62), accent, 0.4),
                )
            } else if k.state.hovered {
                (
                    Color32::from_rgb(0x74, 0x82, 0x92),
                    Color32::from_rgb(0x52, 0x5E, 0x6C),
                )
            } else {
                (
                    Color32::from_rgb(0x66, 0x74, 0x84),
                    Color32::from_rgb(0x46, 0x52, 0x60),
                )
            };
            p.rrect_gradient(rect, 2.0, top, bottom);
            if let Some(h) = k.highlight.filter(|_| !k.pressed) {
                let strip = Rect::from_min_max(
                    Pos2::new(rect.left() + 3.0, rect.bottom() - 6.0),
                    Pos2::new(rect.right() - 3.0, rect.bottom() - 3.0),
                );
                lit_line(
                    p,
                    &[strip.left_center(), strip.right_center()],
                    3.0,
                    h,
                    self.glow_strength * 0.6,
                );
            }
            edge(p, rect, 2.0, 1.0, alpha(Color32::BLACK, 0.55));
        }
        if k.pressed && self.glow_strength > 0.0 {
            p.soft_rect(rect, 2.0, alpha(accent, 0.25 * self.glow_strength), 8.0);
            edge(p, rect, 2.0, 1.0, accent);
        }
    }

    fn keybed(&self, p: &mut Painter<'_>, strip: Rect, pal: &Palette) {
        // A line of light across the back of the keys.
        p.rect_filled(strip, 0.0, pal.well);
        let y = strip.center().y;
        lit_line(
            p,
            &[Pos2::new(strip.left(), y), Pos2::new(strip.right(), y)],
            2.0,
            pal.accent,
            self.glow_strength,
        );
    }

    fn list_bar(&self, p: &mut Painter<'_>, b: &ListBarLook, pal: &Palette) {
        let dim = if b.read_only { 0.5 } else { 1.0 };
        let y = b.row.center().y;
        let bar = b.bar.shrink2(Vec2::new(6.0, 0.0));
        let leader = Stroke::new(1.0, alpha(pal.highlight, 0.9 * dim));
        // Leaders from the name to the bar and on to the value.
        for (x0, x1) in [
            (b.name_end + 10.0, bar.left() - 8.0),
            (bar.right() + 8.0, b.text_start - 8.0),
        ] {
            if x1 > x0 {
                p.line_segment([Pos2::new(x0, y), Pos2::new(x1, y)], leader);
            }
        }
        // Brackets at each end.
        let col = alpha(b.accent, 0.85 * dim);
        let (t, bt) = (bar.top() - 1.0, bar.bottom() + 1.0);
        for (x, dx) in [(bar.left() - 4.0, 3.0), (bar.right() + 4.0, -3.0)] {
            p.line_rounded(
                &[
                    Pos2::new(x + dx, t),
                    Pos2::new(x, t),
                    Pos2::new(x, bt),
                    Pos2::new(x + dx, bt),
                ],
                Stroke::new(1.3, col),
            );
        }
        p.rect_filled(bar, 1.0, pal.well);
        edge(p, bar, 1.0, 1.0, alpha(pal.highlight, 0.8));
        let inner = bar.shrink(2.0);
        let end = inner.left() + inner.width() * b.value;
        // Graduations across the empty part, taller at the default.
        let n = 24;
        for i in 1..n {
            let x = inner.left() + inner.width() * i as f32 / n as f32;
            if x <= end + 2.0 {
                continue;
            }
            let h = inner.height() * 0.3;
            p.line_segment(
                [Pos2::new(x, y - h), Pos2::new(x, y + h)],
                Stroke::new(1.0, alpha(pal.text_dim, 0.3 * dim)),
            );
        }
        let dx = inner.left() + inner.width() * b.default;
        if dx > end + 1.0 {
            p.line_segment(
                [Pos2::new(dx, inner.top()), Pos2::new(dx, inner.bottom())],
                Stroke::new(1.0, alpha(pal.text_dim, 0.8 * dim)),
            );
        }
        if end > inner.left() + 0.5 {
            let fill = Rect::from_min_max(inner.min, Pos2::new(end, inner.bottom()));
            if self.glow_strength > 0.0 {
                p.soft_rect(
                    fill,
                    1.0,
                    alpha(b.accent, 0.25 * self.glow_strength * dim),
                    5.0,
                );
            }
            p.rrect_gradient(
                fill,
                1.0,
                alpha(mix(b.accent, Color32::WHITE, 0.2), 0.95 * dim),
                alpha(shade(b.accent, -0.25), 0.95 * dim),
            );
        }
    }

    fn segmented(&self, p: &mut Painter<'_>, s: &SegmentedLook, pal: &Palette) {
        let r = 3.0f32.min(s.rect.height() * 0.5);
        p.rect_filled(s.rect, r + 1.0, pal.well);
        edge(p, s.rect, r + 1.0, 1.0, alpha(pal.highlight, 0.8));
        // Each segment is its own raised key.
        let n = s.segments.max(1);
        let inner = s.rect.shrink2(Vec2::new(3.0, 0.0));
        let w = inner.width() / n as f32;
        for i in 0..n {
            let cell = Rect::from_min_size(
                Pos2::new(inner.left() + w * i as f32, s.rect.top()),
                Vec2::new(w, s.rect.height()),
            )
            .shrink(2.0);
            p.rrect_gradient(cell, r, shade(pal.module, 0.1), shade(pal.module, -0.08));
            edge(p, cell, r, 1.0, alpha(pal.highlight, 0.9));
        }
        let sel = s.selected.shrink(2.0);
        let glow = self.glow_strength;
        if glow > 0.0 {
            p.soft_rect(sel, r, alpha(s.accent, 0.2 * glow), 10.0);
        }
        p.rrect_gradient(
            sel,
            r,
            mix(pal.module, s.accent, 0.3),
            mix(pal.well, s.accent, 0.16),
        );
        edge(p, sel, r, 1.0, alpha(s.accent, 0.9));
        // Brackets just outside, and a bar of light along the bottom.
        let len = (sel.height() * 0.3).clamp(5.0, 10.0);
        brackets(
            p,
            sel.expand(2.5),
            len,
            1.5,
            mix(s.accent, Color32::WHITE, 0.1),
        );
        let c = sel.center().x;
        let half = sel.width() * 0.3;
        lit_line(
            p,
            &[
                Pos2::new(c - half, sel.bottom() - 2.5),
                Pos2::new(c + half, sel.bottom() - 2.5),
            ],
            1.5,
            mix(s.accent, Color32::WHITE, 0.3),
            glow,
        );
    }

    fn rail(&self, p: &mut Painter<'_>, r: &RailLook<'_>, pal: &Palette) {
        // A rail in its own colour is lit in it throughout.
        let own = r.accent != pal.accent;
        let line = if own {
            alpha(r.accent, 0.45)
        } else {
            pal.highlight
        };
        p.line_rounded(r.path, Stroke::new(if own { 1.5 } else { 2.0 }, line));
        for (i, q) in r.stops.iter().enumerate() {
            if i == r.selected {
                p.soft_circle(*q, 6.0, alpha(r.accent, 0.4 * self.glow_strength), 8.0);
                p.circle_filled(*q, 5.0, r.accent);
                p.circle_filled(*q, 2.0, Color32::WHITE);
            } else {
                p.circle_filled(*q, 4.0, pal.well);
                let ring = if r.hovered == Some(i) {
                    pal.text
                } else if own {
                    alpha(r.accent, 0.85)
                } else {
                    pal.text_dim
                };
                p.circle_stroke(*q, 3.5, Stroke::new(1.0, ring));
            }
        }
    }

    fn led(&self, p: &mut Painter<'_>, l: &LedLook, pal: &Palette) {
        let lv = l.level.clamp(0.0, 1.0);
        if lv > 0.0 && self.glow_strength > 0.0 {
            p.soft_circle(
                l.center,
                l.radius * 1.4,
                alpha(l.color, 0.45 * lv * self.glow_strength),
                l.radius * 2.0,
            );
        }
        p.circle_filled(l.center, l.radius, mix(pal.well, l.color, 0.15 + 0.85 * lv));
        p.circle_stroke(
            l.center,
            l.radius - 0.5,
            Stroke::new(1.0, mix(pal.highlight, l.color, lv)),
        );
        if lv > 0.0 {
            p.circle_filled(l.center, l.radius * 0.4, alpha(Color32::WHITE, 0.7 * lv));
        }
    }

    fn vu_meter(&self, p: &mut Painter<'_>, v: &VuLook<'_>, pal: &Palette) {
        if v.rect.height() > v.rect.width() * 1.1 {
            return self.vu_panel(p, v, pal);
        }
        // A dark glass dial: a cobalt scale, a red zone above 0, and a line
        // of light for the needle.
        let rect = v.rect;
        p.rect_filled(rect, 4.0, pal.screen);
        p.inner_shadow(rect, 4.0, 0.5);
        edge(p, rect, 4.0, 1.0, pal.highlight);
        // The dial fits the face's width as well as its height.
        let rr = (rect.height() * 1.05).min(rect.width() * 0.62);
        // Below the face as a rule; inside a tall one, near its top.
        let pivot_y = (rect.bottom() + rr * 0.3).min(rect.top() + rr * 1.28);
        let pivot = Pos2::new(rect.center().x, pivot_y);
        let ang = basic::vu_angle;
        let red = Color32::from_rgb(255, 80, 110);
        let glow = self.glow_strength;
        p.clipped(rect.shrink(1.0), |p| {
            p.arc(
                pivot,
                rr * 0.86,
                ang(0.0),
                ang(v.zero),
                Stroke::new(1.5, alpha(pal.text_dim, 0.8)),
            );
            p.arc(
                pivot,
                rr * 0.86,
                ang(v.zero),
                ang(1.0),
                Stroke::new(3.0, red),
            );
            for (t, label) in v.marks {
                let d = angled(ang(*t));
                let major = !label.is_empty();
                let col = if *t > v.zero { red } else { pal.text_dim };
                let outer = rr * if major { 0.93 } else { 0.9 };
                p.line_segment(
                    [pivot + d * rr * 0.86, pivot + d * outer],
                    Stroke::new(1.0, col),
                );
                if major {
                    p.text(
                        pivot + d * rr * 0.99,
                        Align2::CENTER_CENTER,
                        label,
                        &v.scale_font.color(col),
                    );
                }
            }
            p.text(
                Pos2::new(
                    rect.center().x,
                    (pivot.y - rr * 0.4).min(rect.top() + rect.height() * 0.62),
                ),
                Align2::CENTER_CENTER,
                v.label,
                &v.label_font.color(alpha(pal.text, 0.8)),
            );
            let d = angled(ang(v.needle));
            let tip = pivot + d * rr * 0.95;
            let inside = pivot.y < rect.bottom();
            let base = pivot
                + d * if inside {
                    rr * 0.22
                } else {
                    pivot.y - rect.bottom()
                };
            if inside {
                p.circle_filled(pivot, 4.0, pal.highlight);
            }
            if glow > 0.0 {
                p.line_round([base, tip], Stroke::new(5.0, alpha(v.tint, 0.15 * glow)));
            }
            p.line_round(
                [base, tip],
                Stroke::new(1.6, mix(v.tint, Color32::WHITE, 0.4)),
            );
        });
        let lamp = Pos2::new(rect.right() - 10.0, rect.top() + 10.0);
        let level = if v.peak { 1.0 } else { 0.0 };
        self.led(
            p,
            &LedLook {
                center: lamp,
                radius: 3.0,
                color: red,
                level,
            },
            pal,
        );
    }

    fn tinted_label_color(
        &self,
        on: bool,
        hovered: bool,
        accent: Color32,
        pal: &Palette,
    ) -> Color32 {
        if !on && !hovered && accent != pal.accent {
            mix(accent, pal.text, 0.2)
        } else {
            self.label_color(on, hovered, accent, pal)
        }
    }

    fn switch(&self, p: &mut Painter<'_>, s: &SwitchLook, pal: &Palette) {
        let rect = s.rect;
        if rect.height() <= rect.width() {
            return basic::switch(self, p, s, pal);
        }
        // A toggle lever: a dark slot with a steel ball that travels in it.
        let w = rect.width();
        let r = w * 0.5;
        let glow = self.glow_strength;
        if s.on && glow > 0.0 {
            p.soft_rect(rect, r, alpha(s.accent, 0.25 * glow * s.t), 8.0);
        }
        p.rrect_gradient(rect, r, shade(pal.well, -0.2), shade(pal.well, 0.15));
        p.inner_shadow(rect, r, 0.7);
        let rim = if s.on {
            alpha(s.accent, 0.8)
        } else {
            alpha(pal.highlight, 0.95)
        };
        edge(p, rect, r, 1.0, rim);
        let slot =
            Rect::from_center_size(rect.center(), Vec2::new(w * 0.22, rect.height() - w * 0.7));
        p.rect_filled(slot, w * 0.11, Color32::from_black_alpha(200));
        let head = r * 0.72;
        let y = emath::lerp(rect.top() + r..=rect.bottom() - r, s.t);
        let c = Pos2::new(rect.center().x, y);
        // The stem from the slot's middle to the ball.
        p.line_round(
            [rect.center(), c],
            Stroke::new(w * 0.2, Color32::from_rgb(0x7E, 0x90, 0xA4)),
        );
        p.soft_circle(c + Vec2::new(0.0, 2.0), head, alpha(pal.shadow, 0.8), 4.0);
        let lift = if s.state.hovered { 0.08 } else { 0.0 };
        p.disc_gradient(
            c,
            head,
            shade(Color32::from_rgb(0xC4, 0xD2, 0xE2), lift),
            Color32::from_rgb(0x3A, 0x48, 0x5A),
        );
        p.circle_stroke(c, head, Stroke::new(1.0, alpha(Color32::BLACK, 0.6)));
        p.circle_filled(
            c + Vec2::new(-head * 0.3, -head * 0.35),
            head * 0.28,
            Color32::from_rgba_unmultiplied(255, 255, 255, 110),
        );
        if s.on {
            p.circle_stroke(c, head + 1.5, Stroke::new(1.0, alpha(s.accent, 0.7)));
        }
    }

    fn label_color(&self, on: bool, hovered: bool, accent: Color32, pal: &Palette) -> Color32 {
        if on {
            mix(accent, Color32::WHITE, 0.25)
        } else if hovered {
            pal.text
        } else {
            mix(pal.text_dim, pal.text, 0.7)
        }
    }
}
