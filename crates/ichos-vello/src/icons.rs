//! Vector icons drawn with strokes, so they scale and take any colour.

use crate::paint::{Painter, Stroke, arc, arc_points};
use ecolor::Color32;
use emath::{Pos2, Rect, Vec2};
use std::f32::consts::{PI, TAU};

/// Built-in icon set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Power,
    /// Phase invert (Ø).
    Phase,
    /// Solo / monitor.
    Headphones,
    Mute,
    ChevronLeft,
    ChevronRight,
    ChevronUp,
    ChevronDown,
    /// Arrow in a circle (navigation).
    ArrowLeft,
    ArrowRight,
    /// Save / export.
    Upload,
    /// Load / import.
    Download,
    Gear,
    Plus,
    Minus,
    Close,
    Play,
    Stop,
    Record,
    Loop,
    /// Valve saturation.
    Tube,
    Tape,
    Diode,
    Sine,
    Saw,
    Square,
    Link,
    Rewind,
    FastForward,
    Metronome,
    /// Audio waveform (audio track / audio clip).
    Waveform,
    /// Piano keys (instrument track / MIDI clip).
    Keys,
    /// Drum (drum track / pattern).
    Drum,
    /// Automation curve.
    Automation,
    /// Split / cut tool.
    Scissors,
    /// Snap to grid.
    Magnet,
    /// Draw tool.
    Pencil,
    /// Open / browse.
    Folder,
    /// Mixer (three faders).
    Sliders,
    Trash,
    /// Duplicate.
    Copy,
    /// Undo (arrow curling left). Mirror with [`Icon::Redo`].
    Undo,
    Redo,
}

