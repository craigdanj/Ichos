//! Arrangement widgets for DAWs: a bar / beat [`Ruler`], a multi-lane
//! [`Timeline`] of clips and automation, a [`TrackHeader`], and a
//! [`VelocityLane`] to sit under a [`PianoRoll`](crate::PianoRoll).
//!
//! They share a [`TimelineView`] (scroll position, zoom and snap), so a
//! ruler and a timeline drawn against the same view line up. They don't own
//! your data: a timeline is handed the clips each frame and reports what
//! was done to them as [`TimelineEvent`]s, for you to apply.

use crate::button::ToggleChip;
use crate::fader::Fader;
use crate::icons::{Icon, paint_icon};
use crate::keys::{KEYS_W, Note};
use crate::meter::Meter;
use crate::paint::{Painter, Stroke, alpha, mix, shade};
use crate::skin::{HandleLook, Interaction, SurfaceKind, SurfaceLook};
use crate::theme::{Accent, Palette};
use crate::ui::{Id, Response, Ui};
use crate::value::Binding;
use ecolor::Color32;
use emath::{Align2, Pos2, Rect, Vec2};
use ichos_wgpu_baseview::baseview::MouseCursor;

/// How beats map to the screen, shared by everything drawn against the same
/// song timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimelineView {
    /// The beat at the left edge.
    pub start: f32,
    /// The zoom: pixels per beat.
    pub px_per_beat: f32,
    pub beats_per_bar: u32,
    /// The snap grid, in beats (0 for none).
    pub snap: f32,
}

impl Default for TimelineView {
    fn default() -> Self {
        Self {
            start: 0.0,
            px_per_beat: 24.0,
            beats_per_bar: 4,
            snap: 1.0,
        }
    }
}

impl TimelineView {
    pub const MIN_ZOOM: f32 = 2.0;
    pub const MAX_ZOOM: f32 = 400.0;

    /// The x of `beat`, for a widget whose content starts at `left`.
    pub fn x_of(&self, left: f32, beat: f32) -> f32 {
        left + (beat - self.start) * self.px_per_beat
    }

    /// The beat at `x`.
    pub fn beat_of(&self, left: f32, x: f32) -> f32 {
        self.start + (x - left) / self.px_per_beat
    }

    /// `beat` rounded to the snap grid.
    pub fn snap(&self, beat: f32) -> f32 {
        if self.snap > 0.0 {
            (beat / self.snap).round() * self.snap
        } else {
            beat
        }
    }

    /// `beat` rounded down to the snap grid.
    pub fn snap_floor(&self, beat: f32) -> f32 {
        if self.snap > 0.0 {
            (beat / self.snap).floor() * self.snap
        } else {
            beat
        }
    }

    /// The finest grid step, in beats, whose lines are at least `min_px`
    /// apart.
    pub fn grid_step(&self, min_px: f32) -> f32 {
        let mut step = 1.0 / 16.0;
        while step * self.px_per_beat < min_px && step < 4096.0 {
            step *= 2.0;
        }
        step
    }

    fn bpb(&self) -> f32 {
        self.beats_per_bar.max(1) as f32
    }

    /// Zooms by `factor`, keeping the beat at `anchor_x` where it is.
    pub fn zoom_around(&mut self, left: f32, anchor_x: f32, factor: f32) {
        let b = self.beat_of(left, anchor_x);
        self.px_per_beat = (self.px_per_beat * factor).clamp(Self::MIN_ZOOM, Self::MAX_ZOOM);
        self.start = (b - (anchor_x - left) / self.px_per_beat).max(0.0);
    }

    /// Scrolls so `beat` shows within `width` pixels, with a margin.
    pub fn follow(&mut self, beat: f32, width: f32) {
        let visible = width / self.px_per_beat;
        if beat < self.start || beat > self.start + visible * 0.92 {
            self.start = (beat - visible * 0.08).max(0.0);
        }
    }

    /// Over `rect`: Command (Control) with the wheel zooms around the
    /// pointer, and the wheel alone scrolls along.
    fn handle_input(&mut self, ui: &mut Ui<'_>, rect: Rect) -> bool {
        let input = ui.input().clone();
        if !ui.hovers(rect) || input.scroll == 0.0 {
            return false;
        }
        match input.pointer {
            Some(p) if input.command => {
                self.zoom_around(
                    rect.left(),
                    p.x,
                    (1.0 + input.scroll * 0.15).clamp(0.5, 2.0),
                );
            }
            _ => self.start = (self.start - input.scroll * 40.0 / self.px_per_beat).max(0.0),
        }
        true
    }
}

/// Vertical bar, beat and grid lines.
fn paint_grid(p: &mut Painter<'_>, rect: Rect, view: &TimelineView, pal: &Palette) {
    let step = view.grid_step(7.0);
    let bpb = view.bpb();
    let last = view.beat_of(rect.left(), rect.right());
    let mut b = (view.start / step).floor() * step;
    let mut guard = 0;
    while b <= last && guard < 4000 {
        guard += 1;
        let x = view.x_of(rect.left(), b);
        let c = if (b / bpb).fract().abs() < 1e-4 {
            mix(pal.grid, pal.text_dim, 0.35)
        } else if b.fract().abs() < 1e-4 {
            alpha(pal.grid, 0.9)
        } else {
            alpha(pal.grid, 0.4)
        };
        p.line_segment(
            [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
            Stroke::new(1.0, c),
        );
        b += step;
    }
}

/// What was done on a [`Ruler`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RulerEvent {
    /// Clicked or scrubbed to this beat.
    Seek(f32),
    /// The loop was drawn, moved or resized (and written back).
    LoopChanged,
    /// The loop strip was double-clicked.
    ToggleLoop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum LoopDrag {
    #[default]
    None,
    New(f32),
    Move {
        grab: f32,
        orig: (f32, f32),
    },
    Start,
    End,
    Seek,
}

/// A bar / beat ruler: a loop strip along its top half and a scrub strip
/// along its bottom. Drag in the loop strip to draw a loop, its body to
/// move it and its ends to resize it; double-click it to switch looping.
/// Click or drag along the bottom to move the playhead.
///
/// ```no_run
/// # fn draw(ui: &mut ichos_vello::Ui, view: &mut ichos_vello::TimelineView, lp: &mut (f32, f32)) {
/// use ichos_vello::{Pos2, Rect, Ruler, RulerEvent, Vec2};
/// let rect = Rect::from_min_size(Pos2::new(240.0, 20.0), Vec2::new(800.0, 34.0));
/// if let (_, Some(RulerEvent::Seek(beat))) = Ruler::new(view).loop_range(lp, true).show(ui, rect) {
///     // move the playhead
/// }
/// # }
/// ```
pub struct Ruler<'a> {
    view: &'a mut TimelineView,
    loop_range: Option<&'a mut (f32, f32)>,
    loop_on: bool,
    playhead: f32,
    markers: &'a [(f32, &'a str)],
    id: Option<Id>,
}

impl std::fmt::Debug for Ruler<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ruler")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

impl<'a> Ruler<'a> {
    pub fn new(view: &'a mut TimelineView) -> Self {
        Self {
            view,
            loop_range: None,
            loop_on: false,
            playhead: 0.0,
            markers: &[],
            id: None,
        }
    }

    pub fn playhead(mut self, beat: f32) -> Self {
        self.playhead = beat;
        self
    }

    /// A loop to edit, in beats, and whether looping is on.
    pub fn loop_range(mut self, range: &'a mut (f32, f32), on: bool) -> Self {
        self.loop_range = Some(range);
        self.loop_on = on;
        self
    }

