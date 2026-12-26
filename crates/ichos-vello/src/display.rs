//! Backlit displays: a value readout, a stepping selector and a small
//! scope, drawn on the theme's display glass.

use crate::drag::{Axis, Place, drag_value};
use crate::icons::{Icon, paint_icon};
use crate::paint::{Stroke, alpha, mix, shade};
use crate::skin::{DisplayLook, Interaction};
use crate::ui::{Id, Response, Ui};
use crate::value::{Binding, Choice, Scale};
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;
use std::ops::RangeInclusive;

/// The pixels of vertical drag that sweep a display's whole range.
const DRAG_PIXELS: f32 = 200.0;

fn radius(rect: Rect) -> f32 {
    (rect.height() * 0.17).clamp(6.0, 16.0)
}

enum Content<'a> {
    Text(String),
    Value(Binding<'a>),
}

/// A backlit readout ("32 Hz"), with optional mode tabs ("FREQ | NOTE")
/// and a level ladder. Read-only text, or a value to drag up and down: a
/// parameter or a number of your own.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, freq: &ichos_params::FloatParam, mut tab: usize) {
/// use ichos_vello::{Pos2, Rect, ValueDisplay, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(130.0, 92.0));
/// ValueDisplay::new(freq).tabs(&["FREQ", "NOTE"], &mut tab).show(ui, rect);
/// ValueDisplay::text("A4").ladder(false).show(ui, rect.translate(Vec2::new(150.0, 0.0)));
/// # }
/// ```
pub struct ValueDisplay<'a> {
    tooltip: Option<String>,
    content: Content<'a>,
    unit: Option<String>,
    tabs: Option<(&'a [&'a str], &'a mut usize)>,
    tint: Option<Color32>,
    ladder: bool,
    lit: bool,
    formatter: Option<Box<dyn Fn(f32) -> String + 'a>>,
    id: Option<Id>,
}

impl std::fmt::Debug for ValueDisplay<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ValueDisplay").finish_non_exhaustive()
    }
}

impl<'a> ValueDisplay<'a> {
    /// Help shown in a box by the pointer once it rests on the control
    /// for a moment.
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// A value to drag: a parameter, or a number of your own.
    pub fn new(value: impl Into<Binding<'a>>) -> Self {
        Self::with(Content::Value(value.into()))
    }

    /// A number of your own in `range`.
    pub fn value(value: &'a mut f32, range: RangeInclusive<f32>) -> Self {
        Self::new(Binding::value(value, range))
    }

    /// Read-only text.
    pub fn text(text: impl Into<String>) -> Self {
        Self::with(Content::Text(text.into()))
    }

    fn with(content: Content<'a>) -> Self {
        Self {
            tooltip: None,
            content,
            unit: None,
            tabs: None,
            tint: None,
            ladder: true,
            lit: true,
            formatter: None,
            id: None,
        }
    }

    /// A unit after the digits, smaller.
    pub fn unit(mut self, u: impl Into<String>) -> Self {
        self.unit = Some(u.into());
        self
    }

