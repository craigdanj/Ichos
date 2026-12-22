//! A preset bar: the preset's name, save and load buttons, and previous /
//! next arrows.

use crate::button::IconButton;
use crate::icons::{Icon, paint_icon};
use crate::paint::{alpha, mix};
use crate::skin::{ButtonLook, ButtonShape, Interaction, SurfaceKind, SurfaceLook};
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;

use crate::ui::Ui;

/// What was pressed on a [`PresetBar`] this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetAction {
    Save,
    Load,
    Previous,
    Next,
    /// The name was clicked: open your preset browser.
    Browse,
}

/// A preset's name in a pill with save and load buttons at its ends, and
/// previous / next arrows after it.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui) {
/// use ichos_vello::{PresetAction, PresetBar, Pos2, Rect, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(440.0, 34.0));
/// match PresetBar::new("Warm Pad").show(ui, rect) {
///     Some(PresetAction::Next) => { /* load the next preset */ }
///     _ => {}
/// }
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct PresetBar<'a> {
    name: &'a str,
    arrows: bool,
}

impl<'a> PresetBar<'a> {
    pub fn new(name: &'a str) -> Self {
        Self { name, arrows: true }
    }

    /// Whether to show the previous / next arrows (on by default).
    pub fn arrows(mut self, on: bool) -> Self {
        self.arrows = on;
        self
    }

    /// Handles the mouse and draws it across `rect`: the pill fills it,
    /// less room for the arrows at its right.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> Option<PresetAction> {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let h = rect.height();
        let arrow = 26.0;
        let pill = if self.arrows {
            Rect::from_min_max(
                rect.min,
                Pos2::new(rect.right() - 2.0 * (arrow + 6.0), rect.bottom()),
            )
        } else {
            rect
        };
        let btn =
            |c: f32| Rect::from_center_size(Pos2::new(c, pill.center().y), Vec2::splat(h - 10.0));
        let (save_r, load_r) = (btn(pill.left() + h * 0.5), btn(pill.right() - h * 0.5));
        let state = |ui: &mut Ui<'_>, r: Rect| Interaction {
            hovered: ui.hovers(r),
            active: ui.hovers(r) && ui.input().primary_down,
            ..Interaction::idle()
        };
        let (save, load) = (state(ui, save_r), state(ui, load_r));
        let name_hovered = ui.hovers(pill) && !save.hovered && !load.hovered;
        let mut action = None;
        if ui.pressed_in(save_r) {
            action = Some(PresetAction::Save);
        } else if ui.pressed_in(load_r) {
            action = Some(PresetAction::Load);
        } else if ui.pressed_in(pill) {
            action = Some(PresetAction::Browse);
        }
        if ui.hovers(pill) {
            ui.set_cursor(MouseCursor::Hand);
        }
        {
            let mut p = ui.painter();
            theme.skin.surface(
                &mut p,
                &SurfaceLook {
                    rect: pill,
                    radius: h * 0.5,
                    kind: SurfaceKind::Well,
                    tint: None,
                },
                pal,
            );
            if name_hovered {
                p.rect_filled(pill.shrink(2.0), h * 0.5, alpha(pal.text, 0.03));
            }
            for (r, st, icon) in [(save_r, save, Icon::Upload), (load_r, load, Icon::Download)] {
                let look = ButtonLook {
                    rect: r,
                    shape: ButtonShape::Ghost,
                    on: false,
                    accent: pal.accent,
                    state: st,
                };
                let c = theme.skin.button(&mut p, &look, pal);
                paint_icon(&mut p, icon, r.shrink(3.0), c);
            }
            let room = Rect::from_min_max(
                Pos2::new(save_r.right() + 6.0, pill.top()),
                Pos2::new(load_r.left() - 6.0, pill.bottom()),
            );
            p.clipped(room, |p| {
                p.text(
                    pill.center(),
                    Align2::CENTER_CENTER,
                    self.name,
                    &theme
                        .typography
                        .label()
                        .color(mix(pal.text_dim, pal.text, 0.4)),
                );
            });
        }
        if self.arrows {
            let cy = rect.center().y;
            let x = pill.right() + 6.0 + arrow * 0.5;
            let prev = IconButton::new(Icon::ArrowLeft).ghost().diameter(arrow);
            if prev.show_at(ui, Pos2::new(x, cy)).clicked {
                action = Some(PresetAction::Previous);
            }
            let next = IconButton::new(Icon::ArrowRight).ghost().diameter(arrow);
            if next.show_at(ui, Pos2::new(x + arrow + 6.0, cy)).clicked {
                action = Some(PresetAction::Next);
            }
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, press};

    #[test]
    fn each_part_reports_its_action() {
        let mut b = Bench::new();
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(300.0, 34.0));
        // The pill ends at 300 - 64 = 236.
        for (x, want) in [
            (17.0, PresetAction::Save),
            (219.0, PresetAction::Load),
            (120.0, PresetAction::Browse),
            (249.0, PresetAction::Previous),
            (281.0, PresetAction::Next),
        ] {
            let got = b.frame(press(x, 17.0), |ui| PresetBar::new("Init").show(ui, rect));
            assert_eq!(got, Some(want), "at {x}");
        }
    }
}