    /// Named markers, drawn as flags.
    pub fn markers(mut self, m: &'a [(f32, &'a str)]) -> Self {
        self.markers = m;
        self
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// Handles the mouse and draws it across `rect`.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> (Response, Option<RulerEvent>) {
        let theme = ui.theme().clone();
        let (pal, ty) = (&theme.palette, &theme.typography);
        let view = self.view;
        let id = self
            .id
            .unwrap_or_else(|| Id::new(("ruler", rect.min.x.to_bits(), rect.min.y.to_bits())));
        let mut changed = view.handle_input(ui, rect);
        let left = rect.left();
        let strip = Rect::from_min_max(
            rect.min,
            Pos2::new(rect.right(), rect.top() + rect.height() * 0.45),
        );
        let in_strip = |p: Pos2| p.y <= strip.bottom();
        let drag = ui.drag_area(id, |p| rect.contains(p));
        let mut event = None;
        let mut range = self.loop_range;
        let (lx0, lx1) = range
            .as_deref()
            .map_or((0.0, 0.0), |r| (view.x_of(left, r.0), view.x_of(left, r.1)));
        if let (Some(h), Some(_)) = (drag.pos.filter(|p| drag.hovered && in_strip(*p)), &range) {
            if (h.x - lx0).abs() < 6.0 || (h.x - lx1).abs() < 6.0 {
                ui.set_cursor(MouseCursor::EwResize);
            } else if h.x > lx0 && h.x < lx1 {
                ui.set_cursor(MouseCursor::Hand);
            }
        }
        if drag.started
            && let Some(p) = drag.origin
        {
            let d = match &range {
                Some(r) if in_strip(p) => {
                    if drag.double_clicked {
                        event = Some(RulerEvent::ToggleLoop);
                        LoopDrag::None
                    } else if (p.x - lx0).abs() < 6.0 {
                        LoopDrag::Start
                    } else if (p.x - lx1).abs() < 6.0 {
                        LoopDrag::End
                    } else if p.x > lx0 && p.x < lx1 {
                        LoopDrag::Move {
                            grab: view.beat_of(left, p.x),
                            orig: **r,
                        }
                    } else {
                        LoopDrag::New(view.snap(view.beat_of(left, p.x)).max(0.0))
                    }
                }
                _ => LoopDrag::Seek,
            };
            *ui.state::<LoopDrag>(id) = d;
        }
        let d = if drag.dragging {
            *ui.state::<LoopDrag>(id)
        } else {
            LoopDrag::None
        };
        if let Some(p) = drag.pos.filter(|_| drag.dragging) {
            let b = view.beat_of(left, p.x).max(0.0);
            let min = if view.snap > 0.0 { view.snap } else { 0.25 };
            if let (Some(r), false) = (
                range.as_deref_mut(),
                matches!(d, LoopDrag::None | LoopDrag::Seek),
            ) {
                let before = *r;
                match d {
                    LoopDrag::New(a) => {
                        let b = view.snap(b);
                        *r = if b >= a { (a, b.max(a + min)) } else { (b, a) };
                    }
                    LoopDrag::Move { grab, orig } => {
                        let s = view.snap(orig.0 + b - grab).max(0.0);
                        *r = (s, s + orig.1 - orig.0);
                    }
                    LoopDrag::Start => r.0 = view.snap(b).min(r.1 - min),
                    LoopDrag::End => r.1 = view.snap(b).max(r.0 + min),
                    LoopDrag::None | LoopDrag::Seek => {}
                }
                if *r != before {
                    event = Some(RulerEvent::LoopChanged);
                    changed = true;
                }
            } else if d == LoopDrag::Seek {
                event = Some(RulerEvent::Seek(b));
            }
        }

        let mut p = ui.painter();
        theme.skin.surface(
            &mut p,
            &SurfaceLook {
                rect,
                radius: 0.0,
                kind: SurfaceKind::Well,
                tint: None,
            },
            pal,
        );
        p.clipped(rect, |p| {
            if let Some(r) = range.as_deref() {
                let (lx0, lx1) = (view.x_of(left, r.0), view.x_of(left, r.1));
                let lr = Rect::from_min_max(
                    Pos2::new(lx0, strip.top() + 2.0),
                    Pos2::new(lx1, strip.bottom()),
                );
                let lc = if self.loop_on {
                    Accent::ORANGE
                } else {
                    pal.text_dim
                };
                p.rect_filled(lr, 3.0, alpha(lc, if self.loop_on { 0.45 } else { 0.18 }));
                p.rect_stroke(lr.shrink(0.5), 3.0, Stroke::new(1.0, alpha(lc, 0.9)));
            }
            // Ticks, and bar numbers where there's room.
            let bpb = view.bpb();
            let label_every = {
                let mut n = 1.0;
                while n * bpb * view.px_per_beat < 36.0 && n < 1024.0 {
                    n *= 2.0;
                }
                n * bpb
            };
            let step = view.grid_step(6.0);
            let last = view.beat_of(left, rect.right());
            let mut b = (view.start / step).floor() * step;
            let mut guard = 0;
            let font = ty.label().size(ty.label_size * 1.05).color(pal.text);
            while b <= last && guard < 4000 {
                guard += 1;
                let x = view.x_of(left, b);
                let bar = (b / bpb).fract().abs() < 1e-4;
                let labelled = (b / label_every).fract().abs() < 1e-4;
                let h = rect.height()
                    * if labelled {
                        0.55
                    } else if bar {
                        0.35
                    } else if b.fract().abs() < 1e-4 {
                        0.22
                    } else {
                        0.12
                    };
                let c = if bar {
                    mix(pal.text_dim, pal.text, 0.3)
                } else {
                    alpha(pal.text_dim, 0.6)
                };
                p.line_segment(
                    [Pos2::new(x, rect.bottom() - h), Pos2::new(x, rect.bottom())],
                    Stroke::new(1.0, c),
                );
                if labelled {
                    let n = format!("{}", (b / bpb).round() as i64 + 1);
                    p.text(
                        Pos2::new(x + 3.0, rect.bottom() - h),
                        Align2::LEFT_TOP,
                        &n,
                        &font,
                    );
                }
                b += step;
            }
            let flag_font = ty.label().size(10.0).color(Color32::WHITE);
            for (beat, name) in self.markers {
                let x = view.x_of(left, *beat);
                let w = p.text_size(name, &flag_font).x + 8.0;
                let flag = Rect::from_min_size(Pos2::new(x, rect.top() + 1.0), Vec2::new(w, 13.0));
                p.rect_filled(flag, 2.0, alpha(Accent::VIOLET, 0.8));
                p.text(
                    flag.left_center() + Vec2::new(4.0, 0.0),
                    Align2::LEFT_CENTER,
                    name,
                    &flag_font,
                );
            }
            let x = view.x_of(left, self.playhead);
            if (rect.left()..=rect.right()).contains(&x) {
                let tri = [
                    Pos2::new(x - 6.0, rect.bottom() - 10.0),
                    Pos2::new(x + 6.0, rect.bottom() - 10.0),
                    Pos2::new(x, rect.bottom()),
                ];
                p.polygon(&tri, mix(pal.accent, Color32::WHITE, 0.4));
            }
        });
        let response = Response {
            rect,
            hovered: drag.hovered,
            dragged: drag.dragging,
            changed,
            clicked: drag.started,
        };
        (response, event)
    }
}

/// A breakpoint on an automation lane; `value` is 0..=1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutoPoint {
    pub beat: f32,
    pub value: f32,
}

/// An automation curve's value at `beat`, between its points (sorted by
/// beat); `default` with no points.
pub fn automation_value(points: &[AutoPoint], beat: f32, default: f32) -> f32 {
    match points.len() {
        0 => default,
        _ if beat <= points[0].beat => points[0].value,
        n if beat >= points[n - 1].beat => points[n - 1].value,
        _ => {
            let i = points.partition_point(|p| p.beat <= beat);
            let (a, b) = (points[i - 1], points[i]);
            let t = if b.beat > a.beat {
                (beat - a.beat) / (b.beat - a.beat)
            } else {
                1.0
            };
            a.value + (b.value - a.value) * t
        }
    }
}

/// What a clip shows in its body.
#[derive(Clone, Copy, Debug)]
pub enum ClipContent<'a> {
    None,
    /// MIDI notes, their starts relative to the clip's, in beats.
    Notes(&'a [Note]),
    /// An audio overview: a (min, max) pair per `beats_per_peak`, from beat
    /// `offset` of the source.
    Peaks {
        peaks: &'a [[f32; 2]],
        beats_per_peak: f32,
        offset: f32,
    },
}

