//! The widget tour's pages. Shared by the example window and the snapshot
//! test.

use ichos_params::{BoolParam, IntParam};
use ichos_vello::{
    Accent, Adsr, Analyzer, AutoPoint, Band, Binding, Channel, ChannelStrip, Chassis, Choice,
    ClipContent, CompressorCurve, CorrelationMeter, DrumPads, EnvelopeEditor, EqBand, EqEditor,
    FilterKind, FilterRange, Goniometer, Icon, IconButton, Keyboard, LabelSide, Lane, Led,
    LevelFader, LfoDisplay, LfoShape, ListRow, MacroRing, MbBand, ModMatrix, Module, Multiband,
    Note, NumberBox, ParameterList, PianoRoll, PillButton, Pos2, PresetAction, PresetBar,
    RailSelector, RangeSlider, Rect, RingSegment, Ruler, RulerEvent, Scope, Segmented, Selector,
    StepSequencer, Switch, Theme, Timeline, TimelineClip, TimelineEvent, TimelineView, ToggleChip,
    TrackHeader, Transport, TransportBar, Tuner, Ui, ValueDisplay, Vec2, VelocityLane,
    VuBallistics, VuMeter, WaveformView, WavetableView, Wheel, XyPad, layout,
};

/// The tour's size, in logical pixels.
pub const SIZE: (u32, u32) = (1180, 760);

pub const PAGES: [&str; 4] = ["CONTROLS", "METERING", "EDITORS", "ARRANGE"];
pub const THEMES: [&str; 7] = [
    "SKEUO", "FLAT", "VINTAGE", "CHROMA", "SCI-FI", "FIELD", "FROST",
];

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
    eq: Vec<EqBand>,
    env: Adsr,
    xy: (f32, f32),
    lfo: usize,
    bend: f32,
    modulation: f32,
    notes: Vec<Note>,
    clip: Vec<f32>,
    selection: Option<(f32, f32)>,
    table: Vec<Vec<f32>>,
    table_pos: f32,
    steps: Vec<Vec<f32>>,
    matrix: Vec<Vec<f32>>,
    view: TimelineView,
    loop_range: (f32, f32),
    transport: Transport,
    preset: usize,
    tracks: Vec<Track>,
    clips: Vec<Clip>,
    automation: Vec<AutoPoint>,
    channels: Vec<Channel>,
    window: (f32, f32),
    swing: f32,
    hp: f32,
    lp: f32,
}

/// A track on the ARRANGE page.
struct Track {
    name: String,
    color: ichos_vello::Color32,
    icon: Icon,
    mute: bool,
    solo: bool,
    arm: bool,
    volume: f32,
}

/// A clip on the ARRANGE page.
struct Clip {
    id: u64,
    lane: usize,
    start: f32,
    len: f32,
    name: &'static str,
    selected: bool,
}

