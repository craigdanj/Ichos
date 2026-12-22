//! Keys: a playable keyboard, pitch and modulation wheels, and a piano
//! roll.

use crate::paint::{Stroke, alpha, mix, shade};
use crate::skin::{Interaction, KeyLook, PadKind, PadLook, SurfaceKind, SurfaceLook};
use crate::ui::{Id, Response, Ui};
use crate::value::Binding;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;
use std::f32::consts::PI;
use std::ops::RangeInclusive;

/// Whether a MIDI note is a black key.
pub fn is_black(note: u8) -> bool {
    matches!(note % 12, 1 | 3 | 6 | 8 | 10)
}

/// A note played on a [`Keyboard`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NoteEvent {
    On { note: u8, velocity: f32 },
    Off { note: u8 },
}

/// A playable piano keyboard: drag across it for a glissando. How far down
/// a key you press sets the velocity.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, held: &[u8]) {
/// use ichos_vello::{Keyboard, NoteEvent, Pos2, Rect, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(600.0, 120.0));
/// let (_, events) = Keyboard::new(48..=84).held(held).show(ui, rect);
/// for e in events {
///     if let NoteEvent::On { note, velocity } = e { /* play it */ }
/// }
/// # }
/// ```
#[derive(Debug, Clone)]
pub struct Keyboard<'a> {
    range: RangeInclusive<u8>,
    held: &'a [u8],
    scale: Option<(u8, &'a [u8])>,
    labels: bool,
    highlight: Option<Color32>,
    id: Option<Id>,
}

impl<'a> Keyboard<'a> {
    pub fn new(range: RangeInclusive<u8>) -> Self {
        Self {
            range,
            held: &[],
            scale: None,
            labels: true,
            highlight: None,
            id: None,
        }
    }

    /// Notes held elsewhere (from MIDI input, say), drawn pressed.
    pub fn held(mut self, notes: &'a [u8]) -> Self {
        self.held = notes;
        self
    }

    /// Tints a scale's notes: `root` as a pitch class (0 to 11) and its
    /// intervals.
    pub fn scale(mut self, root: u8, intervals: &'a [u8]) -> Self {
        self.scale = Some((root % 12, intervals));
        self
    }

    /// Labels each C with its octave (on by default).
    pub fn labels(mut self, on: bool) -> Self {
        self.labels = on;
        self
    }

