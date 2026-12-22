//! A scrolling, filterable list of parameters: for hosted plugins and any
//! device with more parameters than fit as knobs.

use crate::paint::alpha;
use crate::skin::ListBarLook;
use crate::ui::{Id, Ui};
use crate::value::Binding;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_params::Param;
use ichos_wgpu_baseview::baseview::MouseCursor;

/// One row of a [`ParameterList`] of values of your own.
#[derive(Clone, Debug, PartialEq)]
pub struct ListRow {
    /// Your identifier, reported back in [`ParamEdit`]s.
    pub id: u32,
    pub name: String,
    /// Normalised, 0..=1.
    pub value: f32,
    /// Normalised default, restored by a double-click.
    pub default: f32,
    /// The value as text ("-6.0 dB"); empty shows a percentage.
    pub text: String,
    /// Shown dimmed, and can't be edited (meters, plugin outputs).
    pub read_only: bool,
}

impl ListRow {
    pub fn new(id: u32, name: impl Into<String>, value: f32) -> Self {
        Self {
            id,
            name: name.into(),
            value: value.clamp(0.0, 1.0),
            default: 0.0,
            text: String::new(),
            read_only: false,
        }
    }

    pub fn default_value(mut self, d: f32) -> Self {
        self.default = d.clamp(0.0, 1.0);
        self
    }

    pub fn text(mut self, t: impl Into<String>) -> Self {
        self.text = t.into();
        self
    }

    pub fn read_only(mut self, r: bool) -> Self {
        self.read_only = r;
        self
    }
}

/// An edit made in a [`ParameterList`] of [`ListRow`]s. A drag is
/// `Begin`, any number of `Set`s, then `End`, so a host can group
/// automation or undo; a click or double-click sends all three at once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ParamEdit {
    Begin(u32),
    /// The new normalised value.
    Set(u32, f32),
    End(u32),
}

enum Rows<'a> {
    Own(&'a mut [ListRow]),
    Params(&'a [&'a dyn Param]),
}

impl Rows<'_> {
    fn len(&self) -> usize {
        match self {
            Rows::Own(r) => r.len(),
            Rows::Params(p) => p.len(),
        }
    }

    fn name(&self, i: usize) -> String {
        match self {
            Rows::Own(r) => r[i].name.clone(),
            Rows::Params(p) => p[i].name().to_owned(),
        }
    }

    fn value(&self, i: usize) -> f32 {
        match self {
            Rows::Own(r) => r[i].value,
            Rows::Params(p) => p[i].normalized(),
        }
    }

    fn default(&self, i: usize) -> f32 {
        match self {
            Rows::Own(r) => r[i].default,
            Rows::Params(p) => p[i].default_normalized(),
        }
    }

    fn text(&self, i: usize) -> String {
        match self {
            Rows::Own(r) if r[i].text.is_empty() => format!("{:.0}%", r[i].value * 100.0),
            Rows::Own(r) => r[i].text.clone(),
            Rows::Params(p) => crate::value_text(p[i]),
        }
    }

    fn read_only(&self, i: usize) -> bool {
        match self {
            Rows::Own(r) => r[i].read_only,
            Rows::Params(_) => false,
        }
    }
}

/// What happened to a row this frame.
enum Act {
    Begin,
    Set(f32),
    End,
}

/// Rows of name, value bar and readout, scrolled with the wheel or the
/// scroll bar, with an optional filter. Drag a bar sideways to change it
/// (Shift for fine control), click to jump, double-click to restore the
/// default. Only the visible rows are drawn, so plugins with thousands of
/// parameters stay cheap.
///
/// List your plugin's parameters with [`params`](Self::params) (edits go
/// to the host), or rows of your own with [`new`](Self::new), whose edits
/// come back from [`show`](Self::show):
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, rows: &mut [ichos_vello::ListRow], filter: &mut String) {
/// use ichos_vello::{ParamEdit, ParameterList, Pos2, Rect, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(280.0, 200.0));
/// for edit in ParameterList::new(rows).filter(filter).show(ui, rect) {
///     if let ParamEdit::Set(id, v) = edit { /* send it to the plugin */ }
/// }
/// # }
/// ```
pub struct ParameterList<'a> {
    rows: Rows<'a>,
    filter: Option<&'a mut String>,
    row_height: f32,
    accent: Option<Color32>,
    id: Option<Id>,
}

impl std::fmt::Debug for ParameterList<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ParameterList")
            .field("rows", &self.rows.len())
            .finish_non_exhaustive()
    }
}

/// The filter box's height.
const FILTER_H: f32 = 24.0;
/// The scroll bar's width.
const BAR_W: f32 = 6.0;

