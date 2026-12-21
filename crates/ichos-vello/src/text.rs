//! Text: laid out with Parley, drawn as Vello glyphs.
//!
//! Inter (SIL Open Font License, `fonts/Inter-LICENSE.txt`) is built in and
//! is the default; editors can add their own fonts with
//! [`VelloEditor::with_font`](crate::VelloEditor::with_font).

use ecolor::Color32;
use emath::{Pos2, Vec2};
use parley::fontique::{Blob, Collection, CollectionOptions, SourceCache};
use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontWeight, Layout, LayoutContext,
    PositionedLayoutItem, StyleProperty,
};
use std::sync::Arc;
use vello::Scene;
use vello::kurbo::Affine;
use vello::peniko::Fill;

/// Inter, the built-in font: every weight in one variable font.
static INTER: &[u8] = include_bytes!("../fonts/InterVariable.ttf");

/// The family name of the built-in font, Inter, as its variable font
/// names itself.
pub const DEFAULT_FAMILY: &str = "Inter Variable";

/// How text looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    /// Size in logical pixels.
    pub size: f32,
    /// Weight, from 100 (thin) through 400 (regular) to 900 (black).
    pub weight: f32,
    pub color: Color32,
    /// The font family: [`DEFAULT_FAMILY`] or one added with
    /// [`VelloEditor::with_font`](crate::VelloEditor::with_font).
    pub family: &'static str,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            size: 12.0,
            weight: 400.0,
            color: Color32::from_rgb(0xd8, 0xdb, 0xe0),
            family: DEFAULT_FAMILY,
        }
    }
}

impl TextStyle {
    /// This style at another size.
    pub fn size(self, size: f32) -> Self {
        Self { size, ..self }
    }

    /// This style at another weight.
    pub fn weight(self, weight: f32) -> Self {
        Self { weight, ..self }
    }

    /// This style in another colour.
    pub fn color(self, color: Color32) -> Self {
        Self { color, ..self }
    }
}

/// Fonts and layout scratch space, kept for the life of an editor window.
pub(crate) struct Fonts {
    fonts: FontContext,
    layouts: LayoutContext<()>,
    layout: Layout<()>,
    /// A run's variation coordinates (the weight, for Inter), as Vello
    /// takes them.
    coords: Vec<i16>,
}

impl std::fmt::Debug for Fonts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fonts").finish_non_exhaustive()
    }
}

impl Fonts {
    /// The built-in font plus `extra` font files (TTF or OTF data).
    pub(crate) fn new(extra: &[&'static [u8]]) -> Self {
        // Only fonts we ship: system fonts would make plugins look different
        // on every machine.
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        for data in std::iter::once(&INTER).chain(extra) {
            collection.register_fonts(Blob::new(Arc::new(*data)), None);
        }
        Self {
            fonts: FontContext {
                collection,
                source_cache: SourceCache::default(),
            },
            layouts: LayoutContext::new(),
            layout: Layout::new(),
            coords: Vec::new(),
        }
    }

    /// Lays `text` out on one line (or more, at explicit line breaks).
    fn lay_out(&mut self, text: &str, style: &TextStyle) {
        let mut builder = self
            .layouts
            .ranged_builder(&mut self.fonts, text, 1.0, false);
        builder.push_default(StyleProperty::FontFamily(FontFamily::named(style.family)));
        builder.push_default(StyleProperty::FontSize(style.size));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(style.weight)));
        builder.build_into(&mut self.layout, text);
        self.layout.break_all_lines(None);
        self.layout
            .set_alignment(Alignment::Start, AlignmentOptions::default());
        self.layout.break_all_lines(None);
    }

    /// The size `text` takes in `style`, in logical pixels.
    pub(crate) fn measure(&mut self, text: &str, style: &TextStyle) -> Vec2 {
        self.lay_out(text, style);
        Vec2::new(self.layout.width(), self.layout.height())
    }

    /// Draws `text` with its top-left corner at `at`.
    pub(crate) fn draw(&mut self, scene: &mut Scene, text: &str, at: Pos2, style: &TextStyle) {
        self.lay_out(text, style);
        let origin = Affine::translate((at.x as f64, at.y as f64));
        let brush = crate::paint::color(style.color);
        let coords = &mut self.coords;
        for line in self.layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyphs) = item else {
                    continue;
                };
                let run = glyphs.run();
                coords.clear();
                coords.extend(run.normalized_coords().iter().map(|c| c.to_bits()));
                scene
                    .draw_glyphs(run.font())
                    .font_size(run.font_size())
                    .normalized_coords(coords)
                    .transform(origin)
                    .brush(brush)
                    .draw(
                        Fill::NonZero,
                        glyphs.positioned_glyphs().map(|g| vello::Glyph {
                            id: g.id,
                            x: g.x,
                            y: g.y,
                        }),
                    );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_font_lays_text_out() {
        let mut fonts = Fonts::new(&[]);
        let style = TextStyle::default();
        let one = fonts.measure("Feedback", &style);
        assert!(one.x > 30.0 && one.y > 10.0, "{one:?}");
        // Twice the size, about twice as wide; bolder, wider still.
        let big = fonts.measure("Feedback", &style.size(24.0));
        assert!((big.x / one.x - 2.0).abs() < 0.1);
        let bold = fonts.measure("Feedback", &style.weight(800.0));
        assert!(bold.x > one.x);
    }
}