    /// Clickable mode tabs along the top.
    pub fn tabs(mut self, labels: &'a [&'a str], selected: &'a mut usize) -> Self {
        self.tabs = Some((labels, selected));
        self
    }

    /// The backlight's colour: the palette's accent by default.
    pub fn tint(mut self, c: Color32) -> Self {
        self.tint = Some(c);
        self
    }

    /// Shows the level ladder on the right (on by default).
    pub fn ladder(mut self, on: bool) -> Self {
        self.ladder = on;
        self
    }

    /// Lights the backlight (on by default).
    pub fn lit(mut self, on: bool) -> Self {
        self.lit = on;
        self
    }

    /// For a number of your own: how the range maps onto the drag.
    pub fn scale(mut self, s: Scale) -> Self {
        if let Content::Value(b) = &mut self.content
            && let Some(r) = b.range_mut()
        {
            r.scale = s;
        }
        self
    }

    /// For a number of your own: where a double-click resets it to.
    pub fn default_value(mut self, v: f32) -> Self {
        if let Content::Value(b) = &mut self.content
            && let Some(r) = b.range_mut()
        {
            r.default = Some(v);
        }
        self
    }

    /// How the value reads, given the value in its own units (a parameter's
    /// plain value). A parameter formats itself by default.
    pub fn formatter(mut self, f: impl Fn(f32) -> String + 'a) -> Self {
        self.formatter = Some(Box::new(f));
        self
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// Handles the mouse and draws it in `rect`.
    pub fn show(mut self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let tip = self.tooltip.take();
        let r = self.show_untipped(ui, rect);
        if let Some(t) = tip {
            ui.tooltip(r.rect, t);
        }
        r
    }

    fn show_untipped(mut self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let theme = ui.theme().clone();
        let (pal, ty) = (&theme.palette, &theme.typography);
        let tint = self.tint.unwrap_or_else(|| theme.skin.screen_accent(pal));
        let tab_h = if self.tabs.is_some() { 20.0 } else { 0.0 };
        let tab_font = ty.label().size(ty.label_size * 0.95);

        // The tabs take clicks before the value does.
        let mut changed = false;
        let mut tab_rects = Vec::new();
        if let Some((labels, selected)) = self.tabs.as_mut() {
            let mut x = rect.left() + 16.0;
            for (i, l) in labels.iter().enumerate() {
                let w = ui.text_size(l, &tab_font).x;
                let r = Rect::from_min_size(
                    Pos2::new(x - 3.0, rect.top() + 8.0),
                    Vec2::new(w + 6.0, 16.0),
                );
                if ui.pressed_in(r) && **selected != i {
                    **selected = i;
                    changed = true;
                }
                let hovered = ui.hovers(r);
                if hovered {
                    ui.set_cursor(MouseCursor::Hand);
                }
                tab_rects.push((r, i == **selected, hovered));
                x += w + 12.0;
            }
        }
        let on_tab = |p: Pos2| tab_rects.iter().any(|(r, ..)| r.contains(p));

        let mut state = Interaction::idle();
        let mut clicked = false;
        let mut dragged = false;
        let (text, level) = match &mut self.content {
            Content::Text(t) => {
                state.hovered = ui.hovers(rect);
                (t.clone(), None)
            }
            Content::Value(binding) => {
                let id = self.id.unwrap_or_else(|| match binding.param() {
                    Some(p) => Id::param(p),
                    None => Id::new(("display", rect.min.x.to_bits(), rect.min.y.to_bits())),
                });
                let act = drag_value(
                    ui,
                    binding,
                    id,
                    |p| rect.contains(p) && !on_tab(p),
                    Axis::Vertical,
                    DRAG_PIXELS,
                    Place::new(rect, None),
                );
                state.hovered = act.hovered;
                state.active = act.dragged;
                changed |= act.changed;
                clicked = act.clicked;
                dragged = act.dragged;
                let t = binding.normalized();
                let text = match &self.formatter {
                    Some(f) => f(binding.plain_at(t)),
                    None => binding.text(),
                };
                #[cfg(feature = "egui")]
                if let Some(param) = binding.param() {
                    crate::overlay::param_popup(ui, param, id, rect, None);
                }
                (text, Some(t))
            }
        };

        let look = DisplayLook {
            rect,
            radius: radius(rect),
            tint,
            lit: self.lit,
            state,
        };
        let mut p = ui.painter();
        theme.skin.display(&mut p, &look, pal);
        let lit_text = if self.lit {
            mix(tint, Color32::WHITE, 0.25)
        } else {
            pal.text_dim
        };
        let dim_text = if self.lit {
            alpha(mix(tint, pal.text_dim, 0.5), 0.7)
        } else {
            alpha(pal.text_dim, 0.6)
        };
        if let Some((labels, _)) = &self.tabs {
            for ((r, active, hovered), l) in tab_rects.iter().zip(labels.iter()) {
                let c = if *active {
                    lit_text
                } else if *hovered {
                    mix(dim_text, lit_text, 0.5)
                } else {
                    dim_text
                };
                p.text(
                    Pos2::new(r.left() + 3.0, r.center().y),
                    Align2::LEFT_CENTER,
                    l,
                    &tab_font.color(c),
                );
            }
        }

        let ladder_w = if self.ladder { 14.0 } else { 0.0 };
        let body = Rect::from_min_max(
            Pos2::new(rect.left() + 14.0, rect.top() + tab_h + 4.0),
            Pos2::new(rect.right() - 10.0 - ladder_w, rect.bottom() - 10.0),
        );
        // As large as fits: shrunk if the text is wider than the glass.
        let mut vsize = (body.height() * 0.66).min(body.width() * 0.48).max(10.0);
        let measure = |p: &mut crate::Painter<'_>, size: f32| {
            let v = p.text_size(&text, &ty.value(size)).x;
            let u = self
                .unit
                .as_ref()
                .map_or(0.0, |u| p.text_size(u, &ty.value(size * 0.48)).x + 6.0);
            (v, u)
        };
        let (vw, uw) = measure(&mut p, vsize);
        if vw + uw > body.width() {
            vsize = (vsize * body.width() / (vw + uw)).max(8.0);
        }
        let (vw, uw) = measure(&mut p, vsize);
        let vfont = ty.value(vsize).color(lit_text);
        let ufont = ty.value(vsize * 0.48).color(mix(lit_text, tint, 0.5));
        let base = Pos2::new(
            body.left() + ((body.width() - vw - uw) * 0.5).max(0.0),
            body.center().y + vsize * 0.08,
        );
        if self.lit {
            p.soft_rect(
                Rect::from_min_size(
                    base - Vec2::new(0.0, vsize * 0.4),
                    Vec2::new(vw, vsize * 0.8),
                ),
                4.0,
                alpha(tint, 0.12),
                vsize * 0.3,
            );
        }
        let vr = p.text(base, Align2::LEFT_CENTER, &text, &vfont);
        if let Some(u) = &self.unit {
            p.text(
                Pos2::new(vr.right() + 6.0, vr.bottom() - vsize * 0.2),
                Align2::LEFT_BOTTOM,
                u,
                &ufont,
            );
        }
        if self.ladder {
            let n = 9;
            let x1 = rect.right() - 12.0;
            let (top, bot) = (rect.top() + 12.0, rect.bottom() - 14.0);
            let lvl = level.unwrap_or(0.5);
            for i in 0..n {
                let t = i as f32 / (n - 1) as f32;
                let y = bot - (bot - top) * t;
                let on = t <= lvl + 1e-3 && self.lit;
                let c = if on {
                    alpha(shade(tint, 0.15), 0.85)
                } else {
                    alpha(dim_text, 0.5)
                };
                let w = if i % 4 == 0 { 8.0 } else { 5.0 };
                p.line_segment(
                    [Pos2::new(x1 - w, y), Pos2::new(x1, y)],
                    Stroke::new(1.3, c),
                );
            }
        }
        Response {
            rect,
            hovered: state.hovered,
            dragged,
            changed,
            clicked,
        }
    }
}

