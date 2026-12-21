//! Minimal flat skin: solid fills, hairline borders, no shadows or glow.
//! Mostly useful as a reference for writing your own skins.

use super::*;
use crate::paint::*;
use ecolor::Color32;
use emath::{Pos2, Rect, Vec2};

#[derive(Clone, Copy, Debug, Default)]
pub struct FlatSkin;

fn cr(r: f32) -> f32 {
    r
}

impl Skin for FlatSkin {
    fn name(&self) -> &'static str {
        "flat"
    }

    fn surface(&self, p: &mut Painter<'_>, s: &SurfaceLook, pal: &Palette) {
        let (fill, border) = match s.kind {
            SurfaceKind::Chassis => (pal.chassis, alpha(pal.chassis_rim, 0.6)),
            SurfaceKind::Module => (pal.module, alpha(pal.highlight, 0.35)),
            SurfaceKind::Screen => (pal.screen, alpha(pal.highlight, 0.25)),
            SurfaceKind::Well => (pal.well, Color32::TRANSPARENT),
        };
        p.rect(s.rect, cr(s.radius), fill, Stroke::new(1.0, border));
    }

    fn knob(&self, p: &mut Painter<'_>, k: &KnobLook, pal: &Palette) {
        let (c, r) = (k.center, k.radius);
        let accent = if k.state.enabled {
            k.accent
        } else {
            pal.text_dim
        };
        let w = (r * 0.12).clamp(2.0, 5.0);
        // flat knobs always show the arc — it's the main value cue
        arc(
            p,
            c,
            r - w * 0.5,
            k.angle(0.0),
            k.angle(1.0),
            Stroke::new(w, pal.well),
        );
        let (a0, a1) = (k.angle(k.origin), k.angle(k.value));
        let (a0, a1) = if a0 <= a1 { (a0, a1) } else { (a1, a0) };
        arc(p, c, r - w * 0.5, a0, a1, Stroke::new(w, accent));
        super::basic::knob_ring(p, k, pal, 0.0);
        super::basic::knob_mod(p, k, pal, 0.0);
        let body = if k.state.hovered {
            shade(pal.knob, 0.06)
        } else {
            pal.knob
        };
        p.circle_filled(c, r - w - 3.0, body);
        let dir = Vec2::angled(k.angle(k.value));
        p.line_segment(
            [c + dir * (r - w - 3.0) * 0.35, c + dir * (r - w - 5.0)],
            Stroke::new(2.0, pal.text),
        );
        if k.end_dots {
            for v in [0.0, 1.0] {
                p.circle_filled(c + (r + 4.0) * Vec2::angled(k.angle(v)), 1.4, pal.text_dim);
            }
        }
    }

    fn fader(&self, p: &mut Painter<'_>, f: &FaderLook, pal: &Palette) {
        let vertical = f.orientation == Orientation::Vertical;
        let (t0, t1) = f.travel();
        p.line_segment([t0, t1], Stroke::new(4.0, pal.well));
        let tc = f.thumb_center();
        let lv = f
            .meter
            .map(|l| t0 + (t1 - t0) * l.clamp(0.0, 1.0))
            .unwrap_or(tc);
        p.line_segment([t0, lv], Stroke::new(4.0, f.accent));
        let size = if vertical {
            Vec2::new(22.0, 8.0)
        } else {
            Vec2::new(8.0, 22.0)
        };
        let thumb = Rect::from_center_size(tc, size);
        let fill = if f.state.hovered || f.state.active {
            pal.text
        } else {
            shade(pal.text, -0.15)
        };
        p.rect_filled(thumb, cr(3.0), fill);
    }

    fn button(&self, p: &mut Painter<'_>, b: &ButtonLook, pal: &Palette) -> Color32 {
        let r = b.rect.height() * 0.5;
        match b.shape {
            ButtonShape::Ghost => {
                if b.state.hovered {
                    p.rect_filled(b.rect, cr(r), alpha(pal.text, 0.06));
                }
            }
            _ => {
                let fill = if b.on {
                    alpha(b.accent, 0.18)
                } else if b.state.hovered {
                    shade(pal.well, 0.08)
                } else {
                    pal.well
                };
                let border = if b.on {
                    b.accent
                } else {
                    alpha(pal.highlight, 0.4)
                };
                p.rect(b.rect, cr(r), fill, Stroke::new(1.0, border));
            }
        }
        if b.on {
            b.accent
        } else if b.state.hovered {
            pal.text
        } else {
            pal.text_dim
        }
    }

    fn display(&self, p: &mut Painter<'_>, d: &DisplayLook, pal: &Palette) {
        let fill = if d.lit {
            mix(pal.screen, d.tint, 0.18)
        } else {
            pal.screen
        };
        let border = if d.lit {
            alpha(d.tint, 0.6)
        } else {
            alpha(pal.highlight, 0.3)
        };
        p.rect(d.rect, cr(d.radius), fill, Stroke::new(1.0, border));
    }

    fn meter(&self, p: &mut Painter<'_>, m: &MeterLook, pal: &Palette) {
        let vertical = m.orientation == Orientation::Vertical;
        p.rect_filled(m.rect, cr(2.0), pal.well);
        let l = m.level.clamp(0.0, 1.0);
        let r = m.rect;
        let lit = match (vertical, m.inverted) {
            (true, false) => {
                Rect::from_min_max(Pos2::new(r.left(), r.bottom() - r.height() * l), r.max)
            }
            (true, true) => {
                Rect::from_min_max(r.min, Pos2::new(r.right(), r.top() + r.height() * l))
            }
            (false, false) => {
                Rect::from_min_max(r.min, Pos2::new(r.left() + r.width() * l, r.bottom()))
            }
            (false, true) => {
                Rect::from_min_max(Pos2::new(r.right() - r.width() * l, r.top()), r.max)
            }
        };
        p.rect_filled(lit, cr(2.0), gradient_stops(&m.stops, l));
        if let Some(pk) = m.peak {
            let pk = pk.clamp(0.0, 1.0);
            let (a, b) = if vertical {
                let y = m.rect.bottom() - m.rect.height() * pk;
                (Pos2::new(m.rect.left(), y), Pos2::new(m.rect.right(), y))
            } else {
                let x = m.rect.left() + m.rect.width() * pk;
                (Pos2::new(x, m.rect.top()), Pos2::new(x, m.rect.bottom()))
            };
            p.line_segment([a, b], Stroke::new(1.0, pal.text));
        }
    }
}
