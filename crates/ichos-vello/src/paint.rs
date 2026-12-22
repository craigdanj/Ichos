//! Drawing: the [`Painter`] skins and widgets draw with, and colour helpers.
//!
//! The painter takes egui's geometry and colour types ([`Pos2`], [`Rect`],
//! [`Color32`]) and draws with Vello: shapes are true curves, gradients are
//! real gradients and shadows are gaussian blurs, all crisp at any scale.
//! [`Painter::scene`] gives the Vello scene itself for anything else.

use crate::text::{Fonts, TextStyle};
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use std::f32::consts::TAU;
use vello::Scene;
use vello::kurbo::{self, Affine, BezPath, Cap, Join, Shape};
use vello::peniko::{self, BlendMode, Fill, Gradient};

/// A line's width and colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stroke {
    pub width: f32,
    pub color: Color32,
}

impl Stroke {
    pub const NONE: Self = Self {
        width: 0.0,
        color: Color32::TRANSPARENT,
    };

    pub fn new(width: f32, color: impl Into<Color32>) -> Self {
        Self {
            width,
            color: color.into(),
        }
    }

    fn visible(&self) -> bool {
        self.width > 0.0 && self.color.a() > 0
    }
}

// ---- conversions -----------------------------------------------------------

pub(crate) fn kpt(p: Pos2) -> kurbo::Point {
    kurbo::Point::new(p.x as f64, p.y as f64)
}

pub(crate) fn krect(r: Rect) -> kurbo::Rect {
    kurbo::Rect::new(
        r.min.x as f64,
        r.min.y as f64,
        r.max.x as f64,
        r.max.y as f64,
    )
}

/// A Vello colour from an egui one.
pub fn color(c: Color32) -> peniko::Color {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    peniko::Color::from_rgba8(r, g, b, a)
}

fn rounded(rect: Rect, radius: f32) -> kurbo::RoundedRect {
    let r = radius
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5)
        .max(0.0);
    kurbo::RoundedRect::from_rect(krect(rect), r as f64)
}

fn stroke_style(width: f32, cap: Cap) -> kurbo::Stroke {
    kurbo::Stroke::new(width as f64)
        .with_caps(cap)
        .with_join(Join::Round)
}

// ---- colours ---------------------------------------------------------------

/// `c` with its opacity scaled by `a` (0..=1).
#[inline]
pub fn alpha(c: Color32, a: f32) -> Color32 {
    c.gamma_multiply(a.clamp(0.0, 1.0))
}

/// `a` mixed towards `b` by `t`, in gamma space.
#[inline]
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t.clamp(0.0, 1.0))
}

/// Lightens (`t > 0`, towards white) or darkens (`t < 0`, towards black).
pub fn shade(c: Color32, t: f32) -> Color32 {
    if t >= 0.0 {
        mix(c, Color32::from_rgba_premultiplied(255, 255, 255, c.a()), t)
    } else {
        mix(c, Color32::from_rgba_premultiplied(0, 0, 0, c.a()), -t)
    }
}

/// The colour at `t` along multi-stop gradient `stops`.
pub fn gradient_stops(stops: &[(f32, Color32)], t: f32) -> Color32 {
    match stops {
        [] => Color32::TRANSPARENT,
        [only] => only.1,
        _ => {
            if t <= stops[0].0 {
                return stops[0].1;
            }
            for w in stops.windows(2) {
                let (t0, c0) = w[0];
                let (t1, c1) = w[1];
                if t <= t1 {
                    return mix(c0, c1, (t - t0) / (t1 - t0).max(1e-6));
                }
            }
            stops[stops.len() - 1].1
        }
    }
}

/// The unit vector at `angle` radians (0 = right, increasing clockwise on
/// screen).
#[inline]
pub fn angled(angle: f32) -> Vec2 {
    Vec2::angled(angle)
}

/// Points along an arc from angle `a0` to `a1` (radians, clockwise on screen).
pub fn arc_points(center: Pos2, radius: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    let n = (((a1 - a0).abs() * radius * 0.25) as usize).clamp(6, 128);
    (0..=n)
        .map(|i| center + radius * Vec2::angled(a0 + (a1 - a0) * i as f32 / n as f32))
        .collect()
}

