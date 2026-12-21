//! Every skin and palette, live: pick them at the top and the widgets below
//! redraw in them. Everything can be played with.
//!
//! `cargo run -p ichos-vello --example themes`

use ichos_core::{DirectHost, Editor};
use ichos_params::{BoolParam, FloatParam, FloatRange, Param};
use ichos_vello::{
    Accent, Align2, Chassis, Choice, Fader, Icon, Knob, Meter, Module, Palette, Rect, Segmented,
    Switch, Theme, Ui, Vec2, VelloEditor, caption, layout, paint_icon,
};
use std::sync::Arc;
use std::time::Instant;

const SKINS: [&str; 3] = ["SKEUO", "FLAT", "VINTAGE"];
const PALETTES: [&str; 6] = [
    "SLATE", "AMBER", "GRAPHITE", "VINTAGE", "SCI-FI", "DAYLIGHT",
];

struct Params {
    drive: FloatParam,
    tone: FloatParam,
    mix: FloatParam,
    pan: FloatParam,
    level: FloatParam,
    bypass: BoolParam,
}

struct State {
    params: Arc<Params>,
    skin: usize,
    palette: usize,
    link: bool,
    mode: usize,
    started: Instant,
}

fn theme(skin: usize, palette: usize) -> Theme {
    let base = match skin {
        0 => Theme::skeuomorphic(),
        1 => Theme::flat(),
        _ => Theme::vintage(),
    };
    base.with_palette(match palette {
        0 => Palette::slate(),
        1 => Palette::amber(),
        2 => Palette::graphite(),
        3 => Palette::vintage(),
        4 => Palette::scifi(),
        _ => Palette::daylight(),
    })
}

fn draw(ui: &mut Ui<'_>, state: &mut State) {
    // The theme from the switchers, as chosen last frame.
    ui.set_theme(theme(state.skin, state.palette));
    let t = state.started.elapsed().as_secs_f32();
    let p = &*state.params;

    let inside = Chassis::new().margin(16.0).show(ui, ui.rect());
    let (bar, body) = layout::split_top(inside, 44.0, 12.0);
    let (skin, palette) = layout::split_left(bar, 260.0, 16.0);
    Segmented::new(Choice::index(&mut state.skin, &SKINS))
        .show(ui, skin.shrink2(Vec2::new(0.0, 6.0)));
    Segmented::new(Choice::index(&mut state.palette, &PALETTES))
        .show(ui, palette.shrink2(Vec2::new(0.0, 6.0)));

    let (left, right) = layout::split_right(body, 230.0, 12.0);
    let module = Module::new("KNOBS").show(ui, left);
    let rows = layout::rows(module.body, 2, 8.0);
    let top = layout::columns(rows[0], 3, 8.0);
    Knob::new(&p.drive).arc(true).show_labelled(ui, top[0]);
    Knob::new(&p.tone).ticks(11).show_labelled(ui, top[1]);
    Knob::new(&p.mix)
        .value_inside("%")
        .arc(true)
        .no_label()
        .show_labelled(ui, top[2]);
    let bottom = layout::columns(rows[1], 3, 8.0);
    Knob::new(&p.level)
        .led_ring(true)
        .show_labelled(ui, bottom[0]);
    // A modulation ring with a live dot sweeping around it.
    Knob::new(&p.tone)
        .id(ichos_vello::Id::new("tone-mod"))
        .modulation(-0.25, 0.25)
        .mod_live((p.tone.normalized() + 0.25 * (t * 1.5).sin()).clamp(0.0, 1.0))
        .accent(Accent::PINK)
        .label("MOD")
        .show_labelled(ui, bottom[1]);
    Knob::new(&p.pan)
        .bipolar()
        .arc(true)
        .end_dots(true)
        .range_labels("L", "R")
        .accent(Accent::GREEN)
        .show_labelled(ui, bottom[2]);

    let side = Module::new("MORE").show(ui, right);
    let (faders, rest) = layout::split_left(side.body, 76.0, 12.0);
    let f = layout::columns(faders, 2, 8.0);
    // A made-up signal for the meters.
    let signal = (0.55 + 0.4 * (t * 0.9).sin() * (t * 3.7).sin().abs()).clamp(0.0, 1.0);
    let level = p.level.normalized();
    Fader::new(&p.level).meter(signal * level).show(ui, f[0]);
    Meter::new(signal * level)
        .peak(level)
        .segments(20)
        .show(ui, f[1]);
    let r = layout::rows(rest, 6, 6.0);
    Switch::new(&p.bypass).show(ui, r[0].min);
    Switch::new(&mut state.link)
        .label("LINK")
        .show(ui, r[1].min);
    Segmented::new(Choice::index(&mut state.mode, &["A", "B", "C"])).show(ui, r[2]);
    caption(ui, r[3].left_center(), Align2::LEFT_CENTER, "ICONS");
    let icons = [Icon::Power, Icon::Play, Icon::Loop, Icon::Sine, Icon::Gear];
    let color = ui.theme().palette.text;
    let mut painter = ui.painter();
    for (i, icon) in icons.into_iter().enumerate() {
        let rect = Rect::from_min_size(
            r[4].min + Vec2::new(i as f32 * 24.0, 0.0),
            Vec2::splat(18.0),
        );
        paint_icon(&mut painter, icon, rect, color);
    }
    let gr = Rect::from_min_size(r[5].min, Vec2::new(r[5].width(), 8.0));
    Meter::gain_reduction(12.0 * (1.0 - signal), 24.0).show(ui, gr);
}

fn main() {
    let percent = |id, name, default| {
        FloatParam::new(
            id,
            name,
            default,
            FloatRange::Linear {
                min: 0.0,
                max: 100.0,
            },
        )
        .with_unit("%")
    };
    let params = Arc::new(Params {
        drive: percent("drive", "Drive", 60.0),
        tone: percent("tone", "Tone", 45.0),
        mix: percent("mix", "Mix", 70.0),
        pan: FloatParam::new(
            "pan",
            "Pan",
            0.0,
            FloatRange::Linear {
                min: -1.0,
                max: 1.0,
            },
        ),
        level: percent("level", "Level", 80.0),
        bypass: BoolParam::new("bypass", "Bypass", false),
    });
    let state = State {
        params,
        skin: 0,
        palette: 0,
        link: false,
        mode: 1,
        started: Instant::now(),
    };
    VelloEditor::new((820, 520), state, draw)
        .with_resizing((700, 460))
        .run_window("Ichos Vello: skins and themes", Arc::new(DirectHost))
        .expect("editor window");
}
