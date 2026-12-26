//! The networks. Sound is worked on in blocks: every layer handles a block
//! before the next begins. A block's values lie frame by frame, each frame's
//! channels side by side.

use crate::activation::{Activation, sigmoid, tanh};

/// Most frames in a block.
pub(crate) const BLOCK: usize = 64;

/// A filter from some channels to others: for each of a few moments in the
/// past, a matrix.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Conv {
    pub inputs: usize,
    pub outputs: usize,
    /// How far back each matrix looks, in frames.
    pub lags: Vec<usize>,
    /// By lag, input, then output.
    pub weights: Vec<f32>,
    /// By output, or none.
    pub bias: Vec<f32>,
}

impl Conv {
    fn reach(&self) -> usize {
        self.lags.iter().copied().max().unwrap_or(0)
    }

    /// Adds its outputs to `out`. `x(lag)` gives the inputs that long ago, a
    /// block of them.
    fn add<'a>(&self, x: impl Fn(usize) -> &'a [f32], out: &mut [f32]) {
        let size = self.inputs * self.outputs;
        for (&lag, weights) in self.lags.iter().zip(self.weights.chunks_exact(size)) {
            let x = x(lag);
            // the sizes models come in get loops of their own
            match (self.inputs, self.outputs) {
                (1, 1) => multiply::<1, 1>(weights, x, out),
                (3, 3) => multiply::<3, 3>(weights, x, out),
                (4, 4) => multiply::<4, 4>(weights, x, out),
                (6, 6) => multiply::<6, 6>(weights, x, out),
                (8, 8) => multiply::<8, 8>(weights, x, out),
                (12, 12) => multiply::<12, 12>(weights, x, out),
                (16, 16) => multiply::<16, 16>(weights, x, out),
                (16, 8) => multiply::<16, 8>(weights, x, out),
                (inputs, outputs) => {
                    for (x, out) in x.chunks_exact(inputs).zip(out.chunks_exact_mut(outputs)) {
                        for (x, column) in x.iter().zip(weights.chunks_exact(outputs)) {
                            for (o, w) in out.iter_mut().zip(column) {
                                *o += w * x;
                            }
                        }
                    }
                }
            }
        }
        if !self.bias.is_empty() {
            for out in out.chunks_exact_mut(self.outputs) {
                for (o, b) in out.iter_mut().zip(&self.bias) {
                    *o += b;
                }
            }
        }
    }
}

fn multiply<const I: usize, const O: usize>(weights: &[f32], x: &[f32], out: &mut [f32]) {
    let (columns, _) = weights.as_chunks::<O>();
    let Some(columns) = columns.first_chunk::<I>() else {
        return;
    };
    let (x, out) = (x.as_chunks::<I>().0, out.as_chunks_mut::<O>().0);
    for (x, out) in x.iter().zip(out) {
        let mut sum = *out;
        for (x, column) in x.iter().zip(columns) {
            for (s, w) in sum.iter_mut().zip(column) {
                *s += w * x;
            }
        }
        *out = sum;
    }
}

/// The last frames of a signal, as far back as a [`Conv`] looks.
#[derive(Debug)]
pub(crate) struct Past {
    /// A ring, with a copy of its first block after its end so that every
    /// block in it is in one piece.
    frames: Vec<f32>,
    channels: usize,
    size: usize,
    /// Where the latest block starts, and how long it is.
    at: usize,
    count: usize,
}

impl Clone for Past {
    fn clone(&self) -> Self {
        Self {
            frames: self.frames.clone(),
            ..*self
        }
    }

    /// Doesn't allocate for one as long.
    fn clone_from(&mut self, other: &Self) {
        self.frames.clone_from(&other.frames);
        (self.channels, self.size) = (other.channels, other.size);
        (self.at, self.count) = (other.at, other.count);
    }
}