    pub fn highlight_color(mut self, c: Color32) -> Self {
        self.highlight = Some(c);
        self
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// Each key's rectangle when drawn across `rect`.
    pub fn layout(&self, rect: Rect) -> Vec<(u8, Rect)> {
        let (lo, hi) = (*self.range.start(), *self.range.end());
        let whites = (lo..=hi).filter(|n| !is_black(*n)).count().max(1);
        let white_w = rect.width() / whites as f32;
        let (bw, bh) = (white_w * 0.62, rect.height() * 0.62);
        let mut x = rect.left();
        let mut out = Vec::new();
        for n in lo..=hi {
            if is_black(n) {
                out.push((
                    n,
                    Rect::from_min_size(Pos2::new(x - bw * 0.5, rect.top()), Vec2::new(bw, bh)),
                ));
            } else {
                out.push((
                    n,
                    Rect::from_min_size(
                        Pos2::new(x, rect.top()),
                        Vec2::new(white_w, rect.height()),
                    ),
                ));
                x += white_w;
            }
        }
        out
    }

    /// Handles the mouse and draws it across `rect`; returns the notes
    /// played this frame.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> (Response, Vec<NoteEvent>) {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let keys = self.layout(rect);
        let hit = |pos: Pos2| {
            keys.iter()
                .filter(|(n, _)| is_black(*n))
                .chain(keys.iter().filter(|(n, _)| !is_black(*n)))
                .find(|(_, r)| r.contains(pos))
                .map(|(n, r)| (*n, ((pos.y - r.top()) / r.height()).clamp(0.0, 1.0)))
        };
        let id = self
            .id
            .unwrap_or_else(|| Id::new(("keyboard", rect.min.x.to_bits(), rect.min.y.to_bits())));
        let drag = ui.drag_area(id, |p| rect.contains(p));
        let target = if drag.dragging && !drag.stopped {
            drag.pos.and_then(hit)
        } else {
            None
        };
        let current = ui.state::<Option<u8>>(id.with("note"));
        let mut events = Vec::new();
        if current
            .map(|a| Some(a) != target.map(|t| t.0))
            .unwrap_or(target.is_some())
        {
            if let Some(a) = *current {
                events.push(NoteEvent::Off { note: a });
            }
            if let Some((b, v)) = target {
                events.push(NoteEvent::On {
                    note: b,
                    velocity: 0.25 + 0.75 * v,
                });
            }
            *current = target.map(|t| t.0);
        }
        let current = *current;
        let hover = drag.pos.filter(|_| drag.hovered).and_then(hit).map(|h| h.0);
        if drag.hovered {
            ui.set_cursor(MouseCursor::Hand);
        }

        let mut p = ui.painter();
        theme.skin.surface(
            &mut p,
            &SurfaceLook {
                rect: rect.expand(4.0),
                radius: 6.0,
                kind: SurfaceKind::Well,
                tint: None,
            },
            pal,
        );
        let hl = self.highlight.unwrap_or(pal.accent);
        let in_scale = |n: u8| {
            self.scale
                .is_some_and(|(root, iv)| iv.contains(&((n + 12 - root) % 12)))
        };
        for black in [false, true] {
            for (n, r) in keys.iter().filter(|(n, _)| is_black(*n) == black) {
                let pressed = current == Some(*n) || self.held.contains(n);
                theme.skin.key(
                    &mut p,
                    &KeyLook {
                        rect: if black {
                            *r
                        } else {
                            r.shrink2(Vec2::new(0.5, 0.0))
                        },
                        black,
                        pressed,
                        highlight: (pressed || in_scale(*n)).then_some(hl),
                        state: Interaction {
                            hovered: hover == Some(*n),
                            active: pressed,
                            focused: false,
                            enabled: true,
                        },
                    },
                    pal,
                );
                if self.labels && n % 12 == 0 {
                    p.text(
                        Pos2::new(r.center().x, r.bottom() - 10.0),
                        Align2::CENTER_BOTTOM,
                        &format!("C{}", *n as i32 / 12 - 1),
                        &theme
                            .typography
                            .label()
                            .size(9.0)
                            .color(Color32::from_gray(110)),
                    );
                }
            }
        }
        // The felt strip along the top.
        let felt = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 4.0));
        p.rect_filled(
            felt,
            0.0,
            mix(Color32::from_rgb(120, 20, 30), pal.well, 0.4),
        );
        let response = Response {
            rect,
            hovered: drag.hovered,
            dragged: drag.dragging,
            changed: !events.is_empty(),
            clicked: drag.started,
        };
        (response, events)
    }
}

/// A pitch-bend or modulation wheel, for a parameter or a number of your
/// own. Drag it up and down; a pitch wheel springs back to its centre when
/// let go.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, mut bend: f32, modulation: &ichos_params::FloatParam) {
/// use ichos_vello::{Pos2, Rect, Vec2, Wheel};
/// let rect = Rect::from_min_size(Pos2::new(20.0, 20.0), Vec2::new(30.0, 140.0));
/// Wheel::pitch(&mut bend).show(ui, rect);
/// Wheel::new(modulation).label("MOD").show(ui, rect.translate(Vec2::new(40.0, 0.0)));
/// # }
/// ```
pub struct Wheel<'a> {
    value: Binding<'a>,
    spring: bool,
    label: Option<String>,
    accent: Option<Color32>,
}

impl std::fmt::Debug for Wheel<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wheel")
            .field("value", &self.value)
            .field("spring", &self.spring)
            .finish_non_exhaustive()
    }
}

