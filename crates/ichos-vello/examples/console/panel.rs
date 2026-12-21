//! The console's panel: a valve mastering console in the vintage theme.
//! Shared by the example window and the snapshot test.

use ichos_params::{BoolParam, FloatParam, FloatRange, Param};
use ichos_vello::paint::{alpha, angled, mix};
use ichos_vello::skin::{LedLook, VuLook};
use ichos_vello::{
    Align2, Chassis, Color32, Fader, Knob, KnobStyle, Module, Pos2, Rect, Stroke, Ui, Vec2, layout,
    paint_surface,
};
use std::f32::consts::TAU;

/// Where a knob's travel starts and how far it turns, as the knob draws it.
const START: f32 = 0.375 * TAU;
const SWEEP: f32 = 0.75 * TAU;

pub struct ConsoleParams {
    power: BoolParam,
    bypass: BoolParam,
    mono: BoolParam,
    phase: BoolParam,
    input: FloatParam,
    threshold: FloatParam,
    ratio: FloatParam,
    output: FloatParam,
    low_gain: FloatParam,
    mid_gain: FloatParam,
    high_gain: FloatParam,
    low_freq: FloatParam,
    mid_freq: FloatParam,
    high_freq: FloatParam,
    q: FloatParam,
    drive: FloatParam,
    warmth: FloatParam,
    master: FloatParam,
    balance: FloatParam,
    attack: FloatParam,
    release: FloatParam,
    makeup: FloatParam,
}

pub fn params() -> ConsoleParams {
    let lin = |id, name, min, max, v| FloatParam::new(id, name, v, FloatRange::Linear { min, max });
    let skew = |id, name, min, max, v| {
        FloatParam::new(
            id,
            name,
            v,
            FloatRange::Skewed {
                min,
                max,
                factor: 0.3,
            },
        )
    };
    ConsoleParams {
        power: BoolParam::new("power", "Power", true),
        bypass: BoolParam::new("bypass", "Bypass", false),
        mono: BoolParam::new("mono", "Mono", true),
        phase: BoolParam::new("phase", "Phase", false),
        input: lin("input", "Input Gain", -18.0, 18.0, 0.0).with_unit(" dB"),
        threshold: lin("threshold", "Threshold", -40.0, 0.0, -12.0).with_unit(" dB"),
        ratio: lin("ratio", "Ratio", 0.0, 5.0, 1.0),
        output: lin("output", "Output", -18.0, 18.0, 0.0).with_unit(" dB"),
        low_gain: lin("low_gain", "Low Gain", -12.0, 12.0, 2.0).with_unit(" dB"),
        mid_gain: lin("mid_gain", "Mid Gain", -12.0, 12.0, -1.5).with_unit(" dB"),
        high_gain: lin("high_gain", "High Gain", -12.0, 12.0, 3.0).with_unit(" dB"),
        low_freq: skew("low_freq", "Low Freq", 30.0, 400.0, 90.0).with_unit(" Hz"),
        mid_freq: skew("mid_freq", "Mid Freq", 400.0, 4000.0, 900.0).with_unit(" Hz"),
        high_freq: skew("high_freq", "High Freq", 4000.0, 20000.0, 8000.0).with_unit(" Hz"),
        q: lin("q", "Q", 0.3, 3.0, 0.9),
        drive: lin("drive", "Drive", 0.0, 10.0, 6.0),
        warmth: lin("warmth", "Warmth", 0.0, 10.0, 5.0),
        master: lin("master", "Master Level", 0.0, 100.0, 80.0),
        balance: lin("balance", "Balance", -1.0, 1.0, 0.0),
        attack: skew("attack", "Attack", 0.5, 100.0, 10.0).with_unit(" ms"),
        release: skew("release", "Release", 50.0, 2500.0, 300.0).with_unit(" ms"),
        makeup: lin("makeup", "Makeup Gain", 0.0, 12.0, 4.0).with_unit(" dB"),
    }
}

