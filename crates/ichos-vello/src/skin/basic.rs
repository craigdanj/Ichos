//! Neutral default implementations for the optional [`Skin`] methods.
//!
//! They only use the palette and simple shapes, so a custom skin gets a
//! reasonable look for every control without implementing everything.
//! They are public so you can call them from your own skin too.

use super::*;
use crate::paint::*;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use std::f32::consts::TAU;

fn cr(r: f32) -> f32 {
    r
}

pub fn handle(p: &mut Painter<'_>, h: &HandleLook, pal: &Palette) {
    let r = h.radius
        * if h.state.hovered || h.state.active {
            1.15
        } else {
            1.0
        };
    if h.selected || h.state.active {
        p.circle_stroke(h.center, r + 3.0, Stroke::new(1.0, alpha(h.color, 0.6)));
    }
    p.circle_filled(h.center, r, h.color);
    p.circle_stroke(h.center, r, Stroke::new(1.0, pal.screen));
}

pub fn pad(p: &mut Painter<'_>, d: &PadLook, pal: &Palette) {
    let fill = if d.on && d.kind == PadKind::Chip {
        mix(pal.well, d.accent, 0.18)
    } else if d.on {
        mix(pal.well, d.accent, 0.35 + 0.65 * d.level.clamp(0.0, 1.0))
    } else if d.state.hovered {
        shade(pal.well, 0.12)
    } else {
        pal.well
    };
    let border = if d.on {
        d.accent
    } else {
        alpha(pal.highlight, 0.35)
    };
    p.rect(d.rect, cr(d.radius), fill, Stroke::new(1.0, border));
}

pub fn key(p: &mut Painter<'_>, k: &KeyLook, pal: &Palette) {
    let base = if k.black {
        Color32::from_gray(28)
    } else {
        Color32::from_gray(232)
    };
    let mut fill = match k.highlight {
        Some(c) if !k.pressed => mix(base, c, if k.black { 0.5 } else { 0.35 }),
        _ => base,
    };
    if k.pressed {
        fill = mix(fill, k.highlight.unwrap_or(pal.accent), 0.6);
    } else if k.state.hovered {
        fill = shade(fill, if k.black { 0.1 } else { -0.05 });
    }
    p.rect(
        k.rect,
        cr(2.0),
        fill,
        Stroke::new(1.0, Color32::from_black_alpha(120)),
    );
}

pub fn segmented(p: &mut Painter<'_>, s: &SegmentedLook, pal: &Palette) {
    let r = s.rect.height() * 0.5;
    p.rect_filled(s.rect, cr(r), pal.well);
    p.rect(
        s.selected.shrink(2.0),
        cr(r - 2.0),
        alpha(s.accent, 0.18),
        Stroke::new(1.0, alpha(s.accent, 0.7)),
    );
}

/// A felt strip in dark red.
pub fn keybed(p: &mut Painter<'_>, strip: Rect, pal: &Palette) {
    p.rect_filled(
        strip,
        0.0,
        mix(Color32::from_rgb(120, 20, 30), pal.well, 0.4),
    );
}

/// A filled bar in a well, with a mark at the default.
pub fn list_bar(p: &mut Painter<'_>, b: &ListBarLook, pal: &Palette) {
    let dim = if b.read_only { 0.5 } else { 1.0 };
    let bar = b.bar;
    p.rect_filled(bar, 2.0, pal.well);
    let fill = Rect::from_min_max(
        bar.min,
        Pos2::new(
            bar.left() + bar.width() * b.value.clamp(0.0, 1.0),
            bar.bottom(),
        ),
    );
    p.rect_filled(fill, 2.0, alpha(b.accent, 0.75 * dim));
    let dx = bar.left() + bar.width() * b.default;
    p.line_segment(
        [Pos2::new(dx, bar.top()), Pos2::new(dx, bar.bottom())],
        Stroke::new(1.0, alpha(pal.text_dim, 0.6)),
    );
    p.rect_stroke(bar, 2.0, Stroke::new(1.0, pal.shadow));
}

pub fn rail(p: &mut Painter<'_>, r: &RailLook<'_>, pal: &Palette) {
    if r.path.len() >= 2 {
        p.line(r.path, Stroke::new(2.0, pal.well));
    }
    for (i, s) in r.stops.iter().enumerate() {
        let on = i == r.selected;
        p.circle_filled(
            *s,
            if on { 5.0 } else { 3.5 },
            if on { r.accent } else { pal.text_dim },
        );
    }
}

pub fn led(p: &mut Painter<'_>, l: &LedLook, pal: &Palette) {
    let c = mix(shade(l.color, -0.7), l.color, l.level.clamp(0.0, 1.0));
    p.circle_filled(l.center, l.radius, c);
    p.circle_stroke(l.center, l.radius, Stroke::new(1.0, pal.well));
}

