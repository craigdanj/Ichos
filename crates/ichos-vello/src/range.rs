//! Two-ended controls: a range slider, and a high-pass / low-pass strip.

use crate::paint::{Stroke, alpha, mix};
use crate::skin::{HandleLook, Interaction, SurfaceKind, SurfaceLook};
use crate::ui::{Id, PointerDrag, Response, Ui};
use crate::value::{Binding, format_hz};
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;
use std::ops::RangeInclusive;

/// Which end a two-ended control's drag moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum End {
    #[default]
    Low,
    High,
}

/// Drags whichever end the press landed nearer; `to_norm` turns a pointer
/// x into a value, 0..=1, and `x_of` the reverse. The low end stays below
/// the high one by `min_gap` (normalised).
#[allow(clippy::too_many_arguments)]
fn drag_ends(
    ui: &mut Ui<'_>,
    id: Id,
    drag: &PointerDrag,
    low: &mut Binding<'_>,
    high: &mut Binding<'_>,
    x_of: impl Fn(f32) -> f32,
    to_norm: impl Fn(f32) -> f32,
    min_gap: f32,
) -> bool {
    let mut changed = false;
    if drag.started
        && let Some(p) = drag.origin
    {
        let (xl, xh) = (x_of(low.normalized()), x_of(high.normalized()));
        let end = if (p.x - xl).abs() <= (p.x - xh).abs() && p.x <= xh.max(xl + 1.0) {
            End::Low
        } else {
            End::High
        };
        *ui.state::<End>(id) = end;
        match end {
            End::Low => low.begin(ui.host()),
            End::High => high.begin(ui.host()),
        }
    }
    let end = *ui.state::<End>(id);
    if drag.dragging
        && !drag.started
        && let Some(p) = drag.pos
    {
        let t = to_norm(p.x);
        changed = match end {
            End::Low => {
                let t = low.snap(t.min(high.normalized() - min_gap).clamp(0.0, 1.0));
                low.set(ui.host(), t)
            }
            End::High => {
                let t = high.snap(t.max(low.normalized() + min_gap).clamp(0.0, 1.0));
                high.set(ui.host(), t)
            }
        };
    }
    if drag.stopped {
        match end {
            End::Low => low.end(ui.host()),
            End::High => high.end(ui.host()),
        }
    }
    changed
}

/// A horizontal slider with low and high thumbs, each a parameter or a
/// number of your own (with the same range).
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, mut lo: f32, mut hi: f32) {
/// use ichos_vello::{Pos2, RangeSlider, Rect, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(220.0, 26.0));
/// RangeSlider::values(&mut lo, &mut hi, 0.0..=1.0).show(ui, rect);
/// # }
/// ```
pub struct RangeSlider<'a> {
    tooltip: Option<String>,
    low: Binding<'a>,
    high: Binding<'a>,
    accent: Option<Color32>,
    id: Option<Id>,
}

impl std::fmt::Debug for RangeSlider<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RangeSlider")
            .field("low", &self.low)
            .field("high", &self.high)
            .finish_non_exhaustive()
    }
}

impl<'a> RangeSlider<'a> {
    /// Help shown in a box by the pointer once it rests on the control
    /// for a moment.
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    pub fn new(low: impl Into<Binding<'a>>, high: impl Into<Binding<'a>>) -> Self {
        Self {
            tooltip: None,
            low: low.into(),
            high: high.into(),
            accent: None,
            id: None,
        }
    }

    /// Two numbers of your own in `range`.
    pub fn values(low: &'a mut f32, high: &'a mut f32, range: RangeInclusive<f32>) -> Self {
        Self::new(
            Binding::value(low, range.clone()),
            Binding::value(high, range),
        )
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// Handles the mouse and draws it across `rect`.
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
        let pal = &theme.palette;
        let track = Rect::from_center_size(rect.center(), Vec2::new(rect.width(), 10.0));
        let (x0, w) = (track.left() + 9.0, track.width() - 18.0);
        let x_of = |t: f32| x0 + w * t.clamp(0.0, 1.0);
        let to_norm = |x: f32| ((x - x0) / w).clamp(0.0, 1.0);
        let id = self.id.unwrap_or_else(|| match self.low.param() {
            Some(p) => Id::param(p).with("range"),
            None => Id::new(("range_slider", rect.min.x.to_bits(), rect.min.y.to_bits())),
        });
        let drag = ui.drag_area(id, |p| rect.contains(p));
        let changed = drag_ends(
            ui,
            id,
            &drag,
            &mut self.low,
            &mut self.high,
            x_of,
            to_norm,
            0.0,
        );
        if drag.hovered || drag.dragging {
            ui.set_cursor(MouseCursor::EwResize);
        }
        let accent = self.accent.unwrap_or(pal.accent);
        let (a, b) = (x_of(self.low.normalized()), x_of(self.high.normalized()));
        let mut p = ui.painter();
        theme.skin.surface(
            &mut p,
            &SurfaceLook {
                rect: track,
                radius: 5.0,
                kind: SurfaceKind::Well,
                tint: None,
            },
            pal,
        );
        let cy = track.center().y;
        p.glow_line(
            Pos2::new(a, cy),
            Pos2::new(b, cy),
            3.0,
            accent,
            theme.skin.glow(),
        );
        for x in [a, b] {
            theme.skin.handle(
                &mut p,
                &HandleLook {
                    center: Pos2::new(x, cy),
                    radius: 8.0,
                    color: accent,
                    selected: false,
                    state: Interaction {
                        hovered: drag.hovered,
                        active: drag.dragging,
                        ..Interaction::idle()
                    },
                },
                pal,
            );
        }
        Response {
            rect,
            hovered: drag.hovered,
            dragged: drag.dragging,
            changed,
            clicked: drag.started,
        }
    }
}