/// A clip, as a [`Timeline`] draws it.
#[derive(Clone, Copy, Debug)]
pub struct TimelineClip<'a> {
    pub id: u64,
    /// Which of the timeline's lanes it's on (a clip lane).
    pub lane: usize,
    pub start: f32,
    pub len: f32,
    pub name: &'a str,
    pub color: Color32,
    pub muted: bool,
    pub selected: bool,
    pub content: ClipContent<'a>,
}

/// What's in a lane.
pub enum LaneKind<'a> {
    /// A track's clips.
    Clips { color: Color32 },
    /// Breakpoint automation, edited in place.
    Automation {
        points: &'a mut Vec<AutoPoint>,
        color: Color32,
        label: &'a str,
        /// The value drawn with no points.
        default: f32,
        /// How a value (0..=1) reads, for the readout while hovered.
        format: Option<&'a dyn Fn(f32) -> String>,
    },
}

impl std::fmt::Debug for LaneKind<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Clips { color } => f.debug_struct("Clips").field("color", color).finish(),
            Self::Automation { points, label, .. } => f
                .debug_struct("Automation")
                .field("points", points)
                .field("label", label)
                .finish_non_exhaustive(),
        }
    }
}

/// A row of a [`Timeline`].
#[derive(Debug)]
pub struct Lane<'a> {
    pub height: f32,
    pub kind: LaneKind<'a>,
    /// Highlighted (its track is selected).
    pub selected: bool,
}

impl<'a> Lane<'a> {
    pub fn clips(height: f32, color: Color32) -> Self {
        Self {
            height,
            kind: LaneKind::Clips { color },
            selected: false,
        }
    }

    pub fn automation(
        height: f32,
        points: &'a mut Vec<AutoPoint>,
        label: &'a str,
        color: Color32,
        default: f32,
    ) -> Self {
        Self {
            height,
            kind: LaneKind::Automation {
                points,
                color,
                label,
                default,
                format: None,
            },
            selected: false,
        }
    }

    pub fn selected(mut self, on: bool) -> Self {
        self.selected = on;
        self
    }

    /// How an automation lane's values read.
    pub fn format(mut self, f: &'a dyn Fn(f32) -> String) -> Self {
        if let LaneKind::Automation { format, .. } = &mut self.kind {
            *format = Some(f);
        }
        self
    }

    fn is_clips(&self) -> bool {
        matches!(self.kind, LaneKind::Clips { .. })
    }
}

/// The [`Timeline`]'s editing tool.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TimelineTool {
    /// Select, move and resize; double-click to make or open a clip.
    #[default]
    Pointer,
    /// Click an empty clip lane to draw a clip (drag for its length).
    Pencil,
    /// Click a clip to split it.
    Scissors,
}

/// Something done on a [`Timeline`], for you to apply to your model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TimelineEvent {
    /// Select a clip (`additive` with Shift or Command held).
    Select { id: u64, additive: bool },
    /// Empty space was clicked without a modifier.
    ClearSelection,
    /// A dragged clip's new place (sent each frame of the drag).
    Move { id: u64, start: f32, lane: usize },
    /// A trim or extension. Trimming the left edge changes `start` too:
    /// shift the clip's content by as much.
    Resize { id: u64, start: f32, len: f32 },
    /// Copy the clip where it is: the original goes on being dragged.
    Duplicate { id: u64 },
    /// Make a clip (a double-click with the pointer, or the pencil).
    Create { lane: usize, start: f32, len: f32 },
    /// A clip was double-clicked.
    Open { id: u64 },
    /// Split clip `id` at `beat` (the scissors, or an Alt-click).
    Split { id: u64, beat: f32 },
    /// A lane was clicked: select its track.
    LaneClicked { lane: usize },
    /// An automation lane's points changed (and were written back).
    Automation { lane: usize },
    /// A right-click, for a context menu.
    Context {
        lane: Option<usize>,
        clip: Option<u64>,
        beat: f32,
    },
    /// A drag (move, resize, automation) ended: a good time for an undo
    /// step.
    DragFinished,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum TlDrag {
    #[default]
    None,
    Move {
        anchor: u64,
        grab_beat: f32,
        grab_lane: usize,
        items: Vec<(u64, f32, usize)>,
    },
    ResizeRight {
        id: u64,
        start: f32,
    },
    ResizeLeft {
        id: u64,
        end: f32,
    },
    Draw {
        lane: usize,
        start: f32,
    },
    Marquee {
        from: Pos2,
    },
    Point {
        lane: usize,
        idx: usize,
    },
}

/// What a [`Timeline`] remembers between frames.
#[derive(Debug, Default)]
struct TlState {
    drag: TlDrag,
    /// The press has moved far enough to count as a drag.
    moved: bool,
    /// The press was a double-click: its release does nothing.
    done: bool,
}

/// How far a press moves before it's a drag.
const DRAG_SLOP: f32 = 3.0;

/// A multi-lane arrangement: clip lanes and automation lanes under one
/// grid.
///
/// - Drag clips to move them, across clip lanes too; Alt-drag duplicates
///   them.
/// - Drag a clip's edges to trim or extend it; Alt-click (or the scissors)
///   splits it.
/// - Double-click empty space to make a clip, and a clip to open it.
/// - Drag over empty space to select clips (Shift adds to the selection).
/// - On automation lanes, double-click to add or remove a point and drag
///   points to move them.
/// - Command (Control) with the wheel zooms; the wheel scrolls along.
pub struct Timeline<'v, 'l, 'a> {
    view: &'v mut TimelineView,
    lanes: &'l mut [Lane<'a>],
    clips: &'l [TimelineClip<'a>],
    playhead: f32,
    loop_range: Option<(f32, f32)>,
    tool: TimelineTool,
    recording: Option<(usize, f32, f32)>,
    min_len: f32,
    id: Option<Id>,
}

impl std::fmt::Debug for Timeline<'_, '_, '_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Timeline")
            .field("view", &self.view)
            .field("lanes", &self.lanes.len())
            .field("clips", &self.clips.len())
            .finish_non_exhaustive()
    }
}

