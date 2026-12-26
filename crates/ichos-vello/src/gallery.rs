//! Every widget in every skin, rendered to `target/vello-snapshots` by
//! `cargo test -p ichos-vello gallery -- --ignored`, for looking at the
//! skins without a window.

use crate::testing::{bipolar, snapshot};
use crate::{
    Accent, Align2, Chassis, Choice, Fader, Icon, IconButton, Knob, KnobStyle, Meter, Module,
    Palette, Pos2, Rect, Segmented, Switch, Theme, Vec2, caption, layout, paint_icon,
};
use ichos_params::{BoolParam, Param};

fn draw_all(ui: &mut crate::Ui<'_>) {
    let gain = bipolar("gain");
    gain.set_normalized(0.72);
    let mix = bipolar("mix");
    mix.set_normalized(0.35);
    let on = BoolParam::new("bypass", "Bypass", true);
    let inside = Chassis::new().margin(16.0).show(ui, ui.rect());
    let (left, right) = layout::split_right(inside, 200.0, 12.0);
    let module = Module::new("KNOBS").show(ui, left);
    let rows = layout::rows(module.body, 2, 8.0);
    let top = layout::columns(rows[0], 4, 8.0);
    for (i, style) in [
        KnobStyle::Default,
        KnobStyle::Black,
        KnobStyle::Silver,
        KnobStyle::Brass,
    ]
    .into_iter()
    .enumerate()
    {
        Knob::new(&gain)
            .id(crate::Id::new(("k", i)))
            .style(style)
            .arc(i % 2 == 0)
            .ticks(if i == 1 { 11 } else { 0 })
            .show_labelled(ui, top[i]);
    }
    let bottom = layout::columns(rows[1], 4, 8.0);
    Knob::new(&mix).led_ring(true).show_labelled(ui, bottom[0]);
    Knob::new(&mix)
        .id(crate::Id::new("m2"))
        .value_inside("dB")
        .arc(true)
        .no_label()
        .show_labelled(ui, bottom[1]);
    Knob::new(&mix)
        .id(crate::Id::new("m3"))
        .modulation(-0.2, 0.3)
        .mod_live(0.5)
        .accent(Accent::PINK)
        .show_labelled(ui, bottom[2]);
    Knob::new(&gain)
        .id(crate::Id::new("m4"))
        .bipolar()
        .arc(true)
        .end_dots(true)
        .range_labels("-1", "+1")
        .accent(Accent::GREEN)
        .show_labelled(ui, bottom[3]);

    let side = Module::new("MORE").show(ui, right);
    let (faders, rest) = layout::split_left(side.body, 70.0, 10.0);
    let f = layout::columns(faders, 2, 6.0);
    Fader::new(&mix).meter(0.6).show(ui, f[0]);
    Meter::db(-9.0, -60.0).peak(0.9).segments(20).show(ui, f[1]);
    let r = layout::rows(rest, 6, 6.0);
    Switch::new(&on).show(ui, r[0].min);
    let mut off = false;
    Switch::new(&mut off).label("LINK").show(ui, r[1].min);
    let mut mode = 1;
    Segmented::new(Choice::index(&mut mode, &["A", "B", "C"])).show(ui, r[2]);
    caption(ui, r[3].left_center(), Align2::LEFT_CENTER, "ICONS");
    let icons = [Icon::Power, Icon::Play, Icon::Loop, Icon::Sine, Icon::Gear];
    let color = ui.theme().palette.text;
    let mut p = ui.painter();
    for (i, icon) in icons.into_iter().enumerate() {
        let rect = Rect::from_min_size(
            r[4].min + Vec2::new(i as f32 * 22.0, 0.0),
            Vec2::splat(18.0),
        );
        paint_icon(&mut p, icon, rect, color);
    }
    Meter::gain_reduction(6.0, 24.0).show(
        ui,
        Rect::from_min_size(r[5].min, Vec2::new(r[5].width(), 8.0)),
    );
    let _ = Pos2::ZERO;
}