/// Bold cream lettering, as on the panel.
fn title(ui: &mut Ui<'_>, pos: Pos2, anchor: Align2, text: &str) -> Rect {
    let theme = ui.theme().clone();
    let style = theme.typography.heading(0.93).color(theme.palette.text);
    ui.painter().engraved_text(pos, anchor, text, &style)
}

/// Small scale lettering.
fn small(ui: &mut Ui<'_>, pos: Pos2, anchor: Align2, text: &str) {
    let theme = ui.theme().clone();
    let style =
        theme
            .typography
            .scale()
            .color(mix(theme.palette.text_dim, theme.palette.text, 0.55));
    ui.text(pos, anchor, text, &style);
}

/// A knob with its name above and scale labels below.
fn knob(
    ui: &mut Ui<'_>,
    param: &FloatParam,
    cell: Rect,
    d: f32,
    style: KnobStyle,
    scale: [&str; 3],
) {
    knob_at(ui, param, cell, 26.0, d, style, scale);
}

/// [`knob`], its centre `drop` + the radius below the cell's top.
fn knob_at(
    ui: &mut Ui<'_>,
    param: &FloatParam,
    cell: Rect,
    drop: f32,
    d: f32,
    style: KnobStyle,
    scale: [&str; 3],
) {
    let c = Pos2::new(cell.center().x, cell.top() + drop + d * 0.5);
    title(
        ui,
        Pos2::new(c.x, cell.top() + 7.0),
        Align2::CENTER_CENTER,
        &param.name().to_uppercase(),
    );
    Knob::new(param)
        .no_label()
        .style(style)
        .ticks(11)
        .diameter(d)
        .show(ui, c);
    let r = d * 0.5;
    let y = c.y + r + 10.0;
    small(
        ui,
        c + angled(START) * (r + 14.0) + Vec2::new(-3.0, 4.0),
        Align2::CENTER_CENTER,
        scale[0],
    );
    small(ui, Pos2::new(c.x, y + 3.0), Align2::CENTER_CENTER, scale[1]);
    small(
        ui,
        c + angled(START + SWEEP) * (r + 14.0) + Vec2::new(3.0, 4.0),
        Align2::CENTER_CENTER,
        scale[2],
    );
}

/// A pilot lamp, a bat-handle toggle and its labels.
fn toggle(ui: &mut Ui<'_>, param: &BoolParam, cell: Rect, name: &str, on: &str, off: &str) {
    let theme = ui.theme().clone();
    let cx = cell.center().x;
    let lit = param.value();
    theme.skin.led(
        &mut ui.painter(),
        &LedLook {
            center: Pos2::new(cx, cell.top() + 10.0),
            radius: 5.5,
            color: Color32::from_rgb(255, 150, 20),
            level: if lit { 1.0 } else { 0.0 },
        },
        &theme.palette,
    );
    title(
        ui,
        Pos2::new(cx, cell.top() + 36.0),
        Align2::CENTER_CENTER,
        name,
    );
    let size = Vec2::new(30.0, 46.0);
    let at = Pos2::new(cx - size.x * 0.5, cell.top() + 50.0);
    ichos_vello::Switch::new(param)
        .no_label()
        .size(size)
        .show(ui, at);
    small(
        ui,
        Pos2::new(cx + 20.0, at.y + size.y * 0.5),
        Align2::LEFT_CENTER,
        on,
    );
    small(
        ui,
        Pos2::new(cx, at.y + size.y + 10.0),
        Align2::CENTER_CENTER,
        off,
    );
}

/// Position of `db` on a VU scale running from -20 to +3.
fn vu_pos(db: f32) -> f32 {
    let a = |db: f32| 10f32.powf(db / 20.0);
    (a(db) - a(-20.0)) / (a(3.0) - a(-20.0))
}