impl<'v, 'l, 'a> Timeline<'v, 'l, 'a> {
    pub fn new(
        view: &'v mut TimelineView,
        lanes: &'l mut [Lane<'a>],
        clips: &'l [TimelineClip<'a>],
    ) -> Self {
        Self {
            view,
            lanes,
            clips,
            playhead: 0.0,
            loop_range: None,
            tool: TimelineTool::Pointer,
            recording: None,
            min_len: 0.25,
            id: None,
        }
    }

    pub fn playhead(mut self, beat: f32) -> Self {
        self.playhead = beat;
        self
    }

    /// Shades the loop.
    pub fn loop_range(mut self, r: Option<(f32, f32)>) -> Self {
        self.loop_range = r;
        self
    }

    pub fn tool(mut self, t: TimelineTool) -> Self {
        self.tool = t;
        self
    }

    /// Draws a clip being recorded on `lane`, from `start` to `end`.
    pub fn recording(mut self, lane: usize, start: f32, end: f32) -> Self {
        self.recording = Some((lane, start, end));
        self
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// Handles the mouse and draws it in `rect`; returns what was done.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> (Response, Vec<TimelineEvent>) {
        let theme = ui.theme().clone();
        let pal = &theme.palette;
        let id = self
            .id
            .unwrap_or_else(|| Id::new(("timeline", rect.min.x.to_bits(), rect.min.y.to_bits())));
        let view = self.view;
        let lanes = self.lanes;
        let clips = self.clips;
        let mut changed = view.handle_input(ui, rect);
        let left = rect.left();
        let mut events = Vec::new();

        // Where the lanes and clips are.
        let heights: Vec<f32> = lanes.iter().map(|l| l.height).collect();
        let is_clip: Vec<bool> = lanes.iter().map(Lane::is_clips).collect();
        let tops: Vec<f32> = heights
            .iter()
            .scan(rect.top(), |y, h| {
                let top = *y;
                *y += h;
                Some(top)
            })
            .collect();
        let lane_rect = |i: usize| {
            Rect::from_min_size(
                Pos2::new(rect.left(), tops[i]),
                Vec2::new(rect.width(), heights[i]),
            )
        };
        let lane_at =
            |py: f32| (0..tops.len()).find(|i| py >= tops[*i] && py < tops[*i] + heights[*i]);
        let clip_lanes: Vec<usize> = (0..heights.len()).filter(|i| is_clip[*i]).collect();
        let nearest_clip_lane = |py: f32| {
            clip_lanes.iter().copied().min_by(|a, b| {
                let ca = tops[*a] + heights[*a] * 0.5;
                let cb = tops[*b] + heights[*b] * 0.5;
                (ca - py).abs().total_cmp(&(cb - py).abs())
            })
        };
        let clip_rect = |c: &TimelineClip<'_>| {
            let top = tops.get(c.lane).copied().unwrap_or(rect.top());
            let h = heights.get(c.lane).copied().unwrap_or(0.0);
            Rect::from_min_max(
                Pos2::new(view.x_of(left, c.start), top + 1.0),
                Pos2::new(view.x_of(left, c.start + c.len), top + h - 1.0),
            )
        };
        let clip_at = |p: Pos2| clips.iter().rposition(|c| clip_rect(c).contains(p));
        let edge = 6.0;
        let point_at = |p: Pos2, lanes: &[Lane<'_>]| {
            let li = lane_at(p.y)?;
            let LaneKind::Automation { points, .. } = &lanes[li].kind else {
                return None;
            };
            let r = lane_rect(li).shrink2(Vec2::new(0.0, 4.0));
            points
                .iter()
                .position(|pt| {
                    Pos2::new(view.x_of(left, pt.beat), r.bottom() - pt.value * r.height())
                        .distance(p)
                        < 7.0
                })
                .map(|i| (li, i))
        };

        let input = ui.input().clone();
        let additive = input.shift || input.command;
        let drag = ui.drag_area(id, |p| rect.contains(p));
        let hover = drag.pos.filter(|_| drag.hovered);

        if let Some(hp) = hover {
            if let Some(ci) = clip_at(hp) {
                let r = clip_rect(&clips[ci]);
                ui.set_cursor(match self.tool {
                    TimelineTool::Scissors => MouseCursor::Crosshair,
                    _ if (hp.x - r.right()).abs() < edge || (hp.x - r.left()).abs() < edge => {
                        MouseCursor::EwResize
                    }
                    _ => MouseCursor::Hand,
                });
            } else if point_at(hp, lanes).is_some() {
                ui.set_cursor(MouseCursor::Hand);
            } else if self.tool == TimelineTool::Pencil {
                ui.set_cursor(MouseCursor::Crosshair);
            }
        }
        if let Some(p) = input
            .secondary_pressed
            .filter(|p| rect.contains(*p) && ui.hovers(rect))
        {
            events.push(TimelineEvent::Context {
                lane: lane_at(p.y),
                clip: clip_at(p).map(|i| clips[i].id),
                beat: view.beat_of(left, p.x),
            });
        }

        // A press: a double-click acts at once; anything else waits to see
        // whether it's a click or a drag.
        if drag.started
            && let Some(p) = drag.origin
        {
            let mut st = TlState::default();
            if drag.double_clicked {
                st.done = true;
                if let Some((li, pi)) = point_at(p, lanes) {
                    if let LaneKind::Automation { points, .. } = &mut lanes[li].kind {
                        points.remove(pi);
                        events.push(TimelineEvent::Automation { lane: li });
                        events.push(TimelineEvent::DragFinished);
                    }
                } else if let Some(ci) = clip_at(p) {
                    events.push(TimelineEvent::Open { id: clips[ci].id });
                } else if let Some(li) = lane_at(p.y) {
                    let lr = lane_rect(li).shrink2(Vec2::new(0.0, 4.0));
                    let beat = view.beat_of(left, p.x).max(0.0);
                    match &mut lanes[li].kind {
                        LaneKind::Clips { .. } => {
                            let bar = view.bpb();
                            let start = (beat / bar).floor() * bar;
                            events.push(TimelineEvent::Create {
                                lane: li,
                                start,
                                len: bar,
                            });
                        }
                        LaneKind::Automation { points, .. } => {
                            let value = ((lr.bottom() - p.y) / lr.height()).clamp(0.0, 1.0);
                            let b = view.snap(beat).max(0.0);
                            let at = points.partition_point(|q| q.beat <= b);
                            points.insert(at, AutoPoint { beat: b, value });
                            events.push(TimelineEvent::Automation { lane: li });
                            events.push(TimelineEvent::DragFinished);
                        }
                    }
                }
            } else if let Some((lane, idx)) = point_at(p, lanes) {
                st.drag = TlDrag::Point { lane, idx };
            } else if let Some(ci) = clip_at(p) {
                let c = clips[ci];
                let r = clip_rect(&c);
                st.drag = if self.tool == TimelineTool::Scissors {
                    TlDrag::None
                } else if (p.x - r.right()).abs() < edge {
                    TlDrag::ResizeRight {
                        id: c.id,
                        start: c.start,
                    }
                } else if (p.x - r.left()).abs() < edge {
                    TlDrag::ResizeLeft {
                        id: c.id,
                        end: c.start + c.len,
                    }
                } else {
                    let items = if c.selected {
                        clips
                            .iter()
                            .filter(|o| o.selected)
                            .map(|o| (o.id, o.start, o.lane))
                            .collect()
                    } else {
                        vec![(c.id, c.start, c.lane)]
                    };
                    TlDrag::Move {
                        anchor: c.id,
                        grab_beat: view.beat_of(left, p.x),
                        grab_lane: c.lane,
                        items,
                    }
                };
            } else if let Some(li) = lane_at(p.y) {
                st.drag = if self.tool == TimelineTool::Pencil && is_clip[li] {
                    TlDrag::Draw {
                        lane: li,
                        start: view.snap_floor(view.beat_of(left, p.x)).max(0.0),
                    }
                } else {
                    TlDrag::Marquee { from: p }
                };
            }
            *ui.state::<TlState>(id) = st;
        }

        let st = std::mem::take(ui.state::<TlState>(id));
        let TlState {
            drag: d,
            mut moved,
            done,
        } = st;
        if drag.dragging
            && !done
            && let (Some(p), Some(o)) = (drag.pos, drag.origin)
        {
            // The drag begins once the press has moved.
            if !moved && p.distance(o) > DRAG_SLOP {
                moved = true;
                match &d {
                    TlDrag::ResizeLeft { id, .. } | TlDrag::ResizeRight { id, .. } => {
                        events.push(TimelineEvent::Select {
                            id: *id,
                            additive: false,
                        });
                    }
                    TlDrag::Move { anchor, items, .. } => {
                        if items.len() == 1 {
                            events.push(TimelineEvent::Select {
                                id: *anchor,
                                additive: false,
                            });
                        }
                        if input.alt {
                            events.extend(
                                items
                                    .iter()
                                    .map(|(id, ..)| TimelineEvent::Duplicate { id: *id }),
                            );
                        }
                    }
                    _ => {}
                }
            }
            if moved {
                let beat = view.beat_of(left, p.x);
                match &d {
                    TlDrag::Move {
                        anchor,
                        grab_beat,
                        grab_lane,
                        items,
                    } => {
                        let orig = items.iter().find(|i| i.0 == *anchor).map_or(0.0, |i| i.1);
                        let min_start = items.iter().map(|i| i.1).fold(f32::MAX, f32::min);
                        let delta = (view.snap(orig + beat - grab_beat) - orig).max(-min_start);
                        // How many clip lanes over.
                        let ord = |l: usize| clip_lanes.iter().position(|c| *c == l);
                        let mut dl = match (nearest_clip_lane(p.y).and_then(ord), ord(*grab_lane)) {
                            (Some(t), Some(g)) => t as i32 - g as i32,
                            _ => 0,
                        };
                        let ords: Vec<i32> = items
                            .iter()
                            .filter_map(|i| ord(i.2))
                            .map(|o| o as i32)
                            .collect();
                        if let (Some(lo), Some(hi)) = (ords.iter().min(), ords.iter().max()) {
                            dl = dl.clamp(-lo, clip_lanes.len() as i32 - 1 - hi);
                        }
                        for (id, s, l) in items {
                            let lane = ord(*l).map_or(*l, |o| clip_lanes[(o as i32 + dl) as usize]);
                            events.push(TimelineEvent::Move {
                                id: *id,
                                start: s + delta,
                                lane,
                            });
                        }
                        ui.set_cursor(MouseCursor::HandGrabbing);
                    }
                    TlDrag::ResizeRight { id, start } => {
                        let end = view.snap(beat).max(start + self.min_len);
                        events.push(TimelineEvent::Resize {
                            id: *id,
                            start: *start,
                            len: end - start,
                        });
                    }
                    TlDrag::ResizeLeft { id, end } => {
                        let s = view.snap(beat).clamp(0.0, end - self.min_len);
                        events.push(TimelineEvent::Resize {
                            id: *id,
                            start: s,
                            len: end - s,
                        });
                    }
                    TlDrag::Point { lane, idx } => {
                        let lr = lane_rect(*lane).shrink2(Vec2::new(0.0, 4.0));
                        if let LaneKind::Automation { points, .. } = &mut lanes[*lane].kind
                            && *idx < points.len()
                        {
                            let lo = if *idx > 0 { points[idx - 1].beat } else { 0.0 };
                            let hi = points.get(idx + 1).map_or(f32::MAX, |q| q.beat);
                            points[*idx].beat = view.snap(beat).clamp(lo, hi);
                            points[*idx].value =
                                ((lr.bottom() - p.y) / lr.height()).clamp(0.0, 1.0);
                            events.push(TimelineEvent::Automation { lane: *lane });
                        }
                    }
                    TlDrag::Draw { .. } | TlDrag::Marquee { .. } | TlDrag::None => {}
                }
                changed = true;
            }
        }
        if drag.stopped && !done {
            let p = drag.pos.or(drag.origin);
            if !moved {
                // A click.
                if let Some(p) = drag.origin {
                    match clip_at(p) {
                        Some(ci) => {
                            let c = &clips[ci];
                            if self.tool == TimelineTool::Scissors || input.alt {
                                let b = view.snap(view.beat_of(left, p.x));
                                if b > c.start + 1e-3 && b < c.start + c.len - 1e-3 {
                                    events.push(TimelineEvent::Split { id: c.id, beat: b });
                                }
                            } else {
                                events.push(TimelineEvent::Select { id: c.id, additive });
                            }
                            events.push(TimelineEvent::LaneClicked { lane: c.lane });
                        }
                        None => {
                            if let Some(li) = lane_at(p.y) {
                                events.push(TimelineEvent::LaneClicked { lane: li });
                                if self.tool == TimelineTool::Pencil && is_clip[li] {
                                    let start = view.snap_floor(view.beat_of(left, p.x)).max(0.0);
                                    let len = if view.snap > 0.0 {
                                        view.snap.max(1.0)
                                    } else {
                                        1.0
                                    };
                                    events.push(TimelineEvent::Create {
                                        lane: li,
                                        start,
                                        len: len.max(view.bpb()),
                                    });
                                }
                            }
                            if !additive {
                                events.push(TimelineEvent::ClearSelection);
                            }
                        }
                    }
                }
            } else if let Some(p) = p {
                match &d {
                    TlDrag::Draw { lane, start } => {
                        let end = view
                            .snap(view.beat_of(left, p.x))
                            .max(start + view.snap.max(self.min_len));
                        events.push(TimelineEvent::Create {
                            lane: *lane,
                            start: *start,
                            len: end - start,
                        });
                    }
                    TlDrag::Marquee { from } => {
                        let r = Rect::from_two_pos(*from, p);
                        if !additive {
                            events.push(TimelineEvent::ClearSelection);
                        }
                        for c in clips.iter().filter(|c| clip_rect(c).intersects(r)) {
                            events.push(TimelineEvent::Select {
                                id: c.id,
                                additive: true,
                            });
                        }
                    }
                    _ => {}
                }
                events.push(TimelineEvent::DragFinished);
            }
        }
        let preview = (drag.dragging && moved && !drag.stopped).then(|| d.clone());
        if drag.dragging && !drag.stopped {
            *ui.state::<TlState>(id) = TlState {
                drag: d,
                moved,
                done,
            };
        }

        // Painting.
        let glow = theme.skin.glow();
        let mut p = ui.painter();
        theme.skin.surface(
            &mut p,
            &SurfaceLook {
                rect,
                radius: 0.0,
                kind: SurfaceKind::Screen,
                tint: None,
            },
            pal,
        );
        let hovered_point = hover.and_then(|h| point_at(h, lanes));
        p.clipped(rect, |p| {
            for (i, lane) in lanes.iter().enumerate() {
                let lr = lane_rect(i);
                match &lane.kind {
                    LaneKind::Clips { color } if lane.selected => {
                        p.rect_filled(lr, 0.0, alpha(*color, 0.07))
                    }
                    LaneKind::Clips { .. } => {}
                    LaneKind::Automation { .. } => {
                        p.rect_filled(lr, 0.0, alpha(Color32::BLACK, 0.18))
                    }
                }
                p.line_segment(
                    [lr.left_bottom(), lr.right_bottom()],
                    Stroke::new(1.0, alpha(pal.grid, 0.8)),
                );
            }
            paint_grid(p, rect, view, pal);
            if let Some((a, b)) = self.loop_range {
                let lr = Rect::from_min_max(
                    Pos2::new(view.x_of(left, a), rect.top()),
                    Pos2::new(view.x_of(left, b), rect.bottom()),
                );
                p.rect_filled(lr, 0.0, alpha(Accent::ORANGE, 0.05));
                for x in [lr.left(), lr.right()] {
                    p.line_segment(
                        [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                        Stroke::new(1.0, alpha(Accent::ORANGE, 0.35)),
                    );
                }
            }
            // Automation curves.
            let small = theme.typography.label().size(10.0);
            for (i, lane) in lanes.iter().enumerate() {
                let LaneKind::Automation {
                    points,
                    color,
                    label,
                    default,
                    format,
                } = &lane.kind
                else {
                    continue;
                };
                let lr = lane_rect(i);
                let r = lr.shrink2(Vec2::new(0.0, 4.0));
                let yv = |v: f32| r.bottom() - v.clamp(0.0, 1.0) * r.height();
                let first = points.first().map_or(*default, |q| q.value);
                let last = points.last().map_or(*default, |q| q.value);
                let pts: Vec<Pos2> = std::iter::once(Pos2::new(rect.left(), yv(first)))
                    .chain(
                        points
                            .iter()
                            .map(|q| Pos2::new(view.x_of(left, q.beat), yv(q.value))),
                    )
                    .chain(std::iter::once(Pos2::new(rect.right(), yv(last))))
                    .collect();
                p.clipped(lr, |p| {
                    p.fill_under(&pts, r.bottom(), alpha(*color, 0.16), alpha(*color, 0.16));
                    p.glow_curve(&pts, 1.6, *color, glow);
                    for (k, q) in points.iter().enumerate() {
                        let hovered = hovered_point == Some((i, k));
                        theme.skin.handle(
                            p,
                            &HandleLook {
                                center: Pos2::new(view.x_of(left, q.beat), yv(q.value)),
                                radius: 4.5,
                                color: *color,
                                selected: hovered,
                                state: Interaction {
                                    hovered,
                                    ..Interaction::idle()
                                },
                            },
                            pal,
                        );
                    }
                    p.text(
                        lr.left_top() + Vec2::new(6.0, 3.0),
                        Align2::LEFT_TOP,
                        label,
                        &small.color(alpha(*color, 0.9)),
                    );
                    if let Some(h) = hover.filter(|h| lr.contains(*h)) {
                        let v = automation_value(points, view.beat_of(left, h.x), *default);
                        let txt = format.map_or_else(|| format!("{:.0}%", v * 100.0), |f| f(v));
                        p.text(
                            lr.right_top() + Vec2::new(-6.0, 3.0),
                            Align2::RIGHT_TOP,
                            &txt,
                            &small.color(pal.text_dim),
                        );
                    }
                });
            }
            for c in clips {
                let r = clip_rect(c);
                if r.intersects(rect) && c.lane < lanes.len() {
                    paint_clip(p, r, rect, c, pal, glow, &small);
                }
            }
            if let Some((lane, a, b)) = self.recording.filter(|(l, a, b)| *l < lanes.len() && b > a)
            {
                let lr = lane_rect(lane);
                let r = Rect::from_min_max(
                    Pos2::new(view.x_of(left, a), lr.top() + 1.0),
                    Pos2::new(view.x_of(left, b), lr.bottom() - 1.0),
                );
                p.rect_filled(r, 4.0, alpha(Accent::RED, 0.28));
                p.rect_stroke(r.shrink(0.5), 4.0, Stroke::new(1.0, Accent::RED));
                p.text(
                    r.left_top() + Vec2::new(5.0, 2.0),
                    Align2::LEFT_TOP,
                    "REC",
                    &small.color(Color32::WHITE),
                );
            }
            // What a drag would do.
            if let (Some(d), Some(pp)) = (&preview, drag.pos) {
                match d {
                    TlDrag::Marquee { from } => {
                        let r = Rect::from_two_pos(*from, pp);
                        p.rect_filled(r, 2.0, alpha(pal.accent, 0.12));
                        p.rect_stroke(r.shrink(0.5), 2.0, Stroke::new(1.0, alpha(pal.accent, 0.8)));
                    }
                    TlDrag::Draw { lane, start } => {
                        let lr = lane_rect(*lane);
                        let end = view
                            .snap(view.beat_of(left, pp.x))
                            .max(start + view.snap.max(self.min_len));
                        let r = Rect::from_min_max(
                            Pos2::new(view.x_of(left, *start), lr.top() + 1.0),
                            Pos2::new(view.x_of(left, end), lr.bottom() - 1.0),
                        );
                        p.rect_stroke(
                            r.shrink(0.75),
                            4.0,
                            Stroke::new(1.5, alpha(pal.accent, 0.9)),
                        );
                    }
                    _ => {}
                }
            }
            let x = view.x_of(left, self.playhead);
            if (rect.left()..=rect.right()).contains(&x) {
                p.glow_line(
                    Pos2::new(x, rect.top()),
                    Pos2::new(x, rect.bottom()),
                    1.5,
                    mix(pal.accent, Color32::WHITE, 0.45),
                    glow,
                );
            }
        });
        let response = Response {
            rect,
            hovered: drag.hovered,
            dragged: drag.dragging,
            changed,
            clicked: drag.started,
        };
        (response, events)
    }
}