/// A stepped selector on a backlit display, `‹ [icon] ›` with a caption:
/// click its left or right half to step, or scroll over it. For a stepped
/// parameter or an index of your own.
///
/// Under 34 pixels tall it's one line, `‹ caption   value ›`, for
/// toolbars and device headers.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, mut shape: usize) {
/// use ichos_vello::{Choice, Icon, Pos2, Rect, Selector, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(104.0, 92.0));
/// Selector::new(Choice::index(&mut shape, &["SINE", "SAW"]))
///     .icons(&[Icon::Sine, Icon::Saw])
///     .show(ui, rect);
/// # }
/// ```
pub struct Selector<'a> {
    tooltip: Option<String>,
    choice: Choice<'a>,
    caption: Option<&'a str>,
    icons: Option<&'a [Icon]>,
    tint: Option<Color32>,
    wrap: bool,
}

impl std::fmt::Debug for Selector<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Selector")
            .field("choice", &self.choice)
            .finish_non_exhaustive()
    }
}

impl<'a> Selector<'a> {
    /// Help shown in a box by the pointer once it rests on the control
    /// for a moment.
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn new(choice: impl Into<Choice<'a>>) -> Self {
        Self {
            tooltip: None,
            choice: choice.into(),
            caption: None,
            icons: None,
            tint: None,
            wrap: true,
        }
    }