fn polyline(points: &[Pos2]) -> BezPath {
    let mut path = BezPath::new();
    if let Some((first, rest)) = points.split_first() {
        path.move_to(kpt(*first));
        for p in rest {
            path.line_to(kpt(*p));
        }
    }
    path
}

// ---- the painter -----------------------------------------------------------

/// Draws into a frame's scene. Get one from [`Ui::painter`](crate::Ui::painter);
/// skins receive one.
pub struct Painter<'a> {
    scene: &'a mut Scene,
    fonts: &'a mut Fonts,
    clip: Option<Rect>,
}

impl std::fmt::Debug for Painter<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Painter")
            .field("clip", &self.clip)
            .finish_non_exhaustive()
    }
}

impl<'a> Painter<'a> {
    pub(crate) fn new(scene: &'a mut Scene, fonts: &'a mut Fonts) -> Self {
        Self {
            scene,
            fonts,
            clip: None,
        }
    }

    /// The Vello scene, to draw anything the painter doesn't, in logical
    /// pixels. Use [`color`] to convert colours.
    pub fn scene(&mut self) -> &mut Scene {
        self.scene
    }

    /// The area drawing is limited to, if any.
    pub fn clip_rect(&self) -> Option<Rect> {
        self.clip
    }

    /// Runs `draw` with drawing limited to `rect`.
    pub fn clipped<R>(&mut self, rect: Rect, draw: impl FnOnce(&mut Painter<'_>) -> R) -> R {
        let rect = match self.clip {
            Some(c) => c.intersect(rect),
            None => rect,
        };
        self.scene.push_layer(
            Fill::NonZero,
            BlendMode::default(),
            1.0,
            Affine::IDENTITY,
            &krect(rect),
        );
        let mut inner = Painter {
            scene: &mut *self.scene,
            fonts: &mut *self.fonts,
            clip: Some(rect),
        };
        let result = draw(&mut inner);
        self.scene.pop_layer();
        result
    }

    /// Runs `draw` with drawing limited to `rect` with corners of `radius`.
    pub fn clipped_rounded<R>(
        &mut self,
        rect: Rect,
        radius: f32,
        draw: impl FnOnce(&mut Painter<'_>) -> R,
    ) -> R {
        self.scene.push_layer(
            Fill::NonZero,
            BlendMode::default(),
            1.0,
            Affine::IDENTITY,
            &rounded(rect, radius),
        );
        let clip = Some(match self.clip {
            Some(c) => c.intersect(rect),
            None => rect,
        });
        let mut inner = Painter {
            scene: &mut *self.scene,
            fonts: &mut *self.fonts,
            clip,
        };
        let result = draw(&mut inner);
        self.scene.pop_layer();
        result
    }

    // -- basic shapes --

    /// A rectangle with corners of `radius`.
    pub fn rect_filled(&mut self, rect: Rect, radius: f32, fill: Color32) {
        if fill.a() == 0 || !rect.is_positive() {
            return;
        }
        self.scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            color(fill),
            None,
            &rounded(rect, radius),
        );
    }

    /// The outline of a rectangle, drawn inside it.
    pub fn rect_stroke(&mut self, rect: Rect, radius: f32, stroke: Stroke) {
        if !stroke.visible() {
            return;
        }
        let half = stroke.width * 0.5;
        let inner = rect.shrink(half);
        if !inner.is_positive() {
            return;
        }
        self.scene.stroke(
            &stroke_style(stroke.width, Cap::Butt),
            Affine::IDENTITY,
            color(stroke.color),
            None,
            &rounded(inner, (radius - half).max(0.0)),
        );
    }

    /// A filled rectangle with an outline drawn inside it.
    pub fn rect(&mut self, rect: Rect, radius: f32, fill: Color32, stroke: Stroke) {
        self.rect_filled(rect, radius, fill);
        self.rect_stroke(rect, radius, stroke);
    }

    pub fn circle_filled(&mut self, center: Pos2, radius: f32, fill: Color32) {
        if fill.a() == 0 || radius <= 0.0 {
            return;
        }
        self.scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            color(fill),
            None,
            &kurbo::Circle::new(kpt(center), radius as f64),
        );
    }

    /// A circle's outline, centred on its radius.
    pub fn circle_stroke(&mut self, center: Pos2, radius: f32, stroke: Stroke) {
        if !stroke.visible() || radius <= 0.0 {
            return;
        }
        self.scene.stroke(
            &stroke_style(stroke.width, Cap::Butt),
            Affine::IDENTITY,
            color(stroke.color),
            None,
            &kurbo::Circle::new(kpt(center), radius as f64),
        );
    }

