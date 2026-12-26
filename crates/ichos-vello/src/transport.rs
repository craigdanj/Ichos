//! A number box, and a transport bar: play, stop, record, loop, the song
//! position, the tempo and tap tempo.

use crate::button::{IconButton, PillButton};
use crate::icons::Icon;
use crate::paint::mix;
use crate::skin::{DisplayLook, Interaction, SurfaceKind, SurfaceLook};
use crate::theme::Accent;
use crate::ui::{Id, Response, Ui};
use crate::value::Binding;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;
use std::time::Instant;

/// A compact number field, for a parameter or a number of your own: drag
/// it (right or up) to scrub, Shift for fine steps. Double-click to type a
/// value in when the editor has its egui overlay; a parameter's box also
/// gets its right-click menu.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, mut bpm: f32) {
/// use ichos_vello::{NumberBox, Pos2, Rect, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(104.0, 30.0));
/// NumberBox::value(&mut bpm, 20.0..=300.0).label("BPM").decimals(1).show(ui, rect);
/// # }
/// ```
pub struct NumberBox<'a> {
    value: Binding<'a>,
    speed: Option<f32>,
    decimals: usize,
    label: Option<String>,
    unit: String,
    id: Option<Id>,
}

impl std::fmt::Debug for NumberBox<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NumberBox")
            .field("value", &self.value)
            .finish_non_exhaustive()
    }
}

/// What a [`NumberBox`] keeps between frames: the text being typed.
#[derive(Debug, Default)]
struct Entry(Option<String>);

impl<'a> NumberBox<'a> {
    pub fn new(value: impl Into<Binding<'a>>) -> Self {
        Self {
            value: value.into(),
            speed: None,
            decimals: 1,
            label: None,
            unit: String::new(),
            id: None,
        }
    }

    /// A number of your own in `range`.
    pub fn value(value: &'a mut f32, range: std::ops::RangeInclusive<f32>) -> Self {
        Self::new(Binding::value(value, range))
    }

    /// How much a pixel of drag changes it, in its own units (the whole
    /// range over 300 pixels unless set).
    pub fn speed(mut self, s: f32) -> Self {
        self.speed = Some(s);
        self
    }

    /// Decimal places shown for a number of your own (a parameter shows
    /// its own text).
    pub fn decimals(mut self, d: usize) -> Self {
        self.decimals = d;
        self
    }

    /// A caption at its left.
    pub fn label(mut self, l: impl Into<String>) -> Self {
        self.label = Some(l.into());
        self
    }

