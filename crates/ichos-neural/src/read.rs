//! Reading `.nam` files: JSON with the shape of a network and all its weights
//! in one list, in the order the layers use them.

use crate::activation::Activation;
use crate::network::{Conv, Gate, Layer, Network, Stack};
use crate::{ModelError, ModelInfo, Result};
use serde_json::Value;

/// Largest sizes taken seriously, well beyond any model that could play.
const MOST_CHANNELS: usize = 1024;
const MOST_FRAMES: usize = 1 << 22;

fn malformed<T>(message: impl Into<String>) -> Result<T> {
    Err(ModelError::Malformed(message.into()))
}

fn unsupported<T>(message: impl Into<String>) -> Result<T> {
    Err(ModelError::Unsupported(message.into()))
}

/// The value, unless it's missing or null.
fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.get(key).filter(|v| !v.is_null())
}

fn whole(v: &Value, what: &str, most: usize) -> Result<usize> {
    // some tools write 16.0
    let number = v.as_u64().or(v
        .as_f64()
        .filter(|f| *f >= 0.0 && f.fract() == 0.0)
        .map(|f| f as u64));
    match number {
        Some(n) if n <= most as u64 => Ok(n as usize),
        _ => malformed(format!("{what} is {v}")),
    }
}

fn size(v: &Value, key: &str) -> Result<usize> {
    let Some(value) = get(v, key) else {
        return malformed(format!("it doesn't say its {key}"));
    };
    match whole(value, key, MOST_CHANNELS)? {
        0 => malformed(format!("{key} is 0")),
        n => Ok(n),
    }
}

fn size_or(v: &Value, key: &str, default: usize) -> Result<usize> {
    if get(v, key).is_some() {
        size(v, key)
    } else {
        Ok(default)
    }
}

fn yes(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn frames(v: &Value, key: &str) -> Result<Vec<usize>> {
    let Some(list) = v.get(key).and_then(Value::as_array) else {
        return malformed(format!("it doesn't say its {key}"));
    };
    list.iter().map(|v| whole(v, key, MOST_FRAMES)).collect()
}

/// The weights, taken from the front.
struct Weights<'a>(&'a [Value]);

impl Weights<'_> {
    fn next(&mut self) -> Result<f32> {
        let Some((first, rest)) = self.0.split_first() else {
            return malformed("weights are missing");
        };
        self.0 = rest;
        match first.as_f64().map(|v| v as f32) {
            Some(v) if v.is_finite() => Ok(v),
            _ => malformed(format!("a weight is {first}")),
        }
    }

    fn list(&mut self, count: usize) -> Result<Vec<f32>> {
        if count > self.0.len() {
            return malformed("weights are missing");
        }
        (0..count).map(|_| self.next()).collect()
    }

    /// A filter with `taps` matrices `dilation` frames apart. In `groups`,
    /// each part of the outputs sees only its part of the inputs.
    fn conv(
        &mut self,
        (inputs, outputs): (usize, usize),
        (taps, dilation): (usize, usize),
        groups: usize,
        bias: bool,
    ) -> Result<Conv> {
        if !inputs.is_multiple_of(groups) || !outputs.is_multiple_of(groups) {
            return malformed(format!(
                "{inputs} and {outputs} channels in {groups} groups"
            ));
        }
        if taps == 0 || taps.saturating_mul(dilation) > MOST_FRAMES {
            return malformed("a layer has no usable length");
        }
        let (from, to) = (inputs / groups, outputs / groups);
        if (taps * outputs).saturating_mul(from) > self.0.len() {
            return malformed("weights are missing");
        }
        let mut weights = vec![0.0; taps * inputs * outputs];
        for group in 0..groups {
            for o in 0..to {
                for i in 0..from {
                    for tap in 0..taps {
                        let input = group * from + i;
                        let output = group * to + o;
                        weights[(tap * inputs + input) * outputs + output] = self.next()?;
                    }
                }
            }
        }
        let bias = self.list(if bias { outputs } else { 0 })?;
        Ok(Conv {
            inputs,
            outputs,
            // the last one is for the present
            lags: (0..taps).rev().map(|t| t * dilation).collect(),
            weights,
            bias,
        })
    }

    fn matrix(&mut self, sizes: (usize, usize), groups: usize, bias: bool) -> Result<Conv> {
        self.conv(sizes, (1, 1), groups, bias)
    }

    fn finish(&self) -> Result<()> {
        match self.0.len() {
            0 => Ok(()),
            n => malformed(format!("{n} weights too many")),
        }
    }
}