impl<'a> Wheel<'a> {
    /// A wheel for `value` that stays where it's left.
    pub fn new(value: impl Into<Binding<'a>>) -> Self {
        Self {
            value: value.into(),
            spring: false,
            label: None,
            accent: None,
        }
    }

    /// A pitch wheel for a number of your own, -1..=1, springing back to 0.
    pub fn pitch(value: &'a mut f32) -> Self {
        Self {
            spring: true,
            label: Some("PITCH".into()),
            ..Self::new(Binding::value(value, -1.0..=1.0))
        }
    }

    /// A modulation wheel for a number of your own, 0..=1.
    pub fn modulation(value: &'a mut f32) -> Self {
        Self {
            label: Some("MOD".into()),
            ..Self::new(Binding::value(value, 0.0..=1.0))
        }
    }

    /// Springs back to the value's default when let go.
    pub fn spring(mut self, on: bool) -> Self {
        self.spring = on;
        self
    }

    /// A caption under it.
    pub fn label(mut self, l: impl Into<String>) -> Self {
        self.label = Some(l.into());
        self
    }

    pub fn accent(mut self, c: Color32) -> Self {
        self.accent = Some(c);
        self
    }

    /// Handles the mouse and draws it in `rect`, its caption included.
    pub fn show(mut self, ui: &mut Ui<'_>, outer: Rect) -> Response {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let label_h = if self.label.is_some() {
            theme.typography.label_size + 8.0
        } else {
            0.0
        };
        let rect = Rect::from_min_max(
            outer.min,
            Pos2::new(outer.right(), outer.bottom() - label_h),
        );
        if self.spring
            && let Some(r) = self.value.range_mut()
        {
            r.default.get_or_insert(0.0);
        }
        let id = match self.value.param() {
            Some(p) => Id::param(p),
            None => Id::new(("wheel", rect.min.x.to_bits(), rect.min.y.to_bits())),
        };
        let drag = ui.drag_area(id, |p| rect.contains(p));
        let mut changed = false;
        if drag.started {
            self.value.begin(ui.host());
        }
        if drag.dragging && drag.delta.y != 0.0 {
            let t =
                (self.value.normalized() - drag.delta.y / (rect.height() * 0.8)).clamp(0.0, 1.0);
            changed |= self.value.set(ui.host(), self.value.snap(t));
        }
        if drag.stopped {
            if self.spring {
                changed |= self.value.set(ui.host(), self.value.default_normalized());
            }
            self.value.end(ui.host());
        }
        if drag.hovered || drag.dragging {
            ui.set_cursor(MouseCursor::NsResize);
        }
        let norm = self.value.normalized();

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
        let wheel = rect.shrink2(Vec2::new(5.0, 6.0));
        // A cylinder: bright at its middle, dark at its top and bottom.
        let mid = Rect::from_min_max(wheel.min, Pos2::new(wheel.right(), wheel.center().y));
        let low = Rect::from_min_max(Pos2::new(wheel.left(), wheel.center().y), wheel.max);
        p.rrect_gradient(mid, 3.0, shade(pal.knob, -0.55), shade(pal.knob, 0.12));
        p.rrect_gradient(low, 3.0, shade(pal.knob, 0.12), shade(pal.knob, -0.55));
        // Ribs that move with the value, to show it turning.
        let ribs = 14;
        let phase = norm * 60.0;
        for i in 0..ribs {
            let a = ((i as f32 * 10.0 + phase) % (ribs as f32 * 10.0)) / (ribs as f32 * 10.0);
            let ang = (a - 0.5) * PI;
            let y = wheel.center().y + ang.sin() * wheel.height() * 0.5;
            let vis = ang.cos();
            p.line_segment(
                [
                    Pos2::new(wheel.left() + 1.0, y),
                    Pos2::new(wheel.right() - 1.0, y),
                ],
                Stroke::new(1.0, Color32::from_black_alpha((90.0 * vis) as u8)),
            );
            p.line_segment(
                [
                    Pos2::new(wheel.left() + 1.0, y + 1.0),
                    Pos2::new(wheel.right() - 1.0, y + 1.0),
                ],
                Stroke::new(1.0, Color32::from_white_alpha((14.0 * vis) as u8)),
            );
        }
        let my = wheel.center().y + ((0.5 - norm) * 0.85 * PI).sin() * -wheel.height() * 0.5;
        p.line_segment(
            [
                Pos2::new(wheel.left() + 2.0, my),
                Pos2::new(wheel.right() - 2.0, my),
            ],
            Stroke::new(3.0, self.accent.unwrap_or(pal.accent)),
        );
        if let Some(l) = &self.label {
            p.engraved_text(
                Pos2::new(outer.center().x, outer.bottom()),
                Align2::CENTER_BOTTOM,
                l,
                &theme
                    .typography
                    .label()
                    .size(theme.typography.label_size * 0.9)
                    .color(pal.text_dim),
            );
        }
        #[cfg(feature = "egui")]
        if let Some(param) = self.value.param() {
            crate::overlay::param_popup(ui, param, id, rect, None);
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

/// A note in a [`PianoRoll`]. Times are in beats.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    pub key: u8,
    pub start: f32,
    pub len: f32,
    pub velocity: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum RollDrag {
    #[default]
    None,
    Move {
        idx: usize,
        grab_beat: f32,
        grab_key: i32,
        orig: Note,
    },
    Resize {
        idx: usize,
    },
}

/// What a [`PianoRoll`] remembers between frames.
#[derive(Clone, Copy, Debug, Default)]
struct RollState {
    top_key: Option<i32>,
    selected: Option<usize>,
    drag: RollDrag,
}

/// A MIDI note editor. Double-click empty space to add a note and a note
/// to delete it; drag a note to move it and its right edge to resize it;
/// scroll to move up and down in pitch.
pub struct PianoRoll<'a> {
    notes: &'a mut Vec<Note>,
    beats: f32,
    beats_per_bar: f32,
    snap: f32,
    row_h: f32,
    playhead: Option<f32>,
    accent: Option<Color32>,
    id: Option<Id>,
}

impl std::fmt::Debug for PianoRoll<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PianoRoll")
            .field("notes", &self.notes)
            .finish_non_exhaustive()
    }
}

