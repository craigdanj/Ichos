//! A graph of plugins: chains, splits, mixes and sends, with latency
//! compensation.
//!
//! ```no_run
//! use ichos_host::graph::{Graph, Port};
//! use ichos_host::{load, scan};
//!
//! let found = scan();
//! let mut graph = Graph::new(2, 2);
//! let synth = graph.add(load(&found[0]).unwrap());
//! let reverb = graph.add(load(&found[1]).unwrap());
//! graph.connect_events(Graph::INPUT, synth).unwrap();
//! graph.connect_all(synth, reverb).unwrap();
//! graph.connect_all(reverb, Graph::OUTPUT).unwrap();
//! graph.activate(48_000.0, 512).unwrap();
//! // on the audio thread, each block:
//! // graph.process(&inputs, &mut outputs, &events, transport)
//! ```
//!
//! Every node is a [`Processor`]: a loaded plugin, another [`Graph`], or
//! anything of your own. [`Graph::INPUT`] and [`Graph::OUTPUT`] are the
//! graph's own audio and events. Audio connections join one output channel
//! to one input channel; several into the same channel are summed. Event
//! connections merge notes and MIDI in time order.
//!
//! # Latency
//!
//! Paths of different latency are delayed to line up, audio and events
//! alike, so a dry signal mixed with a look-ahead compressor's output stays
//! in time. [`Graph::latency`] is the latency of the whole graph, to report
//! to your host. Plugins' latencies are read in [`Graph::activate`];
//! call [`Graph::update_latency`] when one reports a change.
//!
//! # Threads
//!
//! Build and change the graph on the main thread. [`Graph::process`]
//! doesn't allocate or lock; changing the graph while it's active does, so
//! do that while the audio thread isn't processing it.

use crate::{HostError, HostedPlugin, ProcessBuffers, err};
use ichos_core::{Event, MAX_CHANNELS, Transport};

/// Anything that can sit in a [`Graph`].
pub trait Processor: Send {
    /// `(main inputs, sidechain inputs, main outputs)` channel counts.
    fn channels(&self) -> (usize, usize, usize);
    /// Samples of delay the processor adds.
    fn latency(&self) -> u32 {
        0
    }
    fn activate(&mut self, sample_rate: f64, max_frames: usize) -> Result<(), HostError>;
    fn deactivate(&mut self) {}
    /// Processes one block; see [`HostedPlugin::process`].
    fn process(
        &mut self,
        buffers: ProcessBuffers<'_, '_>,
        events: &[Event],
        transport: Transport,
    ) -> Result<(), HostError>;
    /// Events sent during the last [`Processor::process`].
    fn output_events(&self) -> &[Event] {
        &[]
    }
    /// The plugin, for a node that is one: its parameters, state and editor.
    fn as_plugin(&mut self) -> Option<&mut dyn HostedPlugin> {
        None
    }
}

impl Processor for Box<dyn HostedPlugin> {
    fn channels(&self) -> (usize, usize, usize) {
        HostedPlugin::channels(&**self)
    }
    fn latency(&self) -> u32 {
        HostedPlugin::latency(&**self)
    }
    fn activate(&mut self, sample_rate: f64, max_frames: usize) -> Result<(), HostError> {
        HostedPlugin::activate(&mut **self, sample_rate, max_frames)
    }
    fn deactivate(&mut self) {
        HostedPlugin::deactivate(&mut **self);
    }
    fn process(
        &mut self,
        buffers: ProcessBuffers<'_, '_>,
        events: &[Event],
        transport: Transport,
    ) -> Result<(), HostError> {
        HostedPlugin::process(&mut **self, buffers, events, transport)
    }
    fn output_events(&self) -> &[Event] {
        HostedPlugin::output_events(&**self)
    }
    fn as_plugin(&mut self) -> Option<&mut dyn HostedPlugin> {
        Some(&mut **self)
    }
}

/// A node in a [`Graph`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(u32);

/// Which input of a node an audio connection feeds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Port {
    /// A main input channel.
    Main(usize),
    /// A sidechain input channel.
    Sidechain(usize),
}

/// The most events a node passes on in one block; more are dropped rather
/// than allocate on the audio thread.
const EVENT_CAPACITY: usize = 4096;