/// Paint `icon` centred in `rect` with `color`.
pub fn paint_icon(p: &mut Painter<'_>, icon: Icon, rect: Rect, color: Color32) {
    let s = rect.width().min(rect.height());
    let c = rect.center();
    let w = (s * 0.1).clamp(1.2, 2.4);
    let st = Stroke::new(w, color);
    let r = s * 0.5;
    let pt = |x: f32, y: f32| c + Vec2::new(x * r, y * r);

    match icon {
        Icon::Power => {
            let gap = 0.2 * TAU;
            arc(
                p,
                c,
                r * 0.72,
                -0.25 * TAU + gap * 0.5,
                0.75 * TAU - gap * 0.5,
                st,
            );
            line(p, st, pt(0.0, -0.95), pt(0.0, -0.15));
        }
        Icon::Phase => {
            p.circle_stroke(c, r * 0.6, st);
            line(p, st, pt(-0.75, 0.75), pt(0.75, -0.75));
        }
        Icon::Headphones => {
            arc(p, c + Vec2::new(0.0, r * 0.1), r * 0.72, 0.5 * TAU, TAU, st);
            for sx in [-1.0, 1.0] {
                let cup =
                    Rect::from_center_size(pt(sx * 0.62, 0.38), Vec2::new(r * 0.36, r * 0.62));
                p.rect_filled(cup, r * 0.14, color);
            }
        }
        Icon::Mute => {
            poly(
                p,
                st,
                vec![
                    pt(-0.85, -0.3),
                    pt(-0.45, -0.3),
                    pt(0.0, -0.75),
                    pt(0.0, 0.75),
                    pt(-0.45, 0.3),
                    pt(-0.85, 0.3),
                ],
                true,
                Color32::TRANSPARENT,
            );
            line(p, st, pt(0.3, -0.3), pt(0.9, 0.3));
            line(p, st, pt(0.3, 0.3), pt(0.9, -0.3));
        }
        Icon::ChevronLeft => poly(
            p,
            st,
            vec![pt(0.25, -0.55), pt(-0.25, 0.0), pt(0.25, 0.55)],
            false,
            color,
        ),
        Icon::ChevronRight => poly(
            p,
            st,
            vec![pt(-0.25, -0.55), pt(0.25, 0.0), pt(-0.25, 0.55)],
            false,
            color,
        ),
        Icon::ChevronUp => poly(
            p,
            st,
            vec![pt(-0.55, 0.25), pt(0.0, -0.25), pt(0.55, 0.25)],
            false,
            color,
        ),
        Icon::ChevronDown => poly(
            p,
            st,
            vec![pt(-0.55, -0.25), pt(0.0, 0.25), pt(0.55, -0.25)],
            false,
            color,
        ),
        Icon::ArrowLeft | Icon::ArrowRight => {
            let d = if icon == Icon::ArrowLeft { -1.0 } else { 1.0 };
            p.circle_stroke(c, r * 0.9, Stroke::new(w * 0.85, color));
            line(p, st, pt(-0.42 * d, 0.0), pt(0.42 * d, 0.0));
            poly(
                p,
                st,
                vec![pt(0.0, -0.38), pt(0.42 * d, 0.0), pt(0.0, 0.38)],
                false,
                color,
            );
        }
        Icon::Upload | Icon::Download => {
            let d = if icon == Icon::Upload { -1.0 } else { 1.0 };
            p.circle_stroke(c, r * 0.9, Stroke::new(w * 0.85, color));
            line(p, st, pt(0.0, -0.42 * d), pt(0.0, 0.42 * d));
            poly(
                p,
                st,
                vec![pt(-0.36, 0.06 * d), pt(0.0, 0.42 * d), pt(0.36, 0.06 * d)],
                false,
                color,
            );
            if icon == Icon::Download {
                line(p, st, pt(-0.38, 0.58), pt(0.38, 0.58));
            }
        }
        Icon::Gear => {
            p.circle_stroke(c, r * 0.5, st);
            p.circle_stroke(c, r * 0.18, Stroke::new(w * 0.8, color));
            for i in 0..8 {
                let d = Vec2::angled(i as f32 / 8.0 * TAU);
                p.line_segment(
                    [c + d * r * 0.55, c + d * r * 0.88],
                    Stroke::new(w * 1.6, color),
                );
            }
        }
        Icon::Plus => {
            line(p, st, pt(-0.6, 0.0), pt(0.6, 0.0));
            line(p, st, pt(0.0, -0.6), pt(0.0, 0.6));
        }
        Icon::Minus => line(p, st, pt(-0.6, 0.0), pt(0.6, 0.0)),
        Icon::Close => {
            line(p, st, pt(-0.5, -0.5), pt(0.5, 0.5));
            line(p, st, pt(-0.5, 0.5), pt(0.5, -0.5));
        }
        Icon::Play => {
            p.polygon(&[pt(-0.4, -0.6), pt(0.6, 0.0), pt(-0.4, 0.6)], color);
        }
        Icon::Stop => {
            p.rect_filled(
                Rect::from_center_size(c, Vec2::splat(r * 1.0)),
                r * 0.12,
                color,
            );
        }
        Icon::Record => {
            p.circle_filled(c, r * 0.55, color);
        }
        Icon::Loop => {
            arc(p, c, r * 0.62, 0.55 * TAU, 1.25 * TAU, st);
            let tip = c + r * 0.62 * Vec2::angled(1.25 * TAU);
            poly(
                p,
                st,
                vec![
                    tip + Vec2::new(-r * 0.32, -r * 0.18),
                    tip,
                    tip + Vec2::new(-r * 0.05, r * 0.36),
                ],
                false,
                color,
            );
        }
        Icon::Tube => {
            // glass envelope: a capsule with a domed top
            let body =
                Rect::from_center_size(c + Vec2::new(0.0, r * 0.05), Vec2::new(r * 0.78, r * 1.6));
            let mut pts = arc_points(
                Pos2::new(body.center().x, body.top() + body.width() * 0.5),
                body.width() * 0.5,
                PI,
                TAU,
            );
            pts.push(Pos2::new(body.right(), body.bottom() - r * 0.15));
            pts.push(Pos2::new(body.left(), body.bottom() - r * 0.15));
            p.closed_line(&pts, st);
            // base pins
            for x in [-0.22, 0.0, 0.22] {
                line(p, st, pt(x, 0.72), pt(x, 0.95));
            }
            // glowing filament
            let f = vec![
                pt(-0.18, 0.45),
                pt(-0.18, -0.35),
                pt(0.0, -0.05),
                pt(0.18, -0.35),
                pt(0.18, 0.45),
            ];
            p.line(&f.clone(), Stroke::new(w * 2.6, color.gamma_multiply(0.3)));
            p.line(&f, Stroke::new(w * 0.9, color));
        }
        Icon::Tape => {
            p.rect_stroke_middle(
                Rect::from_center_size(c, Vec2::new(r * 1.8, r * 1.2)),
                r * 0.15,
                st,
            );
            p.circle_stroke(pt(-0.4, -0.05), r * 0.22, st);
            p.circle_stroke(pt(0.4, -0.05), r * 0.22, st);
            line(p, st, pt(-0.4, 0.4), pt(0.4, 0.4));
        }
        Icon::Diode => {
            line(p, st, pt(-0.9, 0.0), pt(0.9, 0.0));
            poly(
                p,
                st,
                vec![pt(-0.35, -0.45), pt(0.3, 0.0), pt(-0.35, 0.45)],
                true,
                color,
            );
            line(p, st, pt(0.35, -0.5), pt(0.35, 0.5));
        }
        Icon::Sine => {
            let pts = (0..=32)
                .map(|i| {
                    let t = i as f32 / 32.0;
                    pt(-0.85 + 1.7 * t, -0.55 * (t * TAU).sin())
                })
                .collect::<Vec<_>>();
            p.line(&pts, st);
        }
        Icon::Saw => poly(
            p,
            st,
            vec![pt(-0.85, 0.5), pt(0.0, -0.5), pt(0.0, 0.5), pt(0.85, -0.5)],
            false,
            color,
        ),
        Icon::Square => poly(
            p,
            st,
            vec![
                pt(-0.85, 0.45),
                pt(-0.85, -0.45),
                pt(0.0, -0.45),
                pt(0.0, 0.45),
                pt(0.85, 0.45),
                pt(0.85, -0.45),
            ],
            false,
            color,
        ),
        Icon::Rewind | Icon::FastForward => {
            let d = if icon == Icon::Rewind { -1.0 } else { 1.0 };
            for off in [-0.42, 0.18] {
                let o = off * d;
                p.polygon(
                    &[
                        pt(o - 0.32 * d, -0.45),
                        pt(o + 0.32 * d, 0.0),
                        pt(o - 0.32 * d, 0.45),
                    ],
                    color,
                );
            }
        }
        Icon::Metronome => {
            p.closed_line(
                &[pt(-0.25, -0.8), pt(0.25, -0.8), pt(0.6, 0.8), pt(-0.6, 0.8)],
                st,
            );
            line(p, st, pt(0.0, 0.5), pt(0.42, -0.55));
            line(p, st, pt(-0.45, 0.5), pt(0.45, 0.5));
        }
        Icon::Link => {
            for sx in [-1.0, 1.0] {
                p.rect_stroke_middle(
                    Rect::from_center_size(pt(sx * 0.3, 0.0), Vec2::new(r * 0.9, r * 0.6)),
                    r * 0.3,
                    st,
                );
            }
        }
        Icon::Waveform => {
            let hs = [0.25, 0.6, 0.9, 0.45, 0.75, 0.3, 0.55, 0.2];
            for (i, h) in hs.iter().enumerate() {
                let x = -0.8 + 1.6 * i as f32 / (hs.len() - 1) as f32;
                line(p, st, pt(x, -h), pt(x, *h));
            }
        }
        Icon::Keys => {
            p.rect_stroke_middle(
                Rect::from_center_size(c, Vec2::new(r * 1.7, r * 1.3)),
                r * 0.12,
                st,
            );
            for x in [-0.28, 0.28] {
                line(p, st, pt(x, -0.65), pt(x, 0.65));
            }
            for x in [-0.56, 0.0, 0.56] {
                p.rect_filled(
                    Rect::from_center_size(pt(x, -0.22), Vec2::new(r * 0.26, r * 0.85)),
                    1.0,
                    color,
                );
            }
        }
        Icon::Drum => {
            p.ellipse_stroke(pt(0.0, -0.35), Vec2::new(r * 0.8, r * 0.28), st);
            line(p, st, pt(-0.8, -0.35), pt(-0.8, 0.45));
            line(p, st, pt(0.8, -0.35), pt(0.8, 0.45));
            let pts = (0..=16)
                .map(|i| {
                    let a = PI * i as f32 / 16.0;
                    pt(-0.8 * a.cos(), 0.45 + 0.28 * a.sin())
                })
                .collect::<Vec<_>>();
            p.line(&pts, st);
            line(p, st, pt(-0.95, -0.95), pt(-0.2, -0.45));
            line(p, st, pt(0.95, -0.95), pt(0.2, -0.45));
        }
        Icon::Automation => {
            poly(
                p,
                st,
                vec![
                    pt(-0.9, 0.5),
                    pt(-0.35, 0.5),
                    pt(0.1, -0.45),
                    pt(0.9, -0.45),
                ],
                false,
                color,
            );
            for (x, y) in [(-0.35, 0.5), (0.1, -0.45)] {
                p.circle_filled(pt(x, y), w * 1.3, color);
            }
        }
        Icon::Scissors => {
            p.circle_stroke(pt(-0.45, 0.55), r * 0.28, st);
            p.circle_stroke(pt(0.45, 0.55), r * 0.28, st);
            line(p, st, pt(-0.3, 0.32), pt(0.5, -0.85));
            line(p, st, pt(0.3, 0.32), pt(-0.5, -0.85));
        }
        Icon::Magnet => {
            let pts = arc_points(pt(0.0, 0.05), r * 0.55, 0.0, PI);
            let mut path = vec![pt(-0.55, -0.75)];
            path.extend(pts.into_iter().rev());
            path.push(pt(0.55, -0.75));
            p.line(&path, Stroke::new(w * 1.8, color));
            for sx in [-0.55, 0.55] {
                line(p, st, pt(sx - 0.18, -0.55), pt(sx + 0.18, -0.55));
            }
        }
        Icon::Pencil => {
            poly(
                p,
                st,
                vec![
                    pt(-0.75, 0.75),
                    pt(-0.65, 0.35),
                    pt(0.45, -0.75),
                    pt(0.75, -0.45),
                    pt(-0.35, 0.65),
                ],
                true,
                Color32::TRANSPARENT,
            );
            line(p, st, pt(0.25, -0.55), pt(0.55, -0.25));
        }
        Icon::Folder => {
            poly(
                p,
                st,
                vec![
                    pt(-0.85, -0.6),
                    pt(-0.3, -0.6),
                    pt(-0.15, -0.4),
                    pt(0.85, -0.4),
                    pt(0.85, 0.65),
                    pt(-0.85, 0.65),
                ],
                true,
                Color32::TRANSPARENT,
            );
        }
        Icon::Sliders => {
            for (x, y) in [(-0.5, 0.3), (0.0, -0.35), (0.5, 0.1)] {
                line(p, st, pt(x, -0.8), pt(x, 0.8));
                p.rect_filled(
                    Rect::from_center_size(pt(x, y), Vec2::new(r * 0.42, r * 0.22)),
                    1.0,
                    color,
                );
            }
        }
        Icon::Trash => {
            line(p, st, pt(-0.75, -0.55), pt(0.75, -0.55));
            line(p, st, pt(-0.25, -0.75), pt(0.25, -0.75));
            poly(
                p,
                st,
                vec![
                    pt(-0.55, -0.55),
                    pt(-0.42, 0.8),
                    pt(0.42, 0.8),
                    pt(0.55, -0.55),
                ],
                false,
                color,
            );
            for x in [-0.15, 0.15] {
                line(p, st, pt(x, -0.3), pt(x, 0.55));
            }
        }
        Icon::Copy => {
            p.rect_stroke_middle(
                Rect::from_min_max(pt(-0.75, -0.35), pt(0.35, 0.8)),
                r * 0.1,
                st,
            );
            poly(
                p,
                st,
                vec![
                    pt(-0.35, -0.55),
                    pt(-0.35, -0.8),
                    pt(0.75, -0.8),
                    pt(0.75, 0.4),
                    pt(0.55, 0.4),
                ],
                false,
                color,
            );
        }
        Icon::Undo | Icon::Redo => {
            let d = if icon == Icon::Undo { 1.0 } else { -1.0 };
            let pts: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let a = -PI * 0.5 + PI * i as f32 / 20.0;
                    pt(d * (0.05 + 0.55 * a.cos()), 0.1 + 0.5 * a.sin())
                })
                .collect();
            let mut path = vec![pt(-0.7 * d, -0.4)];
            path.extend(pts);
            path.push(pt(-0.5 * d, 0.6));
            p.line(&path, st);
            poly(
                p,
                st,
                vec![pt(-0.45 * d, -0.7), pt(-0.8 * d, -0.4), pt(-0.45 * d, -0.1)],
                false,
                color,
            );
        }
    }
}

fn line(p: &mut Painter<'_>, st: Stroke, a: Pos2, b: Pos2) {
    p.line_round([a, b], st);
}

fn poly(p: &mut Painter<'_>, st: Stroke, pts: Vec<Pos2>, closed: bool, fill: Color32) {
    if closed {
        p.polygon(&pts, fill);
        p.closed_line(&pts, st);
    } else {
        p.line_rounded(&pts, st);
    }
}