fn activation(v: &Value) -> Result<Activation> {
    let name = v.as_str().or_else(|| v.get("type")?.as_str());
    let number = |key: &str, default: f32| {
        get(v, key)
            .and_then(Value::as_f64)
            .map_or(default, |v| v as f32)
    };
    Ok(match name {
        Some("Tanh") => Activation::Tanh,
        Some("Fasttanh") => Activation::FastTanh,
        Some("Hardtanh") => Activation::HardTanh,
        Some("ReLU") => Activation::Relu(0.0),
        Some("PReLU") if get(v, "negative_slopes").is_some() => {
            return unsupported("a PReLU with a slope for each channel");
        }
        Some("LeakyReLU" | "PReLU") => Activation::Relu(number("negative_slope", 0.01)),
        Some("Sigmoid") => Activation::Sigmoid,
        Some("SiLU") => Activation::Silu,
        Some("Hardswish") => Activation::HardSwish,
        Some("LeakyHardtanh" | "LeakyHardTanh") => Activation::LeakyHardTanh {
            low: number("min_val", -1.0),
            high: number("max_val", 1.0),
            low_slope: number("min_slope", 0.01),
            high_slope: number("max_slope", 0.01),
        },
        Some("Softsign") => Activation::SoftSign,
        _ => return unsupported(format!("the activation {v}")),
    })
}

/// A setting that's one for all layers or a list with one each.
fn per_layer(v: Option<&Value>, layer: usize, count: usize) -> Result<Option<&Value>> {
    match v.and_then(Value::as_array) {
        Some(list) if list.len() == count => Ok(list.get(layer).filter(|v| !v.is_null())),
        Some(_) => malformed("a list isn't as long as there are layers"),
        None => Ok(v),
    }
}

fn stack(c: &Value, before: Option<&Stack>, w: &mut Weights) -> Result<Stack> {
    for film in [
        "conv_pre_film",
        "conv_post_film",
        "input_mixin_pre_film",
        "input_mixin_post_film",
        "activation_pre_film",
        "activation_post_film",
        "layer1x1_post_film",
        "head1x1_post_film",
    ] {
        let on = |v: &Value| match v.as_bool() {
            Some(on) => on,
            None => v.get("active").and_then(Value::as_bool).unwrap_or(true),
        };
        if get(c, film).is_some_and(on) {
            return unsupported("it uses FiLM");
        }
    }
    if size(c, "condition_size")? != 1 {
        return unsupported("its condition has several channels");
    }
    let channels = size(c, "channels")?;
    let width = size_or(c, "bottleneck", channels)?;
    let input = size(c, "input_size")?;
    if input != before.map_or(1, |b| b.widen.outputs) {
        return malformed("its layers don't fit together");
    }
    let dilations = frames(c, "dilations")?;
    let count = dilations.len();
    let kernels = match get(c, "kernel_size") {
        Some(k) => vec![whole(k, "kernel_size", MOST_FRAMES)?; count],
        None => frames(c, "kernel_sizes")?,
    };
    if kernels.len() != count || count == 0 {
        return malformed("its layers have no lengths");
    }
    let groups = size_or(c, "groups_input", 1)?;
    let input_groups = size_or(c, "groups_input_mixin", 1)?;
    let onward = get(c, "layer1x1");
    let extra = get(c, "head1x1").filter(|v| yes(v, "active"));
    let sum = match extra {
        Some(e) => size(e, "out_channels")?,
        None => width,
    };
    let widen = w.matrix((input, channels), 1, false)?;
    let mut layers = Vec::new();
    for (i, (&dilation, &taps)) in dilations.iter().zip(&kernels).enumerate() {
        let each = |key| per_layer(get(c, key), i, count);
        let second = || match each("secondary_activation")? {
            Some(a) => activation(a),
            None => Ok(Activation::Sigmoid),
        };
        let gate = match each("gating_mode")?.map(Value::as_str) {
            None if yes(c, "gated") => Gate::Multiply(second()?),
            None | Some(Some("none")) => Gate::None,
            Some(Some("gated")) => Gate::Multiply(second()?),
            Some(Some("blended")) => Gate::Blend(second()?),
            Some(_) => return unsupported("an unknown kind of gate"),
        };
        let outputs = if gate == Gate::None { width } else { 2 * width };
        let Some(curve) = each("activation")? else {
            return malformed("it doesn't say its activation");
        };
        layers.push(Layer {
            activation: activation(curve)?,
            gate,
            conv: w.conv((channels, outputs), (taps, dilation), groups, true)?,
            input: w.matrix((1, outputs), input_groups, false)?,
            onward: match onward {
                Some(o) if !yes(o, "active") => None,
                Some(o) => Some(w.matrix((width, channels), size_or(o, "groups", 1)?, true)?),
                None => Some(w.matrix((width, channels), 1, true)?),
            },
            head: match extra {
                Some(e) => Some(w.matrix((width, sum), size_or(e, "groups", 1)?, true)?),
                None => None,
            },
        });
    }
    let (outputs, taps, dilation, bias) = match get(c, "head") {
        Some(h) => (
            size(h, "out_channels")?,
            size(h, "kernel_size")?,
            size_or(h, "head_dilation", 1)?,
            yes(h, "bias"),
        ),
        None => (size(c, "head_size")?, 1, 1, yes(c, "head_bias")),
    };
    if before.is_some_and(|b| b.head.outputs != sum) {
        return malformed("its layers don't fit together");
    }
    let head = w.conv((sum, outputs), (taps, dilation), 1, bias)?;
    Ok(Stack {
        widen,
        layers,
        head,
    })
}

