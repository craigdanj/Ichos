//! Panels: the chassis behind an editor, modules grouping controls, and
//! captions. Drawn by the theme's skin.

use crate::paint::Stroke;
use crate::skin::{SurfaceKind, SurfaceLook};
use crate::ui::Ui;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};

/// Space inside a panel's edges.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Margin {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

impl Margin {
    pub const fn same(m: f32) -> Self {
        Self {
            left: m,
            right: m,
            top: m,
            bottom: m,
        }
    }

    /// `rect` with this margin taken off.
    pub fn inside(&self, rect: Rect) -> Rect {
        let r = Rect::from_min_max(
            rect.min + Vec2::new(self.left, self.top),
            rect.max - Vec2::new(self.right, self.bottom),
        );
        if r.is_negative() {
            Rect::from_center_size(r.center(), Vec2::ZERO)
        } else {
            r
        }
    }
}

impl From<f32> for Margin {
    fn from(m: f32) -> Self {
        Self::same(m)
    }
}

/// The body of a device: the big rounded slab everything sits on.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui) {
/// use ichos_vello::{Chassis, Module};
/// let inside = Chassis::new().show(ui, ui.rect());
/// let module = Module::new("FILTER").show(ui, inside);
/// // Lay the filter's controls out in module.body.
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chassis {
    radius: f32,
    margin: Margin,
}

impl Default for Chassis {
    fn default() -> Self {
        Self::new()
    }
}

impl Chassis {
    pub fn new() -> Self {
        Self {
            radius: 46.0,
            margin: Margin::same(24.0),
        }
    }

    pub fn radius(mut self, r: f32) -> Self {
        self.radius = r;
        self
    }

    pub fn margin(mut self, m: impl Into<Margin>) -> Self {
        self.margin = m.into();
        self
    }

    /// Draws the chassis filling `rect`; returns the space inside it.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> Rect {
        let theme = ui.theme().clone();
        let inset = theme.skin.chassis_inset();
        paint_surface(ui, rect, self.radius, SurfaceKind::Chassis);
        let mut margin = self.margin;
        margin.left += inset;
        margin.right += inset;
        margin.inside(rect)
    }
}

/// Where a [`Module`]'s parts are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModuleRects {
    /// The whole module.
    pub rect: Rect,
    /// The header band, inside the margins: put header controls (a power
    /// button, a menu) at its right.
    pub header: Rect,
    /// Where the module's controls go.
    pub body: Rect,
}

/// A raised (or recessed) panel grouping controls, with an engraved title.
#[derive(Debug, Clone, PartialEq)]
pub struct Module {
    title: String,
    radius: f32,
    margin: Margin,
    kind: SurfaceKind,
    tint: Option<Color32>,
}

impl Module {
    /// A module titled `title`; an empty title leaves the header out.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            radius: 24.0,
            margin: Margin {
                left: 20.0,
                right: 16.0,
                top: 14.0,
                bottom: 14.0,
            },
            kind: SurfaceKind::Module,
            tint: None,
        }
    }

    /// Tints the panel `color`, for skins that colour their modules (the
    /// chroma-metallic skin). Other skins ignore it.
    pub fn tint(mut self, color: Color32) -> Self {
        self.tint = Some(color);
        self
    }

    pub fn radius(mut self, r: f32) -> Self {
        self.radius = r;
        self
    }

    pub fn margin(mut self, m: impl Into<Margin>) -> Self {
        self.margin = m.into();
        self
    }

    /// Sunk into the chassis rather than raised from it.
    pub fn recessed(mut self) -> Self {
        self.kind = SurfaceKind::Well;
        self
    }

    /// A screen-like panel, for displays.
    pub fn screen(mut self) -> Self {
        self.kind = SurfaceKind::Screen;
        self
    }

    /// Draws the module filling `rect`; returns where its parts are.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> ModuleRects {
        let theme = ui.theme().clone();
        paint_surface_tinted(ui, rect, self.radius, self.kind, self.tint);
        theme
            .skin
            .module_frame(&mut ui.painter(), rect, self.radius, &theme.palette);
        let inner = self.margin.inside(rect);
        if self.title.is_empty() {
            return ModuleRects {
                rect,
                header: Rect::from_min_size(inner.min, Vec2::new(inner.width(), 0.0)),
                body: inner,
            };
        }
        let ty = &theme.typography;
        let header_h = ty.heading_size + 18.0;
        let header = Rect::from_min_size(inner.min, Vec2::new(inner.width(), header_h));
        let band = Rect::from_min_max(
            Pos2::new(rect.left(), rect.top()),
            Pos2::new(rect.right(), header.bottom()),
        );
        let mut p = ui.painter();
        theme.skin.module_header(&mut p, band, &theme.palette);
        heading_in(
            &mut p,
            &theme,
            header.translate(Vec2::new(
                0.0,
                8.0 + ty.heading_size * 0.5 - header.height() * 0.5,
            )),
            &self.title,
        );
        ModuleRects {
            rect,
            header,
            body: Rect::from_min_max(Pos2::new(inner.left(), header.bottom()), inner.max),
        }
    }
}