fn vu(ui: &mut Ui<'_>, rect: Rect, name: &str, db: f32) {
    let theme = ui.theme().clone();
    paint_surface(ui, rect, 8.0, ichos_vello::skin::SurfaceKind::Well);
    let marks: Vec<(f32, &str)> = [
        (-20.0, "-20"),
        (-10.0, "-10"),
        (-7.0, "-7"),
        (-5.0, "-5"),
        (-3.0, "-3"),
        (-2.0, ""),
        (-1.0, "-1"),
        (0.0, "0"),
        (1.0, "+1"),
        (2.0, "+2"),
        (3.0, "+3"),
    ]
    .into_iter()
    .map(|(d, l)| (vu_pos(d), l))
    .collect();
    let face = Rect::from_min_max(
        rect.min + Vec2::splat(5.0),
        Pos2::new(rect.right() - 5.0, rect.bottom() - 24.0),
    );
    let ty = &theme.typography;
    theme.skin.vu_meter(
        &mut ui.painter(),
        &VuLook {
            rect: face,
            needle: vu_pos(db).clamp(-0.03, 1.04),
            zero: vu_pos(0.0),
            marks: &marks,
            label: "dB",
            tint: theme.palette.accent,
            peak: false,
            scale_font: ty.scale().size(8.5),
            label_font: ty.heading(0.95),
        },
        &theme.palette,
    );
    title(
        ui,
        Pos2::new(rect.center().x, rect.bottom() - 12.0),
        Align2::CENTER_CENTER,
        name,
    );
}

/// Response of the three bands, in dB, at `f` Hz.
fn eq_db(p: &ConsoleParams, f: f32) -> f32 {
    let band = |gain: f32, centre: f32, width: f32| {
        let x = (f / centre).log2() / width;
        gain * (-x * x).exp()
    };
    let q = p.q.value();
    let low_cut = -18.0 * (1.0 / (1.0 + (f / 28.0).powi(3))).min(1.0);
    band(p.low_gain.value() * 1.6, p.low_freq.value(), 1.3 / q)
        + band(p.mid_gain.value() * 1.5, p.mid_freq.value(), 1.1 / q)
        + band(p.high_gain.value() * 1.4, p.high_freq.value(), 1.0 / q)
        + low_cut
}

