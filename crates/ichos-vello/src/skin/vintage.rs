//! Valve-console skin: 1960s–70s studio outboard.
//!
//! * brushed gunmetal panels on walnut end cheeks, held by brass screws;
//! * charcoal bakelite knobs with scalloped grips, plain or with spun
//!   aluminium caps ([`KnobStyle::Silver`]) or brass ones ([`KnobStyle::Brass`]);
//! * chrome bat-handle toggles under amber jewel lamps;
//! * cream backlit VU meters with a red zone, in black bezels;
//! * chrome-railed faders with ribbed caps;
//! * cream enamel lettering, section titles between engraved rules.
//!
//! [`Theme::vintage`](crate::Theme::vintage) pairs it with
//! [`Palette::vintage`](crate::Palette::vintage).

use super::*;
use crate::image::Image;
use crate::paint::*;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use std::f32::consts::{PI, TAU};
use std::sync::OnceLock;
use vello::kurbo::{self, Affine, BezPath};

/// The vintage skin. Tune it with its fields.
#[derive(Clone, Debug)]
pub struct VintageSkin {
    /// Walnut end cheeks (drawn grain, when the photo is off).
    pub wood: Color32,
    /// Screws, trim and fittings.
    pub brass: Color32,
    /// VU-meter faces.
    pub dial: Color32,
    /// Ink on the VU faces.
    pub ink: Color32,
    /// Walnut cheeks on the left and right of the chassis.
    pub cheeks: bool,
    /// Width of each cheek; the chassis widens its margins by this much.
    pub cheek_width: f32,
    /// Brass screws in the corners of modules.
    pub screws: bool,
    /// Knob drawn for [`KnobStyle::Default`]: plain bakelite unless set.
    pub knob_style: KnobStyle,
    /// How strongly lamps and lit parts glow (0 = not at all).
    pub glow_strength: f32,
}

impl Default for VintageSkin {
    fn default() -> Self {
        Self {
            wood: Color32::from_rgb(0x58, 0x37, 0x27),
            brass: Color32::from_rgb(0xC6, 0x9F, 0x60),
            dial: Color32::from_rgb(0xED, 0xE5, 0xD3),
            ink: Color32::from_rgb(30, 26, 22),
            cheeks: true,
            cheek_width: 30.0,
            screws: true,
            knob_style: KnobStyle::Black,
            glow_strength: 1.0,
        }
    }
}

// ---- artwork ----------------------------------------------------------------

fn walnut() -> Option<&'static Image> {
    static IMG: OnceLock<Option<Image>> = OnceLock::new();
    IMG.get_or_init(|| Image::from_png(include_bytes!("../../assets/vintage/walnut.png")))
        .as_ref()
}

fn toggle(up: bool) -> Option<&'static Image> {
    static UP: OnceLock<Option<Image>> = OnceLock::new();
    static DOWN: OnceLock<Option<Image>> = OnceLock::new();
    if up {
        UP.get_or_init(|| Image::from_png(include_bytes!("../../assets/vintage/toggle-up.png")))
            .as_ref()
    } else {
        DOWN.get_or_init(|| Image::from_png(include_bytes!("../../assets/vintage/toggle-down.png")))
            .as_ref()
    }
}

// ---- materials ----------------------------------------------------------------

const BAKELITE: Color32 = Color32::from_rgb(22, 22, 24);
const CHROME_HI: Color32 = Color32::from_rgb(236, 237, 238);
const CHROME_LO: Color32 = Color32::from_rgb(86, 88, 92);
const RED: Color32 = Color32::from_rgb(200, 44, 34);
/// Light falls from the upper left.
const LIGHT: f32 = -0.68 * PI;

/// How much a surface facing `angle` catches the light, 0..1.
fn lit(angle: f32) -> f32 {
    0.5 + 0.5 * (angle - LIGHT).cos()
}

/// Steady pseudo-random 0..1, for texture that doesn't flicker.
fn hash(x: f32) -> f32 {
    let v = (x * 12.9898 + 4.1414).sin() * 43758.547;
    v - v.floor()
}

fn closed(points: impl IntoIterator<Item = Pos2>) -> BezPath {
    let mut path = BezPath::new();
    for (i, q) in points.into_iter().enumerate() {
        if i == 0 {
            path.move_to(kpt(q));
        } else {
            path.line_to(kpt(q));
        }
    }
    path.close_path();
    path
}

/// Lobes around a knob's scalloped grip.
const GRIP_LOBES: usize = 7;
/// Each valley is cut by a circle this far from the knob's centre, in grip
/// radii, and this big: valleys bottom out at 0.895 r between flat-topped
/// lobes about 15 degrees wide. Measured from a reference drawing.
const SCOOP_DIST: f32 = 1.59;
const SCOOP_R: f32 = 0.695;
/// How much the lobes' shoulders are rounded, in grip radii.
const SHOULDER: f32 = 0.03;

/// The grip's radius at angle `t`, as a fraction of its lobes' radius,
/// with a lobe's middle at `rot`.
fn grip_radius(t: f32, rot: f32) -> f32 {
    let period = TAU / GRIP_LOBES as f32;
    // the angle from the middle of the nearest valley
    let phi = ((t - rot).rem_euclid(period) - period * 0.5).abs();
    let off = SCOOP_DIST * phi.sin();
    let scoop = if off < SCOOP_R {
        SCOOP_DIST * phi.cos() - (SCOOP_R * SCOOP_R - off * off).sqrt()
    } else {
        2.0
    };
    // a smooth minimum of the lobe's arc and the scoop rounds the shoulder
    let h = (SHOULDER - (1.0 - scoop).abs()).max(0.0) / SHOULDER;
    scoop.min(1.0) - h * h * SHOULDER * 0.25
}

/// The direction the grip's edge faces at angle `t`: along the outline's
/// normal, which swings either side of the radius over each lobe.
fn grip_normal(t: f32, rot: f32) -> f32 {
    let dt = 1e-3;
    let r = grip_radius(t, rot);
    let dr = (grip_radius(t + dt, rot) - grip_radius(t - dt, rot)) / (2.0 * dt);
    t - (dr / r).atan()
}