    /// A straight line with flat ends.
    pub fn line_segment(&mut self, [a, b]: [Pos2; 2], stroke: Stroke) {
        self.stroke_path(&polyline(&[a, b]), stroke, Cap::Butt);
    }

    /// A straight line with round ends.
    pub fn line_round(&mut self, [a, b]: [Pos2; 2], stroke: Stroke) {
        self.stroke_path(&polyline(&[a, b]), stroke, Cap::Round);
    }

    /// A line through `points`, with round joins.
    pub fn line(&mut self, points: &[Pos2], stroke: Stroke) {
        if points.len() >= 2 {
            self.stroke_path(&polyline(points), stroke, Cap::Butt);
        }
    }

    /// A line through `points` with round ends and joins.
    pub fn line_rounded(&mut self, points: &[Pos2], stroke: Stroke) {
        if points.len() >= 2 {
            self.stroke_path(&polyline(points), stroke, Cap::Round);
        }
    }

    /// The closed outline through `points`.
    pub fn closed_line(&mut self, points: &[Pos2], stroke: Stroke) {
        if points.len() >= 2 {
            let mut path = polyline(points);
            path.close_path();
            self.stroke_path(&path, stroke, Cap::Round);
        }
    }

    /// A rectangle's outline centred on its edge.
    pub fn rect_stroke_middle(&mut self, rect: Rect, radius: f32, stroke: Stroke) {
        if stroke.visible() {
            self.stroke_path(&rounded(rect, radius).to_path(0.1), stroke, Cap::Butt);
        }
    }

    /// An ellipse's outline.
    pub fn ellipse_stroke(&mut self, center: Pos2, radii: Vec2, stroke: Stroke) {
        if stroke.visible() {
            let e = kurbo::Ellipse::new(kpt(center), (radii.x as f64, radii.y as f64), 0.0);
            self.stroke_path(&e.to_path(0.1), stroke, Cap::Butt);
        }
    }

    /// The polygon through `points`, filled.
    pub fn polygon(&mut self, points: &[Pos2], fill: Color32) {
        if points.len() < 3 || fill.a() == 0 {
            return;
        }
        let mut path = polyline(points);
        path.close_path();
        self.scene
            .fill(Fill::NonZero, Affine::IDENTITY, color(fill), None, &path);
    }

    /// Any kurbo shape, filled.
    pub fn fill_shape(&mut self, shape: &impl Shape, fill: Color32) {
        if fill.a() > 0 {
            self.scene
                .fill(Fill::NonZero, Affine::IDENTITY, color(fill), None, shape);
        }
    }

    /// Any kurbo shape, filled with a gradient (or other brush).
    pub fn fill_brush(&mut self, shape: &impl Shape, brush: &peniko::Brush) {
        self.scene
            .fill(Fill::NonZero, Affine::IDENTITY, brush, None, shape);
    }

    /// Any kurbo shape's outline.
    pub fn stroke_shape(&mut self, shape: &impl Shape, stroke: Stroke) {
        if stroke.visible() {
            self.scene.stroke(
                &stroke_style(stroke.width, Cap::Round),
                Affine::IDENTITY,
                color(stroke.color),
                None,
                shape,
            );
        }
    }

    fn stroke_path(&mut self, path: &BezPath, stroke: Stroke, cap: Cap) {
        if stroke.visible() {
            self.scene.stroke(
                &stroke_style(stroke.width, cap),
                Affine::IDENTITY,
                color(stroke.color),
                None,
                path,
            );
        }
    }

    /// An arc around `center` from angle `a0` to `a1` (radians, 0 = right,
    /// clockwise on screen), with flat ends.
    pub fn arc(&mut self, center: Pos2, radius: f32, a0: f32, a1: f32, stroke: Stroke) {
        if (a1 - a0).abs() < 1e-3 || !stroke.visible() {
            return;
        }
        let arc = kurbo::Arc::new(
            kpt(center),
            (radius as f64, radius as f64),
            a0 as f64,
            (a1 - a0) as f64,
            0.0,
        );
        self.scene.stroke(
            &stroke_style(stroke.width, Cap::Butt),
            Affine::IDENTITY,
            color(stroke.color),
            None,
            &arc,
        );
    }