/// A compact high-pass / low-pass strip: drag either side of its curve.
/// Each cutoff is a parameter or a number of your own, in hertz.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, mut hp: f32, mut lp: f32) {
/// use ichos_vello::{FilterRange, Pos2, Rect, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(280.0, 56.0));
/// FilterRange::values(&mut hp, &mut lp).show(ui, rect);
/// # }
/// ```
pub struct FilterRange<'a> {
    tooltip: Option<String>,
    low: Binding<'a>,
    high: Binding<'a>,
    labels: Option<(String, String)>,
    accent: Option<Color32>,
    id: Option<Id>,
}

impl std::fmt::Debug for FilterRange<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilterRange")
            .field("low", &self.low)
            .field("high", &self.high)
            .finish_non_exhaustive()
    }
}

impl<'a> FilterRange<'a> {
    /// Help shown in a box by the pointer once it rests on the control
    /// for a moment.
    pub fn tooltip(mut self, text: impl Into<String>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// The high-pass and low-pass cutoffs. Bind parameters with a
    /// logarithmic range so the strip reads as a spectrum.
    pub fn new(low_cut: impl Into<Binding<'a>>, high_cut: impl Into<Binding<'a>>) -> Self {
        Self {
            tooltip: None,
            low: low_cut.into(),
            high: high_cut.into(),
            labels: Some(("HP".into(), "LP".into())),
            accent: None,
            id: None,
        }
    }

    /// Two numbers of your own, 20 Hz to 20 kHz on a logarithmic scale.
    pub fn values(low_cut: &'a mut f32, high_cut: &'a mut f32) -> Self {
        Self::freq_values(low_cut, high_cut, 20.0..=20_000.0)
    }

    /// Two numbers of your own in `range`, on a logarithmic scale.
    pub fn freq_values(
        low_cut: &'a mut f32,
        high_cut: &'a mut f32,
        range: RangeInclusive<f32>,
    ) -> Self {
        let range = range.start().max(1.0)..=*range.end();
        let log = |v: &'a mut f32| {
            let mut b = Binding::value(v, range.clone());
            if let Some(r) = b.range_mut() {
                r.scale = crate::value::Scale::Log;
            }
            b
        };
        Self::new(log(low_cut), log(high_cut))
    }