#[test]
#[ignore = "renders on the GPU; run by hand to look at the skins"]
fn gallery() {
    let palettes = [
        ("slate", Palette::slate()),
        ("amber", Palette::amber()),
        ("graphite", Palette::graphite()),
        ("vintage", Palette::vintage()),
        ("scifi", Palette::scifi()),
        ("field-radio", Palette::field_radio()),
        ("frost", Palette::frost()),
        ("daylight", Palette::daylight()),
    ];
    let mut themes = Vec::new();
    for (skin, base) in [
        ("skeuo", Theme::skeuomorphic()),
        ("flat", Theme::flat()),
        ("vintage", Theme::vintage()),
        ("scifi", Theme::scifi()),
        ("field-radio", Theme::field_radio()),
        ("frost", Theme::frost()),
    ] {
        for (palette, colours) in &palettes {
            themes.push((
                format!("{skin}-{palette}"),
                base.clone().with_palette(colours.clone()),
            ));
        }
    }
    for (name, theme) in themes {
        let drawn = snapshot(&name, (640, 400), |ui| {
            ui.set_theme(theme);
            draw_all(ui);
        });
        if !drawn {
            eprintln!("no GPU: nothing rendered");
            return;
        }
    }
}

#[path = "../examples/console/panel.rs"]
#[allow(dead_code)]
mod console;

#[test]
#[ignore = "renders on the GPU; run by hand to look at the vintage skin"]
fn vintage_console() {
    let params = console::params();
    snapshot("vintage-console", (1180, 520), |ui| {
        ui.set_theme(Theme::vintage());
        console::draw(ui, &params, 1.0);
    });
}

#[test]
#[ignore = "renders on the GPU; run by hand to look at the frost skin's crystals"]
fn frost_crystals() {
    snapshot("frost-crystals", (640, 220), |ui| {
        ui.set_theme(Theme::frost());
        let inside = Chassis::new().margin(12.0).show(ui, ui.rect());
        let body = Module::new("CRYSTALS").show(ui, inside).body;
        let mut at = body.min + Vec2::new(8.0, 4.0);
        for (across, mut on, accent) in [
            (126.0, true, None),
            (126.0, false, None),
            (96.0, true, Some(Accent::ORANGE)),
            (60.0, true, Some(Accent::VIOLET)),
            (32.0, false, None),
        ] {
            let mut b = IconButton::toggle(&mut on, Icon::Power).diameter(across);
            if let Some(accent) = accent {
                b = b.accent(accent);
            }
            b.show(ui, at);
            at.x += across + 24.0;
        }
    });
}

#[path = "../examples/controls/panel.rs"]
#[allow(dead_code)]
mod controls;

#[test]
#[ignore = "renders on the GPU; run by hand to look at every control"]
fn every_control() {
    let mut state = controls::controls();
    for (name, theme) in [
        ("controls-skeuo", Theme::skeuomorphic()),
        ("controls-field-radio", Theme::field_radio()),
        ("controls-frost", Theme::frost()),
    ] {
        snapshot(name, (1120, 760), |ui| {
            ui.set_theme(theme);
            controls::draw(ui, &mut state, 1.0);
        });
    }
}

#[path = "../examples/widgets/panel.rs"]
#[allow(dead_code)]
mod widgets;

#[test]
#[ignore = "renders on the GPU; run by hand to look at the widget tour"]
fn widget_tour() {
    let mut state = widgets::State::new();
    for (page, name) in widgets::PAGES.iter().enumerate() {
        for (theme, skin) in widgets::THEMES.iter().enumerate() {
            state.page = page;
            state.theme = theme;
            let file = format!("tour-{}-{}", name.to_lowercase(), skin.to_lowercase());
            if !snapshot(&file, widgets::SIZE, |ui| {
                widgets::draw(ui, &mut state, 1.0)
            }) {
                eprintln!("no GPU: nothing rendered");
                return;
            }
        }
    }
}