impl<'a> ParameterList<'a> {
    /// A list of rows of your own.
    pub fn new(rows: &'a mut [ListRow]) -> Self {
        Self::with_rows(Rows::Own(rows))
    }

    /// A list of parameters, edited through the host.
    pub fn params(params: &'a [&'a dyn Param]) -> Self {
        Self::with_rows(Rows::Params(params))
    }

    fn with_rows(rows: Rows<'a>) -> Self {
        Self {
            rows,
            filter: None,
            row_height: 20.0,
            accent: None,
            id: None,
        }
    }

    /// Shows only rows whose names contain `text`, ignoring case, with a
    /// box to type it in (where the egui overlay is on).
    pub fn filter(mut self, text: &'a mut String) -> Self {
        self.filter = Some(text);
        self
    }

    pub fn row_height(mut self, h: f32) -> Self {
        self.row_height = h.max(14.0);
        self
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    /// Its identity, for its scroll position: needed when the list moves
    /// or there are several.
    pub fn id(mut self, id: impl std::hash::Hash) -> Self {
        self.id = Some(Id::new(("param_list", Id::new(id))));
        self
    }

    /// Handles the mouse and draws the list in `rect`. Returns the edits
    /// to rows of your own (none for parameters, whose edits go to the
    /// host).
    pub fn show(mut self, ui: &mut Ui<'_>, rect: Rect) -> Vec<ParamEdit> {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let accent = self.accent.unwrap_or(pal.accent);
        let id = self
            .id
            .unwrap_or_else(|| Id::new(("param_list", rect.min.x.to_bits(), rect.min.y.to_bits())));
        let font = theme
            .typography
            .label()
            .size(theme.typography.label_size * 1.15);
        let mut edits = Vec::new();

        let mut body = rect;
        let needle = match self.filter.take() {
            Some(text) => {
                let filter_rect = Rect::from_min_size(rect.min, Vec2::new(rect.width(), FILTER_H));
                body.min.y += FILTER_H + 4.0;
                filter_box(ui, id, filter_rect, text, &font);
                text.trim().to_lowercase()
            }
            None => String::new(),
        };
        let shown: Vec<usize> = (0..self.rows.len())
            .filter(|&i| needle.is_empty() || self.rows.name(i).to_lowercase().contains(&needle))
            .collect();
        if shown.is_empty() {
            let msg = if self.rows.len() == 0 {
                "No parameters"
            } else {
                "No match"
            };
            ui.text(
                body.left_top() + Vec2::new(4.0, 4.0),
                Align2::LEFT_TOP,
                msg,
                &font.color(pal.text_dim),
            );
            return edits;
        }

        // Scrolling.
        let row_h = self.row_height;
        let content = shown.len() as f32 * row_h;
        let max_scroll = (content - body.height()).max(0.0);
        let scrolls = max_scroll > 0.0;
        let rows_rect = if scrolls {
            Rect::from_min_max(
                body.min,
                Pos2::new(body.right() - BAR_W - 3.0, body.bottom()),
            )
        } else {
            body
        };
        let track = Rect::from_min_max(Pos2::new(body.right() - BAR_W, body.top()), body.max);
        let thumb_h = (body.height() * body.height() / content.max(1.0))
            .max(18.0)
            .min(track.height());
        let mut scroll = *ui.state::<f32>(id);
        if ui.hovers(body) && ui.input().scroll != 0.0 {
            scroll -= ui.input().scroll * row_h * 2.0;
        }
        if scrolls {
            let bar = ui.drag_area(id.with("bar"), |p| track.contains(p));
            if bar.dragging {
                scroll += bar.delta.y * content / body.height();
            }
        }
        scroll = scroll.clamp(0.0, max_scroll);
        *ui.state::<f32>(id) = scroll;

        // The rows in view: handle the mouse first, then draw.
        let first = (scroll / row_h).floor() as usize;
        let last = (((scroll + body.height()) / row_h).ceil() as usize).min(shown.len());
        let mut hovered_row = None;
        for (k, &i) in shown.iter().enumerate().take(last).skip(first) {
            let top = body.top() + k as f32 * row_h - scroll;
            let row = Rect::from_min_size(
                Pos2::new(rows_rect.left(), top),
                Vec2::new(rows_rect.width(), row_h),
            );
            let visible = row.intersect(rows_rect);
            let bar = bar_rect(row);
            if self.rows.read_only(i) {
                if ui.hovers(visible) {
                    hovered_row = Some(i);
                }
                continue;
            }
            let drag = ui.drag_area(id.with(("row", i)), |p| visible.contains(p));
            if drag.hovered || drag.dragging {
                hovered_row = Some(i);
                ui.set_cursor(MouseCursor::EwResize);
            }
            let mut acts = Vec::new();
            if drag.started {
                acts.push(Act::Begin);
                if drag.double_clicked || ui.input().alt {
                    acts.push(Act::Set(self.rows.default(i)));
                } else if let Some(p) = drag.pos.filter(|p| bar.contains(*p)) {
                    acts.push(Act::Set((p.x - bar.left()) / bar.width().max(1.0)));
                }
            } else if drag.dragging && drag.delta.x != 0.0 {
                let fine = if ui.input().shift { 0.1 } else { 1.0 };
                acts.push(Act::Set(
                    self.rows.value(i) + drag.delta.x / bar.width().max(1.0) * fine,
                ));
            }
            if drag.stopped {
                acts.push(Act::End);
            }
            for act in acts {
                apply(ui, &mut self.rows, i, act, &mut edits);
            }
        }

        let mut p = ui.painter();
        p.clipped(rows_rect, |p| {
            for (k, &i) in shown.iter().enumerate().take(last).skip(first) {
                let top = body.top() + k as f32 * row_h - scroll;
                let row = Rect::from_min_size(
                    Pos2::new(rows_rect.left(), top),
                    Vec2::new(rows_rect.width(), row_h),
                );
                let dim = if self.rows.read_only(i) { 0.5 } else { 1.0 };
                if hovered_row == Some(i) {
                    p.rect_filled(row, 3.0, alpha(pal.highlight, 0.25));
                }
                let name_w = name_width(row);
                let mut name_end = row.left() + 4.0;
                p.clipped(
                    Rect::from_min_size(row.min, Vec2::new(name_w, row_h)),
                    |p| {
                        name_end = p
                            .text(
                                Pos2::new(row.left() + 4.0, row.center().y),
                                Align2::LEFT_CENTER,
                                &self.rows.name(i),
                                &font.color(alpha(pal.text, dim)),
                            )
                            .right()
                            .min(row.left() + name_w);
                    },
                );
                let text_rect = Rect::from_min_max(
                    Pos2::new(row.right() - text_width(row), row.top()),
                    row.max,
                );
                let mut text_start = row.right() - 4.0;
                p.clipped(text_rect, |p| {
                    text_start = p
                        .text(
                            Pos2::new(row.right() - 4.0, row.center().y),
                            Align2::RIGHT_CENTER,
                            &self.rows.text(i),
                            &font.color(alpha(pal.text_dim, if dim < 1.0 { 0.7 } else { 1.0 })),
                        )
                        .left()
                        .max(text_rect.left());
                });
                theme.skin.list_bar(
                    p,
                    &ListBarLook {
                        row,
                        bar: bar_rect(row),
                        name_end,
                        text_start,
                        value: self.rows.value(i).clamp(0.0, 1.0),
                        default: self.rows.default(i),
                        accent,
                        read_only: dim < 1.0,
                    },
                    pal,
                );
            }
        });
        if scrolls {
            p.rect_filled(track, BAR_W / 2.0, alpha(pal.well, 0.8));
            let t = scroll / max_scroll;
            let thumb = Rect::from_min_size(
                Pos2::new(track.left(), track.top() + t * (track.height() - thumb_h)),
                Vec2::new(BAR_W, thumb_h),
            );
            p.rect_filled(thumb, BAR_W / 2.0, alpha(pal.text_dim, 0.7));
        }
        edits
    }
}