    /// A unit after a number of your own.
    pub fn unit(mut self, u: impl Into<String>) -> Self {
        self.unit = u.into();
        self
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    fn text(&self) -> String {
        if self.value.param().is_some() {
            return self.value.text();
        }
        let v = format!("{:.*}", self.decimals, self.value.plain());
        if self.unit.is_empty() {
            v
        } else {
            format!("{v} {}", self.unit)
        }
    }

    /// Handles the mouse and draws it in `rect`.
    pub fn show(mut self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let theme = ui.theme().clone();
        let (pal, ty) = (&theme.palette, &theme.typography);
        let id = self.id.unwrap_or_else(|| match self.value.param() {
            Some(p) => Id::param(p),
            None => Id::new(("number_box", rect.min.x.to_bits(), rect.min.y.to_bits())),
        });
        let typing = ui.state::<Entry>(id).0.is_some();
        let drag = ui.drag_area(id, |p| rect.contains(p));
        let mut changed = false;
        if !typing {
            if drag.started {
                if drag.double_clicked && self.value.param().is_none() {
                    let text = format!("{:.*}", self.decimals, self.value.plain());
                    ui.state::<Entry>(id).0 = Some(text);
                } else {
                    self.value.begin(ui.host());
                }
            }
            if drag.dragging && !drag.started && drag.delta != Vec2::ZERO {
                let span = self.speed.map_or(1.0 / 300.0, |s| {
                    let a = self.value.normalized_of(self.value.plain() + s);
                    (a - self.value.normalized()).abs().max(1e-6)
                });
                let fine = if ui.input().shift { 0.1 } else { 1.0 };
                let t = self.value.normalized() + (drag.delta.x - drag.delta.y) * span * fine;
                let t = self.value.snap(t.clamp(0.0, 1.0));
                changed |= self.value.set(ui.host(), t);
            }
            if drag.stopped && !(drag.double_clicked && self.value.param().is_none()) {
                self.value.end(ui.host());
            }
            if drag.hovered || drag.dragging {
                ui.set_cursor(MouseCursor::EwResize);
            }
        }

        let mut p = ui.painter();
        theme.skin.surface(
            &mut p,
            &SurfaceLook {
                rect,
                radius: 6.0,
                kind: SurfaceKind::Well,
                tint: None,
            },
            pal,
        );
        if let Some(l) = &self.label {
            p.text(
                Pos2::new(rect.left() + 8.0, rect.center().y),
                Align2::LEFT_CENTER,
                l,
                &ty.scale().color(pal.text_dim),
            );
        }
        let font = ty.value(ty.label_size * 1.25);
        if !typing {
            let col = if drag.dragging { pal.accent } else { pal.text };
            p.text(
                Pos2::new(rect.right() - 9.0, rect.center().y),
                Align2::RIGHT_CENTER,
                &self.text(),
                &font.color(col),
            );
        }
        if typing {
            changed |= self.entry(ui, id, rect);
        }
        #[cfg(feature = "egui")]
        if let Some(param) = self.value.param() {
            crate::overlay::param_popup(ui, param, id, rect, Some(rect));
        }
        Response {
            rect,
            hovered: drag.hovered,
            dragged: drag.dragging,
            changed,
            clicked: drag.started,
        }
    }

    /// Typing a value in, over the box.
    #[cfg(feature = "egui")]
    fn entry(&mut self, ui: &mut Ui<'_>, id: Id, rect: Rect) -> bool {
        if ui.egui_ctx().is_none() {
            ui.state::<Entry>(id).0 = None;
            return false;
        }
        let mut text = ui.state::<Entry>(id).0.take().unwrap_or_default();
        let inner = rect.shrink2(Vec2::new(8.0, 5.0));
        let (commit, cancel) = ui.egui_in(("number_box", id), inner, |eui| {
            let r = eui.add(
                egui::TextEdit::singleline(&mut text)
                    .align(egui::Align2::RIGHT_CENTER)
                    .desired_width(inner.width()),
            );
            r.request_focus();
            let enter = eui.input(|i| i.key_pressed(egui::Key::Enter));
            let escape = eui.input(|i| i.key_pressed(egui::Key::Escape));
            (enter || r.lost_focus() && !escape, escape)
        });
        if !(commit || cancel) {
            ui.state::<Entry>(id).0 = Some(text);
            return false;
        }
        let number = text
            .trim()
            .trim_end_matches(self.unit.as_str())
            .trim()
            .parse::<f32>();
        match number {
            Ok(v) if commit => {
                let t = self.value.normalized_of(v).clamp(0.0, 1.0);
                self.value.set_once(ui.host(), t)
            }
            _ => false,
        }
    }

    #[cfg(not(feature = "egui"))]
    fn entry(&mut self, ui: &mut Ui<'_>, id: Id, _rect: Rect) -> bool {
        ui.state::<Entry>(id).0 = None;
        false
    }
}

/// A transport's state, which a [`TransportBar`] shows and changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Transport {
    pub playing: bool,
    pub recording: bool,
    pub looping: bool,
    pub metronome: bool,
    pub bpm: f32,
    /// The song position, in beats.
    pub position: f32,
    pub beats_per_bar: u32,
}

impl Default for Transport {
    fn default() -> Self {
        Self {
            playing: false,
            recording: false,
            looping: false,
            metronome: false,
            bpm: 120.0,
            position: 0.0,
            beats_per_bar: 4,
        }
    }
}

/// The momentary buttons a [`TransportBar`] reports; its latching ones
/// change the [`Transport`] directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportAction {
    Rewind,
    Stop,
    Forward,
    Tap,
}

/// Rewind, stop, play, record, forward, loop and metronome buttons, the song
/// position, the tempo and a tap-tempo button, in a row.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, transport: &mut ichos_vello::Transport) {
/// use ichos_vello::{Pos2, TransportBar};
/// if let Some(action) = TransportBar::new(transport).show(ui, Pos2::new(20.0, 20.0)) {
///     // rewind, stop, forward or tap
/// }
/// # }
/// ```
#[derive(Debug)]
pub struct TransportBar<'a> {
    state: &'a mut Transport,
    id: Option<Id>,
}

/// The tap-tempo button's recent taps.
#[derive(Debug, Default)]
struct Taps(Vec<Instant>);