const PRESETS: [&str; 4] = ["Init", "Warm Pad", "Glass Keys", "Sub Bass"];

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
            eq: vec![
                EqBand::new(FilterKind::LowCut, 40.0, 0.0, 0.7, Accent::BLUE),
                EqBand::new(FilterKind::LowShelf, 120.0, 3.5, 0.7, Accent::VIOLET),
                EqBand::new(FilterKind::Bell, 900.0, -4.0, 1.4, Accent::PINK),
                EqBand::new(FilterKind::Bell, 3200.0, 5.0, 2.0, Accent::ORANGE),
                EqBand::new(FilterKind::HighShelf, 9000.0, -2.5, 0.7, Accent::GREEN),
            ],
            env: Adsr::default(),
            xy: (0.35, 0.65),
            lfo: 0,
            bend: 0.0,
            modulation: 0.4,
            notes: [
                (60, 0.0, 1.0),
                (64, 1.0, 0.5),
                (67, 1.5, 0.5),
                (72, 2.0, 2.0),
                (65, 4.0, 1.0),
                (69, 5.0, 1.0),
                (72, 6.0, 1.5),
                (67, 8.0, 3.0),
            ]
            .iter()
            .map(|&(key, start, len)| Note {
                key,
                start,
                len,
                velocity: 0.5 + (key % 5) as f32 * 0.1,
            })
            .collect(),
            clip: (0..12_000)
                .map(|i| {
                    let t = i as f32 / 12_000.0;
                    let env = (-(t * 4.0).fract() * 5.0).exp();
                    env * ((i as f32 * 0.05).sin() * 0.7 + (i as f32 * 0.31).sin() * 0.3)
                })
                .collect(),
            selection: Some((0.3, 0.45)),
            table: (0..16)
                .map(|f| {
                    let k = f as f32 / 15.0;
                    (0..96)
                        .map(|i| {
                            let a = i as f32 / 96.0 * std::f32::consts::TAU;
                            (a.sin() + k * (2.0 * a).sin() * 0.5 + k * k * (3.0 * a).sin() * 0.33)
                                / (1.0 + k * 0.6)
                        })
                        .collect()
                })
                .collect(),
            table_pos: 0.4,
            steps: [
                "1000100010001000",
                "0000100000001000",
                "1010101010101011",
                "0001000000010010",
            ]
            .iter()
            .map(|r| {
                r.chars()
                    .map(|c| if c == '1' { 0.8 } else { 0.0 })
                    .collect()
            })
            .collect(),
            matrix: vec![
                vec![0.6, 0.0, -0.3],
                vec![0.0, 0.45, 0.0],
                vec![-0.7, 0.0, 0.25],
            ],
            view: TimelineView {
                px_per_beat: 14.0,
                ..TimelineView::default()
            },
            loop_range: (8.0, 24.0),
            transport: Transport {
                playing: true,
                looping: true,
                position: 13.25,
                ..Transport::default()
            },
            preset: 1,
            tracks: [
                ("Drums", Accent::ORANGE, Icon::Drum),
                ("Bass", Accent::BLUE, Icon::Waveform),
                ("Keys", Accent::VIOLET, Icon::Keys),
            ]
            .into_iter()
            .map(|(name, color, icon)| Track {
                name: name.into(),
                color,
                icon,
                mute: false,
                solo: false,
                arm: false,
                volume: -6.0,
            })
            .collect(),
            clips: vec![
                Clip {
                    id: 1,
                    lane: 0,
                    start: 0.0,
                    len: 16.0,
                    name: "Beat A",
                    selected: false,
                },
                Clip {
                    id: 2,
                    lane: 0,
                    start: 16.0,
                    len: 16.0,
                    name: "Beat B",
                    selected: false,
                },
                Clip {
                    id: 3,
                    lane: 1,
                    start: 8.0,
                    len: 24.0,
                    name: "Bassline",
                    selected: true,
                },
                Clip {
                    id: 4,
                    lane: 2,
                    start: 0.0,
                    len: 12.0,
                    name: "Chords",
                    selected: false,
                },
                Clip {
                    id: 5,
                    lane: 2,
                    start: 20.0,
                    len: 16.0,
                    name: "Lead",
                    selected: false,
                },
            ],
            automation: vec![
                AutoPoint {
                    beat: 0.0,
                    value: 0.3,
                },
                AutoPoint {
                    beat: 12.0,
                    value: 0.8,
                },
                AutoPoint {
                    beat: 20.0,
                    value: 0.5,
                },
                AutoPoint {
                    beat: 32.0,
                    value: 0.9,
                },
            ],
            channels: [
                ("DRUMS", Accent::ORANGE),
                ("BASS", Accent::BLUE),
                ("KEYS", Accent::VIOLET),
            ]
            .into_iter()
            .map(|(n, c)| Channel::new(n, c))
            .collect(),
            window: (0.2, 0.7),
            swing: 54.0,
            hp: 60.0,
            lp: 9000.0,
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
        4 => Theme::scifi(),
        5 => Theme::field_radio(),
        6 => Theme::frost(),
        _ => Theme::skeuomorphic(),
    }
}

