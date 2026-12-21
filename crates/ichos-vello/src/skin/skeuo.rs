//! Default skin: soft-machined, matte anodised hardware.
//!
//! Visual language (taken from modern "soft hardware" plugin UIs):
//! * raised surfaces have a bright top edge that fades towards the bottom and a
//!   wide, soft drop shadow;
//! * recesses are the inverse — dark top lip, faint light bottom lip, inner shadow;
//! * knobs are dark, sculpted caps with a rim light and a short glowing pointer;
//! * displays are backlit glass with a coloured glow pooling at the bottom.

use super::*;
use crate::paint::*;
use ecolor::Color32;
use emath::{Pos2, Rect, Vec2};
use std::f32::consts::TAU;

/// The skeuomorphic skin. Tunable via its fields.
#[derive(Clone, Debug)]
pub struct SkeuoSkin {
    /// Multiplier for every drop shadow (0 = none).
    pub shadow_strength: f32,
    /// Multiplier for glows around lit elements (0 = none).
    pub glow_strength: f32,
    /// Strength of rim lights / specular highlights.
    pub highlight_strength: f32,
}

impl Default for SkeuoSkin {
    fn default() -> Self {
        Self {
            shadow_strength: 1.0,
            glow_strength: 1.0,
            highlight_strength: 1.0,
        }
    }
}

impl SkeuoSkin {
    fn shadow(&self, pal: &Palette, a: f32) -> Color32 {
        alpha(pal.shadow, a * self.shadow_strength)
    }

    /// Raised slab: soft shadow, rim-lit edge, gradient face.
    fn raised(
        &self,
        p: &mut Painter<'_>,
        rect: Rect,
        radius: f32,
        base: Color32,
        pal: &Palette,
        lift: f32,
    ) {
        let hs = self.highlight_strength;
        soft_rect(
            p,
            rect.translate(Vec2::new(0.0, lift * 0.6)),
            radius,
            self.shadow(pal, 0.9),
            lift * 2.2,
        );
        // rim: highlight at the top fading into a dark bottom edge
        rrect_gradient(
            p,
            rect,
            radius,
            mix(base, pal.highlight, 0.85 * hs),
            shade(base, -0.25),
        );
        // face
        let face = rect.shrink(1.3);
        rrect_gradient(
            p,
            face,
            (radius - 1.3).max(0.0),
            shade(base, 0.05 * hs),
            shade(base, -0.07),
        );
    }

    /// Recess: dark top lip, light bottom lip, gradient floor, inner shadow.
    fn recessed(
        &self,
        p: &mut Painter<'_>,
        rect: Rect,
        radius: f32,
        floor: Color32,
        pal: &Palette,
        depth: f32,
    ) {
        let hs = self.highlight_strength;
        rrect_gradient(
            p,
            rect,
            radius,
            shade(floor, -0.35),
            mix(floor, pal.highlight, 0.55 * hs),
        );
        let inner = rect.shrink(1.2);
        let r = (radius - 1.2).max(0.0);
        rrect_gradient(p, inner, r, shade(floor, -0.15), shade(floor, 0.06));
        inner_shadow(p, inner, r, depth);
    }