enum Body {
    Input,
    Output,
    Proc(Box<dyn Processor>),
    /// Removed: the slot stays so other ids keep their meaning.
    Empty,
}

struct Node {
    body: Body,
    channels: (usize, usize, usize),
    inputs: Vec<Vec<f32>>,
    sidechain: Vec<Vec<f32>>,
    outputs: Vec<Vec<f32>>,
    events_in: Vec<Event>,
    events_out: Vec<Event>,
    /// Latency from the graph's input to this node's inputs, and outputs.
    in_latency: u32,
    out_latency: u32,
}

impl Node {
    fn new(body: Body, channels: (usize, usize, usize)) -> Self {
        Self {
            body,
            channels,
            inputs: Vec::new(),
            sidechain: Vec::new(),
            outputs: Vec::new(),
            events_in: Vec::new(),
            events_out: Vec::new(),
            in_latency: 0,
            out_latency: 0,
        }
    }

    fn alive(&self) -> bool {
        !matches!(self.body, Body::Empty)
    }

    fn own_latency(&self) -> u32 {
        match &self.body {
            Body::Proc(p) => p.latency(),
            _ => 0,
        }
    }
}

/// A fixed delay, for latency compensation.
#[derive(Default)]
struct Delay {
    ring: Vec<f32>,
    pos: usize,
}

impl Delay {
    fn set(&mut self, samples: u32) {
        if self.ring.len() != samples as usize {
            self.ring = vec![0.0; samples as usize];
            self.pos = 0;
        }
    }

    /// Adds `input`, delayed, into `out`.
    fn mix(&mut self, input: &[f32], out: &mut [f32]) {
        if self.ring.is_empty() {
            for (o, i) in out.iter_mut().zip(input) {
                *o += i;
            }
            return;
        }
        let n = self.ring.len();
        for (o, &i) in out.iter_mut().zip(input) {
            *o += self.ring[self.pos];
            self.ring[self.pos] = i;
            self.pos = (self.pos + 1) % n;
        }
    }
}

struct AudioEdge {
    from: NodeId,
    channel: usize,
    to: NodeId,
    port: Port,
    delay: Delay,
}

struct EventEdge {
    from: NodeId,
    to: NodeId,
    delay: u32,
    /// Delayed events not yet due, timed from the start of the next block.
    waiting: Vec<Event>,
}

/// Plugins and other [`Processor`]s, connected.
pub struct Graph {
    nodes: Vec<Node>,
    audio: Vec<AudioEdge>,
    events: Vec<EventEdge>,
    /// Nodes in processing order.
    order: Vec<NodeId>,
    /// Per node, the audio and event edges into it.
    incoming: Vec<(Vec<usize>, Vec<usize>)>,
    active: Option<(f64, usize)>,
    latency: u32,
}

impl std::fmt::Debug for Graph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Graph")
            .field("nodes", &self.nodes.iter().filter(|n| n.alive()).count())
            .field("audio_connections", &self.audio.len())
            .field("event_connections", &self.events.len())
            .field("latency", &self.latency)
            .finish_non_exhaustive()
    }
}

impl Graph {
    /// The graph's input: its outputs are the audio and events passed to
    /// [`Graph::process`].
    pub const INPUT: NodeId = NodeId(0);
    /// The graph's output: what reaches its inputs is the graph's output.
    pub const OUTPUT: NodeId = NodeId(1);

    /// An empty graph with `inputs` audio channels in and `outputs` out.
    pub fn new(inputs: usize, outputs: usize) -> Self {
        let mut graph = Self {
            nodes: vec![
                Node::new(Body::Input, (0, 0, inputs.min(MAX_CHANNELS))),
                Node::new(Body::Output, (outputs.min(MAX_CHANNELS), 0, 0)),
            ],
            audio: Vec::new(),
            events: Vec::new(),
            order: Vec::new(),
            incoming: Vec::new(),
            active: None,
            latency: 0,
        };
        graph.plan();
        graph
    }