fn paint_clip(
    p: &mut Painter<'_>,
    r: Rect,
    clip: Rect,
    c: &TimelineClip<'_>,
    pal: &Palette,
    glow: f32,
    font: &crate::TextStyle,
) {
    let base = if c.muted {
        mix(c.color, Color32::from_gray(110), 0.75)
    } else {
        c.color
    };
    let radius = 4.0;
    p.rrect_gradient(
        r,
        radius,
        alpha(shade(base, 0.05), 0.55),
        alpha(shade(base, -0.25), 0.45),
    );
    let header_h = 14.0f32.min(r.height() * 0.4);
    let hr = Rect::from_min_size(r.min, Vec2::new(r.width(), header_h));
    let ink = mix(base, Color32::WHITE, 0.55);
    p.clipped_rounded(r, radius, |p| {
        p.rect_filled(hr, 0.0, alpha(base, 0.85));
        if r.width() > 18.0 {
            let name = if pal.is_light() {
                Color32::BLACK
            } else {
                Color32::from_gray(15)
            };
            p.text(
                hr.left_center() + Vec2::new(4.0, 0.0),
                Align2::LEFT_CENTER,
                c.name,
                &font.color(name),
            );
        }
        let body = Rect::from_min_max(
            Pos2::new(r.left() + 1.0, hr.bottom() + 2.0),
            Pos2::new(r.right() - 1.0, r.bottom() - 2.0),
        );
        if body.height() <= 4.0 {
            return;
        }
        match c.content {
            ClipContent::Notes(notes) if !notes.is_empty() => {
                let lo = notes.iter().map(|n| n.key).min().unwrap_or(60) as f32;
                let hi = notes.iter().map(|n| n.key).max().unwrap_or(60) as f32;
                let span = (hi - lo + 1.0).max(8.0);
                let mid = (hi + lo) * 0.5;
                let row = (body.height() / span).clamp(1.5, 6.0);
                let bw = r.width() / c.len.max(1e-3);
                for n in notes.iter().filter(|n| n.start < c.len) {
                    let x0 = r.left() + n.start * bw;
                    let x1 = r.left() + (n.start + n.len).min(c.len) * bw;
                    let y = body.center().y - (n.key as f32 - mid) * row;
                    let nr = Rect::from_min_max(
                        Pos2::new(x0, y - row * 0.5),
                        Pos2::new(x1.max(x0 + 1.5), y + row * 0.5),
                    );
                    p.rect_filled(nr, 1.0, alpha(ink, 0.6 + 0.4 * n.velocity));
                }
            }
            ClipContent::Peaks {
                peaks,
                beats_per_peak,
                offset,
            } if !peaks.is_empty() && beats_per_peak > 0.0 => {
                let bw = r.width() / c.len.max(1e-3);
                let (cy, hh) = (body.center().y, body.height() * 0.5);
                let mut x = r.left().max(clip.left());
                while x < r.right().min(clip.right()) {
                    let b0 = offset + (x - r.left()) / bw;
                    let b1 = offset + (x + 1.0 - r.left()) / bw;
                    let i0 = (b0 / beats_per_peak).floor().max(0.0) as usize;
                    let i1 = ((b1 / beats_per_peak).ceil() as usize)
                        .max(i0 + 1)
                        .min(peaks.len());
                    if i0 < peaks.len() {
                        let (lo, hi) =
                            peaks[i0..i1].iter().fold((0.0f32, 0.0f32), |(lo, hi), pk| {
                                (lo.min(pk[0]), hi.max(pk[1]))
                            });
                        p.line_segment(
                            [Pos2::new(x, cy - hi * hh), Pos2::new(x, cy - lo * hh - 0.5)],
                            Stroke::new(1.0, alpha(ink, 0.85)),
                        );
                    }
                    x += 1.0;
                }
            }
            _ => {}
        }
    });
    if c.selected {
        p.rect_stroke(r.shrink(0.75), radius, Stroke::new(1.5, Color32::WHITE));
        if glow > 0.0 {
            p.rect_stroke(
                r.expand(2.0),
                radius + 1.0,
                Stroke::new(2.0, alpha(Color32::WHITE, 0.15 * glow)),
            );
        }
    } else {
        p.rect_stroke(
            r.shrink(0.5),
            radius,
            Stroke::new(1.0, alpha(shade(base, -0.4), 0.9)),
        );
    }
}