impl Past {
    fn new(channels: usize, reach: usize) -> Self {
        let size = (reach + 2 * BLOCK).next_power_of_two();
        Self {
            frames: vec![0.0; (size + BLOCK) * channels],
            channels,
            size,
            at: 0,
            count: 0,
        }
    }

    fn write(&mut self, block: &[f32]) {
        let n = self.channels;
        self.at = (self.at + self.count) % self.size;
        self.count = block.len() / n;
        let end = self.at + self.count;
        self.frames[self.at * n..end * n].copy_from_slice(block);
        if end > self.size {
            self.frames.copy_within(self.size * n..end * n, 0);
        }
        if self.at < BLOCK {
            let end = end.min(BLOCK);
            self.frames
                .copy_within(self.at * n..end * n, (self.size + self.at) * n);
        }
    }

    /// The latest block, `lag` frames earlier.
    fn read(&self, lag: usize) -> &[f32] {
        let start = (self.at + self.size - lag) % self.size;
        &self.frames[start * self.channels..(start + self.count) * self.channels]
    }
}

/// What a layer does with the second half of its channels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Gate {
    None,
    /// Multiplies the first by them.
    Multiply(Activation),
    /// Mixes the first with what they were before the curve.
    Blend(Activation),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Layer {
    pub conv: Conv,
    /// Adds the network's own input.
    pub input: Conv,
    pub activation: Activation,
    pub gate: Gate,
    /// Onto the signal passed on; without one, it's passed on as it came.
    pub onward: Option<Conv>,
    /// Onto the output; without one, as it is.
    pub head: Option<Conv>,
}

/// Layers with the same number of channels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Stack {
    pub widen: Conv,
    pub layers: Vec<Layer>,
    pub head: Conv,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Network {
    WaveNet {
        stacks: Vec<Stack>,
        gain: f32,
    },
    Lstm {
        /// Each from its inputs and its own last outputs to four times as many
        /// channels.
        layers: Vec<Conv>,
        /// Outputs and memory of each to start with.
        start: Vec<(Vec<f32>, Vec<f32>)>,
        head: Conv,
    },
    ConvNet {
        layers: Vec<(Conv, Activation)>,
        head: Conv,
    },
    Linear(Conv),
}

/// What a network remembers, and its working space.
#[derive(Debug)]
pub(crate) struct State {
    /// By layer; for a WaveNet, each stack's head after its layers.
    pasts: Vec<Past>,
    /// An LSTM's outputs and memory, by layer.
    cells: Vec<(Vec<f32>, Vec<f32>)>,
    signal: Vec<f32>,
    next: Vec<f32>,
    inner: Vec<f32>,
    before: Vec<f32>,
    sum: Vec<f32>,
}

impl Clone for State {
    fn clone(&self) -> Self {
        Self {
            pasts: self.pasts.clone(),
            cells: self.cells.clone(),
            signal: self.signal.clone(),
            next: self.next.clone(),
            inner: self.inner.clone(),
            before: self.before.clone(),
            sum: self.sum.clone(),
        }
    }

    /// Doesn't allocate for the same network's: only what's remembered is
    /// copied.
    fn clone_from(&mut self, other: &Self) {
        self.pasts.clone_from(&other.pasts);
        for (mine, theirs) in self.cells.iter_mut().zip(&other.cells) {
            mine.0.clone_from(&theirs.0);
            mine.1.clone_from(&theirs.1);
        }
    }
}