fn network(architecture: &str, c: &Value, weights: &[Value]) -> Result<Network> {
    let mut w = Weights(weights);
    for key in ["in_channels", "out_channels"] {
        if size_or(c, key, 1)? != 1 {
            return unsupported("it has several inputs or outputs");
        }
    }
    let network = match architecture {
        "WaveNet" => {
            if get(c, "head").is_some() {
                return unsupported("it has a second network after the first");
            }
            if get(c, "condition_dsp").is_some() {
                return unsupported("it has a second network for its condition");
            }
            let mut stacks: Vec<Stack> = Vec::new();
            for layers in c
                .get("layers")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let stack = stack(layers, stacks.last(), &mut w)?;
                stacks.push(stack);
            }
            if stacks.last().is_none_or(|s| s.head.outputs != 1) {
                return malformed("it has no output");
            }
            Network::WaveNet {
                stacks,
                // the file gives it a second time as a setting, but this is
                // the one that counts
                gain: w.next()?,
            }
        }
        "LSTM" => {
            let hidden = size(c, "hidden_size")?;
            if size(c, "input_size")? != 1 {
                return unsupported("it has several inputs or outputs");
            }
            let (mut layers, mut start) = (Vec::new(), Vec::new());
            for i in 0..size(c, "num_layers")? {
                let inputs = if i == 0 { 1 } else { hidden };
                layers.push(w.matrix((inputs + hidden, 4 * hidden), 1, true)?);
                start.push((w.list(hidden)?, w.list(hidden)?));
            }
            Network::Lstm {
                layers,
                start,
                head: w.matrix((hidden, 1), 1, true)?,
            }
        }
        "ConvNet" => {
            let channels = size(c, "channels")?;
            let groups = size_or(c, "groups", 1)?;
            let normal = yes(c, "batchnorm");
            let Some(curve) = get(c, "activation") else {
                return malformed("it doesn't say its activation");
            };
            let curve = activation(curve)?;
            let mut layers = Vec::new();
            for (i, dilation) in frames(c, "dilations")?.into_iter().enumerate() {
                let inputs = if i == 0 { 1 } else { channels };
                let mut conv = w.conv((inputs, channels), (2, dilation), groups, !normal)?;
                if normal {
                    normalize(&mut conv, &mut w)?;
                }
                layers.push((conv, curve));
            }
            if layers.is_empty() {
                return malformed("it has no layers");
            }
            Network::ConvNet {
                layers,
                head: w.matrix((channels, 1), 1, true)?,
            }
        }
        "Linear" => {
            let Some(length) = get(c, "receptive_field") else {
                return malformed("it doesn't say its receptive_field");
            };
            let taps = whole(length, "receptive_field", MOST_FRAMES)?;
            let mut conv = w.conv((1, 1), (taps, 1), 1, yes(c, "bias"))?;
            // here the first is for the present
            conv.lags.reverse();
            Network::Linear(conv)
        }
        other => return unsupported(format!("the kind \"{other}\"")),
    };
    w.finish()?;
    Ok(network)
}