/// What a [`TrackHeader`] reports.
#[derive(Debug, Clone, Copy)]
pub struct TrackHeaderResponse {
    pub response: Response,
    /// The header was clicked: select its track.
    pub clicked: bool,
    /// A control changed: mute, solo, arm, automation, the volume or the
    /// name.
    pub changed: bool,
    /// It was right-clicked.
    pub context_menu: bool,
}

/// An arrangement track's header: a colour tab, an icon, its name
/// (double-click to rename it, with the egui overlay), mute / solo / arm /
/// automation latches, and optionally a volume slider and a level meter.
pub struct TrackHeader<'a> {
    name: &'a mut String,
    color: Color32,
    icon: Icon,
    mute: &'a mut bool,
    solo: &'a mut bool,
    arm: Option<&'a mut bool>,
    automation: Option<&'a mut bool>,
    volume_db: Option<&'a mut f32>,
    level: Option<f32>,
    selected: bool,
    id: Option<Id>,
}

impl std::fmt::Debug for TrackHeader<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TrackHeader")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl<'a> TrackHeader<'a> {
    pub fn new(name: &'a mut String, mute: &'a mut bool, solo: &'a mut bool) -> Self {
        Self {
            name,
            color: Accent::BLUE,
            icon: Icon::Keys,
            mute,
            solo,
            arm: None,
            automation: None,
            volume_db: None,
            level: None,
            selected: false,
            id: None,
        }
    }

    pub fn color(mut self, c: Color32) -> Self {
        self.color = c;
        self
    }

    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = i;
        self
    }

    /// A record-arm latch.
    pub fn arm(mut self, a: &'a mut bool) -> Self {
        self.arm = Some(a);
        self
    }

    /// A "show automation" latch.
    pub fn automation(mut self, a: &'a mut bool) -> Self {
        self.automation = Some(a);
        self
    }

    /// A volume slider, -60 to +6 dB, where there's room.
    pub fn volume(mut self, db: &'a mut f32) -> Self {
        self.volume_db = Some(db);
        self
    }

    /// A level meter at its right, 0..=1.
    pub fn level(mut self, l: f32) -> Self {
        self.level = Some(l);
        self
    }

    pub fn selected(mut self, s: bool) -> Self {
        self.selected = s;
        self
    }

    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// Handles the mouse and draws it in `rect`.
    pub fn show(self, ui: &mut Ui<'_>, rect: Rect) -> TrackHeaderResponse {
        let theme = ui.theme().clone();
        let (pal, ty) = (&theme.palette, &theme.typography);
        let id = self.id.unwrap_or_else(|| {
            Id::new(("track_header", rect.min.x.to_bits(), rect.min.y.to_bits()))
        });
        let meter_w = if self.level.is_some() { 6.0 } else { 0.0 };
        let content = Rect::from_min_max(
            Pos2::new(rect.left() + 32.0, rect.top() + 4.0),
            Pos2::new(rect.right() - 10.0 - meter_w, rect.bottom() - 4.0),
        );
        let name_rect = Rect::from_min_size(content.min, Vec2::new(content.width(), 20.0));
        let chip = Vec2::new(22.0, 17.0);
        let row_y = name_rect.bottom() + 3.0;
        // The latches and slider come first, so a click on them isn't the
        // header's.
        let mut controls = Vec::new();
        let mut x = content.left();
        let fits = row_y + chip.y <= rect.bottom();
        let mut changed = false;
        let mut place = |w: f32| {
            let r = Rect::from_min_size(Pos2::new(x, row_y), Vec2::new(w, chip.y));
            x += w + 3.0;
            r
        };
        let mut chips: Vec<(&mut bool, &str, Color32)> = vec![
            (self.mute, "M", Accent::ORANGE),
            (self.solo, "S", Color32::from_rgb(240, 210, 80)),
        ];
        if let Some(a) = self.arm {
            chips.push((a, "R", Accent::RED));
        }
        if let Some(a) = self.automation {
            chips.push((a, "A", Accent::GREEN));
        }
        let chip_rects: Vec<Rect> = chips.iter().map(|_| place(chip.x)).collect();
        let slider = Rect::from_min_max(
            Pos2::new(x + 2.0, row_y),
            Pos2::new(content.right(), row_y + chip.y),
        );

        // The header itself, under its controls.
        {
            let mut p = ui.painter();
            let body = rect.shrink2(Vec2::new(0.0, 1.0));
            let top = if self.selected {
                mix(pal.module, pal.highlight, 0.35)
            } else {
                pal.module
            };
            p.rrect_gradient(body, 0.0, shade(top, 0.06), shade(top, -0.06));
            if self.selected {
                p.rect_filled(body, 0.0, alpha(self.color, 0.10));
            }
            p.rect_filled(
                Rect::from_min_size(body.min, Vec2::new(5.0, body.height())),
                0.0,
                self.color,
            );
            p.line_segment(
                [rect.left_bottom(), rect.right_bottom()],
                Stroke::new(1.0, alpha(pal.grid, 0.9)),
            );
            let ir = Rect::from_center_size(
                Pos2::new(body.left() + 20.0, body.top() + 14.0),
                Vec2::splat(15.0),
            );
            paint_icon(&mut p, self.icon, ir, mix(self.color, Color32::WHITE, 0.3));
        }
        if fits {
            for ((flag, text, accent), r) in chips.into_iter().zip(&chip_rects) {
                changed |= ToggleChip::new(flag, text)
                    .accent(accent)
                    .size(chip)
                    .show(ui, r.min)
                    .changed;
                controls.push(*r);
            }
            if let Some(v) = self.volume_db
                && slider.width() > 30.0
            {
                changed |= Fader::new(Binding::value(v, -60.0..=6.0))
                    .default_value(0.0)
                    .accent(self.color)
                    .id(id.with("volume"))
                    .show(ui, slider)
                    .changed;
                controls.push(slider);
            }
        }
        if let Some(l) = self.level {
            let mr = Rect::from_min_max(
                Pos2::new(rect.right() - 6.0 - meter_w, rect.top() + 5.0),
                Pos2::new(rect.right() - 6.0, rect.bottom() - 5.0),
            );
            Meter::new(l).show(ui, mr);
        }

        // The name; a double-click renames it.
        let input = ui.input().clone();
        let on_controls = |p: Pos2| controls.iter().any(|r| r.contains(p));
        let pressed = input
            .pressed
            .filter(|p| rect.contains(*p) && !on_controls(*p) && ui.hovers(rect));
        let clicked = pressed.is_some();
        if pressed.is_some_and(|p| name_rect.contains(p)) && input.double_clicked {
            *ui.state::<bool>(id.with("renaming")) = true;
        }
        let renaming = *ui.state::<bool>(id.with("renaming"));
        if renaming {
            changed |= rename(ui, id, name_rect, self.name, ty.label_size * 1.25);
        } else {
            let font = ty.label().size(ty.label_size * 1.3).color(pal.text);
            let mut p = ui.painter();
            p.clipped(name_rect, |p| {
                p.text(
                    name_rect.left_center(),
                    Align2::LEFT_CENTER,
                    self.name,
                    &font,
                );
            });
        }
        let context_menu = input
            .secondary_pressed
            .is_some_and(|p| rect.contains(p) && ui.hovers(rect));
        TrackHeaderResponse {
            response: Response {
                rect,
                hovered: ui.hovers(rect),
                dragged: false,
                changed,
                clicked,
            },
            clicked,
            changed,
            context_menu,
        }
    }
}