/// Tick dots and LED ring around a knob (shared by the built-in skins).
pub fn knob_ring(p: &mut Painter<'_>, k: &KnobLook, pal: &Palette, glow: f32) {
    let (c, r) = (k.center, k.radius);
    let accent = if k.state.enabled {
        k.accent
    } else {
        pal.text_dim
    };
    if k.led_ring {
        let n = ((r * 0.9) as usize).clamp(24, 72);
        let (r0, r1) = (r + 4.0, r + (r * 0.16).clamp(6.0, 12.0));
        let lit_lo = k.origin.min(k.value);
        let lit_hi = k.origin.max(k.value);
        for i in 0..=n {
            let t = i as f32 / n as f32;
            let d = Vec2::angled(k.angle(t));
            let on = t >= lit_lo - 1e-4 && t <= lit_hi + 1e-4;
            let col = if on {
                mix(shade(accent, -0.15), shade(accent, 0.25), t)
            } else {
                alpha(pal.text_dim, 0.28)
            };
            if on && glow > 0.0 {
                p.line_segment(
                    [c + d * r0, c + d * r1],
                    Stroke::new(4.0, alpha(accent, 0.08 * glow)),
                );
            }
            p.line_segment([c + d * r0, c + d * r1], Stroke::new(1.6, col));
        }
    }
    if k.ticks > 1 {
        let arc_push = if k.arc {
            (r * 0.16).clamp(4.0, 9.0) + 4.0
        } else {
            0.0
        };
        let tr = arc_push
            + r
            + if k.led_ring {
                (r * 0.16).clamp(6.0, 12.0) + 9.0
            } else {
                (r * 0.14).clamp(6.0, 10.0) + 2.0
            };
        let dot = (r * 0.035).clamp(1.2, 2.0);
        for i in 0..k.ticks {
            let t = i as f32 / (k.ticks - 1) as f32;
            p.circle_filled(
                c + tr * Vec2::angled(k.angle(t)),
                dot,
                alpha(pal.text, 0.75),
            );
        }
    }
}

/// Outer radius used by [`knob_ring`] (for widget layout).
pub fn knob_ring_extent(r: f32, ticks: u16, led_ring: bool, arc: bool) -> f32 {
    let mut e: f32 = 0.0;
    if led_ring {
        e = (r * 0.16).clamp(6.0, 12.0) + 2.0;
    }
    if ticks > 1 {
        let arc_push = if arc {
            (r * 0.16).clamp(4.0, 9.0) + 4.0
        } else {
            0.0
        };
        e = arc_push
            + if led_ring {
                (r * 0.16).clamp(6.0, 12.0) + 11.0
            } else {
                (r * 0.14).clamp(6.0, 10.0) + 4.0
            };
    }
    e
}

/// Radius of the modulation ring for a knob of radius `r`.
pub fn knob_mod_radius(r: f32) -> f32 {
    r + (r * 0.09).clamp(3.0, 7.0)
}

/// Modulation span and live dot around a knob (shared by the built-in skins).
pub fn knob_mod(p: &mut Painter<'_>, k: &KnobLook, pal: &Palette, glow: f32) {
    let (c, r) = (k.center, k.radius);
    let mr = knob_mod_radius(r);
    let w = (r * 0.06).clamp(2.0, 3.5);
    if let Some((lo, hi)) = k.mod_range {
        let (lo, hi) = (
            lo.clamp(0.0, 1.0).min(hi.clamp(0.0, 1.0)),
            hi.clamp(0.0, 1.0).max(lo.clamp(0.0, 1.0)),
        );
        if hi - lo > 0.002 {
            if glow > 0.0 {
                crate::paint::arc(
                    p,
                    c,
                    mr,
                    k.angle(lo),
                    k.angle(hi),
                    Stroke::new(w + 4.0, alpha(k.mod_color, 0.12 * glow)),
                );
            }
            crate::paint::arc(
                p,
                c,
                mr,
                k.angle(lo),
                k.angle(hi),
                Stroke::new(w, alpha(k.mod_color, 0.85)),
            );
        }
    }
    if let Some(v) = k.mod_live {
        let pt = c + mr * Vec2::angled(k.angle(v));
        if glow > 0.0 {
            crate::paint::soft_circle(p, pt, w * 1.6, alpha(k.mod_color, 0.5 * glow), w * 2.5);
        }
        p.circle_filled(pt, w * 0.9, mix(k.mod_color, Color32::WHITE, 0.5));
        let _ = pal;
    }
}