impl<'a> TransportBar<'a> {
    pub fn new(state: &'a mut Transport) -> Self {
        Self { state, id: None }
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// How wide and tall the bar is.
    pub const SIZE: Vec2 = Vec2::new(626.0, 40.0);

    /// Handles the mouse and draws the bar with its top left at `at`
    /// ([`SIZE`](Self::SIZE) across); returns a momentary button pressed.
    pub fn show(self, ui: &mut Ui<'_>, at: Pos2) -> Option<TransportAction> {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let s = self.state;
        let id = self
            .id
            .unwrap_or_else(|| Id::new(("transport", at.x.to_bits(), at.y.to_bits())));
        let cy = at.y + Self::SIZE.y * 0.5;
        let mut x = at.x;
        let mut next = |w: f32, gap: f32| {
            let c = x + w * 0.5;
            x += w + gap;
            Pos2::new(c, cy)
        };
        let mut action = None;
        if IconButton::new(Icon::Rewind)
            .diameter(34.0)
            .show_at(ui, next(34.0, 8.0))
            .clicked
        {
            s.position = 0.0;
            action = Some(TransportAction::Rewind);
        }
        if IconButton::new(Icon::Stop)
            .diameter(34.0)
            .show_at(ui, next(34.0, 8.0))
            .clicked
        {
            s.playing = false;
            s.recording = false;
            action = Some(TransportAction::Stop);
        }
        IconButton::toggle(&mut s.playing, Icon::Play)
            .diameter(38.0)
            .accent(Accent::GREEN)
            .show_at(ui, next(38.0, 8.0));
        IconButton::toggle(&mut s.recording, Icon::Record)
            .diameter(34.0)
            .accent(Accent::RED)
            .show_at(ui, next(34.0, 8.0));
        if IconButton::new(Icon::FastForward)
            .diameter(34.0)
            .show_at(ui, next(34.0, 14.0))
            .clicked
        {
            s.position += s.beats_per_bar as f32;
            action = Some(TransportAction::Forward);
        }
        IconButton::toggle(&mut s.looping, Icon::Loop)
            .diameter(34.0)
            .accent(Accent::ORANGE)
            .show_at(ui, next(34.0, 8.0));
        IconButton::toggle(&mut s.metronome, Icon::Metronome)
            .diameter(34.0)
            .show_at(ui, next(34.0, 14.0));

        // The song position, as bar, beat and tick.
        let r = Rect::from_center_size(next(150.0, 8.0), Vec2::new(150.0, 38.0));
        let tint = if s.recording {
            Accent::RED
        } else {
            theme.skin.screen_accent(pal)
        };
        let bpb = s.beats_per_bar.max(1) as f32;
        let bar = (s.position / bpb).floor() as i32 + 1;
        let beat = (s.position % bpb).floor() as i32 + 1;
        let tick = (s.position.fract() * 960.0) as i32;
        {
            let mut p = ui.painter();
            theme.skin.display(
                &mut p,
                &DisplayLook {
                    rect: r,
                    radius: 8.0,
                    tint,
                    lit: true,
                    state: Interaction::idle(),
                },
                pal,
            );
            let font = theme.typography.value(18.0);
            p.text(
                r.center(),
                Align2::CENTER_CENTER,
                &format!("{bar:03}.{beat}.{tick:03}"),
                &font.color(mix(tint, Color32::WHITE, 0.35)),
            );
        }
        let bpm = Rect::from_center_size(next(104.0, 8.0), Vec2::new(104.0, 30.0));
        NumberBox::value(&mut s.bpm, 20.0..=300.0)
            .label("BPM")
            .speed(0.25)
            .id(id.with("bpm"))
            .show(ui, bpm);
        let tap = next(54.0, 0.0);
        if PillButton::new("TAP")
            .size(Vec2::new(54.0, 30.0))
            .show(ui, tap - Vec2::new(27.0, 15.0))
            .clicked
        {
            let now = Instant::now();
            let taps = &mut ui.state::<Taps>(id.with("tap")).0;
            taps.retain(|t| now.duration_since(*t).as_secs_f32() < 2.5);
            taps.push(now);
            if taps.len() >= 2 {
                let span = now.duration_since(taps[0]).as_secs_f32();
                s.bpm = (60.0 * (taps.len() - 1) as f32 / span).clamp(20.0, 300.0);
            }
            action = Some(TransportAction::Tap);
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Input;
    use crate::testing::{Bench, drag_to, press, release};

    #[test]
    fn dragging_a_number_box_scrubs_it() {
        let mut b = Bench::new();
        let mut v = 100.0;
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(100.0, 30.0));
        let draw = |ui: &mut Ui<'_>, v: &mut f32| {
            NumberBox::value(v, 0.0..=300.0).speed(0.5).show(ui, rect)
        };
        b.frame(press(50.0, 15.0), |ui| draw(ui, &mut v));
        b.frame(drag_to(70.0, 5.0), |ui| draw(ui, &mut v));
        b.frame(release(70.0, 5.0), |ui| draw(ui, &mut v));
        assert!((v - 115.0).abs() < 1e-3, "{v}");
        // A double-click starts typing (only with an egui overlay), and
        // leaves the value as it was.
        let double = Input {
            double_clicked: true,
            ..press(50.0, 15.0)
        };
        b.frame(double, |ui| draw(ui, &mut v));
        b.frame(release(50.0, 15.0), |ui| draw(ui, &mut v));
        assert!((v - 115.0).abs() < 1e-3);
    }

    #[test]
    fn the_transport_buttons_change_its_state() {
        let mut b = Bench::new();
        let mut t = Transport {
            position: 9.5,
            ..Transport::default()
        };
        // Play is the third button: centred at 34 + 8 + 34 + 8 + 19.
        let a = b.frame(press(103.0, 20.0), |ui| {
            TransportBar::new(&mut t).show(ui, Pos2::ZERO)
        });
        assert!(t.playing && a.is_none());
        let a = b.frame(press(17.0, 20.0), |ui| {
            TransportBar::new(&mut t).show(ui, Pos2::ZERO)
        });
        assert_eq!(a, Some(TransportAction::Rewind));
        assert_eq!(t.position, 0.0);
        let a = b.frame(press(59.0, 20.0), |ui| {
            TransportBar::new(&mut t).show(ui, Pos2::ZERO)
        });
        assert_eq!(a, Some(TransportAction::Stop));
        assert!(!t.playing);
    }
}