/// The scalloped grip's outline, `r` to its lobes, a lobe's middle at `rot`.
fn scallop(c: Pos2, r: f32, rot: f32) -> BezPath {
    let n = GRIP_LOBES * 48;
    closed((0..n).map(|i| {
        let t = i as f32 / n as f32 * TAU;
        c + angled(t) * r * grip_radius(t, rot)
    }))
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

impl VintageSkin {
    fn shadow(&self, pal: &Palette, a: f32) -> Color32 {
        alpha(pal.shadow, a)
    }

    /// Brushed metal: a soft vertical shade with fine horizontal streaks.
    fn brushed(&self, p: &mut Painter<'_>, rect: Rect, r: f32, base: Color32) {
        p.rrect_gradient(rect, r, shade(base, 0.06), shade(base, -0.08));
        p.clipped(rect.shrink(0.5), |p| {
            let mut y = rect.top() + 0.5;
            while y < rect.bottom() {
                let h = hash(y.floor() * 0.731 + rect.left() * 0.013);
                let c = if h > 0.6 {
                    Color32::from_white_alpha((2.0 + 8.0 * (h - 0.6) / 0.4) as u8)
                } else {
                    Color32::from_black_alpha((5.0 + 16.0 * h / 0.6) as u8)
                };
                let x0 = rect.left() + hash(y * 1.37) * rect.width() * 0.3;
                let x1 = rect.right() - hash(y * 2.11) * rect.width() * 0.3;
                p.line_segment([Pos2::new(x0, y), Pos2::new(x1, y)], Stroke::new(0.7, c));
                y += 0.9 + hash(y * 3.3) * 1.6;
            }
        });
    }

    /// A slotted brass screw.
    fn screw(&self, p: &mut Painter<'_>, c: Pos2, r: f32, pal: &Palette) {
        p.soft_circle(c + Vec2::new(0.4, 1.2), r + 0.6, self.shadow(pal, 0.9), 2.0);
        p.circle_filled(c, r + 0.8, Color32::from_black_alpha(120));
        let brass = self.brass;
        p.fill_sweep(&circle(c, r), c, |a| {
            mix(shade(brass, -0.55), shade(brass, 0.45), lit(a))
        });
        p.disc_radial(
            c + Vec2::new(-r * 0.25, -r * 0.3),
            r * 0.8,
            Color32::from_white_alpha(70),
            Color32::TRANSPARENT,
        );
        let d = angled(hash(c.x * 0.37 + c.y * 0.91) * PI) * r * 0.8;
        p.line_segment(
            [c - d, c + d],
            Stroke::new((r * 0.3).max(1.1), shade(brass, -0.75)),
        );
        let lip = Vec2::new(0.0, 0.7);
        p.line_segment(
            [c - d + lip, c + d + lip],
            Stroke::new(0.6, alpha(shade(brass, 0.6), 0.6)),
        );
    }

    /// A walnut end cheek: the photo, with a turned edge and varnish sheen.
    fn cheek(&self, p: &mut Painter<'_>, rect: Rect, r: f32) {
        let shape = rounded(rect, r);
        match walnut() {
            Some(img) => {
                // Grain runs down the cheek; each cheek shows another part of the board.
                let scale = (rect.width() / (img.width() as f32 * 0.45)) as f64;
                let u0 = if hash(rect.left() * 0.37) > 0.5 {
                    20.0
                } else {
                    140.0
                };
                let place = Affine::translate((rect.left() as f64, rect.top() as f64))
                    * Affine::scale(scale)
                    * Affine::translate((-u0, -u0 * 0.7));
                p.fill_image(&shape, img, place);
            }
            None => p.rrect_gradient(rect, r, shade(self.wood, 0.1), shade(self.wood, -0.3)),
        }
        // Rounded profile: darker towards both edges.
        p.rect_stops(
            rect,
            r,
            &[
                (0.0, Color32::from_black_alpha(150)),
                (0.35, Color32::from_black_alpha(0)),
                (0.6, Color32::from_white_alpha(12)),
                (1.0, Color32::from_black_alpha(140)),
            ],
            false,
        );
        p.rrect_gradient(
            rect,
            r,
            Color32::from_white_alpha(14),
            Color32::from_black_alpha(40),
        );
        p.rect_stroke(rect, r, Stroke::new(1.0, Color32::from_black_alpha(160)));
    }

    /// A recessed socket or slot.
    fn recess(
        &self,
        p: &mut Painter<'_>,
        rect: Rect,
        r: f32,
        floor: Color32,
        pal: &Palette,
        depth: f32,
    ) {
        p.rrect_gradient(rect, r, shade(floor, -0.5), mix(floor, pal.highlight, 0.5));
        let inner = rect.shrink(1.0);
        let ir = (r - 1.0).max(0.0);
        p.rrect_gradient(inner, ir, shade(floor, -0.25), shade(floor, 0.06));
        p.inner_shadow(inner, ir, depth);
    }

    /// A polished chrome ring.
    fn chrome_disc(&self, p: &mut Painter<'_>, c: Pos2, r: f32) {
        p.fill_sweep(&circle(c, r), c, |a| mix(CHROME_LO, CHROME_HI, lit(a)));
        p.fill_sweep(&circle(c, r * 0.84), c, |a| {
            mix(CHROME_HI, CHROME_LO, lit(a) * 0.8 + 0.1)
        });
    }

    fn bakelite_cap(&self, p: &mut Painter<'_>, rect: Rect, r: f32, pressed: bool) {
        let base = if pressed {
            shade(BAKELITE, -0.2)
        } else {
            BAKELITE
        };
        p.rrect_gradient(rect, r, shade(base, 0.3), shade(base, -0.5));
        p.rrect_gradient(
            rect.shrink(1.0),
            (r - 1.0).max(0.0),
            shade(base, 0.12),
            shade(base, -0.15),
        );
    }

    /// Spun metal: the bow-tie highlight of circular brushing, plus lathe rings.
    fn spun(&self, p: &mut Painter<'_>, c: Pos2, r: f32, base: Color32) {
        let (hi, lo) = (shade(base, 0.55), shade(base, -0.5));
        p.fill_sweep(&circle(c, r), c, |a| {
            let s = (2.0 * (a - LIGHT - 0.25 * PI)).cos();
            mix(
                lo,
                hi,
                (0.5 + 0.36 * s + 0.14 * (2.0 * lit(a) - 1.0)).clamp(0.0, 1.0),
            )
        });
        let n = ((r / 1.5) as usize).max(4);
        for j in 1..n {
            let rr = r * j as f32 / n as f32;
            let k = hash(j as f32 * 3.1);
            let col = if j % 2 == 0 {
                Color32::from_white_alpha((6.0 + 12.0 * k) as u8)
            } else {
                Color32::from_black_alpha((5.0 + 10.0 * k) as u8)
            };
            p.circle_stroke(c, rr, Stroke::new(0.5, col));
        }
    }

    /// A knob as on the console: a round bakelite skirt, a fluted grip
    /// standing on it with a bevelled rim, and either a plain top with a
    /// cream pointer or a spun-metal cap.
    fn bakelite_knob(&self, p: &mut Painter<'_>, k: &KnobLook, style: KnobStyle, pal: &Palette) {
        let (c, r) = (k.center, k.radius);
        let a = k.angle(k.value);
        let dir = angled(a);
        let lift = if !k.state.enabled {
            -0.35
        } else if k.state.hovered || k.state.active {
            0.1
        } else {
            0.0
        };
        let gray = |g: u8| shade(Color32::from_gray(g), lift);
        let capped = !matches!(style, KnobStyle::Black | KnobStyle::Default);

        // Shadow on the panel.
        p.soft_circle(
            c + Vec2::new(r * 0.06, r * 0.18),
            r * 1.0,
            self.shadow(pal, 1.0),
            r * 0.35,
        );
        p.circle_filled(
            c + Vec2::new(0.0, 0.8),
            r + 0.8,
            Color32::from_black_alpha(170),
        );

        // Skirt: a low cone, its rim catching the light at the upper left.
        p.fill_sweep(&circle(c, r), c, |t| {
            mix(gray(6), gray(74), lit(t).powf(1.6))
        });
        p.fill_sweep(&circle(c, r * 0.95), c, |t| {
            let sheen = 0.5 + 0.5 * (2.0 * (t - LIGHT - 0.3)).cos();
            mix(gray(14), gray(46), 0.35 * lit(t) + 0.25 * sheen)
        });

        // Grip: seven flat-topped lobes between scooped valleys, turning
        // with the knob, a lobe under the pointer.
        let grip_r = r * 0.9;
        let rot = a;
        p.soft_circle(
            c + Vec2::new(0.6, 1.8),
            grip_r * 0.95,
            Color32::from_black_alpha(190),
            r * 0.08,
        );
        let outer = scallop(c, grip_r, rot);
        let normal = move |t: f32| grip_normal(t, rot);
        p.fill_sweep(&outer, c, |t| {
            mix(gray(6), gray(150), lit(normal(t)).powf(2.0))
        });
        let face = scallop(c, grip_r * 0.87, rot);
        p.fill_sweep(&face, c, |t| {
            let sheen = 0.5 + 0.5 * (2.0 * (t - LIGHT - 0.35)).cos();
            mix(gray(16), gray(66), 0.45 * lit(t) + 0.3 * sheen)
        });
        p.stroke_shape(&face, Stroke::new(0.7, Color32::from_black_alpha(110)));

        let ink = if k.state.enabled {
            pal.text
        } else {
            pal.text_dim
        };
        let pw = (r * 0.075).clamp(1.6, 3.2);
        if capped {
            // Spun cap in a dark collar; the pointer is a cream notch over
            // the grip and an engraved line into the cap.
            let cap = r * 0.6;
            p.circle_filled(
                c + Vec2::new(0.0, 0.8),
                cap + 1.8,
                Color32::from_black_alpha(200),
            );
            let metal = if style == KnobStyle::Brass {
                shade(self.brass, lift)
            } else {
                gray(178)
            };
            self.spun(p, c, cap, metal);
            p.circle_stroke(
                c,
                cap - 0.4,
                Stroke::new(0.8, Color32::from_white_alpha(80)),
            );
            p.line_round(
                [c + dir * (cap + 1.5), c + dir * (r * 0.97)],
                Stroke::new(pw, ink),
            );
            p.line_round(
                [c + dir * cap * 0.25, c + dir * (cap - 1.0)],
                Stroke::new(pw * 0.8, Color32::from_gray(16)),
            );
        } else {
            let shadow = Vec2::new(0.5, 1.0);
            p.line_round(
                [c + shadow, c + dir * r * 0.97 + shadow],
                Stroke::new(pw + 0.8, Color32::from_black_alpha(150)),
            );
            p.line_round([c, c + dir * r * 0.97], Stroke::new(pw, ink));
        }
    }

    /// The photographed bat-handle toggle, standing in `rect` (turned a
    /// quarter in a wide one).
    fn photo_toggle(&self, p: &mut Painter<'_>, s: &SwitchLook, pal: &Palette) -> bool {
        let Some(img) = toggle(s.t >= 0.5) else {
            return false;
        };
        let rect = s.rect;
        let vertical = rect.height() >= rect.width();
        let (bw, bh) = if vertical {
            (rect.width(), rect.height())
        } else {
            (rect.height(), rect.width())
        };
        let a = img.aspect();
        let size = if bw / bh > a {
            Vec2::new(bh * a, bh)
        } else {
            Vec2::new(bw, bw / a)
        };
        let img_rect = Rect::from_center_size(rect.center(), size);
        let angle = if vertical { 0.0 } else { 0.5 * PI };
        let nut = size.x * 0.5;
        p.soft_circle(
            rect.center() + Vec2::new(1.0, 3.0),
            nut * 0.95,
            self.shadow(pal, 0.9),
            nut * 0.5,
        );
        for (off, a) in [(Vec2::new(2.0, 4.0), 90u8), (Vec2::new(4.0, 8.0), 45)] {
            p.image_silhouette(
                img,
                img_rect.translate(off),
                angle,
                Color32::from_black_alpha(a),
            );
        }
        let tint = if s.state.hovered {
            Color32::WHITE
        } else {
            Color32::from_gray(232)
        };
        p.image(img, img_rect, angle, tint);
        true
    }

    /// The round meter, a small square VU with a circular bezel.
    fn round_vu(&self, p: &mut Painter<'_>, v: &VuLook<'_>, pal: &Palette) {
        let c = v.rect.center();
        let r = v.rect.width().min(v.rect.height()) * 0.5;
        p.soft_circle(c + Vec2::new(0.0, 3.0), r, self.shadow(pal, 1.0), 7.0);
        p.fill_sweep(&circle(c, r), c, |a| {
            mix(Color32::from_gray(6), Color32::from_gray(80), lit(a))
        });
        p.disc_gradient(c, r * 0.9, Color32::from_gray(10), Color32::from_gray(40));
        let face_r = r * 0.82;
        let warm = mix(self.dial, v.tint, 0.3);
        p.disc_radial(
            c + Vec2::new(0.0, face_r * 0.3),
            face_r * 1.2,
            mix(self.dial, warm, 0.4),
            shade(warm, -0.3),
        );
        p.inner_shadow(
            Rect::from_center_size(c, Vec2::splat(face_r * 2.0)),
            face_r,
            0.8,
        );
        let pivot = c + Vec2::new(0.0, face_r * 0.45);
        let rad = face_r * 0.95;
        let ang = |t: f32| -0.5 * PI + (t - 0.5) * 1.6;
        let (ink, scale) = (self.ink, v.scale_font);
        p.clipped(Rect::from_center_size(c, Vec2::splat(face_r * 2.0)), |p| {
            p.arc(pivot, rad, ang(0.0), ang(v.zero), Stroke::new(1.0, ink));
            p.arc(
                pivot,
                rad + 2.0,
                ang(v.zero),
                ang(1.0),
                Stroke::new(3.0, RED),
            );
            for (t, l) in v.marks {
                let d = angled(ang(*t));
                let col = if *t > v.zero + 1e-3 { RED } else { ink };
                p.line_segment(
                    [pivot + d * rad, pivot + d * (rad + 4.0)],
                    Stroke::new(1.0, col),
                );
                if !l.is_empty() {
                    p.text(
                        pivot + d * (rad + 9.0),
                        Align2::CENTER_CENTER,
                        l,
                        &scale.color(col),
                    );
                }
            }
            p.text(
                pivot - Vec2::new(0.0, rad * 0.45),
                Align2::CENTER_CENTER,
                v.label,
                &v.label_font.color(ink),
            );
            let d = angled(ang(v.needle));
            p.line_round(
                [pivot, pivot + d * (rad + 6.0)],
                Stroke::new(1.3, Color32::from_rgb(16, 14, 12)),
            );
        });
        p.circle_filled(pivot, 3.0, Color32::from_gray(20));
        p.disc_radial(
            c + Vec2::new(-face_r * 0.2, -face_r * 0.45),
            face_r * 0.7,
            Color32::from_white_alpha(46),
            Color32::TRANSPARENT,
        );
        for i in 0..4 {
            let q = c + angled(0.25 * PI + i as f32 * 0.5 * PI) * r * 1.12;
            self.screw(p, q, 2.6, pal);
        }
    }
}

impl Skin for VintageSkin {
    fn name(&self) -> &'static str {
        "vintage"
    }

    fn glow(&self) -> f32 {
        self.glow_strength
    }

    fn chassis_inset(&self) -> f32 {
        if self.cheeks { self.cheek_width } else { 0.0 }
    }

    fn centred_titles(&self) -> bool {
        true
    }

    fn label_color(&self, on: bool, hovered: bool, accent: Color32, pal: &Palette) -> Color32 {
        if on {
            mix(accent, pal.text, 0.25)
        } else if hovered {
            pal.text
        } else {
            mix(pal.text_dim, pal.text, 0.6)
        }
    }

    fn surface(&self, p: &mut Painter<'_>, s: &SurfaceLook, pal: &Palette) {
        let rect = s.rect;
        match s.kind {
            SurfaceKind::Chassis => {
                let r = corner(rect, s.radius, 6.0);
                p.soft_rect(
                    rect.translate(Vec2::new(0.0, 16.0)),
                    r,
                    self.shadow(pal, 0.9),
                    40.0,
                );
                p.soft_rect(
                    rect.translate(Vec2::new(0.0, 3.0)),
                    r,
                    self.shadow(pal, 0.7),
                    8.0,
                );
                let cw = if self.cheeks {
                    self.cheek_width.min(rect.width() * 0.08)
                } else {
                    0.0
                };
                let body = Rect::from_min_max(
                    Pos2::new(rect.left() + cw - 2.0, rect.top()),
                    Pos2::new(rect.right() - cw + 2.0, rect.bottom()),
                );
                p.rrect_gradient(
                    body,
                    2.0,
                    shade(pal.chassis_rim, 0.2),
                    shade(pal.chassis_rim, -0.6),
                );
                let face = body.shrink(1.5);
                self.brushed(p, face, 1.5, pal.chassis);
                if self.cheeks {
                    let left =
                        Rect::from_min_max(rect.min, Pos2::new(rect.left() + cw, rect.bottom()));
                    let right =
                        Rect::from_min_max(Pos2::new(rect.right() - cw, rect.top()), rect.max);
                    for (wood, dir) in [(left, 1.0), (right, -1.0)] {
                        let edge = if dir > 0.0 { wood.right() } else { wood.left() };
                        let strip = Rect::from_min_max(
                            Pos2::new(edge - 2.0, wood.top() + 2.0),
                            Pos2::new(edge + 2.0, wood.bottom() - 2.0),
                        )
                        .translate(Vec2::new(dir * 3.0, 0.0));
                        p.soft_rect(strip, 2.0, self.shadow(pal, 0.8), 7.0);
                        self.cheek(p, wood, r.min(cw * 0.3));
                    }
                }
            }
            SurfaceKind::Module => {
                // A plate in the panel: a dark joint around it, a bevel, then
                // the brushed face with screws in its corners.
                let r = corner(rect, s.radius, 3.0);
                p.rect_stroke(
                    rect.expand(1.5),
                    r + 1.5,
                    Stroke::new(1.5, Color32::from_black_alpha(150)),
                );
                p.rrect_gradient(
                    rect,
                    r,
                    mix(pal.module, pal.highlight, 0.45),
                    shade(pal.module, -0.5),
                );
                self.brushed(p, rect.shrink(1.2), (r - 1.2).max(0.0), pal.chassis);
                if self.screws && rect.width() > 90.0 && rect.height() > 70.0 {
                    let i = 11.0;
                    for c in [
                        Pos2::new(rect.left() + i, rect.top() + i),
                        Pos2::new(rect.right() - i, rect.top() + i),
                        Pos2::new(rect.left() + i, rect.bottom() - i),
                        Pos2::new(rect.right() - i, rect.bottom() - i),
                    ] {
                        self.screw(p, c, 4.6, pal);
                    }
                }
            }
            SurfaceKind::Screen => {
                let r = corner(rect, s.radius, 8.0);
                p.soft_rect(
                    rect.translate(Vec2::new(0.0, 3.0)),
                    r,
                    self.shadow(pal, 0.8),
                    8.0,
                );
                p.rrect_gradient(rect, r, Color32::from_gray(76), Color32::from_gray(6));
                p.rrect_gradient(
                    rect.shrink(1.5),
                    (r - 1.5).max(0.0),
                    Color32::from_gray(30),
                    Color32::from_gray(14),
                );
                let glass = rect.shrink(6.0);
                let gr = (r - 5.0).max(1.0);
                p.rrect_gradient(
                    glass.expand(1.0),
                    gr + 1.0,
                    Color32::from_gray(2),
                    Color32::from_gray(44),
                );
                p.rrect_gradient(glass, gr, shade(pal.screen, 0.15), shade(pal.screen, -0.25));
                p.inner_shadow(glass, gr, 1.2);
                let upper =
                    Rect::from_min_max(glass.min, Pos2::new(glass.right(), glass.center().y));
                p.rrect_gradient(
                    upper.shrink(2.0),
                    gr,
                    Color32::from_white_alpha(7),
                    Color32::TRANSPARENT,
                );
            }
            SurfaceKind::Well => {
                let r = corner(rect, s.radius, 6.0);
                self.recess(p, rect, r, pal.well, pal, 0.9);
            }
        }
    }

    fn module_header(&self, p: &mut Painter<'_>, band: Rect, pal: &Palette) {
        let _ = (p, band, pal);
    }

    fn knob(&self, p: &mut Painter<'_>, k: &KnobLook, pal: &Palette) {
        let (c, r) = (k.center, k.radius);
        let accent = if k.state.enabled {
            k.accent
        } else {
            mix(k.accent, pal.text_dim, 0.7)
        };
        let ink = alpha(pal.text, if k.state.enabled { 0.85 } else { 0.4 });
        let ring = r + (r * 0.16).clamp(4.0, 9.0);
        if k.arc {
            let w = (r * 0.06).clamp(1.8, 3.0);
            p.arc(
                c,
                ring,
                k.angle(0.0),
                k.angle(1.0),
                Stroke::new(w + 1.5, shade(pal.well, -0.3)),
            );
            let (a0, a1) = (k.angle(k.origin), k.angle(k.value));
            let (a0, a1) = if a0 <= a1 { (a0, a1) } else { (a1, a0) };
            if self.glow_strength > 0.0 {
                p.arc(
                    c,
                    ring,
                    a0,
                    a1,
                    Stroke::new(w + 5.0, alpha(accent, 0.14 * self.glow_strength)),
                );
            }
            p.arc(c, ring, a0, a1, Stroke::new(w, accent));
        }
        // Engraved scale: even radial dashes.
        if k.ticks > 1 {
            let len = (r * 0.17).clamp(3.5, 7.0);
            let tr = r * 1.3 + len * 0.5 + if k.arc { 8.0 } else { 0.0 };
            let n = k.ticks - 1;
            for i in 0..=n {
                let d = angled(k.angle(i as f32 / n as f32));
                p.line_segment(
                    [c + d * (tr - len * 0.5), c + d * (tr + len * 0.5)],
                    Stroke::new((r * 0.065).clamp(1.4, 2.4), ink),
                );
            }
        }
        if k.end_dots {
            let dr = ring + if k.arc { 6.0 } else { 0.0 };
            for v in [0.0, 1.0] {
                let d = angled(k.angle(v));
                p.line_round(
                    [c + d * (dr - 2.0), c + d * (dr + 2.0)],
                    Stroke::new(1.5, ink),
                );
            }
        }
        let rings = KnobLook { ticks: 0, ..*k };
        basic::knob_ring(p, &rings, pal, self.glow_strength);
        basic::knob_mod(p, k, pal, self.glow_strength);

        let style = if k.style == KnobStyle::Default {
            self.knob_style
        } else {
            k.style
        };
        self.bakelite_knob(p, k, style, pal);
        if k.state.active && self.glow_strength > 0.0 {
            p.circle_stroke(
                c,
                r + 1.5,
                Stroke::new(1.0, alpha(accent, 0.45 * self.glow_strength)),
            );
        }
    }

    fn fader(&self, p: &mut Painter<'_>, f: &FaderLook, pal: &Palette) {
        let vertical = f.orientation == Orientation::Vertical;
        let r = f.rect;
        let cross = if vertical { r.width() } else { r.height() };
        let (t0, t1) = f.travel();
        let along = if vertical { Vec2::Y } else { Vec2::X };
        let n = if vertical { Vec2::X } else { Vec2::Y };
        let c = r.center();
        let mid = |q: Pos2| q + n * (n.dot(c - q));
        let (t0, t1) = (mid(t0), mid(t1));

        // Rail housing: a chrome-edged capsule with a screw at each end.
        let house_w = (cross * 0.36).clamp(12.0, 22.0);
        let lo = if vertical {
            t0.y.min(t1.y)
        } else {
            t0.x.min(t1.x)
        } - house_w * 0.9;
        let hi = if vertical {
            t0.y.max(t1.y)
        } else {
            t0.x.max(t1.x)
        } + house_w * 0.9;
        let house = if vertical {
            Rect::from_min_max(
                Pos2::new(c.x - house_w * 0.5, lo),
                Pos2::new(c.x + house_w * 0.5, hi),
            )
        } else {
            Rect::from_min_max(
                Pos2::new(lo, c.y - house_w * 0.5),
                Pos2::new(hi, c.y + house_w * 0.5),
            )
        };
        let hr = house_w * 0.5;

        // Engraved scales either side of the housing.
        if cross >= house_w + 14.0 {
            let ink = pal.text;
            let side = hr + 4.0;
            for i in 0..=40 {
                let t = i as f32 / 40.0;
                let pos = t0 + (t1 - t0) * t;
                let len = if i % 4 == 0 { 6.0 } else { 3.5 };
                let a = if i % 4 == 0 { 0.75 } else { 0.45 };
                for s in [-1.0, 1.0] {
                    let q = pos + n * side * s;
                    p.line_segment([q, q + n * len * s], Stroke::new(1.0, alpha(ink, a)));
                }
            }
        }
        p.soft_rect(
            house.translate(Vec2::new(0.0, 2.0)),
            hr,
            self.shadow(pal, 0.8),
            5.0,
        );
        p.rrect_gradient(
            house,
            hr,
            shade(Color32::from_gray(150), 0.0),
            Color32::from_gray(28),
        );
        let lip = house.shrink(1.2);
        p.rrect_gradient(
            lip,
            hr - 1.2,
            Color32::from_gray(26),
            Color32::from_gray(58),
        );
        let well = house.shrink(2.6);
        p.rrect_gradient(
            well,
            hr - 2.6,
            Color32::from_gray(18),
            Color32::from_gray(34),
        );
        let slot_w = (house_w * 0.3).clamp(3.0, 6.0);
        let slot = Rect::from_two_pos(
            t0 - n * slot_w * 0.5 - along * 2.0,
            t1 + n * slot_w * 0.5 + along * 2.0,
        );
        p.rect_filled(slot, slot_w * 0.5, Color32::from_gray(4));
        p.rect_stroke(
            slot,
            slot_w * 0.5,
            Stroke::new(0.8, Color32::from_white_alpha(18)),
        );
        for e in [along * -1.0, along] {
            let end = if e.x + e.y < 0.0 { lo } else { hi };
            let q = if vertical {
                Pos2::new(c.x, end - e.y * hr)
            } else {
                Pos2::new(end - e.x * hr, c.y)
            };
            self.chrome_disc(p, q, hr * 0.42);
            p.circle_filled(q, hr * 0.2, Color32::from_gray(30));
        }
        if let Some(level) = f.meter {
            let lv = t0 + (t1 - t0) * level.clamp(0.0, 1.0);
            if self.glow_strength > 0.0 {
                p.line_round(
                    [t0, lv],
                    Stroke::new(slot_w * 1.6, alpha(f.accent, 0.18 * self.glow_strength)),
                );
            }
            p.line_round([t0, lv], Stroke::new(slot_w * 0.5, f.accent));
        }

        // The ribbed chrome cap: three blocks split by grooves.
        let tc = mid(f.thumb_center());
        let tl = (house_w * 1.7).clamp(18.0, 34.0);
        let tw = (house_w + 12.0).min(cross);
        let size = if vertical {
            Vec2::new(tw, tl)
        } else {
            Vec2::new(tl, tw)
        };
        let thumb = Rect::from_center_size(tc, size);
        p.soft_rect(
            thumb.translate(Vec2::new(1.5, 4.0)),
            2.5,
            self.shadow(pal, 1.0),
            7.0,
        );
        let hl = if f.state.hovered || f.state.active {
            0.08
        } else {
            0.0
        };
        let stops = [
            (0.0, shade(CHROME_LO, -0.3 + hl)),
            (0.18, shade(CHROME_HI, -0.05 + hl)),
            (0.5, shade(Color32::from_gray(170), hl)),
            (0.82, shade(CHROME_HI, -0.2 + hl)),
            (1.0, shade(CHROME_LO, -0.4 + hl)),
        ];
        p.rect_stops(thumb, 2.5, &stops, vertical);
        p.rect_stroke(thumb, 2.5, Stroke::new(0.8, Color32::from_black_alpha(160)));
        let grooves = 7;
        for i in 1..grooves {
            let u = i as f32 / grooves as f32 - 0.5;
            let m = tc + along * u * tl;
            let a = m - n * (tw * 0.5 - 1.5);
            let b = m + n * (tw * 0.5 - 1.5);
            let deep = i == 2 || i == grooves - 2;
            p.line_segment(
                [a, b],
                Stroke::new(
                    if deep { 1.6 } else { 0.9 },
                    Color32::from_black_alpha(if deep { 190 } else { 90 }),
                ),
            );
            p.line_segment(
                [a + along, b + along],
                Stroke::new(0.7, Color32::from_white_alpha(90)),
            );
        }
    }

    fn button(&self, p: &mut Painter<'_>, b: &ButtonLook, pal: &Palette) -> Color32 {
        let rect = b.rect;
        let pressed = b.state.active;
        let lit = b.on && b.state.enabled;
        let content = if lit {
            mix(b.accent, Color32::WHITE, 0.2)
        } else if b.state.hovered && b.state.enabled {
            pal.text
        } else {
            mix(pal.text_dim, pal.text, 0.5)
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
            }
            ButtonShape::Round => {
                let c = rect.center();
                let r = rect.width().min(rect.height()) * 0.5;
                p.soft_circle(c + Vec2::new(0.0, 2.0), r, self.shadow(pal, 0.9), 4.0);
                self.chrome_disc(p, c, r);
                let cap = r * if pressed { 0.7 } else { 0.74 };
                p.disc_gradient(c, cap + 1.0, Color32::from_gray(10), Color32::from_gray(50));
                p.disc_gradient(
                    c,
                    cap,
                    shade(BAKELITE, if pressed { 0.05 } else { 0.2 }),
                    shade(BAKELITE, -0.3),
                );
                if lit {
                    if self.glow_strength > 0.0 {
                        p.soft_circle(
                            c,
                            cap * 0.7,
                            alpha(b.accent, 0.3 * self.glow_strength),
                            cap * 0.6,
                        );
                    }
                    p.circle_stroke(c, cap - 1.0, Stroke::new(1.2, alpha(b.accent, 0.7)));
                }
            }
            ButtonShape::Pill => {
                let r = 3.5_f32.min(rect.height() * 0.3);
                p.soft_rect(
                    rect.translate(Vec2::new(0.0, 2.0)),
                    r,
                    self.shadow(pal, 0.9),
                    4.0,
                );
                p.rrect_gradient(rect, r, CHROME_HI, CHROME_LO);
                let cap = rect.shrink(if pressed { 2.5 } else { 2.0 });
                self.bakelite_cap(p, cap, (r - 1.5).max(1.0), pressed);
                if lit && self.glow_strength > 0.0 {
                    p.soft_rect(
                        cap.shrink2(Vec2::new(cap.width() * 0.2, cap.height() * 0.3)),
                        4.0,
                        alpha(b.accent, 0.28 * self.glow_strength),
                        cap.height() * 0.4,
                    );
                }
            }
        }
        content
    }

    fn display(&self, p: &mut Painter<'_>, d: &DisplayLook, pal: &Palette) {
        self.surface(
            p,
            &SurfaceLook {
                rect: d.rect,
                radius: d.radius,
                kind: SurfaceKind::Screen,
                tint: None,
            },
            pal,
        );
        if d.lit && self.glow_strength > 0.0 {
            let glass = d.rect.shrink(6.0);
            p.soft_rect(
                glass.shrink2(Vec2::new(glass.width() * 0.2, glass.height() * 0.25)),
                4.0,
                alpha(d.tint, 0.1 * self.glow_strength),
                glass.height() * 0.35,
            );
        }
    }

    fn meter(&self, p: &mut Painter<'_>, m: &MeterLook, pal: &Palette) {
        let vertical = m.orientation == Orientation::Vertical;
        let r = m.rect;
        self.recess(p, r, 2.0, shade(pal.well, -0.2), pal, 0.9);
        let inner = r.shrink(2.5);
        let len = if vertical {
            inner.height()
        } else {
            inner.width()
        };
        let n = m
            .segments
            .map(|s| s as usize)
            .unwrap_or(((len / 7.0) as usize).max(4));
        let level = m.level.clamp(0.0, 1.0);
        let gap = 1.5;
        for i in 0..n {
            let t0 = i as f32 / n as f32;
            let t1 = (i + 1) as f32 / n as f32;
            let on = if m.inverted {
                1.0 - t1 < level
            } else {
                t0 < level
            };
            let tm = if m.inverted {
                1.0 - (t0 + t1) * 0.5
            } else {
                (t0 + t1) * 0.5
            };
            let c = gradient_stops(&m.stops, tm);
            let seg = match (vertical, m.inverted) {
                (true, false) => Rect::from_min_max(
                    Pos2::new(inner.left(), inner.bottom() - len * t1 + gap * 0.5),
                    Pos2::new(inner.right(), inner.bottom() - len * t0 - gap * 0.5),
                ),
                (true, true) => Rect::from_min_max(
                    Pos2::new(inner.left(), inner.top() + len * t0 + gap * 0.5),
                    Pos2::new(inner.right(), inner.top() + len * t1 - gap * 0.5),
                ),
                (false, false) => Rect::from_min_max(
                    Pos2::new(inner.left() + len * t0 + gap * 0.5, inner.top()),
                    Pos2::new(inner.left() + len * t1 - gap * 0.5, inner.bottom()),
                ),
                (false, true) => Rect::from_min_max(
                    Pos2::new(inner.right() - len * t1 + gap * 0.5, inner.top()),
                    Pos2::new(inner.right() - len * t0 - gap * 0.5, inner.bottom()),
                ),
            };
            if on {
                if self.glow_strength > 0.0 {
                    p.soft_rect(seg, 1.0, alpha(c, 0.3 * self.glow_strength), 3.0);
                }
                p.rrect_gradient(seg, 1.0, shade(c, 0.3), shade(c, -0.15));
            } else {
                p.rect_filled(seg, 1.0, mix(shade(pal.well, -0.2), c, 0.1));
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
            p.line_segment([a, b], Stroke::new(1.5, shade(c, 0.3)));
        }
    }

    fn handle(&self, p: &mut Painter<'_>, h: &HandleLook, pal: &Palette) {
        let r = h.radius
            * if h.state.hovered || h.state.active {
                1.12
            } else {
                1.0
            };
        let c = h.center;
        p.soft_circle(
            c + Vec2::new(0.0, 2.0),
            r * 1.1,
            self.shadow(pal, 0.9),
            r * 0.8,
        );
        if self.glow_strength > 0.0 && (h.selected || h.state.active) {
            p.soft_circle(
                c,
                r * 1.4,
                alpha(h.color, 0.3 * self.glow_strength),
                r * 1.2,
            );
        }
        self.chrome_disc(p, c, r);
        p.disc_gradient(c, r * 0.55, shade(h.color, 0.3), shade(h.color, -0.3));
        if h.selected {
            p.circle_stroke(c, r + 3.0, Stroke::new(1.2, alpha(h.color, 0.8)));
        }
    }

    fn pad(&self, p: &mut Painter<'_>, d: &PadLook, pal: &Palette) {
        let rect = d.rect;
        let r = d.radius.min(4.0);
        let lvl = d.level.clamp(0.0, 1.0);
        match d.kind {
            PadKind::Chip | PadKind::Pad => {
                let pressed = d.state.active;
                p.soft_rect(
                    rect.translate(Vec2::new(0.0, 1.5)),
                    r,
                    self.shadow(pal, 0.8),
                    3.0,
                );
                p.rrect_gradient(
                    rect,
                    r,
                    mix(pal.module, pal.highlight, 0.6),
                    shade(pal.module, -0.5),
                );
                let cap = rect.shrink(if pressed { 2.5 } else { 2.0 });
                self.bakelite_cap(p, cap, (r - 1.5).max(1.0), pressed);
                if d.on {
                    let g = if d.kind == PadKind::Pad {
                        0.25 + 0.55 * lvl
                    } else {
                        0.3
                    };
                    if self.glow_strength > 0.0 {
                        p.soft_rect(
                            cap.shrink(cap.height() * 0.2),
                            3.0,
                            alpha(d.accent, g * self.glow_strength),
                            cap.height() * 0.4,
                        );
                    }
                    let bar = Rect::from_min_max(
                        Pos2::new(cap.left() + 4.0, cap.bottom() - 3.5),
                        Pos2::new(cap.right() - 4.0, cap.bottom() - 2.0),
                    );
                    p.rect_filled(bar, 1.0, alpha(d.accent, 0.85));
                }
                if d.state.hovered && !d.on {
                    p.rect_filled(cap, r, Color32::from_white_alpha(5));
                }
            }
            PadKind::Cell => {
                if d.on {
                    let c = mix(shade(d.accent, -0.6), d.accent, 0.35 + 0.65 * lvl);
                    if self.glow_strength > 0.0 {
                        p.soft_rect(rect, r, alpha(c, 0.3 * self.glow_strength), 5.0);
                    }
                    p.rrect_gradient(rect, r, shade(c, 0.3), shade(c, -0.2));
                } else {
                    let base = if d.state.hovered {
                        shade(pal.well, 0.25)
                    } else {
                        pal.well
                    };
                    self.recess(p, rect, r, base, pal, 0.5);
                }
            }
        }
    }

    fn key(&self, p: &mut Painter<'_>, k: &KeyLook, pal: &Palette) {
        let rect = k.rect;
        let tint = k.highlight.unwrap_or(pal.accent);
        if k.black {
            let travel = if k.pressed { 2.0 } else { 0.0 };
            p.soft_rect(
                rect.translate(Vec2::new(1.5, 3.0 - travel)),
                2.0,
                self.shadow(pal, 1.0),
                4.0,
            );
            let mut base = Color32::from_gray(22);
            if k.pressed {
                base = mix(base, tint, 0.5);
            } else if let Some(h) = k.highlight {
                base = mix(base, h, 0.4);
            }
            p.rrect_gradient(rect, 2.0, shade(base, 0.2), shade(base, -0.3));
            let face = Rect::from_min_max(
                rect.min + Vec2::new(2.0, 0.0),
                Pos2::new(rect.right() - 2.0, rect.bottom() - 6.0 + travel),
            );
            p.rrect_gradient(
                face,
                1.5,
                shade(base, if k.state.hovered { 0.3 } else { 0.12 }),
                shade(base, 0.4),
            );
        } else {
            let mut base = self.dial;
            if k.pressed {
                base = mix(base, tint, 0.45);
            } else if let Some(h) = k.highlight {
                base = mix(base, h, 0.3);
            } else if k.state.hovered {
                base = shade(base, -0.05);
            }
            p.rrect_gradient(rect, 2.5, shade(base, -0.15), shade(base, -0.35));
            let face = Rect::from_min_max(
                rect.min + Vec2::new(1.0, 0.0),
                Pos2::new(
                    rect.right() - 1.0,
                    rect.bottom() - if k.pressed { 2.0 } else { 5.0 },
                ),
            );
            p.rrect_gradient(face, 2.5, shade(base, -0.1), base);
        }
    }

    fn segmented(&self, p: &mut Painter<'_>, s: &SegmentedLook, pal: &Palette) {
        let r = 3.5_f32.min(s.rect.height() * 0.3);
        self.recess(p, s.rect, r, shade(pal.well, -0.2), pal, 0.9);
        let sel = s.selected.shrink(3.0);
        p.soft_rect(
            sel.translate(Vec2::new(0.0, 1.5)),
            r,
            self.shadow(pal, 0.9),
            3.0,
        );
        self.bakelite_cap(p, sel, (r - 1.0).max(1.0), false);
        let y = sel.bottom() - 2.5;
        let (x0, x1) = (sel.left() + 6.0, sel.right() - 6.0);
        if self.glow_strength > 0.0 {
            p.line_round(
                [Pos2::new(x0, y), Pos2::new(x1, y)],
                Stroke::new(4.0, alpha(s.accent, 0.18 * self.glow_strength)),
            );
        }
        p.line_round(
            [Pos2::new(x0, y), Pos2::new(x1, y)],
            Stroke::new(1.2, alpha(s.accent, 0.9)),
        );
    }

    fn rail(&self, p: &mut Painter<'_>, r: &RailLook<'_>, pal: &Palette) {
        if r.path.len() >= 2 {
            p.line_rounded(r.path, Stroke::new(6.0, shade(pal.well, -0.4)));
            let lower: Vec<Pos2> = r.path.iter().map(|q| *q + Vec2::new(0.0, 1.0)).collect();
            p.line_rounded(&lower, Stroke::new(4.0, alpha(pal.highlight, 0.25)));
            p.line_rounded(r.path, Stroke::new(4.0, shade(pal.well, -0.2)));
        }
        for (i, s) in r.stops.iter().enumerate() {
            if i == r.selected {
                self.led(
                    p,
                    &LedLook {
                        center: *s,
                        radius: 4.5,
                        color: r.accent,
                        level: 1.0,
                    },
                    pal,
                );
            } else {
                let c = if r.hovered == Some(i) {
                    shade(CHROME_LO, 0.3)
                } else {
                    CHROME_LO
                };
                p.disc_gradient(*s, 4.5, shade(c, 0.6), shade(c, -0.4));
            }
        }
    }

    fn led(&self, p: &mut Painter<'_>, l: &LedLook, pal: &Palette) {
        // A jewel pilot lamp in a dark knurled bezel.
        let lv = l.level.clamp(0.0, 1.0);
        let (c, r) = (l.center, l.radius);
        p.soft_circle(c + Vec2::new(0.0, 1.5), r + 3.0, self.shadow(pal, 0.9), 3.0);
        p.fill_sweep(&circle(c, r + 2.6), c, |a| {
            mix(Color32::from_gray(8), Color32::from_gray(96), lit(a))
        });
        p.circle_filled(c, r + 1.0, Color32::from_gray(6));
        if lv > 0.0 && self.glow_strength > 0.0 {
            p.soft_circle(
                c,
                r * 2.2,
                alpha(l.color, 0.45 * lv * self.glow_strength),
                r * 2.6,
            );
        }
        let hot = mix(l.color, Color32::from_rgb(255, 246, 214), 0.6);
        let off_in = shade(l.color, -0.72);
        let off_out = shade(l.color, -0.9);
        p.disc_radial(
            c + Vec2::new(0.0, r * 0.1),
            r,
            mix(off_in, hot, lv),
            mix(off_out, shade(l.color, -0.15), lv),
        );
        // Facets, and the glint on the glass.
        for i in 0..6 {
            let a = i as f32 / 6.0 * TAU + 0.3;
            p.line_segment(
                [c, c + angled(a) * r * 0.9],
                Stroke::new(
                    0.5,
                    Color32::from_black_alpha((20.0 + 30.0 * (1.0 - lv)) as u8),
                ),
            );
        }
        p.disc_radial(
            c + Vec2::new(-r * 0.3, -r * 0.4),
            r * 0.45,
            Color32::from_white_alpha((70.0 + 150.0 * lv) as u8),
            Color32::TRANSPARENT,
        );
    }

    fn switch(&self, p: &mut Painter<'_>, s: &SwitchLook, pal: &Palette) {
        if !self.photo_toggle(p, s, pal) {
            basic::switch(self, p, s, pal);
        }
    }

    fn vu_meter(&self, p: &mut Painter<'_>, v: &VuLook<'_>, pal: &Palette) {
        let rect = v.rect;
        if rect.width() < rect.height() * 1.25 {
            return self.round_vu(p, v, pal);
        }
        // Black bezel with a bevelled edge.
        p.soft_rect(
            rect.translate(Vec2::new(0.0, 4.0)),
            7.0,
            self.shadow(pal, 1.0),
            9.0,
        );
        p.rrect_gradient(rect, 7.0, Color32::from_gray(82), Color32::from_gray(4));
        p.rrect_gradient(
            rect.shrink(1.5),
            6.0,
            Color32::from_gray(34),
            Color32::from_gray(14),
        );
        let face = rect.shrink(7.0);
        p.rrect_gradient(
            face.expand(1.5),
            4.5,
            Color32::from_gray(2),
            Color32::from_gray(48),
        );

        // Cream enamel, lit from below; darker toward its edges.
        let warm = mix(self.dial, v.tint, 0.3);
        p.rrect_gradient(face, 3.5, mix(self.dial, warm, 0.35), shade(warm, -0.05));
        if self.glow_strength > 0.0 {
            let pool = Rect::from_min_max(
                Pos2::new(face.left() + face.width() * 0.15, face.center().y),
                Pos2::new(
                    face.right() - face.width() * 0.15,
                    face.bottom() + face.height() * 0.2,
                ),
            );
            p.clipped(face, |p| {
                p.soft_rect(
                    pool,
                    6.0,
                    alpha(Color32::from_rgb(255, 196, 120), 0.3 * self.glow_strength),
                    face.height() * 0.4,
                )
            });
        }
        p.inner_shadow(face, 3.5, 1.6);
        p.clipped(face, |p| {
            p.rect_stops(
                face,
                3.5,
                &[
                    (0.0, Color32::from_rgba_unmultiplied(70, 46, 20, 70)),
                    (0.12, Color32::TRANSPARENT),
                    (0.88, Color32::TRANSPARENT),
                    (1.0, Color32::from_rgba_unmultiplied(70, 46, 20, 70)),
                ],
                false,
            )
        });

        let ink = self.ink;
        // A long needle on a pivot below the face: the scale is a shallow
        // arc high on the dial.
        let pivot = Pos2::new(face.center().x, face.bottom() + face.height() * 0.55);
        let rad = (face.height() * 1.25).min(face.width() * 0.8);
        let ang = |t: f32| -0.5 * PI + (t - 0.5) * 1.05;
        let (scale, label) = (v.scale_font, v.label_font);
        p.clipped(face.shrink(1.0), |p| {
            p.arc(pivot, rad, ang(-0.02), ang(v.zero), Stroke::new(1.2, ink));
            p.arc(
                pivot,
                rad + 2.5,
                ang(v.zero),
                ang(1.02),
                Stroke::new(4.5, RED),
            );
            p.arc(pivot, rad, ang(v.zero), ang(1.02), Stroke::new(1.2, RED));
            // A second, finer scale under the first.
            p.arc(
                pivot,
                rad - 9.0,
                ang(-0.02),
                ang(1.02),
                Stroke::new(0.7, alpha(ink, 0.6)),
            );
            for w in v.marks.windows(2) {
                for f in [0.25, 0.5, 0.75] {
                    let m = w[0].0 + (w[1].0 - w[0].0) * f;
                    let d = angled(ang(m));
                    let c = if m > v.zero { RED } else { ink };
                    let len = if f == 0.5 { 4.5 } else { 3.0 };
                    p.line_segment(
                        [pivot + d * rad, pivot + d * (rad + len)],
                        Stroke::new(0.8, c),
                    );
                    p.line_segment(
                        [pivot + d * (rad - 9.0), pivot + d * (rad - 9.0 - 2.0)],
                        Stroke::new(0.6, alpha(ink, 0.6)),
                    );
                }
            }
            for (t, l) in v.marks {
                let d = angled(ang(*t));
                let c = if *t > v.zero + 1e-3 { RED } else { ink };
                p.line_segment(
                    [pivot + d * rad, pivot + d * (rad + 8.0)],
                    Stroke::new(1.4, c),
                );
                if !l.is_empty() {
                    p.text(
                        pivot + d * (rad + 15.0),
                        Align2::CENTER_CENTER,
                        l,
                        &scale.color(c),
                    );
                }
            }
            p.text(
                Pos2::new(face.center().x, face.bottom() - face.height() * 0.24),
                Align2::CENTER_CENTER,
                v.label,
                &label.color(alpha(ink, 0.85)),
            );
            // Needle, with its shadow on the dial.
            let a = ang(v.needle);
            let tip = pivot + angled(a) * (rad + 12.0);
            let base = pivot + angled(a) * (face.height() * 0.42);
            p.line_round(
                [base + Vec2::new(2.0, 3.0), tip + Vec2::new(2.0, 3.0)],
                Stroke::new(2.2, Color32::from_black_alpha(40)),
            );
            p.line_round([base, tip], Stroke::new(1.5, Color32::from_rgb(14, 12, 10)));
        });
        // Glass: a soft reflection over the upper face.
        let upper = Rect::from_min_max(
            face.min,
            Pos2::new(face.right(), face.top() + face.height() * 0.5),
        );
        p.rrect_gradient(
            upper.shrink(1.0),
            3.0,
            Color32::from_white_alpha(46),
            Color32::TRANSPARENT,
        );
        if v.peak {
            self.led(
                p,
                &LedLook {
                    center: Pos2::new(face.right() - 10.0, face.top() + 10.0),
                    radius: 3.2,
                    color: Color32::from_rgb(255, 70, 50),
                    level: 1.0,
                },
                pal,
            );
        }
    }
}