    /// The captions under its two ends ("HP" and "LP" unless set); `None`
    /// leaves them out.
    pub fn labels(mut self, l: Option<(&str, &str)>) -> Self {
        self.labels = l.map(|(a, b)| (a.to_string(), b.to_string()));
        self
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// Handles the mouse and draws it in `outer`, its captions included.
    pub fn show(mut self, ui: &mut Ui<'_>, outer: Rect) -> Response {
        let tip = self.tooltip.take();
        let r = self.show_untipped(ui, outer);
        if let Some(t) = tip {
            ui.tooltip(r.rect, t);
        }
        r
    }

    fn show_untipped(mut self, ui: &mut Ui<'_>, outer: Rect) -> Response {
        let theme = ui.theme().clone();
        let (pal, ty) = (&theme.palette, &theme.typography);
        let cap_h = if self.labels.is_some() {
            ty.label_size + 8.0
        } else {
            0.0
        };
        let rect = Rect::from_min_max(outer.min, Pos2::new(outer.right(), outer.bottom() - cap_h));
        let inner = rect.shrink2(Vec2::new(rect.height() * 0.5, 4.0));
        let x_of = |t: f32| inner.left() + inner.width() * t.clamp(0.0, 1.0);
        let to_norm = |x: f32| ((x - inner.left()) / inner.width()).clamp(0.0, 1.0);
        let id = self.id.unwrap_or_else(|| match self.low.param() {
            Some(p) => Id::param(p).with("filter_range"),
            None => Id::new(("filter_range", rect.min.x.to_bits(), rect.min.y.to_bits())),
        });
        let drag = ui.drag_area(id, |p| rect.contains(p));
        let changed = drag_ends(
            ui,
            id,
            &drag,
            &mut self.low,
            &mut self.high,
            x_of,
            to_norm,
            0.02,
        );
        if drag.hovered || drag.dragging {
            ui.set_cursor(MouseCursor::EwResize);
        }

        let accent = self.accent.unwrap_or(pal.text_dim);
        let (xl, xh) = (x_of(self.low.normalized()), x_of(self.high.normalized()));
        let mut p = ui.painter();
        theme.skin.surface(
            &mut p,
            &SurfaceLook {
                rect,
                radius: rect.height() * 0.5,
                kind: SurfaceKind::Well,
                tint: None,
            },
            pal,
        );
        let base = inner.bottom() - 1.0;
        let peak = inner.top() + inner.height() * 0.3;
        // A band-pass silhouette with soft skirts.
        let pts: Vec<Pos2> = (0..=80)
            .map(|i| {
                let x = inner.left() + inner.width() * i as f32 / 80.0;
                let s = ((x - xl) / 14.0).tanh().max(0.0) * ((xh - x) / 14.0).tanh().max(0.0);
                let wobble = 0.08 * ((x * 0.37).sin() * (x * 0.11).cos());
                Pos2::new(
                    x,
                    base - (base - peak) * (s * (1.0 + wobble)).clamp(0.0, 1.0),
                )
            })
            .collect();
        let fill = mix(pal.well, accent, 0.35);
        p.fill_under(&pts, base, fill, alpha(fill, 0.4));
        p.line(
            &pts,
            Stroke::new(1.2, alpha(mix(accent, pal.text, 0.3), 0.7)),
        );
        let font = ty.scale().size(ty.scale_size * 0.95).color(pal.text_dim);
        let hz = |b: &Binding<'_>| match b.param() {
            Some(_) => b.text(),
            None => format_hz(b.plain()),
        };
        p.text(
            Pos2::new(rect.left() + 12.0, rect.center().y),
            Align2::LEFT_CENTER,
            &hz(&self.low),
            &font,
        );
        p.text(
            Pos2::new(rect.right() - 12.0, rect.center().y),
            Align2::RIGHT_CENTER,
            &hz(&self.high),
            &font,
        );
        if let Some((a, b)) = &self.labels {
            let label = ty.label().color(mix(pal.text_dim, pal.text, 0.5));
            p.engraved_text(
                Pos2::new(rect.left() + 10.0, outer.bottom()),
                Align2::LEFT_BOTTOM,
                a,
                &label,
            );
            p.engraved_text(
                Pos2::new(rect.right() - 10.0, outer.bottom()),
                Align2::RIGHT_BOTTOM,
                b,
                &label,
            );
        }
        Response {
            rect: outer,
            hovered: drag.hovered,
            dragged: drag.dragging,
            changed,
            clicked: drag.started,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Bench, drag_to, press, release};

    #[test]
    fn each_thumb_drags_and_they_dont_cross() {
        let mut b = Bench::new();
        let (mut lo, mut hi) = (0.2, 0.8);
        // The track runs from x = 9 to 109: 100 px.
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(118.0, 26.0));
        let draw = |ui: &mut Ui<'_>, lo: &mut f32, hi: &mut f32| {
            RangeSlider::values(lo, hi, 0.0..=1.0).show(ui, rect)
        };
        b.frame(press(30.0, 13.0), |ui| draw(ui, &mut lo, &mut hi));
        b.frame(drag_to(49.0, 13.0), |ui| draw(ui, &mut lo, &mut hi));
        b.frame(release(49.0, 13.0), |ui| draw(ui, &mut lo, &mut hi));
        assert!((lo - 0.4).abs() < 1e-4 && hi == 0.8);
        b.frame(press(88.0, 13.0), |ui| draw(ui, &mut lo, &mut hi));
        b.frame(drag_to(20.0, 13.0), |ui| draw(ui, &mut lo, &mut hi));
        assert!((hi - 0.4).abs() < 1e-4 && (lo - 0.4).abs() < 1e-4);
    }

    #[test]
    fn a_filter_range_moves_its_nearer_cutoff() {
        let mut b = Bench::new();
        let (mut hp, mut lp) = (20.0, 20_000.0);
        // 40 px tall with captions: the strip is 23 tall, inset 11.5 each side.
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(223.0, 40.0));
        let draw = |ui: &mut Ui<'_>, hp: &mut f32, lp: &mut f32| {
            FilterRange::values(hp, lp).show(ui, rect)
        };
        b.frame(press(15.0, 10.0), |ui| draw(ui, &mut hp, &mut lp));
        b.frame(drag_to(111.5, 10.0), |ui| draw(ui, &mut hp, &mut lp));
        b.frame(release(111.5, 10.0), |ui| draw(ui, &mut hp, &mut lp));
        assert!(hp > 400.0 && hp < 1000.0, "{hp}");
        assert_eq!(lp, 20_000.0);
    }
}