/// The width of a piano roll's keyboard column.
pub(crate) const KEYS_W: f32 = 44.0;

impl<'a> PianoRoll<'a> {
    pub fn new(notes: &'a mut Vec<Note>) -> Self {
        Self {
            notes,
            beats: 16.0,
            beats_per_bar: 4.0,
            snap: 0.25,
            row_h: 12.0,
            playhead: None,
            accent: None,
            id: None,
        }
    }

    /// How many beats show (16 by default).
    pub fn beats(mut self, b: f32) -> Self {
        self.beats = b.max(1.0);
        self
    }

    pub fn beats_per_bar(mut self, b: f32) -> Self {
        self.beats_per_bar = b.max(1.0);
        self
    }

    /// The grid notes snap to, in beats (0 for none).
    pub fn snap(mut self, s: f32) -> Self {
        self.snap = s.max(0.0);
        self
    }

    pub fn row_height(mut self, h: f32) -> Self {
        self.row_h = h.max(6.0);
        self
    }

    /// Where playback is, in beats.
    pub fn playhead(mut self, beat: f32) -> Self {
        self.playhead = Some(beat);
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

    /// Handles the mouse and draws it in `rect`.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> Response {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let accent = self.accent.unwrap_or(pal.accent);
        let grid = Rect::from_min_max(
            Pos2::new(rect.left() + KEYS_W, rect.top() + 2.0),
            rect.max - Vec2::splat(2.0),
        );
        let row_h = self.row_h;
        let rows = (grid.height() / row_h).floor() as i32;
        let id = self
            .id
            .unwrap_or_else(|| Id::new(("piano_roll", rect.min.x.to_bits(), rect.min.y.to_bits())));
        let notes = self.notes;
        let mut st = *ui.state::<RollState>(id);
        let default_top = notes
            .iter()
            .map(|n| n.key as i32)
            .max()
            .map_or(72, |k| (k + 4).min(127));
        let mut top_key = st.top_key.unwrap_or(default_top);
        if ui.hovers(rect) && ui.input().scroll != 0.0 {
            top_key += ui.input().scroll.round() as i32 * 2;
        }
        top_key = top_key.clamp(rows - 1, 127);
        st.top_key = Some(top_key);

        let (snap_to, beats) = (self.snap, self.beats);
        let bw = grid.width() / beats;
        let x_at = |b: f32| grid.left() + b * bw;
        let beat_at = |x: f32| (x - grid.left()) / bw;
        let y_at = |k: i32| grid.top() + (top_key - k) as f32 * row_h;
        let key_at = |y: f32| top_key - ((y - grid.top()) / row_h).floor() as i32;
        let snap = |b: f32| {
            if snap_to > 0.0 {
                (b / snap_to).round() * snap_to
            } else {
                b
            }
        };
        let note_rect = |n: &Note| {
            Rect::from_min_max(
                Pos2::new(x_at(n.start), y_at(n.key as i32) + 1.0),
                Pos2::new(x_at(n.start + n.len), y_at(n.key as i32) + row_h - 1.0),
            )
        };
        let hit =
            |pos: Pos2, notes: &[Note]| notes.iter().rposition(|n| note_rect(n).contains(pos));
        let near_edge = |p: Pos2, n: &Note| (note_rect(n).right() - p.x).abs() < 6.0;

        let drag = ui.drag_area(id.with("drag"), |p| grid.contains(p));
        let hover_pos = drag.pos.filter(|p| grid.contains(*p) && drag.hovered);
        let hovered = hover_pos.and_then(|p| hit(p, notes));
        let mut changed = false;
        if drag.started
            && let Some(p) = drag.origin
        {
            let under = hit(p, notes);
            if drag.double_clicked {
                match under {
                    Some(i) => {
                        notes.remove(i);
                        st.selected = None;
                    }
                    None => {
                        let len = if snap_to > 0.0 { snap_to.max(1.0) } else { 1.0 };
                        let start = snap(beat_at(p.x) - snap_to * 0.5).max(0.0);
                        notes.push(Note {
                            key: key_at(p.y).clamp(0, 127) as u8,
                            start,
                            len,
                            velocity: 0.8,
                        });
                        st.selected = Some(notes.len() - 1);
                    }
                }
                st.drag = RollDrag::None;
                changed = true;
            } else {
                st.selected = under;
                st.drag = match under {
                    Some(i) if near_edge(p, &notes[i]) => RollDrag::Resize { idx: i },
                    Some(i) => RollDrag::Move {
                        idx: i,
                        grab_beat: beat_at(p.x),
                        grab_key: key_at(p.y),
                        orig: notes[i],
                    },
                    None => RollDrag::None,
                };
            }
        }
        if drag.dragging
            && !drag.started
            && let Some(p) = drag.pos
        {
            match st.drag {
                RollDrag::Move {
                    idx,
                    grab_beat,
                    grab_key,
                    orig,
                } => {
                    if let Some(n) = notes.get_mut(idx) {
                        let before = *n;
                        n.start = snap(orig.start + beat_at(p.x) - grab_beat)
                            .clamp(0.0, (beats - n.len).max(0.0));
                        n.key = (orig.key as i32 + key_at(p.y) - grab_key).clamp(0, 127) as u8;
                        changed |= *n != before;
                    }
                }
                RollDrag::Resize { idx } => {
                    if let Some(n) = notes.get_mut(idx) {
                        let min = if snap_to > 0.0 { snap_to } else { 0.05 };
                        let len = (snap(beat_at(p.x)) - n.start).max(min);
                        changed |= len != n.len;
                        n.len = len;
                    }
                }
                RollDrag::None => {}
            }
        }
        if drag.stopped {
            st.drag = RollDrag::None;
        }
        if st.selected.is_some_and(|i| i >= notes.len()) {
            st.selected = None;
        }
        *ui.state::<RollState>(id) = st;
        if let (Some(p), Some(i)) = (hover_pos, hovered) {
            ui.set_cursor(if near_edge(p, &notes[i]) {
                MouseCursor::EwResize
            } else {
                MouseCursor::Hand
            });
        }

        let mut p = ui.painter();
        theme.skin.surface(
            &mut p,
            &SurfaceLook {
                rect,
                radius: 8.0,
                kind: SurfaceKind::Screen,
                tint: None,
            },
            pal,
        );
        p.clipped(grid, |p| {
            for r in 0..=rows {
                let k = top_key - r;
                let y = y_at(k);
                if is_black(k.clamp(0, 127) as u8) {
                    p.rect_filled(
                        Rect::from_min_size(
                            Pos2::new(grid.left(), y),
                            Vec2::new(grid.width(), row_h),
                        ),
                        0.0,
                        alpha(Color32::BLACK, 0.18),
                    );
                }
                let line = if k.rem_euclid(12) == 0 {
                    mix(pal.grid, pal.text_dim, 0.25)
                } else {
                    alpha(pal.grid, 0.6)
                };
                p.line_segment(
                    [
                        Pos2::new(grid.left(), y + row_h),
                        Pos2::new(grid.right(), y + row_h),
                    ],
                    Stroke::new(1.0, line),
                );
            }
            let step = if snap_to > 0.0 { snap_to } else { 1.0 };
            let mut b = 0.0;
            while b <= beats {
                let x = x_at(b);
                let line = if (b / self.beats_per_bar).fract() == 0.0 {
                    mix(pal.grid, pal.text_dim, 0.35)
                } else if b.fract() == 0.0 {
                    pal.grid
                } else {
                    alpha(pal.grid, 0.4)
                };
                p.line_segment(
                    [Pos2::new(x, grid.top()), Pos2::new(x, grid.bottom())],
                    Stroke::new(1.0, line),
                );
                b += step;
            }
            for (i, n) in notes.iter().enumerate() {
                let r = note_rect(n);
                theme.skin.pad(
                    p,
                    &PadLook {
                        rect: r,
                        radius: 3.0,
                        on: true,
                        level: n.velocity,
                        accent,
                        kind: PadKind::Cell,
                        state: Interaction {
                            hovered: hovered == Some(i),
                            ..Interaction::idle()
                        },
                    },
                    pal,
                );
                if st.selected == Some(i) {
                    p.rect_stroke(r.expand(1.5), 3.0, Stroke::new(1.5, Color32::WHITE));
                }
            }
            if let Some(ph) = self.playhead {
                let x = x_at(ph);
                p.glow_line(
                    Pos2::new(x, grid.top()),
                    Pos2::new(x, grid.bottom()),
                    1.5,
                    mix(accent, Color32::WHITE, 0.5),
                    theme.skin.glow(),
                );
            }
        });
        let keys = Rect::from_min_max(
            rect.min + Vec2::splat(2.0),
            Pos2::new(grid.left(), grid.bottom()),
        );
        let hovered_key = hovered.map(|h| notes[h].key as i32);
        p.clipped(keys, |p| {
            for r in 0..=rows {
                let k = top_key - r;
                let kr = Rect::from_min_size(
                    Pos2::new(rect.left() + 3.0, y_at(k)),
                    Vec2::new(KEYS_W - 4.0, row_h),
                );
                let black = is_black(k.clamp(0, 127) as u8);
                theme.skin.key(
                    p,
                    &KeyLook {
                        rect: if black {
                            Rect::from_min_size(kr.min, Vec2::new(kr.width() * 0.65, kr.height()))
                        } else {
                            kr
                        },
                        black,
                        pressed: hovered_key == Some(k),
                        highlight: None,
                        state: Interaction::idle(),
                    },
                    pal,
                );
                if k.rem_euclid(12) == 0 {
                    p.text(
                        Pos2::new(kr.right() - 3.0, kr.center().y),
                        Align2::RIGHT_CENTER,
                        &format!("C{}", k / 12 - 1),
                        &theme
                            .typography
                            .label()
                            .size(9.0)
                            .color(Color32::from_gray(90)),
                    );
                }
            }
        });
        Response {
            rect,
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
    use crate::input::Input;
    use crate::testing::{Bench, drag_to, press, release};

    #[test]
    fn black_keys() {
        let black: Vec<u8> = (60..72).filter(|n| is_black(*n)).collect();
        assert_eq!(black, [61, 63, 66, 68, 70]);
    }

    #[test]
    fn a_glissando_plays_each_key_in_turn() {
        let mut b = Bench::new();
        // One octave from C: seven white keys of 20 px.
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(140.0, 100.0));
        let e = b.frame(press(10.0, 90.0), |ui| {
            Keyboard::new(60..=71).show(ui, rect).1
        });
        assert!(matches!(e[..], [NoteEvent::On { note: 60, velocity }] if velocity > 0.9));
        let e = b.frame(drag_to(30.0, 90.0), |ui| {
            Keyboard::new(60..=71).show(ui, rect).1
        });
        assert_eq!(e[0], NoteEvent::Off { note: 60 });
        assert!(matches!(e[1], NoteEvent::On { note: 62, .. }));
        // The black key above, nearer its top: softer.
        let e = b.frame(drag_to(20.0, 10.0), |ui| {
            Keyboard::new(60..=71).show(ui, rect).1
        });
        assert!(matches!(e[1], NoteEvent::On { note: 61, velocity } if velocity < 0.5));
        let e = b.frame(release(20.0, 10.0), |ui| {
            Keyboard::new(60..=71).show(ui, rect).1
        });
        assert_eq!(e, [NoteEvent::Off { note: 61 }]);
    }

    #[test]
    fn a_pitch_wheel_springs_back() {
        let mut b = Bench::new();
        let mut bend = 0.0;
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(30.0, 120.0));
        b.frame(press(15.0, 50.0), |ui| {
            Wheel::pitch(&mut bend).show(ui, rect)
        });
        b.frame(drag_to(15.0, 30.0), |ui| {
            Wheel::pitch(&mut bend).show(ui, rect)
        });
        assert!(bend > 0.0);
        b.frame(release(15.0, 30.0), |ui| {
            Wheel::pitch(&mut bend).show(ui, rect)
        });
        assert_eq!(bend, 0.0);
    }

    #[test]
    fn a_double_click_adds_a_note_and_a_drag_moves_it() {
        let mut b = Bench::new();
        let mut notes = vec![];
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(204.0, 124.0));
        // 16 beats over 160 px: 10 px a beat. Rows of 12 px from the top key.
        let add = Input {
            double_clicked: true,
            ..press(KEYS_W + 41.0, 8.0)
        };
        b.frame(add, |ui| PianoRoll::new(&mut notes).show(ui, rect));
        b.frame(release(KEYS_W + 41.0, 8.0), |ui| {
            PianoRoll::new(&mut notes).show(ui, rect)
        });
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].start, 4.0);
        let key = notes[0].key;
        b.frame(press(KEYS_W + 43.0, 8.0), |ui| {
            PianoRoll::new(&mut notes).show(ui, rect)
        });
        b.frame(drag_to(KEYS_W + 63.0, 20.0), |ui| {
            PianoRoll::new(&mut notes).show(ui, rect)
        });
        b.frame(release(KEYS_W + 63.0, 20.0), |ui| {
            PianoRoll::new(&mut notes).show(ui, rect)
        });
        assert_eq!(notes[0].start, 6.0);
        assert_eq!(notes[0].key, key - 1);
    }
}