    fn knob_cap(&self, p: &mut Painter<'_>, c: Pos2, r: f32, k: &KnobLook, pal: &Palette) {
        let hs = self.highlight_strength;
        let lift = if k.state.active { 0.7 } else { 1.0 };
        // contact shadow + long soft shadow
        soft_circle(
            p,
            c + Vec2::new(0.0, r * 0.22 * lift),
            r * 0.98,
            self.shadow(pal, 0.95),
            r * 0.55,
        );
        soft_circle(
            p,
            c + Vec2::new(0.0, r * 0.06),
            r * 1.0,
            self.shadow(pal, 0.6),
            r * 0.12,
        );

        let base = if k.state.hovered && k.state.enabled {
            shade(pal.knob, 0.04)
        } else {
            pal.knob
        };
        // bezel: rim-lit on top, falls into shadow at the bottom
        disc_gradient(
            p,
            c,
            r,
            mix(base, pal.highlight, 0.9 * hs),
            shade(base, -0.45),
        );
        // cap face, slightly concave (darker top, lighter bottom reads as dished)
        let face_r = r * if k.size == KnobSize::Small { 0.9 } else { 0.94 };
        disc_gradient(p, c, face_r, shade(base, 0.03), shade(base, -0.1));
        if k.size != KnobSize::Small {
            // satin sheen across the upper half
            disc_radial(
                p,
                c + Vec2::new(-r * 0.15, -r * 0.35),
                face_r * 0.75,
                Color32::from_white_alpha((6.0 * hs) as u8),
                Color32::TRANSPARENT,
            );
            // specular arc along the top rim
            arc(
                p,
                c,
                face_r - 0.8,
                0.62 * TAU,
                0.88 * TAU,
                Stroke::new(1.0, Color32::from_white_alpha((22.0 * hs) as u8)),
            );
        }
    }
}

