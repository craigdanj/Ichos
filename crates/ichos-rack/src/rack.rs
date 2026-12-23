//! The chain: plugins in order, wired input to output through a graph.
//!
//! Audio runs down the chain: each plugin takes the one before's output (a
//! mono output feeds both channels of a stereo plugin), and an instrument
//! starts a new signal. Every plugin gets the MIDI coming in. Bypassed
//! plugins, and sandboxed ones that crashed, are wired around.

use crate::engine::{CHANNELS, Engine};
use crate::slot::{Control, Inner, RackPlugin};
use ichos_host::graph::{Graph, NodeId, Port};
use ichos_host::sandbox::Sandbox;
use ichos_host::{HostError, HostParam, HostedPlugin, PluginDescription, load};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// One plugin in the chain, as the window sees it.
#[derive(Debug)]
pub struct Slot {
    pub node: NodeId,
    pub description: PluginDescription,
    pub sandboxed: bool,
    pub bypassed: bool,
    pub control: Arc<Control>,
    pub params: Vec<HostParam>,
    /// The parameters' normalized values, as last read or set.
    pub values: Vec<f64>,
    /// `(inputs, sidechain, outputs)`.
    pub channels: (usize, usize, usize),
    pub has_editor: bool,
    /// Whether the chain goes around it because it crashed.
    pub crashed: Option<String>,
}

impl Slot {
    fn wired(&self) -> bool {
        !self.bypassed && self.crashed.is_none()
    }
}

/// The plugins in the rack, and how they reach the engine.
#[derive(Debug)]
pub struct Rack {
    pub slots: Vec<Slot>,
    /// The program sandboxed plugins run in (this executable by default).
    pub helper: Option<PathBuf>,
}

impl Default for Rack {
    fn default() -> Self {
        Self::new()
    }
}