    /// Adds a node. If the graph is active, the node is activated too.
    pub fn add(&mut self, processor: impl Processor + 'static) -> NodeId {
        let mut processor: Box<dyn Processor> = Box::new(processor);
        let (i, s, o) = processor.channels();
        let channels = (
            i.min(MAX_CHANNELS),
            s.min(MAX_CHANNELS),
            o.min(MAX_CHANNELS),
        );
        if let Some((rate, frames)) = self.active
            && let Err(e) = processor.activate(rate, frames)
        {
            log::warn!("couldn't activate a node added to an active graph: {e}");
        }
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(Node::new(Body::Proc(processor), channels));
        self.plan();
        id
    }

    /// Takes a node out, with its connections, and returns it (deactivated).
    pub fn remove(&mut self, node: NodeId) -> Option<Box<dyn Processor>> {
        if node == Self::INPUT || node == Self::OUTPUT {
            return None;
        }
        let slot = self.nodes.get_mut(node.0 as usize)?;
        let Body::Proc(mut p) = std::mem::replace(&mut slot.body, Body::Empty) else {
            return None;
        };
        if self.active.is_some() {
            p.deactivate();
        }
        self.audio.retain(|e| e.from != node && e.to != node);
        self.events.retain(|e| e.from != node && e.to != node);
        self.plan();
        Some(p)
    }

    /// The node's processor.
    pub fn get_mut(&mut self, node: NodeId) -> Option<&mut dyn Processor> {
        match &mut self.nodes.get_mut(node.0 as usize)?.body {
            Body::Proc(p) => Some(&mut **p),
            _ => None,
        }
    }

    /// The node's plugin, if it's a loaded plugin: for its parameters,
    /// state and editor.
    pub fn plugin_mut(&mut self, node: NodeId) -> Option<&mut dyn HostedPlugin> {
        self.get_mut(node)?.as_plugin()
    }

    /// Connects output `channel` of `from` to `port` of `to`.
    pub fn connect(
        &mut self,
        from: NodeId,
        channel: usize,
        to: NodeId,
        port: Port,
    ) -> Result<(), HostError> {
        let (src, dst) = (self.node(from)?, self.node(to)?);
        if channel >= src.channels.2 {
            return Err(err(format!("{from:?} has no output channel {channel}")));
        }
        let fits = match port {
            Port::Main(c) => c < dst.channels.0,
            Port::Sidechain(c) => c < dst.channels.1,
        };
        if !fits {
            return Err(err(format!("{to:?} has no input {port:?}")));
        }
        if self
            .audio
            .iter()
            .any(|e| e.from == from && e.channel == channel && e.to == to && e.port == port)
        {
            return Ok(());
        }
        self.check_acyclic(from, to)?;
        self.audio.push(AudioEdge {
            from,
            channel,
            to,
            port,
            delay: Delay::default(),
        });
        self.plan();
        Ok(())
    }

    /// Connects each main output channel of `from` to the same main input
    /// channel of `to`, as far as both have channels.
    pub fn connect_all(&mut self, from: NodeId, to: NodeId) -> Result<(), HostError> {
        let n = self.node(from)?.channels.2.min(self.node(to)?.channels.0);
        if n == 0 {
            return Err(err(format!("no channels to connect {from:?} to {to:?}")));
        }
        for c in 0..n {
            self.connect(from, c, to, Port::Main(c))?;
        }
        Ok(())
    }

    /// Sends `from`'s output events (notes, MIDI) to `to`.
    pub fn connect_events(&mut self, from: NodeId, to: NodeId) -> Result<(), HostError> {
        self.node(from)?;
        self.node(to)?;
        if from == Self::OUTPUT || to == Self::INPUT {
            return Err(err("events flow from the input towards the output"));
        }
        if self.events.iter().any(|e| e.from == from && e.to == to) {
            return Ok(());
        }
        self.check_acyclic(from, to)?;
        self.events.push(EventEdge {
            from,
            to,
            delay: 0,
            waiting: Vec::new(),
        });
        self.plan();
        Ok(())
    }

    /// Removes one audio connection. Returns whether there was one.
    pub fn disconnect(&mut self, from: NodeId, channel: usize, to: NodeId, port: Port) -> bool {
        let before = self.audio.len();
        self.audio
            .retain(|e| !(e.from == from && e.channel == channel && e.to == to && e.port == port));
        let removed = self.audio.len() != before;
        if removed {
            self.plan();
        }
        removed
    }