impl Skin for SkeuoSkin {
    fn name(&self) -> &'static str {
        "skeuomorphic"
    }

    fn glow(&self) -> f32 {
        self.glow_strength
    }

    fn handle(&self, p: &mut Painter<'_>, h: &HandleLook, pal: &Palette) {
        let r = h.radius
            * if h.state.hovered || h.state.active {
                1.12
            } else {
                1.0
            };
        let c = h.center;
        soft_circle(
            p,
            c + Vec2::new(0.0, 2.0),
            r * 1.1,
            self.shadow(pal, 0.9),
            r * 0.8,
        );
        if self.glow_strength > 0.0 {
            soft_circle(
                p,
                c,
                r * 1.4,
                alpha(
                    h.color,
                    0.22 * self.glow_strength
                        * if h.selected || h.state.active {
                            1.6
                        } else {
                            1.0
                        },
                ),
                r * 1.2,
            );
        }
        disc_gradient(
            p,
            c,
            r,
            mix(pal.knob, pal.highlight, 0.9),
            shade(pal.knob, -0.4),
        );
        disc_gradient(p, c, r * 0.78, shade(pal.knob, 0.05), shade(pal.knob, -0.1));
        p.circle_filled(
            c,
            r * 0.42,
            shade(
                h.color,
                if h.selected || h.state.active {
                    0.35
                } else {
                    0.1
                },
            ),
        );
        if h.selected {
            p.circle_stroke(c, r + 3.0, Stroke::new(1.2, alpha(h.color, 0.8)));
        }
    }

    fn pad(&self, p: &mut Painter<'_>, d: &PadLook, pal: &Palette) {
        let rect = d.rect;
        let r = d.radius;
        let lvl = d.level.clamp(0.0, 1.0);
        match d.kind {
            PadKind::Chip => {
                self.recessed(p, rect, r, pal.well, pal, 0.5);
                let cap = rect.shrink(2.0);
                let base = if d.on {
                    mix(pal.well, d.accent, 0.12)
                } else {
                    shade(pal.knob, -0.05)
                };
                rrect_gradient(
                    p,
                    cap,
                    r - 2.0,
                    mix(base, pal.highlight, 0.45 * self.highlight_strength),
                    shade(base, -0.3),
                );
                rrect_gradient(
                    p,
                    cap.shrink(1.0),
                    r - 3.0,
                    shade(base, if d.state.hovered { 0.06 } else { 0.0 }),
                    shade(base, -0.1),
                );
                if d.on && self.glow_strength > 0.0 {
                    soft_rect(
                        p,
                        cap.shrink(cap.height() * 0.25),
                        3.0,
                        alpha(d.accent, 0.18 * self.glow_strength),
                        6.0,
                    );
                }
            }
            PadKind::Cell => {
                if d.on {
                    let c = mix(shade(d.accent, -0.55), d.accent, 0.35 + 0.65 * lvl);
                    if self.glow_strength > 0.0 {
                        soft_rect(p, rect, r, alpha(c, 0.35 * self.glow_strength), 6.0);
                    }
                    rrect_gradient(p, rect, r, shade(c, 0.25), shade(c, -0.15));
                    let hl = Rect::from_min_max(
                        rect.min,
                        Pos2::new(rect.right(), rect.top() + rect.height() * 0.45),
                    )
                    .shrink(1.0);
                    rrect_gradient(
                        p,
                        hl,
                        (r - 1.0).max(0.0),
                        Color32::from_white_alpha(26),
                        Color32::TRANSPARENT,
                    );
                } else {
                    let base = if d.state.hovered {
                        shade(pal.module, 0.06)
                    } else {
                        pal.module
                    };
                    rrect_gradient(
                        p,
                        rect,
                        r,
                        mix(base, pal.highlight, 0.4 * self.highlight_strength),
                        shade(base, -0.3),
                    );
                    rrect_gradient(
                        p,
                        rect.shrink(1.0),
                        (r - 1.0).max(0.0),
                        shade(base, 0.02),
                        shade(base, -0.08),
                    );
                }
            }
            PadKind::Pad => {
                self.recessed(p, rect, r, pal.well, pal, 0.8);
                let pressed = d.state.active;
                let cap = rect.shrink(if pressed { 4.0 } else { 3.0 });
                let cr = (r - 3.0).max(0.0);
                soft_rect(
                    p,
                    cap.translate(Vec2::new(0.0, 2.0)),
                    cr,
                    self.shadow(pal, 0.8),
                    if pressed { 2.0 } else { 5.0 },
                );
                let rubber = mix(
                    shade(pal.knob, -0.1),
                    d.accent,
                    if d.on { 0.25 + 0.55 * lvl } else { 0.0 },
                );
                rrect_gradient(
                    p,
                    cap,
                    cr,
                    mix(rubber, pal.highlight, 0.5 * self.highlight_strength),
                    shade(rubber, -0.35),
                );
                rrect_gradient(
                    p,
                    cap.shrink(1.5),
                    (cr - 1.5).max(0.0),
                    shade(rubber, 0.04),
                    shade(rubber, -0.12),
                );
                if d.on && self.glow_strength > 0.0 {
                    soft_rect(
                        p,
                        cap.shrink(cap.width() * 0.2),
                        cr,
                        alpha(d.accent, 0.3 * lvl * self.glow_strength),
                        cap.width() * 0.3,
                    );
                }
                if d.state.hovered && !d.on {
                    p.rect_filled(cap, cr, Color32::from_white_alpha(4));
                }
            }
        }
    }

    fn key(&self, p: &mut Painter<'_>, k: &KeyLook, pal: &Palette) {
        let rect = k.rect;
        if k.black {
            let travel = if k.pressed { 2.0 } else { 0.0 };
            soft_rect(
                p,
                rect.translate(Vec2::new(1.5, 3.0 - travel)),
                3.0,
                self.shadow(pal, 1.0),
                4.0,
            );
            let mut base = Color32::from_gray(30);
            let tint = k.highlight.unwrap_or(pal.accent);
            if k.pressed {
                base = mix(base, tint, 0.55);
            } else if let Some(h) = k.highlight {
                base = mix(base, h, 0.45);
            }
            rrect_gradient(p, rect, 3.0, shade(base, 0.12), shade(base, -0.3));
            let face = Rect::from_min_max(
                rect.min + Vec2::new(2.0, 0.0),
                Pos2::new(rect.right() - 2.0, rect.bottom() - 6.0 + travel),
            );
            rrect_gradient(
                p,
                face,
                2.0,
                shade(base, if k.state.hovered { 0.12 } else { 0.05 }),
                shade(base, 0.2),
            );
        } else {
            let mut base = Color32::from_gray(236);
            let tint = k.highlight.unwrap_or(pal.accent);
            if k.pressed {
                base = mix(base, tint, 0.45);
            } else if let Some(h) = k.highlight {
                base = mix(base, h, 0.3);
            } else if k.state.hovered {
                base = shade(base, -0.04);
            }
            rrect_gradient(p, rect, 3.0, shade(base, -0.1), shade(base, -0.28));
            let face = Rect::from_min_max(
                rect.min + Vec2::new(1.0, 0.0),
                Pos2::new(
                    rect.right() - 1.0,
                    rect.bottom() - if k.pressed { 2.0 } else { 5.0 },
                ),
            );
            rrect_gradient(p, face, 3.0, shade(base, -0.06), base);
        }
    }

    fn segmented(&self, p: &mut Painter<'_>, s: &SegmentedLook, pal: &Palette) {
        let r = s.rect.height() * 0.5;
        // soft outer ring like a bezel, then the recessed track
        soft_rect(
            p,
            s.rect.expand(2.0).translate(Vec2::new(0.0, 2.0)),
            r + 2.0,
            self.shadow(pal, 0.5),
            8.0,
        );
        self.recessed(p, s.rect, r, pal.well, pal, 0.8);
        let sel = s.selected.shrink(3.0);
        let sr = sel.height() * 0.5;
        let base = mix(pal.knob, s.accent, 0.12);
        soft_rect(
            p,
            sel.translate(Vec2::new(0.0, 1.5)),
            sr,
            self.shadow(pal, 0.9),
            4.0,
        );
        rrect_gradient(
            p,
            sel,
            sr,
            mix(base, pal.highlight, 0.6 * self.highlight_strength),
            shade(base, -0.35),
        );
        rrect_gradient(
            p,
            sel.shrink(1.0),
            sr - 1.0,
            shade(base, 0.05),
            shade(base, -0.12),
        );
        if self.glow_strength > 0.0 {
            let y = sel.bottom() - 2.5;
            let (x0, x1) = (sel.left() + sr, sel.right() - sr);
            p.line_segment(
                [Pos2::new(x0, y), Pos2::new(x1, y)],
                Stroke::new(4.0, alpha(s.accent, 0.12 * self.glow_strength)),
            );
            p.line_segment(
                [Pos2::new(x0 + 4.0, y), Pos2::new(x1 - 4.0, y)],
                Stroke::new(1.0, alpha(s.accent, 0.55 * self.glow_strength)),
            );
        }
    }

    fn rail(&self, p: &mut Painter<'_>, r: &RailLook<'_>, pal: &Palette) {
        if r.path.len() >= 2 {
            let pts = r.path.to_vec();
            p.line(&pts.clone(), Stroke::new(7.0, shade(pal.well, -0.3)));
            p.line(
                &pts.iter()
                    .map(|q| *q + Vec2::new(0.0, 1.0))
                    .collect::<Vec<_>>(),
                Stroke::new(5.0, alpha(pal.highlight, 0.25)),
            );
            p.line(&pts, Stroke::new(5.0, pal.well));
        }
        for (i, s) in r.stops.iter().enumerate() {
            let on = i == r.selected;
            disc_gradient(
                p,
                *s,
                6.5,
                shade(pal.well, -0.3),
                mix(pal.well, pal.highlight, 0.5),
            );
            if on {
                if self.glow_strength > 0.0 {
                    soft_circle(p, *s, 7.0, alpha(r.accent, 0.35 * self.glow_strength), 8.0);
                }
                disc_gradient(p, *s, 5.0, shade(r.accent, 0.35), shade(r.accent, -0.2));
                p.circle_filled(
                    *s + Vec2::new(-1.2, -1.5),
                    1.4,
                    Color32::from_white_alpha(120),
                );
            } else {
                let c = if r.hovered == Some(i) {
                    shade(pal.knob, 0.2)
                } else {
                    pal.knob
                };
                disc_gradient(p, *s, 4.5, mix(c, pal.highlight, 0.6), shade(c, -0.3));
            }
        }
    }

    fn led(&self, p: &mut Painter<'_>, l: &LedLook, pal: &Palette) {
        let lv = l.level.clamp(0.0, 1.0);
        disc_gradient(
            p,
            l.center,
            l.radius + 1.5,
            shade(pal.well, -0.3),
            mix(pal.well, pal.highlight, 0.5),
        );
        if lv > 0.0 && self.glow_strength > 0.0 {
            soft_circle(
                p,
                l.center,
                l.radius * 1.6,
                alpha(l.color, 0.35 * lv * self.glow_strength),
                l.radius * 2.0,
            );
        }
        disc_gradient(
            p,
            l.center,
            l.radius,
            mix(shade(l.color, -0.75), shade(l.color, 0.35), lv),
            mix(shade(l.color, -0.85), l.color, lv),
        );
        p.circle_filled(
            l.center + Vec2::new(-l.radius * 0.3, -l.radius * 0.35),
            l.radius * 0.3,
            Color32::from_white_alpha((40.0 + 120.0 * lv) as u8),
        );
    }

    fn surface(&self, p: &mut Painter<'_>, s: &SurfaceLook, pal: &Palette) {
        let (rect, r) = (s.rect, s.radius);
        match s.kind {
            SurfaceKind::Chassis => {
                soft_rect(
                    p,
                    rect.translate(Vec2::new(0.0, 22.0)),
                    r,
                    self.shadow(pal, 0.85),
                    60.0,
                );
                soft_rect(
                    p,
                    rect.translate(Vec2::new(0.0, 6.0)),
                    r,
                    self.shadow(pal, 0.6),
                    14.0,
                );
                // machined outer bevel
                rrect_gradient(
                    p,
                    rect,
                    r,
                    mix(
                        pal.chassis_rim,
                        Color32::WHITE,
                        0.06 * self.highlight_strength,
                    ),
                    shade(pal.chassis_rim, -0.35),
                );
                let ring = rect.shrink(2.0);
                rrect_gradient(
                    p,
                    ring,
                    r - 2.0,
                    shade(pal.chassis_rim, -0.12),
                    shade(pal.chassis, 0.05),
                );
                // body, recessed slightly below the bevel
                let body = rect.shrink(9.0);
                rrect_gradient(
                    p,
                    body,
                    r - 9.0,
                    shade(pal.chassis, -0.2),
                    shade(pal.chassis, 0.02),
                );
                let body_in = body.shrink(1.0);
                rrect_gradient(
                    p,
                    body_in,
                    r - 10.0,
                    shade(pal.chassis, 0.02),
                    shade(pal.chassis, -0.05),
                );
                inner_shadow(p, body_in, r - 10.0, 0.6);
            }
            SurfaceKind::Module => self.raised(p, rect, r, pal.module, pal, 9.0),
            SurfaceKind::Screen => {
                self.recessed(p, rect, r, pal.screen, pal, 1.0);
                // faint vignette pooling light at the bottom of the glass
                let glass = rect.shrink(1.2);
                rrect_gradient(
                    p,
                    glass,
                    (r - 1.2).max(0.0),
                    Color32::TRANSPARENT,
                    Color32::from_white_alpha(4),
                );
            }
            SurfaceKind::Well => self.recessed(p, rect, r, pal.well, pal, 0.7),
        }
    }

    fn knob(&self, p: &mut Painter<'_>, k: &KnobLook, pal: &Palette) {
        let (c, r) = (k.center, k.radius);
        let accent = if k.state.enabled {
            k.accent
        } else {
            mix(k.accent, pal.text_dim, 0.7)
        };
        let ring_r = r + (r * 0.16).clamp(4.0, 9.0);

        if k.arc {
            let w = (r * 0.07).clamp(2.0, 3.5);
            arc(
                p,
                c,
                ring_r,
                k.angle(0.0),
                k.angle(1.0),
                Stroke::new(w + 1.5, shade(pal.well, -0.2)),
            );
            let (a0, a1) = (k.angle(k.origin), k.angle(k.value));
            let (a0, a1) = if a0 <= a1 { (a0, a1) } else { (a1, a0) };
            if self.glow_strength > 0.0 {
                arc(
                    p,
                    c,
                    ring_r,
                    a0,
                    a1,
                    Stroke::new(w + 5.0, alpha(accent, 0.12 * self.glow_strength)),
                );
            }
            arc(p, c, ring_r, a0, a1, Stroke::new(w, accent));
        }
        if k.end_dots {
            let dr = ring_r + if k.arc { 6.0 } else { 0.0 };
            let dot = (r * 0.045).clamp(1.4, 2.2);
            let mut marks = vec![0.0, 1.0];
            if k.origin > 0.0 && k.origin < 1.0 {
                marks.push(k.origin);
            }
            for v in marks {
                p.circle_filled(
                    c + dr * Vec2::angled(k.angle(v)),
                    dot,
                    alpha(pal.text_dim, 0.8),
                );
            }
        }

        super::basic::knob_ring(p, k, pal, self.glow_strength);
        super::basic::knob_mod(p, k, pal, self.glow_strength);
        self.knob_cap(p, c, r, k, pal);

        // pointer
        let a = k.angle(k.value);
        let (r0, r1) = match k.size {
            KnobSize::Small => (0.32, 0.74),
            KnobSize::Medium => (0.42, 0.8),
            KnobSize::Large => (0.5, 0.82),
        };
        let w = (r * 0.075).clamp(2.2, 4.2);
        let dir = Vec2::angled(a);
        glow_line(
            p,
            c + dir * r * r0,
            c + dir * r * r1,
            w,
            accent,
            self.glow_strength * if k.state.active { 1.4 } else { 1.0 },
        );
    }

    fn fader(&self, p: &mut Painter<'_>, f: &FaderLook, pal: &Palette) {
        let vertical = f.orientation == Orientation::Vertical;
        let r = f.rect;
        let slot_w = if vertical {
            (r.width() * 0.42).clamp(8.0, 18.0)
        } else {
            (r.height() * 0.42).clamp(8.0, 18.0)
        };
        let slot = if vertical {
            Rect::from_center_size(r.center(), Vec2::new(slot_w, r.height()))
        } else {
            Rect::from_center_size(r.center(), Vec2::new(r.width(), slot_w))
        };
        self.recessed(p, slot, slot_w * 0.5, pal.well, pal, 1.0);

        let (t0, t1) = f.travel();
        // groove
        p.line_segment([t0, t1], Stroke::new(2.0, shade(pal.well, -0.5)));
        if let Some(level) = f.meter {
            let lv = t0 + (t1 - t0) * level.clamp(0.0, 1.0);
            p.line_segment(
                [t0, lv],
                Stroke::new(5.0, alpha(f.accent, 0.15 * self.glow_strength)),
            );
            p.line_segment([t0, lv], Stroke::new(2.0, f.accent));
        }

        // scale dots either side of the slot near the top of travel
        let side = slot_w * 0.5 + 6.0;
        let room = if vertical { r.width() } else { r.height() };
        if room >= slot_w + 14.0 {
            for v in [1.0, 0.82] {
                let pos = t0 + (t1 - t0) * v;
                let n = if vertical { Vec2::X } else { Vec2::Y };
                for s in [-1.0, 1.0] {
                    p.circle_filled(pos + n * side * s, 1.3, alpha(pal.text_dim, 0.75));
                }
            }
        }

        // thumb: a short machined bar wider than the slot
        let tc = f.thumb_center();
        let (tw, th) = (slot_w + 12.0, 10.0);
        let thumb = if vertical {
            Rect::from_center_size(tc, Vec2::new(tw, th))
        } else {
            Rect::from_center_size(tc, Vec2::new(th, tw))
        };
        soft_rect(
            p,
            thumb.translate(Vec2::new(0.0, 3.0)),
            5.0,
            self.shadow(pal, 1.0),
            6.0,
        );
        let metal = mix(
            pal.knob,
            pal.text_dim,
            if f.state.hovered || f.state.active {
                0.55
            } else {
                0.42
            },
        );
        rrect_gradient(
            p,
            thumb,
            th * 0.5,
            shade(metal, 0.35 * self.highlight_strength),
            shade(metal, -0.35),
        );
        rrect_gradient(
            p,
            thumb.shrink(1.0),
            th * 0.5 - 1.0,
            shade(metal, 0.08),
            shade(metal, -0.12),
        );
        let (a, b) = if vertical {
            (
                Pos2::new(thumb.left() + 4.0, tc.y),
                Pos2::new(thumb.right() - 4.0, tc.y),
            )
        } else {
            (
                Pos2::new(tc.x, thumb.top() + 4.0),
                Pos2::new(tc.x, thumb.bottom() - 4.0),
            )
        };
        p.line_segment([a, b], Stroke::new(1.5, shade(metal, -0.45)));
    }

    fn button(&self, p: &mut Painter<'_>, b: &ButtonLook, pal: &Palette) -> Color32 {
        let rect = b.rect;
        let pressed = b.state.active;
        let lit = b.on && b.state.enabled;
        let content = if lit {
            shade(b.accent, 0.12)
        } else if b.state.hovered && b.state.enabled {
            pal.text
        } else {
            pal.text_dim
        };
        match b.shape {
            ButtonShape::Ghost => {
                if b.state.hovered {
                    p.circle_filled(
                        rect.center(),
                        rect.width().min(rect.height()) * 0.5,
                        Color32::from_white_alpha(8),
                    );
                }
                return content;
            }
            ButtonShape::Round | ButtonShape::Pill => {}
        }
        let radius = rect.height() * 0.5;
        // socket
        self.recessed(p, rect, radius, pal.well, pal, 0.5);
        // cap
        let inset = if pressed { 3.6 } else { 3.0 };
        let cap = rect.shrink(inset);
        let cr = radius - inset;
        soft_rect(
            p,
            cap.translate(Vec2::new(0.0, if pressed { 0.6 } else { 1.6 })),
            cr,
            self.shadow(pal, 0.9),
            if pressed { 2.0 } else { 4.0 },
        );
        let base = if pressed {
            shade(pal.knob, -0.08)
        } else {
            pal.knob
        };
        rrect_gradient(
            p,
            cap,
            cr,
            mix(base, pal.highlight, 0.75 * self.highlight_strength),
            shade(base, -0.35),
        );
        rrect_gradient(
            p,
            cap.shrink(1.0),
            cr - 1.0,
            shade(base, 0.04),
            shade(base, -0.08),
        );
        if lit && self.glow_strength > 0.0 {
            let g = cap.shrink(cap.height() * 0.22);
            soft_rect(
                p,
                g,
                g.height() * 0.5,
                alpha(b.accent, 0.22 * self.glow_strength),
                g.height() * 0.5,
            );
        }
        content
    }

    fn display(&self, p: &mut Painter<'_>, d: &DisplayLook, pal: &Palette) {
        let (rect, r) = (d.rect, d.radius);
        // bezel
        rrect_gradient(
            p,
            rect,
            r,
            shade(pal.well, -0.4),
            mix(pal.well, pal.highlight, 0.5 * self.highlight_strength),
        );
        let glass = rect.shrink(1.5);
        let gr = (r - 1.5).max(0.0);
        if d.lit {
            let top = mix(pal.screen, d.tint, 0.16);
            let bottom = mix(pal.screen, d.tint, 0.4);
            rrect_gradient(p, glass, gr, top, bottom);
            // backlight pooling at the bottom edge
            if self.glow_strength > 0.0 {
                let pool = Rect::from_min_max(
                    Pos2::new(glass.left() + gr, glass.bottom() - glass.height() * 0.35),
                    Pos2::new(glass.right() - gr, glass.bottom() - 1.0),
                );
                soft_rect(
                    p,
                    pool,
                    6.0,
                    alpha(d.tint, 0.18 * self.glow_strength),
                    glass.height() * 0.3,
                );
                let y = glass.bottom() - 2.0;
                let x0 = glass.left() + glass.width() * 0.2;
                let x1 = glass.right() - glass.width() * 0.2;
                p.line_segment(
                    [Pos2::new(x0, y), Pos2::new(x1, y)],
                    Stroke::new(4.0, alpha(d.tint, 0.25 * self.glow_strength)),
                );
                p.line_segment(
                    [Pos2::new(x0 + 6.0, y), Pos2::new(x1 - 6.0, y)],
                    Stroke::new(1.5, alpha(shade(d.tint, 0.3), 0.85)),
                );
            }
        } else {
            rrect_gradient(
                p,
                glass,
                gr,
                shade(pal.screen, -0.1),
                shade(pal.screen, 0.08),
            );
        }
        inner_shadow(p, glass, gr, 0.9);
        // glass reflection on the upper half
        let upper = Rect::from_min_max(glass.min, Pos2::new(glass.right(), glass.center().y));
        rrect_gradient(
            p,
            upper.shrink2(Vec2::new(2.0, 1.0)),
            gr,
            Color32::from_white_alpha((7.0 * self.highlight_strength) as u8),
            Color32::TRANSPARENT,
        );
    }

    fn meter(&self, p: &mut Painter<'_>, m: &MeterLook, pal: &Palette) {
        let vertical = m.orientation == Orientation::Vertical;
        let r = m.rect;
        let radius = if vertical { r.width() } else { r.height() } * 0.5;
        self.recessed(p, r, radius.min(4.0), pal.well, pal, 0.8);
        let inner = r.shrink(2.5);
        let level = m.level.clamp(0.0, 1.0);
        if level > 0.0 {
            let inv = m.inverted;
            let lit = match (vertical, inv) {
                (true, false) => Rect::from_min_max(
                    Pos2::new(inner.left(), inner.bottom() - inner.height() * level),
                    inner.max,
                ),
                (true, true) => Rect::from_min_max(
                    inner.min,
                    Pos2::new(inner.right(), inner.top() + inner.height() * level),
                ),
                (false, false) => Rect::from_min_max(
                    inner.min,
                    Pos2::new(inner.left() + inner.width() * level, inner.bottom()),
                ),
                (false, true) => Rect::from_min_max(
                    Pos2::new(inner.right() - inner.width() * level, inner.top()),
                    inner.max,
                ),
            };
            let along = |pos: Pos2| match (vertical, inv) {
                (true, false) => (inner.bottom() - pos.y) / inner.height(),
                (true, true) => (pos.y - inner.top()) / inner.height(),
                (false, false) => (pos.x - inner.left()) / inner.width(),
                (false, true) => (inner.right() - pos.x) / inner.width(),
            };
            let head = gradient_stops(
                &m.stops,
                along(match (vertical, inv) {
                    (true, false) => lit.center_top(),
                    (true, true) => lit.center_bottom(),
                    (false, false) => lit.right_center(),
                    (false, true) => lit.left_center(),
                }),
            );
            if self.glow_strength > 0.0 {
                soft_rect(p, lit, 2.0, alpha(head, 0.25 * self.glow_strength), 6.0);
            }
            // The gradient spans the whole meter, so the lit part shows the
            // colours of the levels it covers.
            p.clipped(lit, |p| {
                let stops: Vec<(f32, Color32)> = if inv {
                    m.stops.iter().map(|(t, c)| (1.0 - t, *c)).rev().collect()
                } else {
                    m.stops.to_vec()
                };
                p.rect_stops(inner, 1.5, &stops, vertical);
            });
            if let Some(n) = m.segments {
                for i in 1..n {
                    let t = i as f32 / n as f32;
                    let (a, b) = if vertical {
                        let y = inner.bottom() - inner.height() * t;
                        (Pos2::new(inner.left(), y), Pos2::new(inner.right(), y))
                    } else {
                        let x = inner.left() + inner.width() * t;
                        (Pos2::new(x, inner.top()), Pos2::new(x, inner.bottom()))
                    };
                    p.line_segment([a, b], Stroke::new(1.0, pal.well));
                }
            }
        }
        if let Some(pk) = m.peak {
            let pk = pk.clamp(0.0, 1.0);
            let c = gradient_stops(&m.stops, pk);
            let (a, b) = if vertical {
                let y = inner.bottom() - inner.height() * pk;
                (Pos2::new(inner.left(), y), Pos2::new(inner.right(), y))
            } else {
                let x = inner.left() + inner.width() * pk;
                (Pos2::new(x, inner.top()), Pos2::new(x, inner.bottom()))
            };
            p.line_segment([a, b], Stroke::new(1.5, c));
        }
    }
}