/// Default [`Skin::switch`]: a slide switch built from a well and a handle.
/// A tall rect slides up for on; a wide one slides right.
pub fn switch<S: Skin + ?Sized>(skin: &S, p: &mut Painter<'_>, s: &SwitchLook, pal: &Palette) {
    let rect = s.rect;
    let vertical = rect.height() > rect.width();
    let r = rect.width().min(rect.height()) * 0.5;
    skin.surface(
        p,
        &SurfaceLook {
            rect,
            radius: r,
            kind: SurfaceKind::Well,
            tint: None,
        },
        pal,
    );
    if s.t > 0.0 {
        let fill = if vertical {
            Rect::from_min_max(
                Pos2::new(
                    rect.left() + 3.0,
                    rect.bottom() - 3.0 - (rect.height() - 6.0) * s.t,
                ),
                rect.max - Vec2::splat(3.0),
            )
        } else {
            Rect::from_min_max(
                rect.min + Vec2::splat(3.0),
                Pos2::new(
                    rect.left() + 3.0 + (rect.width() - 6.0) * s.t,
                    rect.bottom() - 3.0,
                ),
            )
        };
        p.rect_filled(fill, r - 3.0, alpha(s.accent, 0.35 * s.t));
    }
    let center = if vertical {
        Pos2::new(
            rect.center().x,
            emath::lerp(rect.bottom() - r..=rect.top() + r, s.t),
        )
    } else {
        Pos2::new(
            emath::lerp(rect.left() + r..=rect.right() - r, s.t),
            rect.center().y,
        )
    };
    skin.handle(
        p,
        &HandleLook {
            center,
            radius: r - 3.0,
            color: if s.on { s.accent } else { pal.text_dim },
            selected: false,
            state: s.state,
        },
        pal,
    );
}

/// Angle of a normalised VU position, for a pivot below the face.
pub fn vu_angle(t: f32) -> f32 {
    let half = 0.105 * TAU;
    -0.25 * TAU - half + 2.0 * half * t
}

/// Default [`Skin::vu_meter`]: a backlit display with a tinted scale.
pub fn vu_meter<S: Skin + ?Sized>(skin: &S, p: &mut Painter<'_>, v: &VuLook<'_>, pal: &Palette) {
    let rect = v.rect;
    skin.display(
        p,
        &DisplayLook {
            rect,
            radius: 10.0,
            tint: v.tint,
            lit: true,
            state: Interaction::idle(),
        },
        pal,
    );
    let pivot = Pos2::new(rect.center().x, rect.bottom() + rect.height() * 0.25);
    let rad = rect.height() * 0.9;
    let ink = mix(v.tint, Color32::WHITE, 0.4);
    let red = Color32::from_rgb(255, 90, 70);
    p.clipped(rect.shrink(3.0), |p2| {
        arc(
            p2,
            pivot,
            rad,
            vu_angle(0.0),
            vu_angle(v.zero),
            Stroke::new(1.5, alpha(ink, 0.8)),
        );
        arc(
            p2,
            pivot,
            rad,
            vu_angle(v.zero),
            vu_angle(1.0),
            Stroke::new(4.0, alpha(red, 0.85)),
        );
        for (t, l) in v.marks {
            let d = Vec2::angled(vu_angle(*t));
            let c = if *t > v.zero + 1e-3 { red } else { ink };
            p2.line_segment(
                [pivot + d * rad, pivot + d * (rad + 7.0)],
                Stroke::new(1.3, c),
            );
            if !l.is_empty() {
                p2.text(
                    pivot + d * (rad + 15.0),
                    Align2::CENTER_CENTER,
                    l,
                    &v.scale_font.color(c),
                );
            }
        }
        p2.text(
            Pos2::new(rect.center().x, rect.bottom() - rect.height() * 0.3),
            Align2::CENTER_CENTER,
            v.label,
            &v.label_font.color(alpha(ink, 0.8)),
        );
        let a = vu_angle(v.needle);
        let tip = pivot + Vec2::angled(a) * (rad + 10.0);
        let base = pivot + Vec2::angled(a) * (rect.height() * 0.4);
        p2.line_segment(
            [base + Vec2::new(1.5, 2.0), tip + Vec2::new(1.5, 2.0)],
            Stroke::new(2.0, Color32::from_black_alpha(90)),
        );
        p2.line_segment([base, tip], Stroke::new(1.6, Color32::from_rgb(30, 26, 24)));
    });
    let cover = Rect::from_min_max(
        Pos2::new(rect.left(), rect.bottom() - rect.height() * 0.14),
        rect.max,
    )
    .shrink(2.0);
    skin.surface(
        p,
        &SurfaceLook {
            rect: cover,
            radius: 6.0,
            kind: SurfaceKind::Module,
            tint: None,
        },
        pal,
    );
    if v.peak {
        skin.led(
            p,
            &LedLook {
                center: Pos2::new(rect.right() - 16.0, rect.top() + 16.0),
                radius: 4.0,
                color: red,
                level: 1.0,
            },
            pal,
        );
    }
}
