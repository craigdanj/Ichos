//! The widget tour's pages. Shared by the example window and the snapshot
//! test.

use ichos_params::{BoolParam, IntParam};
use ichos_vello::{
    Accent, Chassis, Choice, Icon, IconButton, LabelSide, Led, ListRow, Module, ParameterList,
    PillButton, Pos2, RailSelector, Rect, Segmented, Switch, Theme, ToggleChip, Ui, Vec2, layout,
};

/// The tour's size, in logical pixels.
pub const SIZE: (u32, u32) = (1180, 760);

pub const PAGES: [&str; 1] = ["CONTROLS"];
pub const THEMES: [&str; 4] = ["SKEUO", "FLAT", "VINTAGE", "CHROMA"];

/// Everything the tour's widgets change.
pub struct State {
    pub page: usize,
    pub theme: usize,
    power: BoolParam,
    solo: bool,
    mute: bool,
    arm: bool,
    phase: bool,
    bypass: bool,
    pill: bool,
    mode: IntParam,
    character: usize,
    stereo: usize,
    switch: bool,
    rows: Vec<ListRow>,
    filter: String,
    clicks: u32,
}

impl State {
    pub fn new() -> Self {
        let names = [
            "Cutoff",
            "Resonance",
            "Drive",
            "Env Amount",
            "Attack",
            "Decay",
            "Sustain",
            "Release",
            "LFO Rate",
            "LFO Depth",
            "Detune",
            "Unison",
            "Glide",
            "Volume",
            "Pan",
            "Spread",
        ];
        Self {
            page: 0,
            theme: 0,
            power: BoolParam::new("power", "Power", true),
            solo: true,
            mute: false,
            arm: false,
            phase: false,
            bypass: false,
            pill: true,
            mode: IntParam::new("mode", "Mode", 1, 0..=3),
            character: 0,
            stereo: 1,
            switch: true,
            rows: names
                .iter()
                .enumerate()
                .map(|(i, n)| {
                    ListRow::new(i as u32, *n, ((i * 37) % 100) as f32 / 100.0)
                        .default_value(0.5)
                        .read_only(i == 7)
                })
                .collect(),
            filter: String::new(),
            clicks: 0,
        }
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

fn theme(i: usize) -> Theme {
    match i {
        1 => Theme::flat(),
        2 => Theme::vintage(),
        3 => Theme::chroma_metallic(),
        _ => Theme::skeuomorphic(),
    }
}

pub fn draw(ui: &mut Ui<'_>, s: &mut State, t: f32) {
    ui.set_theme(theme(s.theme));
    let inside = Chassis::new().margin(14.0).show(ui, ui.rect());
    let (bar, body) = layout::split_top(inside, 34.0, 12.0);
    let (pages, themes) = layout::split_right(bar, 360.0, 12.0);
    let pw = (PAGES.len() as f32 * 130.0).min(pages.width());
    Segmented::new(Choice::index(&mut s.page, &PAGES)).show(
        ui,
        Rect::from_min_size(pages.min, Vec2::new(pw, bar.height())),
    );
    Segmented::new(Choice::index(&mut s.theme, &THEMES)).show(ui, themes);
    controls(ui, s, body, t);
}

fn controls(ui: &mut Ui<'_>, s: &mut State, body: Rect, t: f32) {
    let (left, right) = layout::split_right(body, 380.0, 12.0);
    let rows = layout::rows(left, 2, 12.0);
    let top = layout::columns(rows[0], 2, 12.0);

    // Buttons.
    let m = Module::new("BUTTONS").show(ui, top[0]);
    let mut at = m.body.min + Vec2::new(4.0, 6.0);
    IconButton::toggle(&s.power, Icon::Power)
        .diameter(40.0)
        .show(ui, at);
    at.x += 52.0;
    IconButton::toggle(&mut s.phase, Icon::Phase)
        .diameter(40.0)
        .accent(Accent::ORANGE)
        .show(ui, at);
    at.x += 52.0;
    if IconButton::new(Icon::Gear)
        .diameter(40.0)
        .show(ui, at)
        .clicked
    {
        s.clicks += 1;
    }
    at.x += 52.0;
    IconButton::new(Icon::Loop)
        .ghost()
        .diameter(40.0)
        .show(ui, at);
    let mut at = m.body.min + Vec2::new(4.0, 62.0);
    let r = PillButton::toggle("BYPASS", &mut s.bypass).show(ui, at);
    at.x = r.rect.right() + 10.0;
    let r = PillButton::toggle("ACTIVE", &mut s.pill)
        .accent(Accent::GREEN)
        .show(ui, at);
    at.x = r.rect.right() + 10.0;
    if PillButton::new("TAP").show(ui, at).clicked {
        s.clicks += 1;
    }
    let mut at = m.body.min + Vec2::new(4.0, 106.0);
    for (flag, text, accent) in [
        (&mut s.solo, "S", Accent::ORANGE),
        (&mut s.mute, "M", Accent::BLUE),
        (&mut s.arm, "R", Accent::RED),
    ] {
        ToggleChip::new(flag, text).accent(accent).show(ui, at);
        at.x += 42.0;
    }
    ui.text(
        at + Vec2::new(8.0, 13.0),
        ichos_vello::Align2::LEFT_CENTER,
        &format!("{} clicks", s.clicks),
        &ui.theme().typography.label(),
    );

    // LEDs and switches.
    let m = Module::new("LEDS & SWITCHES").show(ui, top[1]);
    let mut at = m.body.min + Vec2::new(6.0, 8.0);
    for (i, color) in [Accent::GREEN, Accent::ORANGE, Accent::RED, Accent::BLUE]
        .into_iter()
        .enumerate()
    {
        let level = (0.5 + 0.5 * (t * 2.0 + i as f32).sin()).powf(2.0);
        let r = Led::new(level).color(color).radius(6.0).show(ui, at);
        at.x = r.right() + 14.0;
    }
    Led::new(1.0).radius(4.0).show(ui, at + Vec2::new(0.0, 2.0));
    let at = m.body.min + Vec2::new(6.0, 52.0);
    Switch::new(&mut s.switch).label("SYNC").show(ui, at);
    Switch::new(&mut s.mute)
        .label("MUTE")
        .size(Vec2::new(22.0, 40.0))
        .show(ui, at + Vec2::new(130.0, -8.0));

    // Selectors.
    let bottom = layout::columns(rows[1], 2, 12.0);
    let m = Module::new("SELECTORS").show(ui, bottom[0]);
    RailSelector::new(&s.mode).show(ui, m.body.min + Vec2::new(4.0, 4.0));
    RailSelector::new(Choice::index(
        &mut s.character,
        &["TAPE", "TUBE", "TRANSFO"],
    ))
    .bend(10.0)
    .labels(LabelSide::Right)
    .accent(Accent::ORANGE)
    .show(ui, m.body.min + Vec2::new(150.0, 4.0));
    let m = Module::new("SEGMENTED").show(ui, bottom[1]);
    let row = Rect::from_min_size(
        m.body.min + Vec2::new(0.0, 6.0),
        Vec2::new(m.body.width(), 30.0),
    );
    Segmented::new(&s.mode).show(ui, row);
    Segmented::new(Choice::index(&mut s.stereo, &["MID", "SIDE", "STEREO"]))
        .accent(Accent::VIOLET)
        .show(ui, row.translate(Vec2::new(0.0, 44.0)));

    // A parameter list.
    let m = Module::new("PARAMETER LIST").show(ui, right);
    ParameterList::new(&mut s.rows)
        .filter(&mut s.filter)
        .id("tour")
        .show(ui, m.body);
    let _ = Pos2::ZERO;
}