/// Renaming a track over its name, in the egui overlay; true if the name
/// changed.
#[cfg(feature = "egui")]
fn rename(ui: &mut Ui<'_>, id: Id, rect: Rect, name: &mut String, size: f32) -> bool {
    if ui.egui_ctx().is_none() {
        *ui.state::<bool>(id.with("renaming")) = false;
        return false;
    }
    let (changed, done) = ui.egui_in(("track_name", id), rect, |eui| {
        let r = eui.add(egui::TextEdit::singleline(name).font(egui::FontId::proportional(size)));
        r.request_focus();
        let keys =
            eui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Escape));
        (r.changed(), r.lost_focus() || keys)
    });
    if done {
        *ui.state::<bool>(id.with("renaming")) = false;
    }
    changed
}

#[cfg(not(feature = "egui"))]
fn rename(ui: &mut Ui<'_>, id: Id, _rect: Rect, _name: &mut String, _size: f32) -> bool {
    *ui.state::<bool>(id.with("renaming")) = false;
    false
}

/// Velocity stalks for a [`PianoRoll`](crate::PianoRoll): given the same
/// notes, width and beats as the roll, it lines up under it. Drag across
/// it to draw velocities.
pub struct VelocityLane<'a> {
    notes: &'a mut [Note],
    beats: f32,
    accent: Option<Color32>,
    id: Option<Id>,
}

impl std::fmt::Debug for VelocityLane<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VelocityLane")
            .field("notes", &self.notes)
            .finish_non_exhaustive()
    }
}

impl<'a> VelocityLane<'a> {
    pub fn new(notes: &'a mut [Note]) -> Self {
        Self {
            notes,
            beats: 16.0,
            accent: None,
            id: None,
        }
    }