fn name_width(row: Rect) -> f32 {
    (row.width() * 0.42).clamp(60.0, 180.0)
}

fn text_width(row: Rect) -> f32 {
    (row.width() * 0.22).clamp(44.0, 90.0)
}

fn bar_rect(row: Rect) -> Rect {
    Rect::from_min_max(
        Pos2::new(row.left() + name_width(row) + 4.0, row.top() + 4.0),
        Pos2::new(row.right() - text_width(row) - 4.0, row.bottom() - 4.0),
    )
}

fn apply(ui: &Ui<'_>, rows: &mut Rows<'_>, i: usize, act: Act, edits: &mut Vec<ParamEdit>) {
    match rows {
        Rows::Own(r) => {
            let row = &mut r[i];
            match act {
                Act::Begin => edits.push(ParamEdit::Begin(row.id)),
                Act::Set(v) => {
                    let v = v.clamp(0.0, 1.0);
                    if v != row.value {
                        row.value = v;
                        edits.push(ParamEdit::Set(row.id, v));
                    }
                }
                Act::End => edits.push(ParamEdit::End(row.id)),
            }
        }
        Rows::Params(p) => {
            let mut b = Binding::Param(p[i]);
            match act {
                Act::Begin => b.begin(ui.host()),
                Act::Set(v) => {
                    let t = b.snap(v.clamp(0.0, 1.0));
                    if t != b.normalized() {
                        b.set(ui.host(), t);
                    }
                }
                Act::End => b.end(ui.host()),
            }
        }
    }
}