    /// A small caption along the top.
    pub fn caption(mut self, c: &'a str) -> Self {
        self.caption = Some(c);
        self
    }

    /// An icon per option, drawn large in the middle.
    pub fn icons(mut self, icons: &'a [Icon]) -> Self {
        self.icons = Some(icons);
        self
    }

    pub fn tint(mut self, c: Color32) -> Self {
        self.tint = Some(c);
        self
    }

    /// Wraps around at the ends (on by default).
    pub fn wrap(mut self, on: bool) -> Self {
        self.wrap = on;
        self
    }

    /// Handles the mouse and draws it in `rect`.
    pub fn show(mut self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let tip = self.tooltip.take();
        let r = self.show_untipped(ui, rect);
        if let Some(t) = tip {
            ui.tooltip(r.rect, t);
        }
        r
    }

    fn show_untipped(mut self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let theme = ui.theme().clone();
        let (pal, ty) = (&theme.palette, &theme.typography);
        let tint = self.tint.unwrap_or_else(|| theme.skin.screen_accent(pal));
        let n = self.choice.len().max(1);
        let hovered = ui.hovers(rect);
        let clicked = ui.pressed_in(rect);
        let mut step = 0i32;
        if clicked && let Some(p) = ui.input().pressed {
            step = if p.x < rect.center().x { -1 } else { 1 };
        } else if hovered && ui.input().scroll != 0.0 {
            step = ui.input().scroll.signum() as i32;
        }
        let mut changed = false;
        if step != 0 {
            let cur = self.choice.selected() as i32 + step;
            let next = if self.wrap {
                cur.rem_euclid(n as i32)
            } else {
                cur.clamp(0, n as i32 - 1)
            };
            changed = self.choice.select(ui.host(), next as usize);
        }
        let id = match self.choice.param() {
            Some(p) => Id::param(p),
            None => Id::new(("selector", rect.min.x.to_bits(), rect.min.y.to_bits())),
        };
        changed |= crate::access::choice(ui, id, rect, self.caption, &mut self.choice, clicked);
        if hovered {
            ui.set_cursor(MouseCursor::Hand);
        }
        let sel = self.choice.selected().min(n - 1);
        let name = self.choice.label(sel);
        let hover_side = hovered
            .then(|| ui.input().pointer.map(|p| p.x < rect.center().x))
            .flatten();

        let look = DisplayLook {
            rect,
            radius: radius(rect),
            tint,
            lit: true,
            state: Interaction {
                hovered,
                ..Interaction::idle()
            },
        };
        let mut p = ui.painter();
        theme.skin.display(&mut p, &look, pal);
        let lit_text = mix(tint, Color32::WHITE, 0.2);
        let chevron = |left: bool| {
            if hover_side == Some(left) {
                lit_text
            } else {
                alpha(mix(tint, pal.text_dim, 0.4), 0.7)
            }
        };
        if rect.height() < 34.0 {
            for (left, icon) in [(true, Icon::ChevronLeft), (false, Icon::ChevronRight)] {
                let x = if left {
                    rect.left() + 10.0
                } else {
                    rect.right() - 10.0
                };
                paint_icon(
                    &mut p,
                    icon,
                    Rect::from_center_size(Pos2::new(x, rect.center().y), Vec2::splat(10.0)),
                    chevron(left),
                );
            }
            let inner = rect.shrink2(Vec2::new(20.0, 0.0));
            let font = ty
                .value((rect.height() * 0.5).clamp(10.0, 14.0))
                .color(lit_text);
            match self.caption {
                Some(c) => {
                    let cap = ty
                        .label()
                        .size(ty.label_size * 0.85)
                        .color(alpha(lit_text, 0.6));
                    p.text(
                        Pos2::new(inner.left(), rect.center().y),
                        Align2::LEFT_CENTER,
                        c,
                        &cap,
                    );
                    p.text(
                        Pos2::new(inner.right(), rect.center().y),
                        Align2::RIGHT_CENTER,
                        &name,
                        &font,
                    );
                }
                None => {
                    p.text(rect.center(), Align2::CENTER_CENTER, &name, &font);
                }
            }
        } else {
            for (left, icon) in [(true, Icon::ChevronLeft), (false, Icon::ChevronRight)] {
                let x = if left {
                    rect.left() + 13.0
                } else {
                    rect.right() - 13.0
                };
                paint_icon(
                    &mut p,
                    icon,
                    Rect::from_center_size(Pos2::new(x, rect.center().y + 6.0), Vec2::splat(12.0)),
                    chevron(left),
                );
            }
            let top = if self.icons.is_some() {
                name.clone()
            } else {
                match self.caption {
                    Some(c) => format!("{c}  {}/{}", sel + 1, n),
                    None => format!("{}/{}", sel + 1, n),
                }
            };
            let top_color = if self.icons.is_some() {
                lit_text
            } else {
                alpha(lit_text, 0.65)
            };
            p.text(
                Pos2::new(rect.center().x, rect.top() + 15.0),
                Align2::CENTER_CENTER,
                &top,
                &ty.label().size(ty.label_size * 0.95).color(top_color),
            );
            let body = Rect::from_center_size(
                Pos2::new(rect.center().x, rect.center().y + 8.0),
                Vec2::splat(rect.height() * 0.48),
            );
            match self.icons.and_then(|i| i.get(sel)) {
                Some(icon) => {
                    p.soft_circle(
                        body.center(),
                        body.width() * 0.35,
                        alpha(tint, 0.25),
                        body.width() * 0.4,
                    );
                    paint_icon(&mut p, *icon, body, shade(tint, 0.1));
                }
                None => {
                    let size = (rect.height() * 0.24)
                        .min(rect.width() * 0.75 / name.chars().count().max(1) as f32 * 1.8);
                    p.text(
                        Pos2::new(rect.center().x, rect.center().y + 6.0),
                        Align2::CENTER_CENTER,
                        &name,
                        &ty.value(size).color(lit_text),
                    );
                }
            }
        }
        #[cfg(feature = "egui")]
        if let Some(param) = self.choice.param() {
            crate::overlay::param_popup(ui, param, Id::param(param), rect, None);
        }
        Response {
            rect,
            hovered,
            dragged: false,
            changed,
            clicked,
        }
    }
}