    // -- gradients, shadows and glows --

    /// A rectangle with corners of `radius`, shading from `top` to `bottom`.
    pub fn rrect_gradient(&mut self, rect: Rect, radius: f32, top: Color32, bottom: Color32) {
        if !rect.is_positive() || (top.a() == 0 && bottom.a() == 0) {
            return;
        }
        let gradient = Gradient::new_linear(
            (rect.center().x as f64, rect.top() as f64),
            (rect.center().x as f64, rect.bottom() as f64),
        )
        .with_stops([color(top), color(bottom)]);
        self.scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            &gradient,
            None,
            &rounded(rect, radius),
        );
    }

    /// A rectangle with corners of `radius`, shading from `left` to `right`.
    pub fn rrect_h_gradient(&mut self, rect: Rect, radius: f32, left: Color32, right: Color32) {
        if !rect.is_positive() {
            return;
        }
        let gradient = Gradient::new_linear(
            (rect.left() as f64, rect.center().y as f64),
            (rect.right() as f64, rect.center().y as f64),
        )
        .with_stops([color(left), color(right)]);
        self.scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            &gradient,
            None,
            &rounded(rect, radius),
        );
    }

    /// A rectangle filled along a multi-stop gradient, from its bottom to
    /// top (`vertical`) or left to right.
    pub fn rect_stops(
        &mut self,
        rect: Rect,
        radius: f32,
        stops: &[(f32, Color32)],
        vertical: bool,
    ) {
        if !rect.is_positive() || stops.is_empty() {
            return;
        }
        let (a, b) = if vertical {
            (rect.center_bottom(), rect.center_top())
        } else {
            (rect.left_center(), rect.right_center())
        };
        let gradient = Gradient::new_linear(kpt(a), kpt(b)).with_stops(
            stops
                .iter()
                .map(|(t, c)| (*t, color(*c)))
                .collect::<Vec<_>>()
                .as_slice(),
        );
        self.scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            &gradient,
            None,
            &rounded(rect, radius),
        );
    }

    /// A disc shading from `top` to `bottom`.
    pub fn disc_gradient(&mut self, center: Pos2, radius: f32, top: Color32, bottom: Color32) {
        if radius <= 0.0 {
            return;
        }
        let gradient = Gradient::new_linear(
            (center.x as f64, (center.y - radius) as f64),
            (center.x as f64, (center.y + radius) as f64),
        )
        .with_stops([color(top), color(bottom)]);
        self.scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            &gradient,
            None,
            &kurbo::Circle::new(kpt(center), radius as f64),
        );
    }

    /// A disc shading from `inner` at its centre to `outer` at its rim.
    pub fn disc_radial(&mut self, center: Pos2, radius: f32, inner: Color32, outer: Color32) {
        if radius <= 0.0 {
            return;
        }
        let gradient =
            Gradient::new_radial(kpt(center), radius).with_stops([color(inner), color(outer)]);
        self.scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            &gradient,
            None,
            &kurbo::Circle::new(kpt(center), radius as f64),
        );
    }

    /// Fills `shape` with a colour that varies with the angle around
    /// `center` (0 = right, clockwise): a sweep gradient sampled from
    /// `color_at`. Lit metal and turned surfaces are drawn with it.
    pub fn fill_sweep(
        &mut self,
        shape: &impl Shape,
        center: Pos2,
        color_at: impl Fn(f32) -> Color32,
    ) {
        const STEPS: usize = 72;
        let stops: Vec<(f32, peniko::Color)> = (0..=STEPS)
            .map(|i| {
                let t = i as f32 / STEPS as f32;
                (t, color(color_at(t * TAU)))
            })
            .collect();
        let gradient = Gradient::new_sweep(kpt(center), 0.0, TAU).with_stops(stops.as_slice());
        self.scene
            .fill(Fill::NonZero, Affine::IDENTITY, &gradient, None, shape);
    }

    /// Draws `image` stretched over `rect`, turned by `angle` radians about
    /// its centre and multiplied by `tint` (white for none).
    pub fn image(&mut self, image: &crate::Image, rect: Rect, angle: f32, tint: Color32) {
        if !rect.is_positive() {
            return;
        }
        let (w, h) = (image.width() as f64, image.height() as f64);
        let c = rect.center();
        let transform = Affine::translate((c.x as f64, c.y as f64))
            * Affine::rotate(angle as f64)
            * Affine::scale_non_uniform(rect.width() as f64 / w, rect.height() as f64 / h)
            * Affine::translate((-w / 2.0, -h / 2.0));
        let brush = image.brush(peniko::Extend::Pad);
        if tint == Color32::WHITE {
            self.scene.draw_image(&brush, transform);
            return;
        }
        // Tint inside a layer bounded by the image, so only its pixels change.
        let bounds = kurbo::Rect::new(0.0, 0.0, w, h);
        let [r, g, b, a] = tint.to_srgba_unmultiplied();
        self.scene.push_layer(
            Fill::NonZero,
            BlendMode::default(),
            a as f32 / 255.0,
            transform,
            &bounds,
        );
        self.scene.draw_image(&brush, transform);
        self.scene.push_layer(
            Fill::NonZero,
            BlendMode::new(peniko::Mix::Multiply, peniko::Compose::SrcAtop),
            1.0,
            transform,
            &bounds,
        );
        self.scene.fill(
            Fill::NonZero,
            transform,
            color(Color32::from_rgb(r, g, b)),
            None,
            &bounds,
        );
        self.scene.pop_layer();
        self.scene.pop_layer();
    }

    /// The shape of `image` as a flat silhouette in `fill`, for shadows.
    pub fn image_silhouette(
        &mut self,
        image: &crate::Image,
        rect: Rect,
        angle: f32,
        fill: Color32,
    ) {
        if !rect.is_positive() {
            return;
        }
        let (w, h) = (image.width() as f64, image.height() as f64);
        let c = rect.center();
        let transform = Affine::translate((c.x as f64, c.y as f64))
            * Affine::rotate(angle as f64)
            * Affine::scale_non_uniform(rect.width() as f64 / w, rect.height() as f64 / h)
            * Affine::translate((-w / 2.0, -h / 2.0));
        let bounds = kurbo::Rect::new(0.0, 0.0, w, h);
        let [r, g, b, a] = fill.to_srgba_unmultiplied();
        self.scene.push_layer(
            Fill::NonZero,
            BlendMode::default(),
            a as f32 / 255.0,
            transform,
            &bounds,
        );
        self.scene
            .draw_image(&image.brush(peniko::Extend::Pad), transform);
        self.scene.push_layer(
            Fill::NonZero,
            BlendMode::new(peniko::Mix::Normal, peniko::Compose::SrcIn),
            1.0,
            transform,
            &bounds,
        );
        self.scene.fill(
            Fill::NonZero,
            transform,
            color(Color32::from_rgb(r, g, b)),
            None,
            &bounds,
        );
        self.scene.pop_layer();
        self.scene.pop_layer();
    }

    /// Fills `shape` with `image`, placed by `image_to_screen` (which maps
    /// image pixels to logical pixels) and mirrored to tile beyond its edges.
    pub fn fill_image(
        &mut self,
        shape: &impl Shape,
        image: &crate::Image,
        image_to_screen: Affine,
    ) {
        let brush = image.brush(peniko::Extend::Reflect);
        self.scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            &brush,
            Some(image_to_screen),
            shape,
        );
    }

    /// A soft, blurred rectangle, for drop shadows and glows. `blur` is how
    /// wide its edge fades, in logical pixels.
    pub fn soft_rect(&mut self, rect: Rect, radius: f32, fill: Color32, blur: f32) {
        if fill.a() == 0 {
            return;
        }
        if blur <= 0.5 {
            self.rect_filled(rect, radius, fill);
            return;
        }
        let r = radius
            .min(rect.width() * 0.5)
            .min(rect.height() * 0.5)
            .max(0.0);
        self.scene.draw_blurred_rounded_rect(
            Affine::IDENTITY,
            krect(rect),
            color(fill),
            r as f64,
            (blur / 3.5) as f64,
        );
    }

    /// A soft, blurred disc.
    pub fn soft_circle(&mut self, center: Pos2, radius: f32, fill: Color32, blur: f32) {
        self.soft_rect(
            Rect::from_center_size(center, Vec2::splat(radius * 2.0)),
            radius,
            fill,
            blur,
        );
    }

    /// The shadow inside a recess, darkest along its top edge.
    pub fn inner_shadow(&mut self, rect: Rect, radius: f32, strength: f32) {
        let steps = 5;
        for i in 0..steps {
            let t = i as f32 / steps as f32;
            let r = rect
                .shrink(i as f32 * 0.6)
                .translate(Vec2::new(0.0, i as f32 * 0.7))
                .intersect(rect);
            self.rect_stroke(
                r,
                (radius - i as f32 * 0.6).max(0.0),
                Stroke::new(
                    1.2,
                    Color32::from_black_alpha(((1.0 - t) * 90.0 * strength) as u8),
                ),
            );
        }
    }

    /// A line with round ends and a soft glow of `glow` strength around it.
    pub fn glow_line(&mut self, a: Pos2, b: Pos2, width: f32, line: Color32, glow: f32) {
        if glow > 0.0 {
            for (w, al) in [
                (width + 7.0, 0.07),
                (width + 4.0, 0.12),
                (width + 2.0, 0.22),
            ] {
                self.line_round([a, b], Stroke::new(w, alpha(line, al * glow)));
            }
        }
        self.line_round([a, b], Stroke::new(width, line));
    }

    /// A curve through `points` with a soft glow of `glow` strength under it.
    pub fn glow_curve(&mut self, points: &[Pos2], width: f32, line: Color32, glow: f32) {
        if glow > 0.0 {
            self.line(points, Stroke::new(width + 6.0, alpha(line, 0.08 * glow)));
            self.line(points, Stroke::new(width + 2.5, alpha(line, 0.16 * glow)));
        }
        self.line(points, Stroke::new(width, line));
    }

    /// Fills between the curve through `points` and the horizontal line at
    /// `base_y`: `top` at the curve's highest point, fading to `base` at the
    /// line.
    pub fn fill_under(&mut self, points: &[Pos2], base_y: f32, top: Color32, base: Color32) {
        if points.len() < 2 {
            return;
        }
        let mut path = polyline(points);
        path.line_to((points[points.len() - 1].x as f64, base_y as f64));
        path.line_to((points[0].x as f64, base_y as f64));
        path.close_path();
        let peak = points.iter().map(|p| p.y).fold(base_y, |m, y| {
            if (y - base_y).abs() > (m - base_y).abs() {
                y
            } else {
                m
            }
        });
        let gradient = Gradient::new_linear((0.0, peak as f64), (0.0, base_y as f64))
            .with_stops([color(top), color(base)]);
        self.scene
            .fill(Fill::NonZero, Affine::IDENTITY, &gradient, None, &path);
    }

    /// Fills between the curve through `points` and the line at `base_y`,
    /// coloured along x by `stops` (positions 0..=1 across the curve's
    /// width), fading by `fade` towards the line.
    pub fn fill_under_stops(
        &mut self,
        points: &[Pos2],
        base_y: f32,
        stops: &[(f32, Color32)],
        fade: f32,
    ) {
        if points.len() < 2 || stops.is_empty() {
            return;
        }
        let (x0, x1) = (points[0].x, points[points.len() - 1].x);
        let mut path = polyline(points);
        path.line_to((x1 as f64, base_y as f64));
        path.line_to((x0 as f64, base_y as f64));
        path.close_path();
        let along = Gradient::new_linear((x0 as f64, 0.0), (x1 as f64, 0.0)).with_stops(
            stops
                .iter()
                .map(|(t, c)| (*t, color(*c)))
                .collect::<Vec<_>>()
                .as_slice(),
        );
        // Draw the colour, then fade it towards the base line with a mask.
        let bounds = path.bounding_box();
        self.scene.push_layer(
            Fill::NonZero,
            BlendMode::default(),
            1.0,
            Affine::IDENTITY,
            &path,
        );
        self.scene
            .fill(Fill::NonZero, Affine::IDENTITY, &along, None, &bounds);
        let top = points.iter().map(|p| p.y).fold(base_y, f32::min);
        let mask = Gradient::new_linear((0.0, top as f64), (0.0, base_y as f64)).with_stops([
            peniko::Color::from_rgba8(0, 0, 0, 255),
            peniko::Color::from_rgba8(0, 0, 0, (fade.clamp(0.0, 1.0) * 255.0) as u8),
        ]);
        self.scene.push_layer(
            Fill::NonZero,
            peniko::Compose::DestIn,
            1.0,
            Affine::IDENTITY,
            &bounds,
        );
        self.scene
            .fill(Fill::NonZero, Affine::IDENTITY, &mask, None, &bounds);
        self.scene.pop_layer();
        self.scene.pop_layer();
    }

    // -- text --

    /// Draws `text` placed by `anchor` relative to `pos` (e.g.
    /// [`Align2::CENTER_CENTER`] centres it on `pos`). Returns the rectangle
    /// it covers.
    pub fn text(&mut self, pos: Pos2, anchor: Align2, text: &str, style: &TextStyle) -> Rect {
        if text.is_empty() {
            return Rect::from_min_size(pos, Vec2::ZERO);
        }
        let size = self.fonts.measure(text, style);
        let rect = anchor.anchor_size(pos, size);
        self.fonts.draw(self.scene, text, rect.min, style);
        rect
    }

    /// Text with a dark shadow a pixel below it, so it looks engraved.
    pub fn engraved_text(
        &mut self,
        pos: Pos2,
        anchor: Align2,
        text: &str,
        style: &TextStyle,
    ) -> Rect {
        // Light text casts a shadow; dark text, on a light panel, catches a
        // highlight along its lower edge.
        let [r, g, b, _] = style.color.to_array();
        let luma = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
        let under = if luma > 110.0 {
            Color32::from_black_alpha(110)
        } else {
            Color32::from_white_alpha(150)
        };
        let shadow = style.color(under);
        self.text(pos + Vec2::new(0.0, 1.0), anchor, text, &shadow);
        self.text(pos, anchor, text, style)
    }

    /// The size `text` takes in `style`.
    pub fn text_size(&mut self, text: &str, style: &TextStyle) -> Vec2 {
        if text.is_empty() {
            return Vec2::ZERO;
        }
        self.fonts.measure(text, style)
    }
}