    /// Removes the event connection from `from` to `to`.
    pub fn disconnect_events(&mut self, from: NodeId, to: NodeId) -> bool {
        let before = self.events.len();
        self.events.retain(|e| !(e.from == from && e.to == to));
        let removed = self.events.len() != before;
        if removed {
            self.plan();
        }
        removed
    }

    /// The audio connections, as `(from, channel, to, port)`.
    pub fn connections(&self) -> impl Iterator<Item = (NodeId, usize, NodeId, Port)> + '_ {
        self.audio.iter().map(|e| (e.from, e.channel, e.to, e.port))
    }

    /// The event connections, as `(from, to)`.
    pub fn event_connections(&self) -> impl Iterator<Item = (NodeId, NodeId)> + '_ {
        self.events.iter().map(|e| (e.from, e.to))
    }

    /// The graph's latency in samples: the longest path to its output.
    pub fn latency(&self) -> u32 {
        self.latency
    }

    /// Reads every node's latency again and re-aligns the paths. Call it
    /// when a plugin reports that its latency changed. Allocates.
    pub fn update_latency(&mut self) {
        self.plan();
    }

    /// Activates every node and readies the buffers.
    pub fn activate(&mut self, sample_rate: f64, max_frames: usize) -> Result<(), HostError> {
        if self.active.is_some() {
            self.deactivate();
        }
        for node in &mut self.nodes {
            if let Body::Proc(p) = &mut node.body {
                p.activate(sample_rate, max_frames)?;
            }
        }
        self.active = Some((sample_rate, max_frames));
        self.plan();
        Ok(())
    }

    pub fn deactivate(&mut self) {
        if self.active.take().is_some() {
            for node in &mut self.nodes {
                if let Body::Proc(p) = &mut node.body {
                    p.deactivate();
                }
            }
        }
    }

    /// Events that reached [`Graph::OUTPUT`] in the last block.
    pub fn output_events(&self) -> &[Event] {
        &self.nodes[Self::OUTPUT.0 as usize].events_in
    }

    /// Runs one block: `inputs` into [`Graph::INPUT`], [`Graph::OUTPUT`]'s
    /// inputs into `outputs`. Channels past the graph's own are ignored or
    /// silent. Doesn't allocate.
    pub fn process(
        &mut self,
        inputs: &[&[f32]],
        outputs: &mut [&mut [f32]],
        events: &[Event],
        transport: Transport,
    ) -> Result<(), HostError> {
        let Some((_, max_frames)) = self.active else {
            return Err(err("the graph isn't active"));
        };
        let frames = outputs
            .iter()
            .map(|o| o.len())
            .chain(inputs.iter().map(|i| i.len()))
            .min()
            .unwrap_or(0);
        if frames > max_frames {
            return Err(err(format!(
                "a block of {frames} frames is bigger than the {max_frames} activated"
            )));
        }
        // the graph's input
        {
            let input = &mut self.nodes[Self::INPUT.0 as usize];
            for (c, out) in input.outputs.iter_mut().enumerate() {
                match inputs.get(c) {
                    Some(src) => out[..frames].copy_from_slice(&src[..frames]),
                    None => out[..frames].fill(0.0),
                }
            }
            input.events_out.clear();
            let n = events.len().min(EVENT_CAPACITY);
            input.events_out.extend_from_slice(&events[..n]);
        }
        let mut result = Ok(());
        for i in 0..self.order.len() {
            let id = self.order[i];
            if id == Self::INPUT {
                continue;
            }
            self.gather(id, frames);
            let node = &mut self.nodes[id.0 as usize];
            match &mut node.body {
                Body::Proc(p) => {
                    let r = run(
                        &mut **p,
                        &node.inputs,
                        &node.sidechain,
                        &mut node.outputs,
                        frames,
                        &node.events_in,
                        transport,
                    );
                    node.events_out.clear();
                    let sent = p.output_events();
                    let n = sent.len().min(EVENT_CAPACITY);
                    node.events_out.extend_from_slice(&sent[..n]);
                    if r.is_err() {
                        for out in &mut node.outputs {
                            out[..frames].fill(0.0);
                        }
                        if result.is_ok() {
                            result = r;
                        }
                    }
                }
                Body::Output => {
                    for (c, out) in outputs.iter_mut().enumerate() {
                        match node.inputs.get(c) {
                            Some(src) => out[..frames].copy_from_slice(&src[..frames]),
                            None => out[..frames].fill(0.0),
                        }
                    }
                }
                Body::Input | Body::Empty => {}
            }
        }
        result
    }

    /// Fills `id`'s inputs and incoming events from the nodes before it.
    fn gather(&mut self, id: NodeId, frames: usize) {
        let index = id.0 as usize;
        let mut inputs = std::mem::take(&mut self.nodes[index].inputs);
        let mut sidechain = std::mem::take(&mut self.nodes[index].sidechain);
        let mut events_in = std::mem::take(&mut self.nodes[index].events_in);
        for buf in inputs.iter_mut().chain(sidechain.iter_mut()) {
            buf[..frames].fill(0.0);
        }
        events_in.clear();
        let (audio_in, event_in) = &self.incoming[index];
        for &e in audio_in {
            let edge = &mut self.audio[e];
            let src = &self.nodes[edge.from.0 as usize].outputs[edge.channel][..frames];
            let dst = match edge.port {
                Port::Main(c) => &mut inputs[c],
                Port::Sidechain(c) => &mut sidechain[c],
            };
            edge.delay.mix(src, &mut dst[..frames]);
        }
        for &e in event_in {
            let edge = &mut self.events[e];
            // what was waiting from earlier blocks first
            let mut k = 0;
            while k < edge.waiting.len() {
                let ev = &mut edge.waiting[k];
                if (ev.time as usize) < frames {
                    if events_in.len() < EVENT_CAPACITY {
                        events_in.push(*ev);
                    }
                    edge.waiting.swap_remove(k);
                } else {
                    ev.time -= frames as u32;
                    k += 1;
                }
            }
            for ev in &self.nodes[edge.from.0 as usize].events_out {
                let mut ev = *ev;
                ev.time += edge.delay;
                if (ev.time as usize) < frames {
                    if events_in.len() < EVENT_CAPACITY {
                        events_in.push(ev);
                    }
                } else if edge.waiting.len() < EVENT_CAPACITY {
                    ev.time -= frames as u32;
                    edge.waiting.push(ev);
                }
            }
        }
        sort_stable(&mut events_in);
        let node = &mut self.nodes[index];
        node.inputs = inputs;
        node.sidechain = sidechain;
        node.events_in = events_in;
    }

    fn node(&self, id: NodeId) -> Result<&Node, HostError> {
        self.nodes
            .get(id.0 as usize)
            .filter(|n| n.alive())
            .ok_or_else(|| err(format!("no node {id:?}")))
    }

    /// Fails if a connection from `from` to `to` would make a loop.
    fn check_acyclic(&self, from: NodeId, to: NodeId) -> Result<(), HostError> {
        if from == to || self.reaches(to, from) {
            return Err(err(format!(
                "connecting {from:?} to {to:?} would make a loop"
            )));
        }
        Ok(())
    }

    /// Whether `target` can be reached from `start`.
    fn reaches(&self, start: NodeId, target: NodeId) -> bool {
        let mut stack = vec![start];
        let mut seen = vec![false; self.nodes.len()];
        while let Some(n) = stack.pop() {
            if n == target {
                return true;
            }
            if std::mem::replace(&mut seen[n.0 as usize], true) {
                continue;
            }
            stack.extend(self.audio.iter().filter(|e| e.from == n).map(|e| e.to));
            stack.extend(self.events.iter().filter(|e| e.from == n).map(|e| e.to));
        }
        false
    }

    /// Works out the processing order, the latencies and the compensating
    /// delays, and sizes the buffers. Allocates.
    fn plan(&mut self) {
        let n = self.nodes.len();
        let mut incoming = vec![(Vec::new(), Vec::new()); n];
        let mut indegree = vec![0usize; n];
        for (i, e) in self.audio.iter().enumerate() {
            incoming[e.to.0 as usize].0.push(i);
            indegree[e.to.0 as usize] += 1;
        }
        for (i, e) in self.events.iter().enumerate() {
            incoming[e.to.0 as usize].1.push(i);
            indegree[e.to.0 as usize] += 1;
        }
        // Kahn's algorithm; connections are checked for loops as they're made
        let mut order = Vec::with_capacity(n);
        let mut ready: Vec<NodeId> = (0..n as u32)
            .rev()
            .map(NodeId)
            .filter(|id| indegree[id.0 as usize] == 0 && self.nodes[id.0 as usize].alive())
            .collect();
        while let Some(id) = ready.pop() {
            order.push(id);
            let mut next: Vec<NodeId> = Vec::new();
            for e in self.audio.iter().filter(|e| e.from == id) {
                next.push(e.to);
            }
            for e in self.events.iter().filter(|e| e.from == id) {
                next.push(e.to);
            }
            for to in next {
                let d = &mut indegree[to.0 as usize];
                *d -= 1;
                if *d == 0 {
                    ready.push(to);
                }
            }
        }
        // latencies along the order
        for &id in &order {
            let i = id.0 as usize;
            let (audio_in, event_in) = &incoming[i];
            let in_latency = audio_in
                .iter()
                .map(|&e| self.nodes[self.audio[e].from.0 as usize].out_latency)
                .chain(
                    event_in
                        .iter()
                        .map(|&e| self.nodes[self.events[e].from.0 as usize].out_latency),
                )
                .max()
                .unwrap_or(0);
            let node = &mut self.nodes[i];
            node.in_latency = in_latency;
            node.out_latency = in_latency + node.own_latency();
        }
        for e in &mut self.audio {
            let wait =
                self.nodes[e.to.0 as usize].in_latency - self.nodes[e.from.0 as usize].out_latency;
            e.delay.set(wait);
        }
        for e in &mut self.events {
            e.delay =
                self.nodes[e.to.0 as usize].in_latency - self.nodes[e.from.0 as usize].out_latency;
            e.waiting
                .reserve(EVENT_CAPACITY.saturating_sub(e.waiting.capacity()));
        }
        self.latency = self.nodes[Self::OUTPUT.0 as usize].in_latency;
        // buffers
        let frames = self.active.map_or(0, |(_, f)| f);
        for node in &mut self.nodes {
            let (i, s, o) = node.channels;
            let size = |bufs: &mut Vec<Vec<f32>>, count: usize| {
                bufs.resize_with(count, Vec::new);
                for b in bufs.iter_mut() {
                    b.resize(frames, 0.0);
                }
            };
            size(&mut node.inputs, i);
            size(&mut node.sidechain, s);
            size(&mut node.outputs, o);
            node.events_in
                .reserve(EVENT_CAPACITY.saturating_sub(node.events_in.capacity()));
            node.events_out
                .reserve(EVENT_CAPACITY.saturating_sub(node.events_out.capacity()));
        }
        self.order = order;
        self.incoming = incoming;
    }
}

