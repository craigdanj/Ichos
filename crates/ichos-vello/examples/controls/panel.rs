//! Every control, on one panel. Shared by the example window and the
//! snapshot test.

use ichos_params::{BoolParam, FloatParam, FloatRange, Param};
use ichos_vello::paint::alpha;
use ichos_vello::skin::{
    ButtonLook, ButtonShape, HandleLook, Interaction, KeyLook, LedLook, PadKind, PadLook, RailLook,
    VuLook,
};
use ichos_vello::{
    Accent, Align2, Chassis, Choice, Fader, Icon, Knob, Meter, Module, Pos2, Rect, Segmented,
    Stroke, Switch, Ui, Vec2, caption, layout, paint_icon,
};

const ICONS: [(Icon, &str); 43] = [
    (Icon::Power, "Power"),
    (Icon::Phase, "Phase"),
    (Icon::Headphones, "Headphones"),
    (Icon::Mute, "Mute"),
    (Icon::ChevronLeft, "ChevronLeft"),
    (Icon::ChevronRight, "ChevronRight"),
    (Icon::ChevronUp, "ChevronUp"),
    (Icon::ChevronDown, "ChevronDown"),
    (Icon::ArrowLeft, "ArrowLeft"),
    (Icon::ArrowRight, "ArrowRight"),
    (Icon::Upload, "Upload"),
    (Icon::Download, "Download"),
    (Icon::Gear, "Gear"),
    (Icon::Plus, "Plus"),
    (Icon::Minus, "Minus"),
    (Icon::Close, "Close"),
    (Icon::Play, "Play"),
    (Icon::Stop, "Stop"),
    (Icon::Record, "Record"),
    (Icon::Loop, "Loop"),
    (Icon::Tube, "Tube"),
    (Icon::Tape, "Tape"),
    (Icon::Diode, "Diode"),
    (Icon::Sine, "Sine"),
    (Icon::Saw, "Saw"),
    (Icon::Square, "Square"),
    (Icon::Link, "Link"),
    (Icon::Rewind, "Rewind"),
    (Icon::FastForward, "FastForward"),
    (Icon::Metronome, "Metronome"),
    (Icon::Waveform, "Waveform"),
    (Icon::Keys, "Keys"),
    (Icon::Drum, "Drum"),
    (Icon::Automation, "Automation"),
    (Icon::Scissors, "Scissors"),
    (Icon::Magnet, "Magnet"),
    (Icon::Pencil, "Pencil"),
    (Icon::Folder, "Folder"),
    (Icon::Sliders, "Sliders"),
    (Icon::Trash, "Trash"),
    (Icon::Copy, "Copy"),
    (Icon::Undo, "Undo"),
    (Icon::Redo, "Redo"),
];

pub struct Controls {
    knobs: [FloatParam; 10],
    fader_a: FloatParam,
    fader_b: FloatParam,
    fader_h: FloatParam,
    bypass: BoolParam,
    sync: BoolParam,
    tall: BoolParam,
    mode: usize,
    pills: [bool; 2],
    rounds: [bool; 3],
    rail: usize,
    pads: [bool; 8],
    chips: [bool; 2],
    steps: [bool; 16],
    keys: Option<usize>,
    handle: Option<usize>,
}