/// A full turn, in radians.
pub const TURN: f32 = TAU;

// Free-function forms of the painter's helpers, as skins call them.

pub fn rrect_gradient(p: &mut Painter<'_>, rect: Rect, radius: f32, top: Color32, bottom: Color32) {
    p.rrect_gradient(rect, radius, top, bottom)
}
pub fn disc_gradient(
    p: &mut Painter<'_>,
    center: Pos2,
    radius: f32,
    top: Color32,
    bottom: Color32,
) {
    p.disc_gradient(center, radius, top, bottom)
}
pub fn disc_radial(p: &mut Painter<'_>, center: Pos2, radius: f32, inner: Color32, outer: Color32) {
    p.disc_radial(center, radius, inner, outer)
}
pub fn soft_rect(p: &mut Painter<'_>, rect: Rect, radius: f32, fill: Color32, blur: f32) {
    p.soft_rect(rect, radius, fill, blur)
}
pub fn soft_circle(p: &mut Painter<'_>, center: Pos2, radius: f32, fill: Color32, blur: f32) {
    p.soft_circle(center, radius, fill, blur)
}
pub fn inner_shadow(p: &mut Painter<'_>, rect: Rect, radius: f32, strength: f32) {
    p.inner_shadow(rect, radius, strength)
}
pub fn arc(p: &mut Painter<'_>, center: Pos2, radius: f32, a0: f32, a1: f32, stroke: Stroke) {
    p.arc(center, radius, a0, a1, stroke)
}
pub fn glow_line(p: &mut Painter<'_>, a: Pos2, b: Pos2, width: f32, line: Color32, glow: f32) {
    p.glow_line(a, b, width, line, glow)
}
pub fn glow_curve(p: &mut Painter<'_>, points: &[Pos2], width: f32, line: Color32, glow: f32) {
    p.glow_curve(points, width, line, glow)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_helpers() {
        let c = Color32::from_rgb(100, 100, 100);
        assert_eq!(shade(c, 1.0), Color32::WHITE);
        assert_eq!(shade(c, -1.0), Color32::BLACK);
        assert_eq!(alpha(c, 0.0).a(), 0);
        let stops = [(0.0, Color32::BLACK), (1.0, Color32::WHITE)];
        assert_eq!(gradient_stops(&stops, 0.0), Color32::BLACK);
        assert_eq!(gradient_stops(&stops, 2.0), Color32::WHITE);
        assert_eq!(
            color(Color32::from_rgb(1, 2, 3)),
            peniko::Color::from_rgb8(1, 2, 3)
        );
    }
}