    /// How many beats show: the same as the piano roll's.
    pub fn beats(mut self, b: f32) -> Self {
        self.beats = b.max(1.0);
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
            Pos2::new(rect.left() + KEYS_W, rect.top() + 6.0),
            Pos2::new(rect.right() - 2.0, rect.bottom() - 4.0),
        );
        let bw = grid.width() / self.beats;
        let x_of = |b: f32| grid.left() + b * bw;
        let id = self.id.unwrap_or_else(|| {
            Id::new(("velocity_lane", rect.min.x.to_bits(), rect.min.y.to_bits()))
        });
        let drag = ui.drag_area(id, |p| grid.expand(3.0).contains(p));
        let mut changed = false;
        if drag.dragging
            && let Some(p) = drag.pos
        {
            let v = ((grid.bottom() - p.y) / grid.height()).clamp(0.02, 1.0);
            // From where the pointer was, so a fast drag paints each note
            // it passed.
            let prev = if drag.started { p } else { p - drag.delta };
            let (xa, xb) = (prev.x.min(p.x) - 3.0, prev.x.max(p.x) + 3.0);
            for n in self.notes.iter_mut() {
                let x = x_of(n.start);
                if x >= xa && x <= xb && n.velocity != v {
                    n.velocity = v;
                    changed = true;
                }
            }
        }
        if drag.hovered {
            ui.set_cursor(MouseCursor::Crosshair);
        }
        let mut p = ui.painter();
        theme.skin.surface(
            &mut p,
            &SurfaceLook {
                rect,
                radius: 6.0,
                kind: SurfaceKind::Screen,
                tint: None,
            },
            pal,
        );
        let small = theme.typography.label().size(10.0);
        p.text(
            Pos2::new(rect.left() + 8.0, rect.center().y),
            Align2::LEFT_CENTER,
            "VEL",
            &small.color(pal.text_dim),
        );
        p.clipped(grid.expand(3.0), |p| {
            for q in [0.25, 0.5, 0.75] {
                let y = grid.bottom() - grid.height() * q;
                p.line_segment(
                    [Pos2::new(grid.left(), y), Pos2::new(grid.right(), y)],
                    Stroke::new(1.0, alpha(pal.grid, 0.5)),
                );
            }
            for n in self.notes.iter() {
                let x = x_of(n.start);
                let top = grid.bottom() - grid.height() * n.velocity.clamp(0.0, 1.0);
                let c = mix(accent, Color32::WHITE, 0.2 * n.velocity);
                p.line_segment(
                    [Pos2::new(x, grid.bottom()), Pos2::new(x, top)],
                    Stroke::new(2.0, alpha(c, 0.85)),
                );
                p.circle_filled(Pos2::new(x, top), 3.0, c);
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
    fn automation_interpolates_between_points() {
        let pts = [
            AutoPoint {
                beat: 0.0,
                value: 0.0,
            },
            AutoPoint {
                beat: 4.0,
                value: 1.0,
            },
        ];
        assert_eq!(automation_value(&pts, 2.0, 0.5), 0.5);
        assert_eq!(automation_value(&pts, 9.0, 0.5), 1.0);
        assert_eq!(automation_value(&[], 9.0, 0.3), 0.3);
    }

    #[test]
    fn the_view_zooms_around_the_pointer() {
        let mut v = TimelineView::default();
        let b = v.beat_of(0.0, 120.0);
        v.zoom_around(0.0, 120.0, 2.0);
        assert!((v.beat_of(0.0, 120.0) - b).abs() < 1e-4);
        assert_eq!(v.px_per_beat, 48.0);
    }

    #[test]
    fn the_ruler_seeks_and_draws_a_loop() {
        let mut b = Bench::new();
        let mut view = TimelineView::default();
        let mut lp = (0.0, 0.0);
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 40.0));
        // 24 px a beat; the bottom half seeks.
        let (_, e) = b.frame(press(48.0, 35.0), |ui| {
            Ruler::new(&mut view)
                .loop_range(&mut lp, true)
                .show(ui, rect)
        });
        assert_eq!(e, Some(RulerEvent::Seek(2.0)));
        let (_, e) = b.frame(drag_to(72.0, 35.0), |ui| {
            Ruler::new(&mut view)
                .loop_range(&mut lp, true)
                .show(ui, rect)
        });
        assert_eq!(e, Some(RulerEvent::Seek(3.0)));
        b.frame(release(72.0, 35.0), |ui| {
            Ruler::new(&mut view)
                .loop_range(&mut lp, true)
                .show(ui, rect)
        });
        // The top strip draws a loop from beat 4 to 8.
        b.frame(press(97.0, 5.0), |ui| {
            Ruler::new(&mut view)
                .loop_range(&mut lp, true)
                .show(ui, rect)
        });
        let (_, e) = b.frame(drag_to(190.0, 5.0), |ui| {
            Ruler::new(&mut view)
                .loop_range(&mut lp, true)
                .show(ui, rect)
        });
        assert_eq!(e, Some(RulerEvent::LoopChanged));
        assert_eq!(lp, (4.0, 8.0));
    }

    fn clip(id: u64, lane: usize, start: f32, selected: bool) -> TimelineClip<'static> {
        TimelineClip {
            id,
            lane,
            start,
            len: 4.0,
            name: "clip",
            color: Accent::BLUE,
            muted: false,
            selected,
            content: ClipContent::None,
        }
    }

    #[test]
    fn a_clip_click_selects_and_a_drag_moves() {
        let mut b = Bench::new();
        let mut view = TimelineView::default();
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 100.0));
        let clips = [clip(7, 0, 2.0, false)];
        let mut run = |b: &mut Bench, input: Input| {
            let mut lanes = [
                Lane::clips(50.0, Accent::BLUE),
                Lane::clips(50.0, Accent::PINK),
            ];
            b.frame(input, |ui| {
                Timeline::new(&mut view, &mut lanes, &clips)
                    .show(ui, rect)
                    .1
            })
        };
        // The clip spans x = 48 to 144 on the first lane.
        assert!(run(&mut b, press(90.0, 25.0)).is_empty());
        let e = run(&mut b, release(90.0, 25.0));
        assert!(e.contains(&TimelineEvent::Select {
            id: 7,
            additive: false
        }));
        run(&mut b, press(90.0, 25.0));
        let e = run(&mut b, drag_to(138.0, 75.0));
        assert!(
            e.contains(&TimelineEvent::Move {
                id: 7,
                start: 4.0,
                lane: 1
            }),
            "{e:?}"
        );
        let e = run(&mut b, release(138.0, 75.0));
        assert!(e.contains(&TimelineEvent::DragFinished));
    }

    #[test]
    fn a_double_click_adds_an_automation_point() {
        let mut b = Bench::new();
        let mut view = TimelineView::default();
        let mut pts = vec![];
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 58.0));
        let double = Input {
            double_clicked: true,
            ..press(96.0, 29.0)
        };
        let e = b.frame(double, |ui| {
            let mut lanes = [Lane::automation(58.0, &mut pts, "CUT", Accent::GREEN, 0.5)];
            Timeline::new(&mut view, &mut lanes, &[]).show(ui, rect).1
        });
        assert!(e.contains(&TimelineEvent::Automation { lane: 0 }));
        assert_eq!(
            pts,
            [AutoPoint {
                beat: 4.0,
                value: 0.5
            }]
        );
    }

    #[test]
    fn dragging_across_the_lane_paints_velocities() {
        let mut b = Bench::new();
        let mut notes: Vec<Note> = (0..4)
            .map(|i| Note {
                key: 60,
                start: i as f32 * 4.0,
                len: 1.0,
                velocity: 0.8,
            })
            .collect();
        // 16 beats over 160 px from x = 44: notes at 44, 84, 124, 164.
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(206.0, 110.0));
        b.frame(press(44.0, 56.0), |ui| {
            VelocityLane::new(&mut notes).show(ui, rect)
        });
        b.frame(drag_to(126.0, 56.0), |ui| {
            VelocityLane::new(&mut notes).show(ui, rect)
        });
        let v: Vec<f32> = notes.iter().map(|n| (n.velocity * 100.0).round()).collect();
        assert_eq!(v, [50.0, 50.0, 50.0, 80.0]);
    }
}
