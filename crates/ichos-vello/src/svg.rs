//! SVG artwork: parsed once, drawn anywhere at any size.

use crate::ui::Ui;
use emath::{Rect, Vec2};
use std::sync::Arc;
use vello::Scene;
use vello::kurbo::Affine;

/// An SVG drawing, ready to draw. Parse it once (in the editor's state, not
/// every frame); cloning it is cheap.
///
/// Gradients, paths, strokes, groups and transforms are supported. Filters,
/// masks, patterns, embedded raster images and complex clipping are not.
///
/// ```no_run
/// # fn f() -> Result<(), ichos_vello::SvgError> {
/// let logo = ichos_vello::Svg::from_str(r#"<svg xmlns="http://www.w3.org/2000/svg"
///     width="40" height="40"><circle cx="20" cy="20" r="18" fill="orange"/></svg>"#)?;
/// # Ok(()) }
/// ```
#[derive(Clone)]
pub struct Svg {
    scene: Arc<Scene>,
    size: Vec2,
}

impl std::fmt::Debug for Svg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Svg").field("size", &self.size).finish()
    }
}

/// An SVG that couldn't be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvgError(String);

impl std::fmt::Display for SvgError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "couldn't read the SVG: {}", self.0)
    }
}

impl std::error::Error for SvgError {}

impl Svg {
    /// Parses SVG text.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(svg: &str) -> Result<Self, SvgError> {
        Self::from_bytes(svg.as_bytes())
    }

    /// Parses an SVG file's contents, for example from `include_bytes!`.
    pub fn from_bytes(svg: &[u8]) -> Result<Self, SvgError> {
        use vello_svg::usvg;
        let tree = usvg::Tree::from_data(svg, &usvg::Options::default())
            .map_err(|e| SvgError(e.to_string()))?;
        let size = tree.size();
        Ok(Self {
            scene: Arc::new(vello_svg::render_tree(&tree)),
            size: Vec2::new(size.width(), size.height()),
        })
    }

    /// Its size as drawn at scale 1: the SVG's width and height.
    pub fn size(&self) -> Vec2 {
        self.size
    }

    /// The transform that fits it inside `rect`, centred, keeping its shape.
    pub fn fit(&self, rect: Rect) -> Affine {
        let scale =
            (rect.width() / self.size.x.max(1e-9)).min(rect.height() / self.size.y.max(1e-9));
        let drawn = self.size * scale;
        Affine::translate((
            (rect.min.x + (rect.width() - drawn.x) / 2.0) as f64,
            (rect.min.y + (rect.height() - drawn.y) / 2.0) as f64,
        )) * Affine::scale(scale as f64)
    }

    pub(crate) fn scene(&self) -> &Scene {
        &self.scene
    }
}

impl Ui<'_> {
    /// Draws `svg` fitted inside `rect`, centred, keeping its shape.
    pub fn svg(&mut self, svg: &Svg, rect: Rect) {
        let transform = svg.fit(rect);
        self.svg_with(svg, transform);
    }

    /// Draws `svg` with `transform` applied: its own coordinates, in which
    /// it is [`size`](Svg::size) big, mapped into the editor's.
    pub fn svg_with(&mut self, svg: &Svg, transform: Affine) {
        self.scene().append(svg.scene(), Some(transform));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOT: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
        <circle cx="10" cy="10" r="8" fill="orange"/></svg>"#;

    #[test]
    fn it_reads_the_size_and_fits_inside_a_rectangle() {
        let svg = Svg::from_str(DOT).unwrap();
        assert_eq!(svg.size(), Vec2::new(40.0, 20.0));
        // Twice as wide as tall, in a 100×100 square: 100×50, centred.
        let fit = svg.fit(Rect::from_min_size(emath::Pos2::ZERO, Vec2::splat(100.0)));
        assert_eq!(fit * vello::kurbo::Point::ORIGIN, (0.0, 25.0).into());
        assert_eq!(
            fit * vello::kurbo::Point::new(40.0, 20.0),
            (100.0, 75.0).into()
        );
    }

    #[test]
    fn bad_svg_is_an_error() {
        assert!(Svg::from_str("not svg").is_err());
    }
}