fn eq_screen(ui: &mut Ui<'_>, rect: Rect, p: &ConsoleParams) {
    let theme = ui.theme().clone();
    let pal = &theme.palette;
    paint_surface(ui, rect, 8.0, ichos_vello::skin::SurfaceKind::Screen);
    let glass = rect.shrink(8.0);
    let plot = Rect::from_min_max(
        glass.min + Vec2::new(40.0, 10.0),
        glass.max - Vec2::new(10.0, 20.0),
    );
    let x_of = |f: f32| plot.left() + plot.width() * ((f / 20.0).log10() / 3.0);
    let y_of = |db: f32| plot.center().y - db / 36.0 * plot.height();
    let grid = alpha(Color32::from_rgb(150, 104, 40), 0.35);
    let label = ichos_vello::TextStyle {
        size: 8.0,
        ..theme.typography.scale()
    }
    .color(Color32::from_rgb(190, 150, 96));
    {
        let mut painter = ui.painter();
        for k in 1..=4 {
            for m in 1..10 {
                let f = m as f32 * 10f32.powi(k);
                if (20.0..=20000.0).contains(&f) {
                    let x = x_of(f);
                    painter.line_segment(
                        [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
                        Stroke::new(if m == 1 { 0.9 } else { 0.5 }, grid),
                    );
                }
            }
        }
        for i in 0..=12 {
            let db = 18.0 - i as f32 * 3.0;
            let y = y_of(db);
            let w = if i % 2 == 0 { 0.8 } else { 0.4 };
            painter.line_segment(
                [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
                Stroke::new(w, grid),
            );
            if i % 2 == 0 {
                let text = if db > 0.0 {
                    format!("+{db} dB")
                } else {
                    format!("{db} dB")
                };
                painter.text(
                    Pos2::new(plot.left() - 5.0, y),
                    Align2::RIGHT_CENTER,
                    &text,
                    &label,
                );
            }
        }
        for (f, text, anchor) in [
            (20.0, "20 Hz", Align2::LEFT_CENTER),
            (100.0, "100 Hz", Align2::CENTER_CENTER),
            (1000.0, "1 kHz", Align2::CENTER_CENTER),
            (10000.0, "10 kHz", Align2::RIGHT_CENTER),
            (20000.0, "20 kHz", Align2::RIGHT_CENTER),
        ] {
            let x = if f == 10000.0 { x_of(f) - 2.0 } else { x_of(f) };
            painter.text(
                Pos2::new(x, plot.bottom() + 9.0),
                anchor,
                text,
                &label.size(7.5),
            );
        }
        let points: Vec<Pos2> = (0..=160)
            .map(|i| {
                let f = 20.0 * 1000f32.powf(i as f32 / 160.0);
                Pos2::new(x_of(f), y_of(eq_db(p, f).clamp(-18.0, 18.0)))
            })
            .collect();
        let amber = pal.accent;
        painter.clipped(plot, |painter| {
            painter.fill_under(&points, y_of(0.0), alpha(amber, 0.18), alpha(amber, 0.0));
            painter.glow_curve(&points, 2.2, amber, 1.0);
        });
    }
}

/// The brass grille over two glowing valves.
fn tube_grille(ui: &mut Ui<'_>, rect: Rect, heat: f32) {
    let theme = ui.theme().clone();
    let brass = Color32::from_rgb(0xC6, 0x9F, 0x60);
    let mut p = ui.painter();
    p.soft_rect(
        rect.translate(Vec2::new(0.0, 4.0)),
        6.0,
        Color32::from_black_alpha(160),
        9.0,
    );
    p.rrect_gradient(
        rect,
        6.0,
        ichos_vello::paint::shade(brass, 0.25),
        ichos_vello::paint::shade(brass, -0.55),
    );
    let face = rect.shrink(3.0);
    p.rrect_gradient(
        face,
        4.5,
        ichos_vello::paint::shade(brass, 0.1),
        ichos_vello::paint::shade(brass, -0.3),
    );
    // Brushed streaks across the brass.
    p.clipped(face, |p| {
        let mut y = face.top();
        let mut k = 0.37f32;
        while y < face.bottom() {
            k = (k * 97.13 + 0.71).fract();
            let c = if k > 0.5 {
                Color32::from_white_alpha((k * 22.0) as u8)
            } else {
                Color32::from_black_alpha((k * 30.0) as u8)
            };
            p.line_segment(
                [Pos2::new(face.left(), y), Pos2::new(face.right(), y)],
                Stroke::new(0.6, c),
            );
            y += 1.3;
        }
    });
    let slots = Rect::from_min_max(
        face.min + Vec2::new(22.0, 12.0),
        face.max - Vec2::new(22.0, 32.0),
    );
    let halves = layout::columns(slots, 2, 12.0);
    let rows = 9;
    let pitch = slots.height() / rows as f32;
    for half in &halves {
        // The valve seen through this half's slots.
        let tube = Rect::from_center_size(
            half.center() + Vec2::new(0.0, 2.0),
            Vec2::new(half.width() * 0.34, slots.height() * 1.05),
        );
        for i in 0..rows {
            let slot = Rect::from_min_size(
                Pos2::new(half.left(), slots.top() + i as f32 * pitch + pitch * 0.18),
                Vec2::new(half.width(), pitch * 0.62),
            );
            let r = slot.height() * 0.5;
            p.rect_filled(
                slot.translate(Vec2::new(0.0, -0.8)),
                r,
                Color32::from_black_alpha(90),
            );
            p.rect_filled(slot, r, Color32::from_rgb(10, 8, 6));
            p.clipped(slot.shrink(0.5), |p| {
                p.rrect_h_gradient(
                    tube,
                    tube.width() * 0.5,
                    Color32::from_rgba_unmultiplied(120, 110, 100, 40),
                    Color32::from_rgba_unmultiplied(200, 190, 170, 70),
                );
                p.rect_stroke(
                    tube,
                    tube.width() * 0.5,
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(220, 210, 190, 60)),
                );
                let fil = Rect::from_center_size(
                    tube.center(),
                    Vec2::new(tube.width() * 0.35, tube.height() * 0.5),
                );
                p.soft_rect(
                    fil,
                    4.0,
                    alpha(Color32::from_rgb(255, 130, 30), 0.35 + 0.5 * heat),
                    14.0,
                );
                p.rect_filled(
                    fil.shrink2(Vec2::new(fil.width() * 0.3, 0.0)),
                    2.0,
                    alpha(Color32::from_rgb(255, 190, 90), 0.25 + 0.6 * heat),
                );
            });
            p.line_segment(
                [
                    slot.left_bottom() + Vec2::new(r, 0.6),
                    slot.right_bottom() + Vec2::new(-r, 0.6),
                ],
                Stroke::new(0.8, Color32::from_white_alpha(70)),
            );
        }
    }
    let skin = theme.skin.clone();
    for c in [
        face.left_top() + Vec2::new(9.0, 9.0),
        face.right_top() + Vec2::new(-9.0, 9.0),
        face.left_bottom() + Vec2::new(9.0, -9.0),
        face.right_bottom() + Vec2::new(-9.0, -9.0),
    ] {
        p.circle_filled(c, 4.0, ichos_vello::paint::shade(brass, -0.6));
        p.disc_gradient(
            c,
            3.4,
            ichos_vello::paint::shade(brass, 0.4),
            ichos_vello::paint::shade(brass, -0.4),
        );
        p.line_segment(
            [c - Vec2::new(2.4, 0.8), c + Vec2::new(2.4, 0.8)],
            Stroke::new(1.0, ichos_vello::paint::shade(brass, -0.7)),
        );
    }
    let _ = skin;
    let style = theme
        .typography
        .heading(1.0)
        .color(Color32::from_rgb(44, 34, 20));
    p.text(
        Pos2::new(face.center().x, face.bottom() - 15.0),
        Align2::CENTER_CENTER,
        "VACUUM TUBE DRIVE",
        &style,
    );
}

/// A horizontal fader with its scale numbers.
fn fader(ui: &mut Ui<'_>, param: &FloatParam, rect: Rect, name: &str, numbers: &[(f32, &str)]) {
    title(
        ui,
        Pos2::new(rect.center().x, rect.top() + 7.0),
        Align2::CENTER_CENTER,
        name,
    );
    let track = Rect::from_min_max(
        Pos2::new(rect.left(), rect.top() + 18.0),
        Pos2::new(rect.right(), rect.bottom() - 14.0),
    );
    Fader::new(param).show(ui, track);
    // The travel, as the fader lays it out: inset by half a cap from each end.
    let inset = 9.0;
    for (t, text) in numbers {
        let x = track.left() + inset + (track.width() - 2.0 * inset) * t;
        small(
            ui,
            Pos2::new(x, rect.bottom() - 5.0),
            Align2::CENTER_CENTER,
            text,
        );
    }
}

/// Draws the whole console into the window.
pub fn draw(ui: &mut Ui<'_>, p: &ConsoleParams, t: f32) {
    let inside = Chassis::new().margin(Margin::same(0.0)).show(ui, ui.rect());
    let (rows_area, status) = layout::split_bottom(inside, 24.0, 0.0);
    let rows = layout::rows_weighted(rows_area, &[150.0, 214.0, 112.0], 0.0);

    // A signal for the meters.
    let level = 0.5 + 0.5 * (t * 1.3).sin() * (t * 0.7 + 1.0).sin();
    let on = p.power.value();
    let input = p.input.value();

    // ---- top row: switches, VU meters, dynamics -----------------------------
    let top = Module::new("")
        .radius(0.0)
        .margin(Margin::same(14.0))
        .show(ui, rows[0])
        .body;
    let (switches, rest) = layout::split_left(top, 340.0, 14.0);
    let (vus, dynamics) = layout::split_left(rest, 330.0, 16.0);
    let cells = layout::columns(switches, 4, 4.0);
    toggle(ui, &p.power, cells[0], "POWER", "ON", "OFF");
    toggle(ui, &p.bypass, cells[1], "BYPASS", "IN", "OUT");
    toggle(ui, &p.mono, cells[2], "MONO", "", "STEREO");
    toggle(ui, &p.phase, cells[3], "PHASE INVERT", "0°", "180°");
    let meters = layout::columns(vus.shrink2(Vec2::new(0.0, 2.0)), 2, 14.0);
    let db = |offset: f32| {
        if on {
            -14.0 + 16.0 * level + offset + input * 0.5
        } else {
            -25.0
        }
    };
    vu(ui, meters[0], "LEFT CHANNEL VU", db(0.0));
    vu(
        ui,
        meters[1],
        "RIGHT CHANNEL VU",
        db(-1.2 * (t * 2.1).sin()),
    );
    let cells = layout::columns(dynamics, 4, 4.0);
    let d = 46.0;
    let drop = 42.0;
    knob_at(
        ui,
        &p.input,
        cells[0],
        drop,
        d,
        KnobStyle::Black,
        ["-18", "dB", "+18"],
    );
    knob_at(
        ui,
        &p.threshold,
        cells[1],
        drop,
        d,
        KnobStyle::Black,
        ["-40", "dB", "0"],
    );
    knob_at(
        ui,
        &p.ratio,
        cells[2],
        drop,
        d,
        KnobStyle::Black,
        ["", "", ""],
    );
    // The ratio's steps, around its scale.
    let c = Pos2::new(cells[2].center().x, cells[2].top() + drop + d * 0.5);
    let steps = [
        (0.17, "1.5:1", Align2::RIGHT_CENTER),
        (0.36, "2:1", Align2::RIGHT_BOTTOM),
        (0.5, "3:1", Align2::CENTER_BOTTOM),
        (0.64, "4:1", Align2::LEFT_BOTTOM),
        (0.83, "8:1", Align2::LEFT_CENTER),
        (1.0, "LIMIT", Align2::LEFT_CENTER),
    ];
    for (t, text, anchor) in steps {
        small(
            ui,
            c + angled(START + SWEEP * t) * (d * 0.5 + 13.0),
            anchor,
            text,
        );
    }
    knob_at(
        ui,
        &p.output,
        cells[3],
        drop,
        d,
        KnobStyle::Black,
        ["-18", "dB", "+18"],
    );

    // ---- middle row: EQ, its curve, the valves ------------------------------
    let mid = Module::new("")
        .radius(0.0)
        .margin(Margin::same(14.0))
        .show(ui, rows[1])
        .body;
    let (eq, rest) = layout::split_left(mid, 400.0, 16.0);
    let (screen, valve) = layout::split_left(rest, 330.0, 20.0);
    let (head, eq_body) = layout::split_top(eq, 20.0, 4.0);
    ichos_vello::heading(ui, head, "3-BAND TUBE EQUALIZER");
    let (bands, q_cell) = layout::split_right(eq_body, 70.0, 0.0);
    let grid = layout::rows(bands, 2, 2.0);
    let top_cells = layout::columns(grid[0], 3, 4.0);
    let bottom_cells = layout::columns(grid[1], 3, 4.0);
    let d = 38.0;
    let s = KnobStyle::Silver;
    knob(ui, &p.low_gain, top_cells[0], d, s, ["-12", "dB", "+12"]);
    knob(ui, &p.mid_gain, top_cells[1], d, s, ["-12", "dB", "+12"]);
    knob(ui, &p.high_gain, top_cells[2], d, s, ["-12", "dB", "+12"]);
    knob(
        ui,
        &p.low_freq,
        bottom_cells[0],
        d,
        s,
        ["30 Hz", "", "400 Hz"],
    );
    knob(
        ui,
        &p.mid_freq,
        bottom_cells[1],
        d,
        s,
        ["400 Hz", "", "4 kHz"],
    );
    knob(
        ui,
        &p.high_freq,
        bottom_cells[2],
        d,
        s,
        ["4 kHz", "", "20 kHz"],
    );
    // The Q knob, bracketed to the gain and frequency rows.
    let qc = Pos2::new(q_cell.center().x + 6.0, q_cell.center().y);
    title(ui, qc - Vec2::new(0.0, 36.0), Align2::CENTER_CENTER, "Q");
    Knob::new(&p.q)
        .no_label()
        .style(s)
        .ticks(11)
        .diameter(d)
        .show(ui, qc);
    {
        let ink = alpha(ui.theme().palette.text, 0.8);
        let mut painter = ui.painter();
        let x = q_cell.center().x + 6.0;
        let (y0, y1) = (top_cells[2].top() + 7.0, bottom_cells[2].top() + 77.0);
        painter.line(
            &[
                Pos2::new(top_cells[2].right() - 8.0, y0),
                Pos2::new(x, y0),
                Pos2::new(x, qc.y - 46.0),
            ],
            Stroke::new(1.2, ink),
        );
        painter.line(
            &[
                Pos2::new(x, qc.y + 34.0),
                Pos2::new(x, y1),
                Pos2::new(bottom_cells[2].right() - 4.0, y1),
            ],
            Stroke::new(1.2, ink),
        );
    }
    eq_screen(ui, screen, p);
    let (head, valve_body) = layout::split_top(valve, 20.0, 4.0);
    ichos_vello::heading(ui, head, "VALVE SATURATION");
    let (grille, knobs) = layout::split_right(valve_body, 76.0, 10.0);
    tube_grille(
        ui,
        grille.shrink2(Vec2::new(0.0, 2.0)),
        if on { p.drive.value() / 10.0 } else { 0.0 },
    );
    let k = layout::rows(knobs, 2, 0.0);
    knob(ui, &p.drive, k[0], 34.0, s, ["0", "", "10"]);
    knob(ui, &p.warmth, k[1], 34.0, s, ["0", "", "10"]);

    // ---- bottom row: faders, envelope, gain reduction -----------------------
    let bottom = Module::new("")
        .radius(0.0)
        .margin(Margin::same(14.0))
        .show(ui, rows[2])
        .body;
    let (level_area, rest) = layout::split_left(bottom, 340.0, 40.0);
    let (balance_area, rest) = layout::split_left(rest, 320.0, 30.0);
    let numbers: Vec<(f32, String)> = (0..=10)
        .map(|i| (i as f32 / 10.0, format!("{}", i * 10)))
        .collect();
    let numbers: Vec<(f32, &str)> = numbers.iter().map(|(t, s)| (*t, s.as_str())).collect();
    fader(ui, &p.master, level_area, "MASTER LEVEL", &numbers);
    fader(
        ui,
        &p.balance,
        balance_area,
        "L / R BALANCE",
        &[(0.0, "L"), (0.5, "<  0  >"), (1.0, "R")],
    );
    let (env, gr) = layout::split_right(rest, 90.0, 8.0);
    let cells = layout::columns(env, 3, 4.0);
    let d = 34.0;
    knob(ui, &p.attack, cells[0], d, s, ["0.5 ms", "", "100 ms"]);
    knob(ui, &p.release, cells[1], d, s, ["50 ms", "", "2.5 s"]);
    knob(ui, &p.makeup, cells[2], d, s, ["0", "dB", "+12"]);
    let theme = ui.theme().clone();
    let gr_marks: [(f32, &str); 4] = [(0.0, "-12"), (0.33, "-6"), (0.66, "-3"), (1.0, "0")];
    let reduction = if on { 0.65 + 0.3 * level } else { 1.0 };
    theme.skin.vu_meter(
        &mut ui.painter(),
        &VuLook {
            rect: Rect::from_center_size(
                gr.center(),
                Vec2::splat(gr.width().min(gr.height()) - 12.0),
            ),
            needle: reduction,
            zero: 0.999,
            marks: &gr_marks,
            label: "GR dB",
            tint: theme.palette.accent,
            peak: false,
            scale_font: theme.typography.scale().size(6.5),
            label_font: theme.typography.heading(0.55),
        },
        &theme.palette,
    );

    // ---- status line --------------------------------------------------------
    let style = theme
        .typography
        .scale()
        .size(10.0)
        .color(theme.palette.text_dim);
    ui.text(
        status.center(),
        Align2::CENTER_CENTER,
        "DSP Load: 14%  •  Latency: 0.8 ms  •  True Peak Limiter: Active  •  Calibration: +4 dBu = 0 VU",
        &style,
    );
}

use ichos_vello::Margin;