/// The filter box: an egui text field where the overlay is on, otherwise
/// the filter as text.
#[cfg_attr(not(feature = "egui"), allow(clippy::ptr_arg))]
fn filter_box(ui: &mut Ui<'_>, id: Id, rect: Rect, text: &mut String, font: &crate::TextStyle) {
    let pal = ui.theme().palette.clone();
    #[cfg(feature = "egui")]
    if ui.egui_ctx().is_some() {
        ui.egui_in(("param_list_filter", id), rect, |eui| {
            eui.add(
                egui::TextEdit::singleline(text)
                    .hint_text("Filter parameters")
                    .desired_width(rect.width() - 8.0),
            );
        });
        return;
    }
    let _ = id;
    let mut p = ui.painter();
    p.rect_filled(rect, 4.0, pal.well);
    let (shown, color) = if text.is_empty() {
        ("Filter parameters", pal.text_dim)
    } else {
        (text.as_str(), pal.text)
    };
    p.text(
        Pos2::new(rect.left() + 6.0, rect.center().y),
        Align2::LEFT_CENTER,
        shown,
        &font.color(color),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Input;
    use crate::testing::{Bench, at, drag_to, press, release};
    use ichos_params::{FloatParam, FloatRange};

    const RECT: Rect = Rect {
        min: Pos2::ZERO,
        max: Pos2::new(300.0, 100.0),
    };

    fn rows() -> Vec<ListRow> {
        (0..20)
            .map(|i| ListRow::new(i, format!("Param {i}"), 0.5))
            .collect()
    }

    #[test]
    fn a_click_on_a_bar_jumps_and_a_drag_moves_it() {
        let mut b = Bench::new();
        let mut rows = rows();
        let bar = bar_rect(Rect::from_min_size(Pos2::ZERO, Vec2::new(291.0, 20.0)));
        let x = bar.left() + bar.width() * 0.25;
        let e = b.frame(press(x, 10.0), |ui| {
            ParameterList::new(&mut rows).show(ui, RECT)
        });
        assert_eq!(e[0], ParamEdit::Begin(0));
        assert!(matches!(e[1], ParamEdit::Set(0, v) if (v - 0.25).abs() < 1e-3));
        let dx = bar.width() * 0.5;
        let e = b.frame(drag_to(x + dx, 10.0), |ui| {
            ParameterList::new(&mut rows).show(ui, RECT)
        });
        assert!(matches!(e[0], ParamEdit::Set(0, v) if (v - 0.75).abs() < 1e-3));
        let e = b.frame(release(x + dx, 10.0), |ui| {
            ParameterList::new(&mut rows).show(ui, RECT)
        });
        assert_eq!(e, [ParamEdit::End(0)]);
    }

    #[test]
    fn the_wheel_scrolls_and_the_filter_narrows() {
        let mut b = Bench::new();
        let mut rows = rows();
        let scroll = Input {
            scroll: -1.0,
            ..at(20.0, 50.0)
        };
        b.frame(scroll, |ui| ParameterList::new(&mut rows).show(ui, RECT));
        // Scrolled two rows: the top row is now row 2.
        let e = b.frame(press(20.0, 5.0), |ui| {
            ParameterList::new(&mut rows).show(ui, RECT)
        });
        assert_eq!(e[0], ParamEdit::Begin(2));
        b.frame(release(20.0, 5.0), |ui| {
            ParameterList::new(&mut rows).show(ui, RECT)
        });

        let mut filter = "param 1".to_owned();
        let mut b = Bench::new();
        let e = b.frame(press(20.0, FILTER_H + 4.0 + 25.0), |ui| {
            ParameterList::new(&mut rows)
                .filter(&mut filter)
                .show(ui, RECT)
        });
        // Rows 1, 10, 11...: the second shown is row 10.
        assert_eq!(e[0], ParamEdit::Begin(10));
    }

    #[test]
    fn parameters_are_edited_through_the_host() {
        let mut b = Bench::new();
        let gain = FloatParam::new(
            "gain",
            "Gain",
            0.0,
            FloatRange::Linear { min: 0.0, max: 1.0 },
        );
        let params: [&dyn Param; 1] = [&gain];
        let r = Rect::from_min_size(Pos2::ZERO, Vec2::new(300.0, 100.0));
        let bar = bar_rect(Rect::from_min_size(Pos2::ZERO, Vec2::new(300.0, 20.0)));
        b.frame(press(bar.center().x, 10.0), |ui| {
            ParameterList::params(&params).show(ui, r)
        });
        b.frame(release(bar.center().x, 10.0), |ui| {
            ParameterList::params(&params).show(ui, r)
        });
        assert_eq!(b.host.take(), ["begin", "set 0.500", "end"]);
    }
}