/// A small backlit waveform or activity display, read-only: mirrored
/// bars by default, or a line.
#[derive(Debug, Clone, Copy)]
pub struct Scope<'a> {
    samples: &'a [f32],
    tint: Option<Color32>,
    bars: bool,
}

impl<'a> Scope<'a> {
    /// `samples` in -1..=1.
    pub fn new(samples: &'a [f32]) -> Self {
        Self {
            samples,
            tint: None,
            bars: true,
        }
    }

    pub fn tint(mut self, c: Color32) -> Self {
        self.tint = Some(c);
        self
    }

    /// Mirrored bars (the default) or a continuous line.
    pub fn bars(mut self, on: bool) -> Self {
        self.bars = on;
        self
    }

    /// Draws it in `rect`.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let tint = self.tint.unwrap_or_else(|| theme.skin.screen_accent(pal));
        let mut p = ui.painter();
        theme.skin.display(
            &mut p,
            &DisplayLook {
                rect,
                radius: radius(rect),
                tint,
                lit: true,
                state: Interaction::idle(),
            },
            pal,
        );
        let n = self.samples.len();
        if n == 0 {
            return;
        }
        let inner = rect.shrink2(Vec2::new(8.0, 12.0));
        let (cy, half) = (inner.center().y, inner.height() * 0.5);
        p.clipped(inner, |p| {
            if self.bars {
                let cols = (inner.width() / 2.0) as usize;
                for i in 0..cols {
                    let t = i as f32 / cols.max(1) as f32;
                    let a = self.samples[((t * n as f32) as usize).min(n - 1)]
                        .abs()
                        .min(1.0);
                    let x = inner.left() + i as f32 * 2.0 + 1.0;
                    let c = mix(shade(tint, -0.1), shade(tint, 0.35), a);
                    p.line_segment(
                        [Pos2::new(x, cy - a * half), Pos2::new(x, cy + a * half)],
                        Stroke::new(1.0, c),
                    );
                }
                p.line_segment(
                    [Pos2::new(inner.left(), cy), Pos2::new(inner.right(), cy)],
                    Stroke::new(1.0, alpha(tint, 0.35)),
                );
            } else {
                let pts: Vec<Pos2> = (0..n)
                    .map(|i| {
                        Pos2::new(
                            inner.left() + inner.width() * i as f32 / (n - 1).max(1) as f32,
                            cy - self.samples[i].clamp(-1.0, 1.0) * half,
                        )
                    })
                    .collect();
                p.glow_curve(&pts, 1.5, shade(tint, 0.2), 4.0);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, drag_to, press, release};
    use ichos_params::IntParam;

    const RECT: Rect = Rect {
        min: Pos2::ZERO,
        max: Pos2::new(130.0, 92.0),
    };

    #[test]
    fn a_display_drags_its_value_and_its_tabs_click() {
        let mut b = Bench::new();
        let (mut v, mut tab) = (0.0, 0);
        b.frame(press(60.0, 60.0), |ui| {
            ValueDisplay::value(&mut v, 0.0..=1.0).show(ui, RECT)
        });
        b.frame(drag_to(60.0, 40.0), |ui| {
            ValueDisplay::value(&mut v, 0.0..=1.0).show(ui, RECT)
        });
        b.frame(release(60.0, 40.0), |ui| {
            ValueDisplay::value(&mut v, 0.0..=1.0).show(ui, RECT)
        });
        assert!((v - 0.1).abs() < 1e-4);
        // A click on the second tab picks it and leaves the value alone.
        let r = b.frame(press(60.0, 14.0), |ui| {
            ValueDisplay::value(&mut v, 0.0..=1.0)
                .tabs(&["FREQ", "NOTE"], &mut tab)
                .show(ui, RECT)
        });
        assert_eq!(tab, 1);
        assert!(r.changed && !r.dragged);
    }

    #[test]
    fn a_selector_steps_by_halves_and_wraps() {
        let mut b = Bench::new();
        let param = IntParam::new("wave", "Wave", 0, 0..=2);
        b.frame(press(10.0, 46.0), |ui| Selector::new(&param).show(ui, RECT));
        assert_eq!(param.value(), 2);
        b.frame(press(120.0, 46.0), |ui| {
            Selector::new(&param).show(ui, RECT)
        });
        assert_eq!(param.value(), 0);
        let mut i = 0;
        b.frame(press(10.0, 46.0), |ui| {
            Selector::new(Choice::index(&mut i, &["A", "B"]))
                .wrap(false)
                .show(ui, RECT)
        });
        assert_eq!(i, 0);
    }
}