pub fn controls() -> Controls {
    let k = |id, name, v| FloatParam::new(id, name, v, FloatRange::Linear { min: 0.0, max: 1.0 });
    let percent = |id, name, v| {
        FloatParam::new(
            id,
            name,
            v,
            FloatRange::Linear {
                min: 0.0,
                max: 100.0,
            },
        )
        .with_unit("%")
    };
    Controls {
        knobs: [
            k("plain", "Plain", 0.6),
            k("arc", "Arc", 0.7),
            k("ticks", "Ticks", 0.4),
            k("ring", "LED Ring", 0.55),
            percent("inside", "Value", 72.0),
            k("mod", "Mod", 0.45),
            FloatParam::new(
                "pan",
                "Pan",
                0.2,
                FloatRange::Linear {
                    min: -1.0,
                    max: 1.0,
                },
            ),
            k("accent", "Accent", 0.8),
            k("small", "Small", 0.3),
            FloatParam::new(
                "steps",
                "Steps",
                2.0,
                FloatRange::Linear { min: 0.0, max: 4.0 },
            ),
        ],
        fader_a: percent("fa", "Level", 75.0),
        fader_b: percent("fb", "Send", 40.0),
        fader_h: FloatParam::new(
            "fh",
            "Balance",
            0.0,
            FloatRange::Linear {
                min: -1.0,
                max: 1.0,
            },
        ),
        bypass: BoolParam::new("bypass", "Bypass", true),
        sync: BoolParam::new("sync", "Sync", false),
        tall: BoolParam::new("tall", "Up", true),
        mode: 1,
        pills: [true, false],
        rounds: [true, false, true],
        rail: 1,
        pads: [true, false, false, true, false, true, false, false],
        chips: [true, false],
        steps: [
            true, false, false, true, false, false, true, false, true, false, true, false, false,
            true, false, false,
        ],
        keys: None,
        handle: None,
    }
}

fn idle(hovered: bool, active: bool) -> Interaction {
    Interaction {
        hovered,
        active,
        focused: false,
        enabled: true,
    }
}

/// A click toggles `on`; returns whether the pointer is over `rect`.
fn latch(ui: &mut Ui<'_>, rect: Rect, on: &mut bool) -> bool {
    if ui.pressed_in(rect) {
        *on = !*on;
    }
    ui.hovers(rect)
}

fn knobs(ui: &mut Ui<'_>, c: &Controls, body: Rect, t: f32) {
    let rows = layout::rows(body, 2, 6.0);
    let top = layout::columns(rows[0], 5, 6.0);
    let bottom = layout::columns(rows[1], 5, 6.0);
    let k = &c.knobs;
    Knob::new(&k[0]).show_labelled(ui, top[0]);
    Knob::new(&k[1]).arc(true).show_labelled(ui, top[1]);
    Knob::new(&k[2]).ticks(11).show_labelled(ui, top[2]);
    Knob::new(&k[3]).led_ring(true).show_labelled(ui, top[3]);
    Knob::new(&k[4])
        .value_inside("%")
        .arc(true)
        .no_label()
        .show_labelled(ui, top[4]);
    let live = (k[5].normalized() + 0.2 * (t * 1.7).sin()).clamp(0.0, 1.0);
    Knob::new(&k[5])
        .modulation(-0.2, 0.2)
        .mod_live(live)
        .show_labelled(ui, bottom[0]);
    Knob::new(&k[6])
        .bipolar()
        .arc(true)
        .end_dots(true)
        .range_labels("L", "R")
        .show_labelled(ui, bottom[1]);
    Knob::new(&k[7])
        .arc(true)
        .ticks(7)
        .accent(Accent::PINK)
        .show_labelled(ui, bottom[2]);
    Knob::new(&k[8])
        .small()
        .arc(true)
        .show_labelled(ui, bottom[3]);
    Knob::new(&k[9])
        .ticks(5)
        .step(1.0)
        .end_dots(true)
        .show_labelled(ui, bottom[4]);
}

fn faders(ui: &mut Ui<'_>, c: &Controls, body: Rect, signal: f32) {
    let (verticals, horizontal) = layout::split_bottom(body, 46.0, 8.0);
    let cols = layout::columns(verticals, 2, 10.0);
    Fader::new(&c.fader_a)
        .named()
        .meter(signal * c.fader_a.normalized())
        .show(ui, cols[0]);
    Fader::new(&c.fader_b)
        .named()
        .accent(Accent::GREEN)
        .show(ui, cols[1]);
    Fader::new(&c.fader_h).named().show(ui, horizontal);
}

