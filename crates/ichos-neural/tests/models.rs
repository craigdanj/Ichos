//! Models with made-up weights, against a plain, slow version of the same
//! networks written straight from the format's description.

// a counting allocator needs `unsafe impl GlobalAlloc`
#![allow(unsafe_code)]

use ichos_neural::{AmpModel, ModelError, NeuralAmp};
use serde_json::{Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        CALLS.with(|c| c.set(c.get() + 1));
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        CALLS.with(|c| c.set(c.get() + 1));
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// By channel, then time.
type Signal = Vec<Vec<f64>>;

struct Weights {
    list: Vec<f64>,
    at: usize,
    seed: u32,
}

impl Weights {
    fn new() -> Self {
        Self {
            list: Vec::new(),
            at: 0,
            seed: 9,
        }
    }

    /// Makes up a weight the first time round, and gives it again later.
    fn next(&mut self) -> f64 {
        if self.at == self.list.len() {
            self.seed ^= self.seed << 13;
            self.seed ^= self.seed >> 17;
            self.seed ^= self.seed << 5;
            // as a file would hold it, in single precision
            let v = (f64::from(self.seed) / f64::from(u32::MAX) - 0.5) * 0.8;
            self.list.push(f64::from(v as f32));
        }
        self.at += 1;
        self.list[self.at - 1]
    }

    fn conv(
        &mut self,
        x: &Signal,
        out: usize,
        taps: usize,
        gap: usize,
        groups: usize,
        bias: bool,
    ) -> Signal {
        let len = x[0].len();
        let mut y = vec![vec![0.0; len]; out];
        let (from, to) = (x.len() / groups, out / groups);
        for o in 0..out {
            for i in 0..from {
                for k in 0..taps {
                    let w = self.next();
                    let lag = (taps - 1 - k) * gap;
                    for t in lag..len {
                        y[o][t] += w * x[o / to * from + i][t - lag];
                    }
                }
            }
        }
        for y in y.iter_mut().filter(|_| bias) {
            let b = self.next();
            y.iter_mut().for_each(|y| *y += b);
        }
        y
    }
}

fn add(a: &Signal, b: &Signal) -> Signal {
    let one = |(a, b): (&Vec<f64>, &Vec<f64>)| a.iter().zip(b).map(|(a, b)| a + b).collect();
    a.iter().zip(b).map(one).collect()
}

fn curve(name: &str, x: f64) -> f64 {
    match name {
        "Tanh" => x.tanh(),
        "Sigmoid" => 1.0 / (1.0 + (-x).exp()),
        "LeakyReLU" => {
            if x > 0.0 {
                x
            } else {
                0.01 * x
            }
        }
        _ => panic!("{name}"),
    }
}

struct Stack {
    channels: usize,
    width: usize,
    /// Taps and dilation.
    layers: Vec<(usize, usize)>,
    curve: &'static str,
    gate: &'static str,
    groups: usize,
    onward: bool,
    head1x1: Option<usize>,
    /// Outputs, taps, bias.
    head: (usize, usize, bool),
}

impl Stack {
    fn plain(channels: usize, dilations: &[usize], head: (usize, usize, bool)) -> Self {
        Self {
            channels,
            width: channels,
            layers: dilations.iter().map(|&d| (3, d)).collect(),
            curve: "Tanh",
            gate: "none",
            groups: 1,
            onward: true,
            head1x1: None,
            head,
        }
    }

    fn json(&self, input: usize, old: bool) -> Value {
        let dilations: Vec<usize> = self.layers.iter().map(|l| l.1).collect();
        if old {
            return json!({
                "input_size": input, "condition_size": 1, "channels": self.channels,
                "head_size": self.head.0, "head_bias": self.head.2, "kernel_size": 3,
                "dilations": dilations, "activation": self.curve, "gated": self.gate == "gated",
            });
        }
        let count = self.layers.len();
        let kernels: Vec<usize> = self.layers.iter().map(|l| l.0).collect();
        let off = json!({"active": false, "shift": true, "groups": 1});
        json!({
            "input_size": input, "condition_size": 1, "channels": self.channels,
            "bottleneck": self.width, "kernel_sizes": kernels, "dilations": dilations,
            "head": {"out_channels": self.head.0, "kernel_size": self.head.1, "bias": self.head.2},
            "activation": vec![json!({"type": self.curve, "negative_slope": 0.01}); count],
            "gating_mode": vec![self.gate; count],
            "secondary_activation": vec![Value::Null; count],
            "groups_input": self.groups, "groups_input_mixin": 1,
            "layer1x1": {"active": self.onward, "groups": 1},
            "head1x1": {"active": self.head1x1.is_some(), "out_channels": self.head1x1.unwrap_or(1), "groups": 1},
            "conv_pre_film": off, "layer1x1_post_film": false, "slimmable": null,
        })
    }
}

/// The output, and the weights it made up on the way.
fn wave_net(stacks: &[Stack], x: &[f64], w: &mut Weights) -> Vec<f64> {
    let input = vec![x.to_vec()];
    let mut signal = input.clone();
    let mut carried: Option<Signal> = None;
    for s in stacks {
        signal = w.conv(&signal, s.channels, 1, 1, 1, false);
        let mut sum = carried
            .take()
            .unwrap_or(vec![vec![0.0; x.len()]; s.head1x1.unwrap_or(s.width)]);
        for &(taps, gap) in &s.layers {
            let gated = s.gate != "none";
            let outputs = if gated { 2 * s.width } else { s.width };
            let z = w.conv(&signal, outputs, taps, gap, s.groups, true);
            let z = add(&z, &w.conv(&input, outputs, 1, 1, 1, false));
            let mut y = vec![vec![0.0; x.len()]; s.width];
            for c in 0..s.width {
                for t in 0..x.len() {
                    let bent = curve(s.curve, z[c][t]);
                    let g = if gated {
                        curve("Sigmoid", z[c + s.width][t])
                    } else {
                        1.0
                    };
                    y[c][t] = match s.gate {
                        "blended" => g * bent + (1.0 - g) * z[c][t],
                        _ => g * bent,
                    };
                }
            }
            if s.onward {
                signal = add(&signal, &w.conv(&y, s.channels, 1, 1, 1, true));
            }
            sum = match s.head1x1 {
                Some(n) => add(&sum, &w.conv(&y, n, 1, 1, 1, true)),
                None => add(&sum, &y),
            };
        }
        carried = Some(w.conv(&sum, s.head.0, s.head.1, 1, 1, s.head.2));
    }
    let gain = w.next();
    carried.unwrap()[0].iter().map(|y| y * gain).collect()
}

fn lstm(hidden: usize, count: usize, x: &[f64], w: &mut Weights) -> Vec<f64> {
    let mut signal = vec![x.to_vec()];
    for _ in 0..count {
        let inputs = signal.len();
        let columns = inputs + hidden;
        let matrix: Vec<f64> = (0..4 * hidden * columns).map(|_| w.next()).collect();
        let bias: Vec<f64> = (0..4 * hidden).map(|_| w.next()).collect();
        let mut h: Vec<f64> = (0..hidden).map(|_| w.next()).collect();
        let mut c: Vec<f64> = (0..hidden).map(|_| w.next()).collect();
        let mut out = vec![Vec::new(); hidden];
        for t in 0..x.len() {
            let both: Vec<f64> = signal
                .iter()
                .map(|s| s[t])
                .chain(h.iter().copied())
                .collect();
            let gate = |row: usize| {
                let weights = &matrix[row * columns..][..columns];
                bias[row] + weights.iter().zip(&both).map(|(w, x)| w * x).sum::<f64>()
            };
            for i in 0..hidden {
                let sigmoid = |v| curve("Sigmoid", v);
                c[i] = sigmoid(gate(hidden + i)) * c[i]
                    + sigmoid(gate(i)) * gate(2 * hidden + i).tanh();
                h[i] = sigmoid(gate(3 * hidden + i)) * c[i].tanh();
                out[i].push(h[i]);
            }
        }
        signal = out;
    }
    w.conv(&signal, 1, 1, 1, 1, true).remove(0)
}

fn file(architecture: &str, config: Value, weights: &[f64]) -> String {
    json!({
        "version": "0.5.4", "architecture": architecture, "config": config, "weights": weights,
        "sample_rate": 48000.0, "metadata": {"name": "Test", "gear_make": "", "loudness": -24.0},
    })
    .to_string()
}

/// Silence for it to settle in, then a sound.
fn sound(settle: usize) -> Vec<f64> {
    let wave = |i: usize| ((i as f64 * 0.05).sin() + (i as f64 * 0.31).sin()) * 0.4;
    (0..settle + 700)
        .map(|i| {
            if i < settle {
                0.0
            } else {
                f64::from(wave(i) as f32)
            }
        })
        .collect()
}

fn compare(what: &str, text: &str, x: &[f64], want: &[f64], settle: usize) {
    let mut model = AmpModel::from_json(text, 1.0).unwrap_or_else(|e| panic!("{what}: {e}"));
    let start: Vec<f32> = x[settle..].iter().map(|&v| v as f32).collect();
    let mut y = start.clone();
    // in blocks of any size
    let mut rest = &mut y[..];
    for size in [1, 64, 7, 130, 65].into_iter().cycle() {
        let (block, more) = rest.split_at_mut(size.min(rest.len()));
        model.process(block);
        rest = more;
        if rest.is_empty() {
            break;
        }
    }
    let loud = want[settle..].iter().fold(0.0f64, |m, v| m.max(v.abs()));
    let (low, high) = want[settle..]
        .iter()
        .fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
    let spread = high - low;
    assert!(spread > 1e-6, "{what} is silent");
    for (t, (y, want)) in y.iter().zip(&want[settle..]).enumerate() {
        let off = (f64::from(*y) - want).abs();
        assert!(
            off < spread * 1e-3 + loud * 2e-6,
            "{what} at {t}: {y} for {want}"
        );
    }

    let calls = CALLS.with(Cell::get);
    model.reset();
    let mut again = [0.0; 700];
    again.copy_from_slice(&start);
    model.process(&mut again);
    assert_eq!(CALLS.with(Cell::get), calls, "{what} allocated");
    assert!(
        again.iter().zip(&y).all(|(a, b)| (a - b).abs() < 1e-5),
        "{what} after a reset"
    );
}

#[test]
fn wave_nets_match_the_plain_version() {
    let first = [
        Stack::plain(16, &[1, 2, 4, 8, 16, 32], (8, 1, false)),
        Stack::plain(8, &[1, 2, 4, 8, 16, 32], (1, 1, true)),
    ];
    let gated = [Stack {
        gate: "gated",
        ..Stack::plain(5, &[1, 30], (1, 1, true))
    }];
    // the second generation's shape: long filters, one stack
    let second = [Stack {
        layers: vec![(6, 1), (6, 3), (6, 17), (15, 1), (15, 13), (6, 41)],
        curve: "LeakyReLU",
        ..Stack::plain(8, &[], (1, 16, true))
    }];
    let everything = [
        Stack {
            width: 4,
            gate: "blended",
            groups: 2,
            head1x1: Some(3),
            ..Stack::plain(6, &[1, 5, 9], (4, 2, true))
        },
        Stack {
            onward: false,
            ..Stack::plain(4, &[2], (1, 1, false))
        },
    ];
    let cases: [(&str, &[Stack], bool); 4] = [
        ("first generation", &first, true),
        ("gated", &gated, true),
        ("second generation", &second, false),
        ("everything", &everything, false),
    ];
    for (what, stacks, old) in cases {
        let settle = 1500;
        let x = sound(settle);
        let mut w = Weights::new();
        let want = wave_net(stacks, &x, &mut w);
        let mut input = 1;
        let mut layers = Vec::new();
        for s in stacks {
            layers.push(s.json(input, old));
            input = s.channels;
        }
        let config = json!({"layers": layers, "head": null, "head_scale": 0.02});
        compare(what, &file("WaveNet", config, &w.list), &x, &want, settle);
    }
}

#[test]
fn lstms_match_the_plain_version() {
    // it runs half a second of silence, in whole blocks
    let settle = 24_000;
    let x = sound(settle);
    let mut w = Weights::new();
    let want = lstm(12, 2, &x, &mut w);
    let config = json!({"input_size": 1, "hidden_size": 12, "num_layers": 2});
    compare("LSTM", &file("LSTM", config, &w.list), &x, &want, settle);
}

#[test]
fn conv_nets_and_linear_models_match_the_plain_version() {
    let settle = 300;
    let x = sound(settle);
    for normal in [false, true] {
        let mut w = Weights::new();
        let mut signal = vec![x.clone()];
        for gap in [1, 2, 4, 50] {
            signal = w.conv(&signal, 6, 2, gap, 1, !normal);
            if normal {
                let mut four = || (0..6).map(|_| w.next().abs() + 0.1).collect::<Vec<_>>();
                let (mean, variance, scale, offset) = (four(), four(), four(), four());
                w.list.push(0.5);
                w.at += 1;
                for c in 0..6 {
                    for v in &mut signal[c] {
                        *v = (*v - mean[c]) / (variance[c] + 0.5).sqrt() * scale[c] + offset[c];
                    }
                }
                // made up, so not as the generator would give them again
                let at = w.list.len() - 25;
                let all = [mean, variance, scale, offset].concat();
                w.list[at..at + 24].copy_from_slice(&all);
            }
            signal.iter_mut().flatten().for_each(|v| *v = v.tanh());
        }
        let want = w.conv(&signal, 1, 1, 1, 1, true).remove(0);
        let config = json!({"channels": 6, "dilations": [1, 2, 4, 50], "batchnorm": normal, "activation": "Tanh"});
        compare(
            "ConvNet",
            &file("ConvNet", config, &w.list),
            &x,
            &want,
            settle,
        );
    }

    let mut w = Weights::new();
    let kernel: Vec<f64> = (0..200).map(|_| w.next()).collect();
    let bias = w.next();
    let want: Vec<f64> = (0..x.len())
        .map(|t| {
            bias + (0..200.min(t + 1))
                .map(|j| kernel[j] * x[t - j])
                .sum::<f64>()
        })
        .collect();
    let config = json!({"receptive_field": 200, "bias": true});
    compare(
        "Linear",
        &file("Linear", config, &w.list),
        &x,
        &want,
        settle,
    );
}

/// A model that only multiplies.
fn times(gain: f64) -> Value {
    let text = file(
        "Linear",
        json!({"receptive_field": 1, "bias": false}),
        &[gain],
    );
    serde_json::from_str(&text).unwrap()
}

#[test]
fn runs_at_any_rate_and_evens_out_loudness() {
    let model = AmpModel::from_json(&times(0.5).to_string(), 1.0).unwrap();
    assert_eq!(model.info().name.as_deref(), Some("Test"));
    assert_eq!(model.info().loudness_db, Some(-24.0));
    // 6 dB up from -24 to -18
    let expected = 0.5 * 10f32.powf(6.0 / 20.0);
    for rate in [22_050.0, 44_100.0, 48_000.0, 88_200.0, 192_000.0] {
        let mut amp = NeuralAmp::new(model.clone(), rate);
        let late = amp.latency();
        assert_eq!(late == 0, rate == 48_000.0);
        assert!(late as f64 / rate < 0.0025, "{late} at {rate}");
        let x: Vec<f32> = (0..6000)
            .map(|i| (i as f64 * 1000.0 / rate * std::f64::consts::TAU).sin() as f32 * 0.5)
            .collect();
        let mut y = x.clone();
        let calls = CALLS.with(Cell::get);
        y.chunks_mut(333).for_each(|b| amp.process(b));
        assert_eq!(CALLS.with(Cell::get), calls, "allocated at {rate}");
        for t in 1000 + late..6000 {
            let want = x[t - late] * expected;
            assert!((y[t] - want).abs() < 2e-3, "{rate} {t}: {} {want}", y[t]);
        }
        amp.reset();
        let mut again = x.clone();
        amp.process(&mut again);
        assert_eq!(again, y, "after a reset");
        amp.set_even_loudness(false);
        amp.reset();
        amp.process(&mut again);
        assert!(again[5000].abs() <= 0.5 * 0.52 * expected + 1e-3);
    }
}

#[test]
fn a_file_with_several_sizes_gives_the_one_asked_for() {
    let sized = json!({
        "version": "0.7.0", "architecture": "SlimmableContainer", "weights": [], "sample_rate": 44100,
        "metadata": {"loudness": -20.0, "input_level_dbu": 14.5},
        "config": {"submodels": [
            {"max_value": 0.5, "model": times(1.0)}, {"max_value": 1.0, "model": times(2.0)},
        ]},
    });
    for (size, gain) in [(0.2, 1.0), (0.5, 1.0), (0.7, 2.0), (1.0, 2.0), (9.0, 2.0)] {
        let mut m = AmpModel::from_json(&sized.to_string(), size).unwrap();
        let mut x = [0.25];
        m.process(&mut x);
        assert_eq!(x, [0.25 * gain], "size {size}");
        assert_eq!(m.info().input_level_dbu, Some(14.5));
        assert_eq!(m.info().loudness_db, Some(-24.0), "the part's own");
    }
}

#[test]
fn what_cannot_be_played_is_an_error_that_says_why() {
    let read = |v: &Value| AmpModel::from_json(&v.to_string(), 1.0);
    let unsupported = |v: &Value, word: &str| match read(v) {
        Err(ModelError::Unsupported(m)) => assert!(m.contains(word), "{m}"),
        other => panic!("{other:?}"),
    };
    let malformed = |v: &Value, word: &str| match read(v) {
        Err(ModelError::Malformed(m)) => assert!(m.contains(word), "{m}"),
        other => panic!("{other:?}"),
    };
    assert!(AmpModel::from_json("not json", 1.0).is_err());
    malformed(&json!({"a": 1}), ".nam");
    let with = |change: &dyn Fn(&mut Value)| {
        let mut v = times(1.0);
        change(&mut v);
        v
    };
    unsupported(&with(&|v| v["version"] = json!("0.4.0")), "too old");
    unsupported(&with(&|v| v["version"] = json!("0.8.0")), "too new");
    unsupported(&with(&|v| v["architecture"] = json!("Magic")), "Magic");
    malformed(&with(&|v| v["weights"] = json!([1.0, 2.0])), "too many");
    malformed(&with(&|v| v["weights"] = json!([])), "missing");
    malformed(&with(&|v| v["weights"] = json!(["x"])), "a weight");
    malformed(
        &with(&|v| v["config"]["receptive_field"] = json!(-3)),
        "receptive_field",
    );
    malformed(
        &with(&|v| v["config"]["receptive_field"] = json!(1e15)),
        "receptive_field",
    );
    malformed(&with(&|v| v["weights"] = json!([1e39])), "a weight");

    let mut stack = Stack::plain(4, &[1], (1, 1, true)).json(1, false);
    stack["conv_pre_film"]["active"] = json!(true);
    let net = |stack: &Value| {
        let config = json!({"layers": [stack], "head_scale": 1.0});
        serde_json::from_str::<Value>(&file("WaveNet", config, &[0.1; 40])).unwrap()
    };
    unsupported(&net(&stack), "FiLM");
    stack["conv_pre_film"] = Value::Null;
    malformed(&net(&stack), "missing");
    stack["channels"] = json!(0);
    malformed(&net(&stack), "channels");
}