/// A section title across `rect`, in the theme's style: at the left, or
/// centred between engraved rules. Returns the rectangle the text covers.
pub fn heading(ui: &mut Ui<'_>, rect: Rect, title: &str) -> Rect {
    let theme = ui.theme().clone();
    heading_in(&mut ui.painter(), &theme, rect, title)
}

fn heading_in(p: &mut crate::Painter<'_>, theme: &crate::Theme, rect: Rect, title: &str) -> Rect {
    let y = rect.center().y;
    let style = theme.typography.heading(1.0).color(theme.palette.text);
    if let Some(covered) = theme.skin.heading(p, rect, title, &style, &theme.palette) {
        return covered;
    }
    if !theme.skin.centred_titles() {
        return p.engraved_text(
            Pos2::new(rect.left(), y),
            Align2::LEFT_CENTER,
            title,
            &style,
        );
    }
    let text = p.engraved_text(
        Pos2::new(rect.center().x, y),
        Align2::CENTER_CENTER,
        title,
        &style,
    );
    // Engraved rules either side.
    let ink = crate::paint::alpha(theme.palette.text, 0.55);
    for (a, b) in [
        (rect.left() + 4.0, text.left() - 12.0),
        (text.right() + 12.0, rect.right() - 4.0),
    ] {
        if b > a {
            p.line_segment([Pos2::new(a, y), Pos2::new(b, y)], Stroke::new(1.2, ink));
        }
    }
    text
}

/// Draws a surface of `kind` (chassis, module, screen or well) without a
/// container's layout.
pub fn paint_surface(ui: &mut Ui<'_>, rect: Rect, radius: f32, kind: SurfaceKind) {
    paint_surface_tinted(ui, rect, radius, kind, None);
}

/// [`paint_surface`] with a tint (see [`Module::tint`]).
pub fn paint_surface_tinted(
    ui: &mut Ui<'_>,
    rect: Rect,
    radius: f32,
    kind: SurfaceKind,
    tint: Option<Color32>,
) {
    let theme = ui.theme().clone();
    theme.skin.surface(
        &mut ui.painter(),
        &SurfaceLook {
            rect,
            radius,
            kind,
            tint,
        },
        &theme.palette,
    );
}

/// An engraved label, placed by `anchor` relative to `pos`. Returns the
/// rectangle it covers.
pub fn caption(ui: &mut Ui<'_>, pos: Pos2, anchor: Align2, text: &str) -> Rect {
    let theme = ui.theme().clone();
    let color = crate::paint::mix(theme.palette.text_dim, theme.palette.text, 0.5);
    ui.painter()
        .engraved_text(pos, anchor, text, &theme.typography.label().color(color))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, at};

    #[test]
    fn a_module_inside_a_chassis_leaves_room_for_its_header() {
        let mut b = Bench::new();
        b.frame(at(0.0, 0.0), |ui| {
            let inside = Chassis::new().show(ui, ui.rect());
            assert!(ui.rect().contains_rect(inside));
            let m = Module::new("FILTER").show(ui, inside);
            assert!(m.body.top() >= m.header.bottom());
            assert!(inside.contains_rect(m.body));
            let plain = Module::new("").recessed().show(ui, inside);
            assert_eq!(
                plain.body,
                Margin {
                    left: 20.0,
                    right: 16.0,
                    top: 14.0,
                    bottom: 14.0
                }
                .inside(inside)
            );
            caption(ui, inside.center(), Align2::CENTER_CENTER, "CUTOFF");
        });
    }
}