impl Network {
    pub(crate) fn state(&self) -> State {
        let past = |c: &Conv| Past::new(c.inputs, c.reach());
        // the most channels anywhere
        let widest = |convs: &mut dyn Iterator<Item = &Conv>| {
            convs.map(|c| c.inputs.max(c.outputs)).max().unwrap_or(1)
        };
        let (pasts, cells, channels) = match self {
            Self::WaveNet { stacks, .. } => {
                let mut pasts = Vec::new();
                let mut channels = 1;
                for s in stacks {
                    pasts.extend(s.layers.iter().map(|l| past(&l.conv)));
                    pasts.push(past(&s.head));
                    let of_layer = |l| {
                        let Layer {
                            conv, head, onward, ..
                        }: &Layer = l;
                        widest(
                            &mut [Some(conv), head.as_ref(), onward.as_ref()]
                                .into_iter()
                                .flatten(),
                        )
                    };
                    channels = channels
                        .max(widest(&mut [&s.widen, &s.head].into_iter()))
                        .max(s.layers.iter().map(of_layer).max().unwrap_or(1));
                }
                (pasts, Vec::new(), channels)
            }
            Self::Lstm {
                layers,
                start,
                head,
            } => {
                let channels = widest(&mut layers.iter().chain([head]));
                (Vec::new(), start.clone(), channels)
            }
            Self::ConvNet { layers, head } => {
                let convs = || layers.iter().map(|l| &l.0);
                let channels = widest(&mut convs().chain([head]));
                (convs().map(past).collect(), Vec::new(), channels)
            }
            Self::Linear(conv) => (vec![past(conv)], Vec::new(), 1),
        };
        let space = || vec![0.0; BLOCK * channels];
        State {
            pasts,
            cells,
            signal: space(),
            next: space(),
            inner: space(),
            before: space(),
            sum: space(),
        }
    }

    /// Samples it takes for the past to be forgotten, or so it seems.
    pub(crate) fn memory(&self, sample_rate: f64) -> usize {
        match self {
            Self::WaveNet { stacks, .. } => stacks
                .iter()
                .map(|s| s.head.reach() + s.layers.iter().map(|l| l.conv.reach()).sum::<usize>())
                .sum(),
            // no end to it, in theory
            Self::Lstm { .. } => (sample_rate / 2.0) as usize,
            Self::ConvNet { layers, .. } => layers.iter().map(|l| l.0.reach()).sum(),
            Self::Linear(conv) => conv.reach(),
        }
    }

    /// At most [`BLOCK`] samples, in place.
    pub(crate) fn process(&self, state: &mut State, audio: &mut [f32]) {
        match self {
            Self::WaveNet { stacks, gain } => wave_net(stacks, *gain, state, audio),
            Self::Lstm { layers, head, .. } => {
                for x in audio {
                    *x = lstm(layers, head, state, *x);
                }
            }
            Self::ConvNet { layers, head } => {
                let n = audio.len();
                state.signal[..n].copy_from_slice(audio);
                for ((conv, activation), past) in layers.iter().zip(&mut state.pasts) {
                    past.write(&state.signal[..n * conv.inputs]);
                    let out = &mut state.next[..n * conv.outputs];
                    out.fill(0.0);
                    conv.add(|lag| past.read(lag), out);
                    activation.apply(out);
                    std::mem::swap(&mut state.signal, &mut state.next);
                }
                audio.fill(0.0);
                head.add(|_| &state.signal[..n * head.inputs], audio);
            }
            Self::Linear(conv) => {
                let past = &mut state.pasts[0];
                past.write(audio);
                audio.fill(0.0);
                conv.add(|lag| past.read(lag), audio);
            }
        }
    }
}