/// Works the statistics a layer's outputs were trained with into its weights.
fn normalize(conv: &mut Conv, w: &mut Weights) -> Result<()> {
    let n = conv.outputs;
    let mean = w.list(n)?;
    let variance = w.list(n)?;
    let scale = w.list(n)?;
    let offset = w.list(n)?;
    let least = w.next()?;
    let scale: Vec<f32> = scale
        .iter()
        .zip(&variance)
        .map(|(s, v)| s / (v + least).sqrt())
        .collect();
    for column in conv.weights.chunks_exact_mut(n) {
        column.iter_mut().zip(&scale).for_each(|(w, s)| *w *= s);
    }
    conv.bias = (0..n).map(|i| offset[i] - scale[i] * mean[i]).collect();
    Ok(())
}

/// Reads the whole file. `wanted` is which size, if it has several.
pub(crate) fn model(text: &str, wanted: f32) -> Result<(ModelInfo, Network)> {
    let file: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return malformed(e.to_string()),
    };
    let mut chosen = &file;
    let mut version = check(chosen)?;
    if version.1 == "SlimmableContainer" {
        let sizes = chosen["config"]["submodels"].as_array();
        let Some(sizes) = sizes.filter(|s| !s.is_empty()) else {
            return malformed("it has no models in it");
        };
        // smallest first
        let fits = |s: &&Value| s["max_value"].as_f64().is_some_and(|m| m as f32 >= wanted);
        let Some(size) = sizes.iter().find(fits).or(sizes.last()) else {
            return malformed("it has no models in it");
        };
        chosen = &size["model"];
        version = check(chosen)?;
    }
    let Some(weights) = chosen["weights"].as_array() else {
        return malformed("weights are missing");
    };
    let network = network(version.1, &chosen["config"], weights)?;

    // what the part doesn't say, the whole may
    let of = |key: &str| {
        [chosen, &file]
            .into_iter()
            .find_map(|m| get(m.get("metadata")?, key))
    };
    let words = |key| of(key).and_then(Value::as_str).map(str::to_string);
    let number = |key| of(key).and_then(Value::as_f64).map(|v| v as f32);
    let rate = [chosen, &file]
        .into_iter()
        .find_map(|m| m.get("sample_rate")?.as_f64());
    let info = ModelInfo {
        name: words("name"),
        modeled_by: words("modeled_by"),
        gear_make: words("gear_make"),
        gear_model: words("gear_model"),
        loudness_db: number("loudness"),
        input_level_dbu: number("input_level_dbu"),
        output_level_dbu: number("output_level_dbu"),
        sample_rate: rate
            .filter(|r| (1000.0..1e6).contains(r))
            .unwrap_or(48_000.0),
    };
    Ok((info, network))
}

/// The version, if it's one this can read, and the architecture.
fn check(model: &Value) -> Result<((u32, u32), &str)> {
    let (Some(version), Some(architecture)) =
        (model["version"].as_str(), model["architecture"].as_str())
    else {
        return malformed("it isn't a .nam file");
    };
    let mut parts = version.split('.').map(|p| p.parse::<u32>().ok());
    let (Some(Some(major)), Some(Some(minor))) = (parts.next(), parts.next()) else {
        return malformed(format!("its version is {version}"));
    };
    if (major, minor) < (0, 5) {
        return unsupported(format!("its format, {version}, is too old"));
    }
    if (major, minor) > (0, 7) {
        return unsupported(format!("its format, {version}, is too new"));
    }
    Ok(((major, minor), architecture))
}
