//! An indicator LED, drawn by the theme's skin.

use crate::skin::LedLook;
use crate::theme::Accent;
use crate::ui::Ui;
use ecolor::Color32;
use emath::{Pos2, Rect, Vec2};

/// A read-only indicator light: `level` 0 (off) to 1 (fully lit), so it
/// can show a signal's level as well as on or off.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, clipping: bool) {
/// use ichos_vello::{Accent, Led, Pos2};
/// Led::new(clipping as u8 as f32).color(Accent::RED).show(ui, Pos2::new(20.0, 20.0));
/// # }
/// ```
#[derive(Debug, Clone, Copy)]
pub struct Led {
    level: f32,
    color: Option<Color32>,
    radius: f32,
}

impl Led {
    /// An LED lit to `level`, 0..=1.
    pub fn new(level: f32) -> Self {
        Self {
            level: level.clamp(0.0, 1.0),
            color: None,
            radius: 5.0,
        }
    }

    /// Its colour when lit: green by default.
    pub fn color(mut self, c: Color32) -> Self {
        self.color = Some(c);
        self
    }

    pub fn radius(mut self, r: f32) -> Self {
        self.radius = r;
        self
    }

    /// The square it takes: its lens with a little room for its glow.
    pub fn size(&self) -> Vec2 {
        Vec2::splat(self.radius * 2.0 + 6.0)
    }

    /// Draws it with the top left of its square at `at`; returns the square.
    pub fn show(self, ui: &mut Ui<'_>, at: Pos2) -> Rect {
        let rect = Rect::from_min_size(at, self.size());
        self.show_at(ui, rect.center());
        rect
    }

    /// Draws it centred on `center`.
    pub fn show_at(self, ui: &mut Ui<'_>, center: Pos2) {
        let theme = ui.theme().clone();
        theme.skin.led(
            &mut ui.painter(),
            &LedLook {
                center,
                radius: self.radius,
                color: self.color.unwrap_or(Accent::GREEN),
                level: self.level,
            },
            &theme.palette,
        );
    }
}