fn meters(ui: &mut Ui<'_>, body: Rect, t: f32) {
    let (bars, rest) = layout::split_left(body, 92.0, 12.0);
    let cols = layout::columns(bars, 3, 6.0);
    let l = 0.55 + 0.35 * (t * 2.3).sin() * (t * 0.9).cos();
    let r = 0.5 + 0.35 * (t * 1.9 + 1.0).sin() * (t * 1.1).cos();
    Meter::new(l)
        .peak((l + 0.1).min(1.0))
        .segments(18)
        .show(ui, cols[0]);
    Meter::new(r)
        .peak((r + 0.08).min(1.0))
        .segments(18)
        .show(ui, cols[1]);
    Meter::new((l + r) * 0.5).show(ui, cols[2]);
    let rows = layout::rows(rest, 4, 6.0);
    caption(
        ui,
        rows[0].left_center(),
        Align2::LEFT_CENTER,
        "GAIN REDUCTION",
    );
    let gr = Rect::from_min_size(rows[1].min, Vec2::new(rows[1].width(), 10.0));
    Meter::gain_reduction(9.0 * (1.0 - l), 18.0).show(ui, gr);
    caption(ui, rows[2].left_center(), Align2::LEFT_CENTER, "HORIZONTAL");
    let h = Rect::from_min_size(rows[3].min, Vec2::new(rows[3].width(), 10.0));
    Meter::new(r).segments(24).show(ui, h);
}

fn switches_and_buttons(ui: &mut Ui<'_>, c: &mut Controls, body: Rect) {
    let theme = ui.theme().clone();
    let (pal, skin) = (&theme.palette, theme.skin.clone());
    let cols = layout::columns_weighted(body, &[1.0, 1.2, 1.1], 14.0);

    // Switches and a segmented choice.
    let rows = layout::rows(cols[0], 4, 6.0);
    Switch::new(&c.bypass).show(ui, rows[0].min);
    Switch::new(&c.sync)
        .accent(Accent::GREEN)
        .show(ui, rows[1].min);
    Switch::new(&c.tall)
        .size(Vec2::new(22.0, 40.0))
        .show(ui, rows[2].min - Vec2::new(0.0, 6.0));
    let seg = Rect::from_min_size(rows[3].min, Vec2::new(rows[3].width(), 30.0));
    Segmented::new(Choice::index(&mut c.mode, &["LP", "BP", "HP"])).show(ui, seg);

    // Buttons: pills, round icon buttons and flush ones.
    let rows = layout::rows(cols[1], 3, 8.0);
    let pills = layout::columns(
        Rect::from_min_size(rows[0].min, Vec2::new(rows[0].width(), 28.0)),
        2,
        8.0,
    );
    for (i, label) in ["BYPASS", "SOLO"].iter().enumerate() {
        let hovered = latch(ui, pills[i], &mut c.pills[i]);
        let look = ButtonLook {
            rect: pills[i],
            shape: ButtonShape::Pill,
            on: c.pills[i],
            accent: if i == 1 { Accent::GREEN } else { pal.accent },
            state: idle(hovered, false),
        };
        let ink = skin.button(&mut ui.painter(), &look, pal);
        ui.text_in(
            pills[i],
            Align2::CENTER_CENTER,
            label,
            &theme.typography.label().color(ink),
        );
    }
    let icons = [Icon::Power, Icon::Phase, Icon::Mute];
    for (i, icon) in icons.into_iter().enumerate() {
        let rect = Rect::from_min_size(
            rows[1].min + Vec2::new(i as f32 * 44.0, 0.0),
            Vec2::splat(34.0),
        );
        let hovered = latch(ui, rect, &mut c.rounds[i]);
        let look = ButtonLook {
            rect,
            shape: ButtonShape::Round,
            on: c.rounds[i],
            accent: pal.accent,
            state: idle(hovered, false),
        };
        let ink = skin.button(&mut ui.painter(), &look, pal);
        paint_icon(&mut ui.painter(), icon, rect.shrink(10.0), ink);
    }
    for (i, icon) in [Icon::ChevronLeft, Icon::ChevronRight, Icon::Gear]
        .into_iter()
        .enumerate()
    {
        let rect = Rect::from_min_size(
            rows[2].min + Vec2::new(i as f32 * 34.0, 0.0),
            Vec2::splat(28.0),
        );
        let hovered = ui.hovers(rect);
        let look = ButtonLook {
            rect,
            shape: ButtonShape::Ghost,
            on: false,
            accent: pal.accent,
            state: idle(hovered, false),
        };
        let ink = skin.button(&mut ui.painter(), &look, pal);
        paint_icon(&mut ui.painter(), icon, rect.shrink(7.0), ink);
    }

    // Lamps and a rail selector.
    let rows = layout::rows(cols[2], 3, 8.0);
    caption(
        ui,
        rows[0].left_top() + Vec2::new(0.0, 6.0),
        Align2::LEFT_CENTER,
        "LEDS",
    );
    for (i, (color, level)) in [
        (pal.accent, 1.0),
        (Accent::GREEN, 1.0),
        (Accent::PINK, 0.5),
        (pal.accent, 0.0),
    ]
    .into_iter()
    .enumerate()
    {
        let center = rows[0].left_top() + Vec2::new(10.0 + i as f32 * 26.0, 30.0);
        skin.led(
            &mut ui.painter(),
            &LedLook {
                center,
                radius: 5.0,
                color,
                level,
            },
            pal,
        );
    }
    caption(
        ui,
        rows[1].left_top() + Vec2::new(0.0, 10.0),
        Align2::LEFT_CENTER,
        "RAIL",
    );
    let y = rows[1].top() + 34.0;
    let stops: Vec<Pos2> = (0..4)
        .map(|i| Pos2::new(rows[1].left() + 10.0 + i as f32 * 40.0, y))
        .collect();
    let mut hovered = None;
    for (i, s) in stops.iter().enumerate() {
        let hit = Rect::from_center_size(*s, Vec2::splat(18.0));
        if ui.hovers(hit) {
            hovered = Some(i);
        }
        if ui.pressed_in(hit) {
            c.rail = i;
        }
    }
    let path = [stops[0], stops[3]];
    skin.rail(
        &mut ui.painter(),
        &RailLook {
            path: &path,
            stops: &stops,
            selected: c.rail,
            hovered,
            accent: pal.accent,
        },
        pal,
    );
    for (i, l) in ["1", "2", "3", "4"].iter().enumerate() {
        let style = theme.typography.scale().color(pal.text_dim);
        ui.text(
            stops[i] + Vec2::new(0.0, 14.0),
            Align2::CENTER_CENTER,
            l,
            &style,
        );
    }
}

