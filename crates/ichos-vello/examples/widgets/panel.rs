//! The widget tour's pages. Shared by the example window and the snapshot
//! test.

use ichos_params::{BoolParam, IntParam};
use ichos_vello::{
    Accent, Analyzer, Band, Binding, Chassis, Choice, CompressorCurve, CorrelationMeter,
    Goniometer, Icon, IconButton, LabelSide, Led, LevelFader, ListRow, MacroRing, MbBand, Module,
    Multiband, ParameterList, PillButton, Pos2, RailSelector, Rect, RingSegment, Scope, Segmented,
    Selector, Switch, Theme, ToggleChip, Tuner, Ui, ValueDisplay, Vec2, VuBallistics, VuMeter,
    layout,
};

/// The tour's size, in logical pixels.
pub const SIZE: (u32, u32) = (1180, 760);

pub const PAGES: [&str; 2] = ["CONTROLS", "METERING"];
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
    gain_in: f32,
    gain_out: f32,
    freq: f32,
    tab: usize,
    shape: usize,
    vu: [VuBallistics; 2],
    last: f32,
    threshold: f32,
    ratio: f32,
    bands: Vec<Band>,
    mb: Vec<MbBand>,
    ring: Vec<RingSegment>,
    macro_value: f32,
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
            gain_in: -6.0,
            gain_out: 0.0,
            freq: 440.0,
            tab: 0,
            shape: 1,
            vu: [VuBallistics::default(); 2],
            last: 0.0,
            threshold: -24.0,
            ratio: 4.0,
            bands: vec![
                Band::new(90.0, 0.55, 0.7, [Accent::BLUE, Accent::VIOLET]),
                Band::new(900.0, 0.8, 0.9, [Accent::VIOLET, Accent::PINK]),
                Band::new(6000.0, 0.45, 0.6, [Accent::ORANGE, Accent::RED]),
            ],
            mb: (0..4)
                .map(|i| {
                    let colors = [
                        [Accent::BLUE, Accent::VIOLET],
                        [Accent::VIOLET, Accent::PINK],
                        [Accent::ORANGE, Accent::RED],
                        [Accent::GREEN, Accent::BLUE],
                    ][i];
                    MbBand::new(vec![0.0; 10], 0.45 + 0.1 * i as f32, colors)
                })
                .collect(),
            ring: vec![
                RingSegment::new(0.05, 0.3, Accent::BLUE),
                RingSegment::new(0.4, 0.62, Accent::PINK),
                RingSegment::new(0.7, 0.9, Accent::GREEN),
            ],
            macro_value: 0.6,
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
    match s.page {
        1 => metering(ui, s, body, t),
        _ => controls(ui, s, body, t),
    }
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

/// A smooth pseudo-random wobble, for the demo's signals.
fn wobble(t: f32, seed: f32) -> f32 {
    0.5 + 0.25 * (t * 1.3 + seed).sin()
        + 0.15 * (t * 3.1 + seed * 2.7).sin()
        + 0.1 * (t * 7.7 + seed * 5.3).sin()
}