impl Rack {
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            helper: None,
        }
    }

    /// Loads `description`, in its own process if `sandboxed`, and adds it
    /// at the end of the chain.
    pub fn add(
        &mut self,
        engine: &Engine,
        description: &PluginDescription,
        sandboxed: bool,
    ) -> Result<usize, HostError> {
        let inner = if sandboxed {
            let mut sandbox = Sandbox::new().process_timeout(Duration::from_millis(250));
            if let Some(h) = &self.helper {
                sandbox = sandbox.helper(h);
            }
            Inner::Sandboxed(Box::new(sandbox.load(description)?))
        } else {
            Inner::Local(load(description)?)
        };
        let (plugin, control) = RackPlugin::new(inner);
        let params = plugin.params();
        let values = params
            .iter()
            .map(|p| plugin.param(p.id).unwrap_or(p.default))
            .collect();
        let channels = plugin.channels();
        let has_editor = plugin.has_editor();
        let description = plugin.description().clone();
        let node = {
            let mut core = engine.lock();
            core.graph.add(Box::new(plugin) as Box<dyn HostedPlugin>)
        };
        self.slots.push(Slot {
            node,
            description,
            sandboxed,
            bypassed: false,
            control,
            params,
            values,
            channels,
            has_editor,
            crashed: None,
        });
        self.rewire(engine);
        Ok(self.slots.len() - 1)
    }

    /// Takes plugin `i` out of the chain.
    pub fn remove(&mut self, engine: &Engine, i: usize) {
        if i >= self.slots.len() {
            return;
        }
        let slot = self.slots.remove(i);
        let removed = {
            let mut core = engine.lock();
            if slot.has_editor
                && let Some(p) = core.graph.plugin_mut(slot.node)
            {
                p.close_editor();
            }
            core.graph.remove(slot.node)
        };
        drop(removed); // closes it, outside the lock
        self.rewire(engine);
    }

    /// Moves plugin `from` to position `to`.
    pub fn move_slot(&mut self, engine: &Engine, from: usize, to: usize) {
        if from >= self.slots.len() || to >= self.slots.len() || from == to {
            return;
        }
        let slot = self.slots.remove(from);
        self.slots.insert(to, slot);
        self.rewire(engine);
    }

    pub fn set_bypass(&mut self, engine: &Engine, i: usize, bypassed: bool) {
        if let Some(s) = self.slots.get_mut(i)
            && s.bypassed != bypassed
        {
            s.bypassed = bypassed;
            self.rewire(engine);
        }
    }

    /// Sets parameter `k` of plugin `i` (normalized).
    pub fn set_param(&mut self, engine: &Engine, i: usize, k: usize, value: f64) {
        let Some(s) = self.slots.get_mut(i) else {
            return;
        };
        let Some(p) = s.params.get(k) else { return };
        s.values[k] = value;
        if let Some(plugin) = engine.lock().graph.plugin_mut(s.node) {
            plugin.set_param(p.id, value);
        }
    }

    /// The plugin's text for its parameter's value.
    pub fn param_text(&self, engine: &Engine, i: usize, k: usize) -> Option<String> {
        let s = self.slots.get(i)?;
        let p = s.params.get(k)?;
        engine
            .lock()
            .graph
            .plugin_mut(s.node)?
            .param_text(p.id, s.values[k])
    }

    /// Main-thread housekeeping: lets plugins run their timers, reads
    /// values they changed themselves, and notices crashes (wiring around
    /// a crashed plugin and back once it's restarted).
    pub fn idle(&mut self, engine: &Engine) {
        let mut rewire = false;
        {
            let mut core = engine.lock();
            for s in &mut self.slots {
                let Some(plugin) = core.graph.plugin_mut(s.node) else {
                    continue;
                };
                plugin.idle();
                for change in plugin.take_param_changes() {
                    if let ichos_host::ParamChange::Set(id, v) = change
                        && let Some(k) = s.params.iter().position(|p| p.id == id)
                    {
                        s.values[k] = v;
                    }
                }
                let crashed = s.control.crashed();
                if crashed != s.crashed {
                    rewire |= crashed.is_some() != s.crashed.is_some();
                    s.crashed = crashed;
                }
            }
        }
        if rewire {
            self.rewire(engine);
        }
    }

    /// Reads every parameter's value from the plugins again.
    pub fn read_values(&mut self, engine: &Engine) {
        let mut core = engine.lock();
        for s in &mut self.slots {
            let Some(plugin) = core.graph.plugin_mut(s.node) else {
                continue;
            };
            for (k, p) in s.params.iter().enumerate() {
                if let Some(v) = plugin.param(p.id) {
                    s.values[k] = v;
                }
            }
        }
    }

    /// Restarts crashed plugin `i` in a new process.
    pub fn restart(&mut self, engine: &Engine, i: usize) {
        if let Some(s) = self.slots.get(i) {
            s.control.request_restart();
        }
        self.idle(engine);
        engine.lock().graph.update_latency();
    }

    /// The chain's latency in samples.
    pub fn latency(&self, engine: &Engine) -> u32 {
        engine.lock().graph.latency()
    }

    /// Connects the chain again from scratch.
    pub fn rewire(&self, engine: &Engine) {
        let mut core = engine.lock();
        let g = &mut core.graph;
        let audio: Vec<_> = g.connections().collect();
        for (from, channel, to, port) in audio {
            g.disconnect(from, channel, to, port);
        }
        let events: Vec<_> = g.event_connections().collect();
        for (from, to) in events {
            g.disconnect_events(from, to);
        }
        let mut prev = (Graph::INPUT, CHANNELS);
        for s in self.slots.iter().filter(|s| s.wired()) {
            let _ = g.connect_events(Graph::INPUT, s.node);
            let (ins, _, outs) = s.channels;
            if ins > 0 {
                link(g, prev, s.node, ins);
            }
            if outs > 0 {
                prev = (s.node, outs);
            }
        }
        link(g, prev, Graph::OUTPUT, CHANNELS);
    }

    /// Plugin `i`'s graph node, for its editor or state.
    pub fn plugin<'a>(
        &self,
        core: &'a mut crate::engine::Core,
        i: usize,
    ) -> Option<&'a mut dyn HostedPlugin> {
        core.graph.plugin_mut(self.slots.get(i)?.node)
    }
}

/// Connects `from`'s outputs to `to`'s main inputs: channel to channel,
/// with a mono output feeding every input.
fn link(g: &mut Graph, (from, outs): (NodeId, usize), to: NodeId, ins: usize) {
    if outs == 0 {
        return;
    }
    for c in 0..ins {
        let src = if outs == 1 { 0 } else { c };
        if src < outs
            && let Err(e) = g.connect(from, src, to, Port::Main(c))
        {
            log::warn!("couldn't connect {from:?} to {to:?}: {e}");
        }
    }
}