fn pads(ui: &mut Ui<'_>, c: &mut Controls, body: Rect, t: f32) {
    let theme = ui.theme().clone();
    let (pal, skin) = (&theme.palette, theme.skin.clone());
    let (grid, rest) = layout::split_top(body, body.height() * 0.55, 8.0);
    let rows = layout::rows(grid, 2, 6.0);
    for (r, row) in rows.iter().enumerate() {
        for (i, cell) in layout::columns(*row, 4, 6.0).into_iter().enumerate() {
            let n = r * 4 + i;
            let hovered = latch(ui, cell, &mut c.pads[n]);
            let level = 0.6 + 0.4 * (t * 3.0 + n as f32).sin();
            skin.pad(
                &mut ui.painter(),
                &PadLook {
                    rect: cell,
                    radius: 5.0,
                    on: c.pads[n],
                    level,
                    accent: if r == 0 { pal.accent } else { Accent::GREEN },
                    kind: PadKind::Pad,
                    state: idle(hovered, false),
                },
                pal,
            );
        }
    }
    let (chips, cells) = layout::split_left(rest, 50.0, 8.0);
    for (i, label) in ["S", "M"].iter().enumerate() {
        let rect = Rect::from_min_size(
            chips.min + Vec2::new(0.0, i as f32 * 28.0),
            Vec2::new(24.0, 22.0),
        );
        let hovered = latch(ui, rect, &mut c.chips[i]);
        skin.pad(
            &mut ui.painter(),
            &PadLook {
                rect,
                radius: 3.0,
                on: c.chips[i],
                level: 1.0,
                accent: if i == 0 { Accent::GREEN } else { Accent::PINK },
                kind: PadKind::Chip,
                state: idle(hovered, false),
            },
            pal,
        );
        ui.text_in(
            rect,
            Align2::CENTER_CENTER,
            label,
            &theme.typography.label().color(pal.text),
        );
    }
    // A step sequencer: the playhead sweeps the cells.
    let playing = ((t * 4.0) as usize) % 8;
    for (r, row) in layout::rows(cells, 2, 4.0).iter().enumerate() {
        for (i, cell) in layout::columns(*row, 8, 3.0).into_iter().enumerate() {
            let n = r * 8 + i;
            let hovered = latch(ui, cell, &mut c.steps[n]);
            skin.pad(
                &mut ui.painter(),
                &PadLook {
                    rect: cell,
                    radius: 2.0,
                    on: c.steps[n],
                    level: if i == playing { 1.0 } else { 0.5 },
                    accent: pal.accent,
                    kind: PadKind::Cell,
                    state: idle(hovered, false),
                },
                pal,
            );
        }
    }
}