fn metering(ui: &mut Ui<'_>, s: &mut State, body: Rect, t: f32) {
    let dt = (t - s.last).clamp(0.0, 0.1);
    s.last = t;
    let cols = layout::columns_weighted(body, &[1.05, 2.2, 1.5], 12.0);

    // In and out columns.
    let m = Module::new("LEVELS").show(ui, cols[0]);
    let halves = layout::columns(m.body, 2, 4.0);
    let level = |seed: f32| -40.0 + 36.0 * wobble(t, seed);
    LevelFader::new(Binding::value(&mut s.gain_in, -56.0..=0.0), -56.0..=0.0)
        .levels(level(0.0), level(1.0))
        .label("IN")
        .scale_side(LabelSide::Left)
        .show(ui, halves[0]);
    LevelFader::new(Binding::value(&mut s.gain_out, -56.0..=0.0), -56.0..=0.0)
        .levels(level(2.0), level(3.0))
        .label("OUT")
        .show(ui, halves[1]);

    // The middle: an analyser, a multiband display and the stereo meters.
    let rows = layout::rows_weighted(cols[1], &[1.2, 1.0, 1.1], 12.0);
    let m = Module::new("ANALYZER").screen().show(ui, rows[0]);
    let spectrum: Vec<f32> = (0..96)
        .map(|i| {
            let x = i as f32 / 95.0;
            (0.75 - 0.5 * x + 0.12 * (x * 30.0 + t * 2.0).sin() * wobble(t, x * 9.0))
                .clamp(0.0, 1.0)
        })
        .collect();
    Analyzer::new()
        .spectrum(&spectrum)
        .bands(&mut s.bands)
        .title("SPECTRA")
        .show(ui, m.body);
    let m = Module::new("MULTIBAND").show(ui, rows[1]);
    for (i, b) in s.mb.iter_mut().enumerate() {
        for (k, l) in b.levels.iter_mut().enumerate() {
            *l = (wobble(t * 1.5, i as f32 * 3.0 + k as f32 * 0.7) - 0.1).clamp(0.0, 1.0);
        }
    }
    Multiband::new(&mut s.mb).show(ui, m.body);
    let bottom = layout::columns(rows[2], 2, 12.0);
    let m = Module::new("VU").show(ui, bottom[0]);
    let vus = layout::columns(m.body, 2, 8.0);
    for (i, r) in vus.iter().enumerate() {
        let db = -14.0 + 16.0 * wobble(t * 2.0, i as f32 * 5.0);
        let v = s.vu[i].update(db, dt.max(1.0 / 60.0));
        VuMeter::new(v)
            .peak(v > 1.0)
            .label(if i == 0 { "L" } else { "R" })
            .show(ui, *r);
    }
    let m = Module::new("STEREO").screen().show(ui, bottom[1]);
    let (scope, corr) = layout::split_bottom(m.body, 40.0, 6.0);
    let pairs: Vec<(f32, f32)> = (0..400)
        .map(|i| {
            let a = i as f32 * 0.37 + t * 3.0;
            let l = 0.6 * a.sin() * wobble(t, i as f32 * 0.01);
            (l, l * 0.7 + 0.25 * (a * 1.7).cos())
        })
        .collect();
    Goniometer::new(&pairs).show(ui, scope);
    CorrelationMeter::new(0.55 + 0.4 * (t * 0.7).sin()).show(ui, corr);

    // The right: displays, a tuner, a compressor and a macro ring.
    let rows = layout::rows_weighted(cols[2], &[0.75, 1.05, 1.25], 12.0);
    let m = Module::new("DISPLAYS").show(ui, rows[0]);
    let d = layout::columns(m.body, 3, 8.0);
    ValueDisplay::value(&mut s.freq, 20.0..=20_000.0)
        .scale(ichos_vello::Scale::Log)
        .formatter(|t| ichos_vello::format_hz(20.0 * 1000f32.powf(t)))
        .tabs(&["FREQ", "NOTE"], &mut s.tab)
        .show(ui, d[0]);
    Selector::new(Choice::index(&mut s.shape, &["SINE", "SAW", "SQUARE"]))
        .icons(&[Icon::Sine, Icon::Saw, Icon::Square])
        .show(ui, d[1]);
    let wave: Vec<f32> = (0..64)
        .map(|i| (i as f32 * 0.4 + t * 4.0).sin() * wobble(t, i as f32 * 0.1))
        .collect();
    Scope::new(&wave).tint(Accent::GREEN).show(ui, d[2]);
    let m = Module::new("TUNER & COMPRESSOR").show(ui, rows[1]);
    let (tuner, comp) = layout::split_right(m.body, m.body.height(), 10.0);
    Tuner::new(Some(440.0 * 2f32.powf((t * 0.4).sin() * 0.03))).show(ui, tuner);
    CompressorCurve::values(&mut s.threshold, &mut s.ratio)
        .input_level(-40.0 + 36.0 * wobble(t, 7.0))
        .show(ui, comp);
    let m = Module::new("MACRO").show(ui, rows[2]);
    MacroRing::new(&mut s.ring)
        .center_value(Binding::value(&mut s.macro_value, 0.0..=1.0))
        .show(ui, m.body);
}