fn wave_net(stacks: &[Stack], gain: f32, state: &mut State, audio: &mut [f32]) {
    let n = audio.len();
    let mut pasts = state.pasts.iter_mut();
    for (i, stack) in stacks.iter().enumerate() {
        // what the layers pass along
        state.next[..n * stack.widen.outputs].fill(0.0);
        let from: &[f32] = if i == 0 { audio } else { &state.signal };
        stack.widen.add(
            |_| &from[..n * stack.widen.inputs],
            &mut state.next[..n * stack.widen.outputs],
        );
        std::mem::swap(&mut state.signal, &mut state.next);
        let signal = &mut state.signal[..n * stack.widen.outputs];
        // what they add up to: starts as the output of the stack before
        let sum = &mut state.sum[..n * stack.head.inputs];
        if i == 0 {
            sum.fill(0.0);
        }

        for (layer, past) in stack.layers.iter().zip(&mut pasts) {
            past.write(signal);
            let width = layer.conv.outputs;
            let inner = &mut state.inner[..n * width];
            inner.fill(0.0);
            layer.conv.add(|lag| past.read(lag), inner);
            layer.input.add(|_| audio, inner);
            let inner = match layer.gate {
                Gate::None => {
                    layer.activation.apply(inner);
                    inner
                }
                Gate::Multiply(gate) | Gate::Blend(gate) => {
                    // the halves apart, each frame's first channels in front
                    let half = width / 2;
                    let gates = &mut state.before[..n * half];
                    for f in 0..n {
                        let (keep, second) = (f * half, f * width + half);
                        gates[keep..keep + half].copy_from_slice(&inner[second..second + half]);
                        inner.copy_within(f * width..f * width + half, keep);
                    }
                    let inner = &mut inner[..n * half];
                    gate.apply(gates);
                    if matches!(layer.gate, Gate::Multiply(_)) {
                        layer.activation.apply(inner);
                        inner.iter_mut().zip(gates).for_each(|(x, g)| *x *= *g);
                    } else {
                        let bent = &mut state.next[..n * half];
                        bent.copy_from_slice(inner);
                        layer.activation.apply(bent);
                        for ((x, bent), g) in inner.iter_mut().zip(bent).zip(gates) {
                            *x += *g * (*bent - *x);
                        }
                    }
                    inner
                }
            };
            match &layer.head {
                Some(head) => head.add(|_| inner, sum),
                None => sum.iter_mut().zip(&*inner).for_each(|(s, x)| *s += x),
            }
            if let Some(onward) = &layer.onward {
                onward.add(|_| inner, signal);
            }
        }

        let Some(past) = pasts.next() else {
            return;
        };
        past.write(sum);
        let out = &mut state.sum[..n * stack.head.outputs];
        out.fill(0.0);
        stack.head.add(|lag| past.read(lag), out);
    }
    for (x, sum) in audio.iter_mut().zip(&state.sum) {
        *x = sum * gain;
    }
}

fn lstm(layers: &[Conv], head: &Conv, state: &mut State, x: f32) -> f32 {
    state.signal[0] = x;
    let mut inputs = 1;
    for (layer, (out, memory)) in layers.iter().zip(&mut state.cells) {
        let size = out.len();
        let both = &mut state.signal[..inputs + size];
        both[inputs..].copy_from_slice(out);
        let gates = &mut state.inner[..4 * size];
        gates.fill(0.0);
        layer.add(|_| both, gates);
        let (write, rest) = gates.split_at(size);
        let (keep, rest) = rest.split_at(size);
        let (new, show) = rest.split_at(size);
        for i in 0..size {
            memory[i] = sigmoid(keep[i]) * memory[i] + sigmoid(write[i]) * tanh(new[i]);
            out[i] = sigmoid(show[i]) * tanh(memory[i]);
        }
        state.signal[..size].copy_from_slice(out);
        inputs = size;
    }
    let mut y = [0.0];
    head.add(|_| &state.signal[..inputs], &mut y);
    y[0]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_past_is_what_was_written() {
        for reach in [0, 5, 100, 1000] {
            let mut past = Past::new(2, reach);
            let mut written = vec![0.0; 2 * 2000];
            let mut value = 0.0;
            for step in 0..300 {
                let count = 1 + step * 7 % BLOCK;
                let block: Vec<f32> = (0..2 * count)
                    .map(|_| {
                        value += 1.0;
                        value
                    })
                    .collect();
                past.write(&block);
                written.extend(&block);
                for lag in [0, reach / 2, reach] {
                    let end = written.len() - 2 * lag;
                    assert_eq!(past.read(lag), &written[end - 2 * count..end]);
                }
            }
        }
    }
}