impl Drop for Graph {
    fn drop(&mut self) {
        self.deactivate();
    }
}

/// Calls `p` with the node's buffers, without allocating.
fn run(
    p: &mut dyn Processor,
    inputs: &[Vec<f32>],
    sidechain: &[Vec<f32>],
    outputs: &mut [Vec<f32>],
    frames: usize,
    events: &[Event],
    transport: Transport,
) -> Result<(), HostError> {
    let mut ins: [&[f32]; MAX_CHANNELS] = [&[]; MAX_CHANNELS];
    for (slot, buf) in ins.iter_mut().zip(inputs) {
        *slot = &buf[..frames];
    }
    let mut side: [&[f32]; MAX_CHANNELS] = [&[]; MAX_CHANNELS];
    for (slot, buf) in side.iter_mut().zip(sidechain) {
        *slot = &buf[..frames];
    }
    let mut outs: [&mut [f32]; MAX_CHANNELS] = std::array::from_fn(|_| Default::default());
    let n = outputs.len();
    for (slot, buf) in outs.iter_mut().zip(outputs.iter_mut()) {
        *slot = &mut buf[..frames];
    }
    p.process(
        ProcessBuffers {
            frames,
            inputs: &ins[..inputs.len()],
            sidechain: &side[..sidechain.len()],
            outputs: &mut outs[..n],
        },
        events,
        transport,
    )
}