pub fn draw(ui: &mut Ui<'_>, s: &mut State, t: f32) {
    ui.set_theme(theme(s.theme));
    let inside = Chassis::new().margin(14.0).show(ui, ui.rect());
    let (bar, body) = layout::split_top(inside, 34.0, 12.0);
    let (pages, themes) = layout::split_right(bar, 500.0, 12.0);
    let pw = (PAGES.len() as f32 * 130.0).min(pages.width());
    Segmented::new(Choice::index(&mut s.page, &PAGES)).show(
        ui,
        Rect::from_min_size(pages.min, Vec2::new(pw, bar.height())),
    );
    Segmented::new(Choice::index(&mut s.theme, &THEMES)).show(ui, themes);
    if s.theme == 4 {
        status_line(ui, s.page, t);
    }
    match s.page {
        1 => metering(ui, s, body, t),
        2 => editors(ui, s, body, t),
        3 => arrange(ui, s, body, t),
        _ => controls(ui, s, body, t),
    }
}

/// The sci-fi panel's readouts along the top edge, in the chassis margin.
fn status_line(ui: &mut Ui<'_>, page: usize, t: f32) {
    let style = ui.theme().typography.label().size(8.5);
    let dim = style.color(ui.theme().palette.text_dim);
    let y = ui.rect().top() + 7.5;
    let state = ["CONFIG", "MONITORING", "ACTIVE", "ACTIVE"][page.min(3)];
    let at = ui.text(
        Pos2::new(ui.rect().left() + 16.0, y),
        ichos_vello::Align2::LEFT_CENTER,
        "SYS: ",
        &dim,
    );
    ui.text(
        Pos2::new(at.right(), y),
        ichos_vello::Align2::LEFT_CENTER,
        state,
        &style.color(if page == 0 {
            ui.theme().palette.text_dim
        } else {
            Accent::GREEN
        }),
    );
    let dsp = 14.0 + 4.0 * (t * 0.7).sin().abs();
    let module = [
        "MODULE: IO_MATRIX v4.2",
        "AUDIO ENGINE: 96kHz",
        "EDIT MODE: MATRIX",
        "LATENCY: 1.4ms",
    ][page.min(3)];
    ui.text(
        Pos2::new(ui.rect().right() - 16.0, y),
        ichos_vello::Align2::RIGHT_CENTER,
        &format!("{module}    DSP: {dsp:.1}%"),
        &dim,
    );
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
        .formatter(ichos_vello::format_hz)
        .tooltip("Drag to sweep the frequency. The tabs show it in hertz or as a note")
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

fn editors(ui: &mut Ui<'_>, s: &mut State, body: Rect, t: f32) {
    let (top, keys) = layout::split_bottom(body, 150.0, 12.0);
    let cols = layout::columns_weighted(top, &[1.5, 1.6, 1.1], 12.0);

    // The left: an EQ, an envelope and an LFO.
    let rows = layout::rows_weighted(cols[0], &[1.4, 1.0], 12.0);
    let m = Module::new("EQ").screen().show(ui, rows[0]);
    let spectrum: Vec<f32> = (0..96)
        .map(|i| {
            let x = i as f32 / 95.0;
            (0.7 - 0.45 * x + 0.1 * (x * 25.0 + t * 2.0).sin() * wobble(t, x * 7.0)).clamp(0.0, 1.0)
        })
        .collect();
    EqEditor::new(&mut s.eq)
        .spectrum(&spectrum)
        .show(ui, m.body);
    let row = layout::columns(rows[1], 2, 12.0);
    let m = Module::new("ENVELOPE").screen().show(ui, row[0]);
    EnvelopeEditor::new(&mut s.env).show(ui, m.body);
    let m = Module::new("LFO").screen().show(ui, row[1]);
    let (shape, lfo) = layout::split_top(m.body, 30.0, 6.0);
    let names = ["SINE", "TRIANGLE", "SAW", "RAMP", "SQUARE", "S & H"];
    Selector::new(Choice::index(&mut s.lfo, &names))
        .wrap(true)
        .show(ui, shape);
    LfoDisplay::new(LfoShape::ALL[s.lfo], t * 0.5)
        .cycles(2.0)
        .show(ui, lfo);

    // The middle: a piano roll, a waveform and a step sequencer.
    let rows = layout::rows_weighted(cols[1], &[1.25, 0.8, 1.0], 12.0);
    let m = Module::new("PIANO ROLL").show(ui, rows[0]);
    PianoRoll::new(&mut s.notes)
        .playhead((t * 2.0) % 16.0)
        .row_height(10.0)
        .show(ui, m.body);
    let m = Module::new("SAMPLE").show(ui, rows[1]);
    WaveformView::new(&s.clip)
        .selection(&mut s.selection)
        .duration(2.0)
        .playhead((t * 0.25).fract())
        .show(ui, m.body);
    let m = Module::new("STEPS").show(ui, rows[2]);
    StepSequencer::new(&mut s.steps)
        .labels(&["KICK", "SNARE", "HAT", "PERC"])
        .colors(&[Accent::ORANGE, Accent::PINK, Accent::BLUE, Accent::GREEN])
        .playhead((t * 4.0) as usize % 16)
        .show(ui, m.body);

    // The right: a wavetable, an XY pad, pads and a mod matrix.
    let rows = layout::rows_weighted(cols[2], &[0.9, 1.15, 0.8], 12.0);
    let m = Module::new("WAVETABLE").show(ui, rows[0]);
    let live = (s.table_pos + 0.2 * (t * 1.3).sin()).clamp(0.0, 1.0);
    WavetableView::value(&s.table, &mut s.table_pos)
        .live(live)
        .label("HARMONIC")
        .show(ui, m.body);
    let row = layout::columns(rows[1], 2, 12.0);
    let m = Module::new("XY").screen().show(ui, row[0]);
    XyPad::values(&mut s.xy.0, &mut s.xy.1)
        .labels("CUTOFF", "RES")
        .show(ui, m.body);
    let m = Module::new("PADS").show(ui, row[1]);
    let lit: Vec<f32> = (0..9)
        .map(|i| {
            if (t * 4.0) as usize % 9 == i {
                1.0
            } else {
                0.0
            }
        })
        .collect();
    DrumPads::new(3, 3)
        .lit(&lit)
        .colors(&[Accent::ORANGE, Accent::PINK, Accent::BLUE])
        .show(ui, m.body);
    let m = Module::new("MOD MATRIX").show(ui, rows[2]);
    ModMatrix::new(
        &mut s.matrix,
        &["LFO", "ENV", "VEL"],
        &["CUT", "RES", "PAN"],
    )
    .show(ui, m.body);

    // The bottom: wheels and a keyboard.
    let m = Module::new("KEYS").show(ui, keys);
    let (wheels, kb) = layout::split_left(m.body, 76.0, 12.0);
    let w = layout::columns(wheels, 2, 8.0);
    Wheel::pitch(&mut s.bend).show(ui, w[0]);
    Wheel::modulation(&mut s.modulation).show(ui, w[1]);
    let held = [60 + ((t * 2.0) as u8 % 3) * 4];
    Keyboard::new(36..=96)
        .held(&held)
        .scale(4, &[0, 2, 4, 5, 7, 9, 11])
        .show(ui, kb.shrink2(Vec2::new(4.0, 4.0)));
}

fn arrange(ui: &mut Ui<'_>, s: &mut State, body: Rect, t: f32) {
    let (top, rest) = layout::split_top(body, 58.0, 12.0);
    let (main, mixer) =
        layout::split_right(rest, 3.0 * ChannelStrip::WIDTH + 2.0 * 10.0 + 36.0, 12.0);

    // The top: presets and the transport.
    let m = Module::new("").show(ui, top);
    let (presets, transport) = layout::split_right(m.body, TransportBar::SIZE.x, 16.0);
    let preset = Rect::from_center_size(presets.center(), Vec2::new(presets.width(), 34.0));
    match PresetBar::new(PRESETS[s.preset]).show(ui, preset) {
        Some(PresetAction::Next) => s.preset = (s.preset + 1) % PRESETS.len(),
        Some(PresetAction::Previous) => s.preset = (s.preset + PRESETS.len() - 1) % PRESETS.len(),
        _ => {}
    }
    if s.transport.playing {
        s.transport.position = 13.25 + t * s.transport.bpm / 60.0 % 32.0;
    }
    let at = Pos2::new(
        transport.left(),
        transport.center().y - TransportBar::SIZE.y * 0.5,
    );
    TransportBar::new(&mut s.transport).show(ui, at);

    // The arrangement: track headers, a ruler and the timeline.
    let (arr, lower) = layout::split_bottom(main, 150.0, 12.0);
    let m = Module::new("ARRANGEMENT").show(ui, arr);
    let (heads, lanes_rect) = layout::split_left(m.body, 190.0, 0.0);
    let (ruler, lanes_rect) = layout::split_top(lanes_rect, 30.0, 0.0);
    let lane_h = ((lanes_rect.height() - 70.0) / 3.0).floor();
    let mut y = lanes_rect.top();
    for (i, tr) in s.tracks.iter_mut().enumerate() {
        let r = Rect::from_min_size(Pos2::new(heads.left(), y), Vec2::new(heads.width(), lane_h));
        let level = if tr.mute {
            0.0
        } else {
            wobble(t * 2.0, i as f32 * 4.0)
        };
        TrackHeader::new(&mut tr.name, &mut tr.mute, &mut tr.solo)
            .color(tr.color)
            .icon(tr.icon)
            .arm(&mut tr.arm)
            .volume(&mut tr.volume)
            .level(level)
            .selected(i == 1)
            .show(ui, r);
        y += lane_h;
    }
    let auto_head = Rect::from_min_max(
        Pos2::new(heads.left(), y),
        Pos2::new(heads.right(), lanes_rect.bottom()),
    );
    {
        let theme = ui.theme().clone();
        let mut p = ui.painter();
        p.rect_filled(
            auto_head,
            0.0,
            ichos_vello::paint::alpha(theme.palette.module, 0.6),
        );
        p.text(
            auto_head.left_center() + Vec2::new(32.0, 0.0),
            ichos_vello::Align2::LEFT_CENTER,
            "Cutoff",
            &theme.typography.label().color(Accent::GREEN),
        );
    }
    let playhead = s.transport.position;
    let (_, ev) = Ruler::new(&mut s.view)
        .playhead(playhead)
        .loop_range(&mut s.loop_range, s.transport.looping)
        .markers(&[(0.0, "Intro"), (16.0, "Drop")])
        .show(
            ui,
            Rect::from_min_max(Pos2::new(lanes_rect.left(), ruler.top()), ruler.max),
        );
    match ev {
        Some(RulerEvent::Seek(b)) => s.transport.position = b,
        Some(RulerEvent::ToggleLoop) => s.transport.looping = !s.transport.looping,
        _ => {}
    }
    let notes = s.notes.clone();
    let peaks: Vec<[f32; 2]> = (0..96)
        .map(|i| {
            let a =
                0.2 + 0.7 * ((i as f32 * 0.7).sin() * 0.5 + 0.5) * (-((i % 8) as f32) * 0.3).exp();
            [-a, a]
        })
        .collect();
    let clips: Vec<TimelineClip<'_>> = s
        .clips
        .iter()
        .map(|c| TimelineClip {
            id: c.id,
            lane: c.lane,
            start: c.start,
            len: c.len,
            name: c.name,
            color: s.tracks[c.lane].color,
            muted: s.tracks[c.lane].mute,
            selected: c.selected,
            content: match c.lane {
                0 => ClipContent::Peaks {
                    peaks: &peaks,
                    beats_per_peak: 0.25,
                    offset: 0.0,
                },
                _ => ClipContent::Notes(&notes),
            },
        })
        .collect();
    let mut lanes: Vec<Lane<'_>> = s
        .tracks
        .iter()
        .enumerate()
        .map(|(i, tr)| Lane::clips(lane_h, tr.color).selected(i == 1))
        .collect();
    lanes.push(Lane::automation(
        lanes_rect.height() - 3.0 * lane_h,
        &mut s.automation,
        "CUTOFF",
        Accent::GREEN,
        0.5,
    ));
    let loop_range = s.transport.looping.then_some(s.loop_range);
    let (_, events) = Timeline::new(&mut s.view, &mut lanes, &clips)
        .playhead(playhead)
        .loop_range(loop_range)
        .show(ui, lanes_rect);
    drop(lanes);
    for e in events {
        match e {
            TimelineEvent::Select { id, additive } => {
                for c in &mut s.clips {
                    if c.id == id {
                        c.selected = true;
                    } else if !additive {
                        c.selected = false;
                    }
                }
            }
            TimelineEvent::ClearSelection => s.clips.iter_mut().for_each(|c| c.selected = false),
            TimelineEvent::Move { id, start, lane } => {
                if let Some(c) = s.clips.iter_mut().find(|c| c.id == id) {
                    (c.start, c.lane) = (start, lane);
                }
            }
            TimelineEvent::Resize { id, start, len } => {
                if let Some(c) = s.clips.iter_mut().find(|c| c.id == id) {
                    (c.start, c.len) = (start, len);
                }
            }
            TimelineEvent::Create { lane, start, len } => {
                let id = s.clips.iter().map(|c| c.id).max().unwrap_or(0) + 1;
                s.clips.push(Clip {
                    id,
                    lane,
                    start,
                    len,
                    name: "New",
                    selected: false,
                });
            }
            _ => {}
        }
    }

    // Under it: the smaller controls and a velocity lane.
    let cols = layout::columns_weighted(lower, &[1.0, 1.3], 12.0);
    let m = Module::new("RANGES").show(ui, cols[0]);
    let rows = layout::rows_weighted(m.body, &[0.8, 1.2], 8.0);
    let (slider, number) = layout::split_right(rows[0], 110.0, 12.0);
    RangeSlider::values(&mut s.window.0, &mut s.window.1, 0.0..=1.0).show(ui, slider);
    NumberBox::value(&mut s.swing, 50.0..=75.0)
        .label("SWING")
        .unit("%")
        .decimals(0)
        .show(
            ui,
            Rect::from_center_size(number.center(), Vec2::new(number.width(), 30.0)),
        );
    FilterRange::values(&mut s.hp, &mut s.lp).show(ui, rows[1]);
    let m = Module::new("VELOCITY").show(ui, cols[1]);
    VelocityLane::new(&mut s.notes).show(ui, m.body);

    // The mixer.
    let m = Module::new("MIXER").show(ui, mixer);
    let strips = layout::columns(m.body, 3, 10.0);
    for (i, (ch, r)) in s.channels.iter_mut().zip(strips).enumerate() {
        ch.levels_db = [
            -40.0 + 36.0 * wobble(t * 2.0, i as f32 * 3.0),
            -40.0 + 36.0 * wobble(t * 2.0, i as f32 * 3.0 + 1.0),
        ];
        ChannelStrip::new(ch).show(ui, r);
    }
}
