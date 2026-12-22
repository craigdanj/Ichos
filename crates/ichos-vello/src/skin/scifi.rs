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

impl SciFiSkin {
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
                // A faint cyan edge-light, as if lit from within.
                edge(
                    p,
                    rect.shrink(1.0),
                    (r - 1.0).max(0.0),
                    1.0,
                    alpha(pal.accent, 0.06),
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
                    shade(module, 0.05),
                    shade(module, -0.14),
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

    fn module_header(&self, p: &mut Painter<'_>, band: Rect, pal: &Palette) {
        // A lighter title strip, its top corners rounded, with a hairline
        // under it.
        let r = self.max_radius.min(band.height() * 0.5);
        let strip = band.shrink(1.0);
        let rounded = Rect::from_min_max(strip.min, Pos2::new(strip.right(), strip.bottom() + r));
        p.clipped_rounded(rounded, r, |p| {
            p.rrect_gradient(
                strip,
                0.0,
                alpha(shade(pal.module, 0.12), 0.9),
                alpha(shade(pal.module, 0.03), 0.9),
            );
        });
        p.line_segment(
            [
                Pos2::new(band.left() + 1.0, band.bottom()),
                Pos2::new(band.right() - 1.0, band.bottom()),
            ],
            Stroke::new(1.0, pal.highlight),
        );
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

        // The value arc: a dim track and the lit span.
        let ar = if small || !self.knob_ticks {
            r * 0.86
        } else {
            r * 0.78
        };
        let aw = (r * 0.09).clamp(2.0, 4.5);
        p.arc(
            c,
            ar,
            k.angle(0.0),
            k.angle(1.0),
            Stroke::new(aw, shade(pal.well, 0.25)),
        );
        if hi > lo {
            let pts = arc_points(c, ar, k.angle(lo), k.angle(hi));
            lit_line(p, &pts, aw, accent, glow);
            // A brighter core along the leading half.
            let n = pts.len();
            p.line_rounded(
                &pts[n / 2..],
                Stroke::new(aw * 0.45, mix(accent, Color32::WHITE, 0.45)),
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

        // The cap: a dark glass disc with a cobalt rim and a soft top sheen.
        let cap = if small || !self.knob_ticks {
            r * 0.68
        } else {
            r * 0.62
        };
        let hover = if k.state.hovered && enabled {
            0.08
        } else {
            0.0
        };
        p.disc_gradient(
            c,
            cap + 1.5,
            alpha(pal.highlight, 0.9),
            shade(pal.well, -0.2),
        );
        p.disc_gradient(
            c,
            cap,
            shade(pal.knob, 0.22 + hover),
            shade(pal.knob, -0.35),
        );
        p.disc_radial(
            c + Vec2::new(0.0, -cap * 0.35),
            cap * 0.75,
            Color32::from_rgba_unmultiplied(140, 210, 255, 22),
            Color32::TRANSPARENT,
        );
        let rim = if k.state.active { 0.7 } else { 0.18 };
        p.circle_stroke(c, cap, Stroke::new(1.0, alpha(accent, rim)));

        // The pointer: a short bar of light near the cap's rim.
        let dir = angled(k.angle(k.value));
        let pw = (r * 0.06).clamp(1.6, 2.8);
        let (p0, p1) = (c + dir * cap * 0.42, c + dir * cap * 0.88);
        if glow > 0.0 {
            p.line_round([p0, p1], Stroke::new(pw + 3.0, alpha(accent, 0.2 * glow)));
        }
        p.line_round([p0, p1], Stroke::new(pw, mix(accent, Color32::WHITE, 0.55)));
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
                if b.on {
                    p.soft_circle(c, r, alpha(accent, 0.25 * self.glow_strength), 8.0);
                }
                p.disc_gradient(c, r, shade(pal.module, 0.12), shade(pal.well, -0.1));
                let ring = if b.on { accent } else { pal.highlight };
                p.circle_stroke(c, r - 0.5, Stroke::new(1.0, ring));
                if b.state.hovered {
                    p.circle_filled(c, r, alpha(accent, 0.06));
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
        if b.on {
            mix(accent, Color32::WHITE, 0.2)
        } else if b.state.hovered {
            pal.text
        } else {
            pal.text_dim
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
        if d.on && self.glow_strength > 0.0 && d.kind != PadKind::Cell {
            p.soft_rect(
                d.rect,
                r,
                alpha(d.accent, 0.25 * lvl * self.glow_strength),
                8.0,
            );
        }
        let fill = if d.on {
            mix(pal.well, d.accent, 0.25 + 0.5 * lvl)
        } else if d.state.hovered {
            shade(pal.well, 0.25)
        } else {
            pal.well
        };
        p.rect_filled(d.rect, r, fill);
        let rim = if d.on {
            mix(d.accent, Color32::WHITE, 0.2)
        } else {
            alpha(pal.highlight, 0.9)
        };
        edge(p, d.rect, r, 1.0, rim);
    }

    fn key(&self, p: &mut Painter<'_>, k: &KeyLook, pal: &Palette) {
        let rect = k.rect;
        let accent = k.highlight.unwrap_or(pal.accent);
        let rim = if k.pressed { accent } else { pal.highlight };
        if k.black {
            let (top, bottom) = if k.pressed {
                (mix(pal.well, accent, 0.5), mix(pal.well, accent, 0.3))
            } else {
                (shade(pal.well, 0.3), shade(pal.background, -0.2))
            };
            p.rrect_gradient(rect, 2.0, top, bottom);
            edge(p, rect, 2.0, 1.0, alpha(rim, 0.9));
        } else {
            let base = if k.pressed {
                mix(pal.module, accent, 0.4)
            } else if k.state.hovered {
                shade(pal.module, 0.18)
            } else {
                shade(pal.module, 0.08)
            };
            p.rrect_gradient(rect, 2.0, base, shade(base, -0.25));
            if let Some(h) = k.highlight.filter(|_| !k.pressed) {
                let strip = Rect::from_min_max(
                    Pos2::new(rect.left() + 2.0, rect.bottom() - 6.0),
                    rect.max - Vec2::splat(2.0),
                );
                p.rect_filled(strip, 1.0, alpha(h, 0.7));
            }
            edge(p, rect, 2.0, 1.0, rim);
        }
        if k.pressed && self.glow_strength > 0.0 {
            p.soft_rect(rect, 2.0, alpha(accent, 0.18 * self.glow_strength), 8.0);
        }
    }

    fn segmented(&self, p: &mut Painter<'_>, s: &SegmentedLook, pal: &Palette) {
        let r = 4.0f32.min(s.rect.height() * 0.5);
        p.rect_filled(s.rect, r, pal.well);
        edge(p, s.rect, r, 1.0, pal.highlight);
        let sel = s.selected.shrink(2.0);
        if self.glow_strength > 0.0 {
            p.soft_rect(sel, r, alpha(s.accent, 0.12 * self.glow_strength), 8.0);
        }
        p.rrect_gradient(
            sel,
            r - 1.0,
            mix(pal.module, s.accent, 0.22),
            mix(pal.module, s.accent, 0.1),
        );
        edge(p, sel, r - 1.0, 1.0, alpha(s.accent, 0.8));
    }

    fn rail(&self, p: &mut Painter<'_>, r: &RailLook<'_>, pal: &Palette) {
        p.line_rounded(r.path, Stroke::new(2.0, pal.highlight));
        for (i, q) in r.stops.iter().enumerate() {
            if i == r.selected {
                p.soft_circle(*q, 6.0, alpha(r.accent, 0.4 * self.glow_strength), 8.0);
                p.circle_filled(*q, 5.0, r.accent);
                p.circle_filled(*q, 2.0, Color32::WHITE);
            } else {
                p.circle_filled(*q, 4.0, pal.well);
                let ring = if r.hovered == Some(i) {
                    pal.text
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

    fn label_color(&self, on: bool, hovered: bool, accent: Color32, pal: &Palette) -> Color32 {
        if on {
            mix(accent, Color32::WHITE, 0.25)
        } else if hovered {
            pal.text
        } else {
            pal.text_dim
        }
    }
}