/// Insertion sort by time: stable (a note-off before a note-on at the same
/// time stays first) and without allocating.
fn sort_stable(events: &mut [Event]) {
    for i in 1..events.len() {
        let mut j = i;
        while j > 0 && events[j - 1].time > events[j].time {
            events.swap(j - 1, j);
            j -= 1;
        }
    }
}

/// A graph is a processor too, so graphs nest.
impl Processor for Graph {
    fn channels(&self) -> (usize, usize, usize) {
        (
            self.nodes[Self::INPUT.0 as usize].channels.2,
            0,
            self.nodes[Self::OUTPUT.0 as usize].channels.0,
        )
    }
    fn latency(&self) -> u32 {
        self.latency
    }
    fn activate(&mut self, sample_rate: f64, max_frames: usize) -> Result<(), HostError> {
        Graph::activate(self, sample_rate, max_frames)
    }
    fn deactivate(&mut self) {
        Graph::deactivate(self);
    }
    fn process(
        &mut self,
        buffers: ProcessBuffers<'_, '_>,
        events: &[Event],
        transport: Transport,
    ) -> Result<(), HostError> {
        Graph::process(self, buffers.inputs, buffers.outputs, events, transport)
    }
    fn output_events(&self) -> &[Event] {
        Graph::output_events(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_core::EventKind;

    /// Delays its input by `latency` samples and scales it, and echoes its
    /// events.
    struct Line {
        latency: u32,
        gain: f32,
        ring: Vec<f32>,
        pos: usize,
        events: Vec<Event>,
    }

    impl Line {
        fn new(latency: u32, gain: f32) -> Self {
            Self {
                latency,
                gain,
                ring: vec![0.0; latency as usize],
                pos: 0,
                events: Vec::new(),
            }
        }
    }

    impl Processor for Line {
        fn channels(&self) -> (usize, usize, usize) {
            (1, 1, 1)
        }
        fn latency(&self) -> u32 {
            self.latency
        }
        fn activate(&mut self, _: f64, _: usize) -> Result<(), HostError> {
            Ok(())
        }
        fn process(
            &mut self,
            b: ProcessBuffers<'_, '_>,
            events: &[Event],
            _: Transport,
        ) -> Result<(), HostError> {
            for i in 0..b.frames {
                let x = b.inputs[0][i] + b.sidechain[0][i];
                let y = if self.ring.is_empty() {
                    x
                } else {
                    let y = self.ring[self.pos];
                    self.ring[self.pos] = x;
                    self.pos = (self.pos + 1) % self.ring.len();
                    y
                };
                b.outputs[0][i] = y * self.gain;
            }
            self.events.clear();
            self.events.extend_from_slice(events);
            Ok(())
        }
        fn output_events(&self) -> &[Event] {
            &self.events
        }
    }

    fn impulse_response(graph: &mut Graph, frames: usize) -> Vec<f32> {
        let mut input = vec![0.0; frames];
        input[0] = 1.0;
        let mut out = vec![0.0; frames];
        graph
            .process(&[&input], &mut [&mut out], &[], Transport::default())
            .unwrap();
        out
    }

    #[test]
    fn a_chain_runs_in_order() {
        let mut g = Graph::new(1, 1);
        let a = g.add(Line::new(0, 2.0));
        let b = g.add(Line::new(0, 3.0));
        // connected out of order on purpose
        g.connect_all(b, Graph::OUTPUT).unwrap();
        g.connect_all(a, b).unwrap();
        g.connect_all(Graph::INPUT, a).unwrap();
        g.activate(48_000.0, 64).unwrap();
        let out = impulse_response(&mut g, 8);
        assert_eq!(out[0], 6.0);
        assert_eq!(g.latency(), 0);
    }

    #[test]
    fn parallel_paths_are_aligned() {
        // a dry path and a path with 3 samples of latency, mixed
        let mut g = Graph::new(1, 1);
        let slow = g.add(Line::new(3, 1.0));
        let fast = g.add(Line::new(0, 1.0));
        for n in [slow, fast] {
            g.connect_all(Graph::INPUT, n).unwrap();
            g.connect_all(n, Graph::OUTPUT).unwrap();
        }
        g.activate(48_000.0, 64).unwrap();
        assert_eq!(g.latency(), 3);
        let out = impulse_response(&mut g, 8);
        assert_eq!(out, [0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn compensation_carries_across_blocks_and_into_sidechains() {
        let mut g = Graph::new(1, 1);
        let slow = g.add(Line::new(5, 1.0));
        let mix = g.add(Line::new(0, 1.0));
        g.connect_all(Graph::INPUT, slow).unwrap();
        g.connect(slow, 0, mix, Port::Main(0)).unwrap();
        g.connect(Graph::INPUT, 0, mix, Port::Sidechain(0)).unwrap();
        g.connect_all(mix, Graph::OUTPUT).unwrap();
        g.activate(48_000.0, 4).unwrap();
        let first = impulse_response(&mut g, 4);
        let mut second = vec![0.0; 4];
        g.process(&[&[0.0; 4]], &mut [&mut second], &[], Transport::default())
            .unwrap();
        assert_eq!(first, [0.0; 4]);
        assert_eq!(second, [0.0, 2.0, 0.0, 0.0]);
    }

    #[test]
    fn events_are_merged_in_order_and_delayed_with_the_audio() {
        let mut g = Graph::new(1, 1);
        let slow = g.add(Line::new(6, 1.0));
        let echo = g.add(Line::new(0, 1.0));
        g.connect_all(Graph::INPUT, slow).unwrap();
        g.connect_all(slow, echo).unwrap();
        g.connect_events(Graph::INPUT, echo).unwrap();
        g.connect_events(echo, Graph::OUTPUT).unwrap();
        g.connect_all(echo, Graph::OUTPUT).unwrap();
        g.activate(48_000.0, 4).unwrap();
        let note = |time| {
            Event::new(
                time,
                EventKind::NoteOn {
                    channel: 0,
                    key: 60,
                    velocity: 1.0,
                    note_id: -1,
                },
            )
        };
        let mut out = [0.0f32; 4];
        g.process(
            &[&[0.0; 4]],
            &mut [&mut out],
            &[note(1)],
            Transport::default(),
        )
        .unwrap();
        assert!(g.output_events().is_empty(), "held back with the audio");
        g.process(&[&[0.0; 4]], &mut [&mut out], &[], Transport::default())
            .unwrap();
        // sent at 1, 6 samples late: block 2, sample 3
        assert_eq!(g.output_events(), &[note(3)]);
    }

    #[test]
    fn loops_and_bad_channels_are_refused() {
        let mut g = Graph::new(1, 1);
        let a = g.add(Line::new(0, 1.0));
        let b = g.add(Line::new(0, 1.0));
        g.connect_all(a, b).unwrap();
        assert!(g.connect_all(b, a).is_err());
        assert!(g.connect_events(b, a).is_err());
        assert!(g.connect(a, 0, a, Port::Main(0)).is_err());
        assert!(g.connect(a, 3, b, Port::Main(0)).is_err());
        assert!(g.connect(a, 0, b, Port::Sidechain(4)).is_err());
        assert!(g.remove(Graph::OUTPUT).is_none());
        assert!(g.remove(a).is_some());
        assert_eq!(g.connections().count(), 0);
        assert!(g.connect_all(a, b).is_err(), "removed");
    }

    #[test]
    fn graphs_nest() {
        let mut inner = Graph::new(1, 1);
        let x = inner.add(Line::new(2, 2.0));
        inner.connect_all(Graph::INPUT, x).unwrap();
        inner.connect_all(x, Graph::OUTPUT).unwrap();
        let mut g = Graph::new(1, 1);
        let sub = g.add(inner);
        let dry = g.add(Line::new(0, 1.0));
        for n in [sub, dry] {
            g.connect_all(Graph::INPUT, n).unwrap();
            g.connect_all(n, Graph::OUTPUT).unwrap();
        }
        g.activate(48_000.0, 16).unwrap();
        assert_eq!(g.latency(), 2);
        let out = impulse_response(&mut g, 4);
        assert_eq!(out, [0.0, 0.0, 3.0, 0.0]);
    }

    #[test]
    fn a_stable_sort_keeps_same_time_order() {
        let off = Event::new(
            2,
            EventKind::NoteOff {
                channel: 0,
                key: 60,
                velocity: 0.0,
                note_id: -1,
            },
        );
        let on = Event::new(
            2,
            EventKind::NoteOn {
                channel: 0,
                key: 60,
                velocity: 1.0,
                note_id: -1,
            },
        );
        let early = Event::new(0, on.kind);
        let mut v = [off, on, early];
        sort_stable(&mut v);
        assert_eq!(v, [early, off, on]);
    }
}