fn vus(ui: &mut Ui<'_>, body: Rect, t: f32) {
    let theme = ui.theme().clone();
    let (pal, ty) = (&theme.palette, &theme.typography);
    let marks = [
        (0.0, "-20"),
        (0.25, "-10"),
        (0.45, "-5"),
        (0.62, "-3"),
        (0.75, "0"),
        (0.88, "+2"),
        (1.0, "+3"),
    ];
    let needle = 0.5 + 0.3 * (t * 1.3).sin() * (t * 0.6 + 2.0).cos();
    let look = |rect, label| VuLook {
        rect,
        needle,
        zero: 0.75,
        marks: &marks,
        label,
        tint: pal.accent,
        peak: needle > 0.78,
        scale_font: ty.scale().size(8.5),
        label_font: ty.heading(0.8),
    };
    let skin = theme.skin.clone();
    let size = Vec2::new(body.width(), body.width() * 0.6).min(body.size());
    let face = Rect::from_center_size(body.center(), size);
    skin.vu_meter(&mut ui.painter(), &look(face, "VU"), pal);
}

fn keys_and_envelope(ui: &mut Ui<'_>, c: &mut Controls, body: Rect) {
    let theme = ui.theme().clone();
    let (pal, skin) = (&theme.palette, theme.skin.clone());
    let (keys, env) = layout::split_left(body, body.width() * 0.56, 16.0);

    // Two octaves; the held key and C major are lit.
    let whites = 15;
    let w = keys.width() / whites as f32;
    let pointer = ui.input().pointer;
    let down = ui.input().primary_down;
    let black_of = [Some(0), Some(1), None, Some(3), Some(4), Some(5), None];
    let mut black_rects = Vec::new();
    for i in 0..whites - 1 {
        if black_of[i % 7].is_some() {
            let x = keys.left() + (i + 1) as f32 * w - w * 0.3;
            black_rects.push((
                i,
                Rect::from_min_size(
                    Pos2::new(x, keys.top()),
                    Vec2::new(w * 0.6, keys.height() * 0.6),
                ),
            ));
        }
    }
    let over_black = black_rects
        .iter()
        .find(|(_, r)| pointer.is_some_and(|p| r.contains(p)))
        .map(|(i, _)| 100 + i);
    c.keys = if down {
        over_black.or_else(|| {
            pointer
                .filter(|p| keys.contains(*p))
                .map(|p| ((p.x - keys.left()) / w) as usize)
        })
    } else {
        None
    };
    for i in 0..whites {
        let rect = Rect::from_min_size(
            Pos2::new(keys.left() + i as f32 * w, keys.top()),
            Vec2::new(w - 1.0, keys.height()),
        );
        let hover_white = ui.hovers(rect) && over_black.is_none();
        skin.key(
            &mut ui.painter(),
            &KeyLook {
                rect,
                black: false,
                pressed: c.keys == Some(i),
                highlight: (i % 7 == 0).then_some(alpha(pal.accent, 0.8)),
                state: idle(hover_white, false),
            },
            pal,
        );
    }
    for (i, rect) in &black_rects {
        let hover_black = ui.hovers(*rect);
        skin.key(
            &mut ui.painter(),
            &KeyLook {
                rect: *rect,
                black: true,
                pressed: c.keys == Some(100 + i),
                highlight: None,
                state: idle(hover_black, false),
            },
            pal,
        );
    }

    // An envelope drawn with handles.
    paint_surface_well(ui, env);
    let e = env.shrink(14.0);
    let points = [
        e.left_bottom(),
        Pos2::new(e.left() + e.width() * 0.18, e.top()),
        Pos2::new(e.left() + e.width() * 0.42, e.top() + e.height() * 0.4),
        Pos2::new(e.left() + e.width() * 0.75, e.top() + e.height() * 0.4),
        e.right_bottom(),
    ];
    ui.painter().fill_under(
        &points,
        e.bottom(),
        alpha(pal.accent, 0.3),
        alpha(pal.accent, 0.0),
    );
    ui.painter().glow_curve(&points, 2.0, pal.accent, 1.0);
    for (i, q) in points[1..4].iter().enumerate() {
        let hit = Rect::from_center_size(*q, Vec2::splat(16.0));
        if ui.pressed_in(hit) {
            c.handle = Some(i);
        }
        let over = ui.hovers(hit);
        skin.handle(
            &mut ui.painter(),
            &HandleLook {
                center: *q,
                radius: 6.0,
                color: pal.accent,
                selected: c.handle == Some(i),
                state: idle(over, false),
            },
            pal,
        );
    }
    let mut p = ui.painter();
    p.line_segment(
        [e.left_bottom(), e.right_bottom()],
        Stroke::new(1.0, alpha(pal.text_dim, 0.4)),
    );
}

fn paint_surface_well(ui: &mut Ui<'_>, rect: Rect) {
    ichos_vello::paint_surface(ui, rect, 8.0, ichos_vello::skin::SurfaceKind::Well);
}

fn icons(ui: &mut Ui<'_>, body: Rect) {
    let theme = ui.theme().clone();
    let pal = &theme.palette;
    let (grid, name) = layout::split_bottom(body, 18.0, 4.0);
    let cols = 11;
    let cell = grid.width() / cols as f32;
    let mut hovered = None;
    for (i, (icon, label)) in ICONS.iter().enumerate() {
        let c = Pos2::new(
            grid.left() + (i % cols) as f32 * cell + cell * 0.5,
            grid.top() + (i / cols) as f32 * cell.min(grid.height() / 4.0) + cell * 0.45,
        );
        let rect = Rect::from_center_size(c, Vec2::splat(18.0));
        let over = ui.hovers(rect.expand(6.0));
        if over {
            hovered = Some(*label);
        }
        let color = if over { pal.accent } else { pal.text };
        paint_icon(&mut ui.painter(), *icon, rect, color);
    }
    let text = hovered.unwrap_or("Point at an icon for its name");
    caption(ui, name.left_center(), Align2::LEFT_CENTER, text);
}

/// Draws every control into the window.
pub fn draw(ui: &mut Ui<'_>, c: &mut Controls, t: f32) {
    let inside = Chassis::new().margin(16.0).show(ui, ui.rect());
    let rows = layout::rows_weighted(inside, &[250.0, 190.0, 180.0], 12.0);
    let signal = 0.6 + 0.3 * (t * 1.7).sin();

    let top = layout::columns_weighted(rows[0], &[610.0, 210.0, 250.0], 12.0);
    let m = Module::new("KNOBS").show(ui, top[0]);
    knobs(ui, c, m.body, t);
    let m = Module::new("FADERS").show(ui, top[1]);
    faders(ui, c, m.body, signal);
    let m = Module::new("METERS").recessed().show(ui, top[2]);
    meters(ui, m.body, t);

    let mid = layout::columns_weighted(rows[1], &[560.0, 260.0, 250.0], 12.0);
    let m = Module::new("SWITCHES & BUTTONS").show(ui, mid[0]);
    switches_and_buttons(ui, c, m.body);
    let m = Module::new("PADS").show(ui, mid[1]);
    pads(ui, c, m.body, t);
    let m = Module::new("VU").show(ui, mid[2]);
    vus(ui, m.body, t);

    let bottom = layout::columns_weighted(rows[2], &[620.0, 450.0], 12.0);
    let m = Module::new("KEYS & ENVELOPE").show(ui, bottom[0]);
    keys_and_envelope(ui, c, m.body);
    let m = Module::new("ICONS").show(ui, bottom[1]);
    icons(ui, m.body);
}
