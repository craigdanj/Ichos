//! Running plugins in helper processes, so a plugin that crashes or hangs
//! can't take the host down.
//!
//! ```no_run
//! use ichos_host::{scan, HostedPlugin};
//! use ichos_host::sandbox::Sandbox;
//!
//! fn main() {
//!     // first thing: this executable may have been started as a helper
//!     ichos_host::scan_helper_main();
//!
//!     let found = scan();
//!     let mut plugin = Sandbox::new().load(&found[0]).expect("load");
//!     plugin.activate(48_000.0, 512).expect("activate");
//!     // process as with any HostedPlugin; if the plugin crashes, process
//!     // returns an error and outputs silence, and `crashed()` says why
//! }
//! ```
//!
//! A [`Sandboxed`] plugin is a [`HostedPlugin`] like any other, so it fits
//! in a [`Graph`](crate::graph::Graph) too. Each block's audio, events and
//! parameter changes go to the helper over a local socket and back, which
//! adds roughly 0.1 ms a block. If the helper dies or takes
//! longer than [`Sandbox::process_timeout`] over a block, the plugin is
//! marked [crashed](Sandboxed::crashed): it goes silent and the host
//! carries on. [`Sandboxed::restart`] starts it again.
//!
//! The helper is the host's own executable unless [`Sandbox::helper`] names
//! another (the `ichos-scan-helper` program serves both scanning and
//! sandboxing). Either way, call [`scan_helper_main`](crate::scan_helper_main)
//! first thing in `main`.
//!
//! Sandboxed plugins have no editor yet: their windows would have to be
//! shown across processes.

mod child;
mod wire;

use crate::{
    HostError, HostParam, HostedPlugin, ParamChange, PluginDescription, ProcessBuffers, err,
};
use ichos_core::{EditorError, Event, ParentWindow, Transport};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};
use wire::{In, Out};

pub(crate) use child::main_if_helper;

/// How to start sandboxed plugins.
#[derive(Debug, Clone)]
pub struct Sandbox {
    helper: Option<PathBuf>,
    load_timeout: Duration,
    process_timeout: Duration,
}

impl Default for Sandbox {
    fn default() -> Self {
        Self::new()
    }
}

impl Sandbox {
    /// The host's own executable as the helper, 30 seconds to load, half a
    /// second a block.
    pub fn new() -> Self {
        Self {
            helper: None,
            load_timeout: Duration::from_secs(30),
            process_timeout: Duration::from_millis(500),
        }
    }

    /// Runs this program as the helper instead of the host's executable.
    pub fn helper(mut self, program: impl Into<PathBuf>) -> Self {
        self.helper = Some(program.into());
        self
    }

    /// How long starting the helper and loading the plugin may take, and
    /// any other call outside processing (activating, saving state).
    pub fn load_timeout(mut self, timeout: Duration) -> Self {
        self.load_timeout = timeout;
        self
    }

    /// How long one block may take before the plugin counts as hung.
    pub fn process_timeout(mut self, timeout: Duration) -> Self {
        self.process_timeout = timeout;
        self
    }

    /// Starts a helper and loads `description` in it.
    pub fn load(&self, description: &PluginDescription) -> Result<Sandboxed, HostError> {
        let mut plugin = Sandboxed {
            sandbox: self.clone(),
            conn: RefCell::new(Conn {
                link: None,
                crashed: None,
                name: description.name.clone(),
                out: Out::with_capacity(1 << 16),
                msg: In::with_capacity(1 << 16),
            }),
            description: description.clone(),
            channels: (0, 0, 0),
            params: Vec::new(),
            values: HashMap::new(),
            latency: 0,
            active: None,
            pending: Vec::with_capacity(1024),
            events: Vec::with_capacity(4096),
            changes: Vec::new(),
        };
        plugin.start()?;
        Ok(plugin)
    }
}

/// Loads `description` in a helper process with [`Sandbox::new`]'s settings.
pub fn load_sandboxed(description: &PluginDescription) -> Result<Box<dyn HostedPlugin>, HostError> {
    Sandbox::new()
        .load(description)
        .map(|p| Box::new(p) as Box<dyn HostedPlugin>)
}

struct Link {
    child: Child,
    stream: TcpStream,
}

impl Link {
    /// Stops the helper now. Returns how it had ended by itself, if it had.
    fn kill(mut self) -> Option<ExitStatus> {
        let ended = self.child.try_wait().ok().flatten();
        let _ = self.child.kill();
        let status = self.child.wait().ok();
        std::mem::forget(self);
        ended.or(status.filter(crashed_by_itself))
    }
}

/// Whether a helper that was then killed was crashing already. Linux writes
/// a crashed program's core dump before it's gone, which can take longer than
/// the host waits for a block; the signal it crashed with stays its status.
fn crashed_by_itself(killed: &ExitStatus) -> bool {
    #[cfg(unix)]
    {
        const SIGKILL: i32 = 9;
        use std::os::unix::process::ExitStatusExt;
        killed.signal().is_some_and(|s| s != SIGKILL)
    }
    #[cfg(not(unix))]
    {
        let _ = killed;
        false
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        let mut out = Out::default();
        out.start(wire::QUIT);
        let _ = out.send(&mut &self.stream);
        // give it a moment to finish cleanly, then make sure it's gone
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The connection to the helper, and its buffers.
struct Conn {
    link: Option<Link>,
    crashed: Option<String>,
    name: String,
    out: Out,
    msg: In,
}

impl Conn {
    /// Marks the plugin crashed, stops its helper, and returns the error.
    fn crash(&mut self, why: impl Into<String>) -> HostError {
        let mut why = why.into();
        // a helper that died says how
        if let Some(status) = self.link.take().and_then(Link::kill) {
            why = format!("the plugin's helper exited ({status})");
        }
        log::warn!("{}: {why}", self.name);
        self.crashed = Some(why.clone());
        err(why)
    }

    fn stopped(&self) -> HostError {
        err(self
            .crashed
            .clone()
            .unwrap_or_else(|| "the plugin isn't running".into()))
    }

    fn receive(&mut self) -> Result<u8, HostError> {
        let Some(link) = &mut self.link else {
            return Err(self.stopped());
        };
        match self.msg.recv(&mut &link.stream) {
            Ok(tag) => Ok(tag),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Err(self.crash("the plugin stopped responding"))
            }
            Err(e) => Err(self.lost(e)),
        }
    }

    /// The connection broke: `crash`, saying why.
    fn lost(&mut self, e: io::Error) -> HostError {
        use io::ErrorKind::*;
        // how a dead helper's end of the connection looks varies by system
        match e.kind() {
            UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe => {
                self.crash("the plugin's helper exited")
            }
            _ => self.crash(format!("lost the plugin's helper: {e}")),
        }
    }

    /// Sends the request in `out` and waits for the answer's tag.
    fn call(&mut self) -> Result<u8, HostError> {
        let Some(link) = &mut self.link else {
            return Err(self.stopped());
        };
        if let Err(e) = self.out.send(&mut &link.stream) {
            return Err(self.lost(e));
        }
        self.receive()
    }

    /// The error in a FAILED answer.
    fn failure(&mut self) -> HostError {
        match self.msg.string() {
            Ok(s) => err(s),
            Err(e) => self.crash(format!("a bad answer: {e}")),
        }
    }

    /// Makes a call that expects OK.
    fn call_ok(&mut self) -> Result<(), HostError> {
        match self.call()? {
            wire::OK => Ok(()),
            wire::FAILED => Err(self.failure()),
            other => Err(self.crash(format!("an unexpected answer ({other})"))),
        }
    }

    fn set_timeout(&self, timeout: Duration) {
        if let Some(link) = &self.link {
            let _ = link.stream.set_read_timeout(Some(timeout));
            let _ = link.stream.set_write_timeout(Some(timeout));
        }
    }
}

/// A plugin running in a helper process: see [the module](self).
pub struct Sandboxed {
    sandbox: Sandbox,
    conn: RefCell<Conn>,
    description: PluginDescription,
    channels: (usize, usize, usize),
    params: Vec<HostParam>,
    values: HashMap<u32, f64>,
    latency: u32,
    active: Option<(f64, usize)>,
    /// Parameter changes for the next block.
    pending: Vec<(u32, f64)>,
    events: Vec<Event>,
    changes: Vec<ParamChange>,
}

impl std::fmt::Debug for Sandboxed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sandboxed")
            .field("plugin", &self.description.name)
            .field("crashed", &self.crashed())
            .finish_non_exhaustive()
    }
}

impl Sandboxed {
    /// Why the plugin stopped (its helper crashed, hung or broke the
    /// protocol), or `None` while it's running.
    pub fn crashed(&self) -> Option<String> {
        self.conn.borrow().crashed.clone()
    }

    /// The helper's process id, while it runs.
    pub fn helper_id(&self) -> Option<u32> {
        self.conn.borrow().link.as_ref().map(|l| l.child.id())
    }

    /// Starts a new helper after a crash: loads the plugin again, sets the
    /// parameters as they were, and activates it if it was active. Its
    /// other state is lost; load a saved state afterwards to restore it.
    pub fn restart(&mut self) -> Result<(), HostError> {
        {
            let conn = self.conn.get_mut();
            if let Some(link) = conn.link.take() {
                link.kill();
            }
            conn.crashed = None;
        }
        let values = self.values.clone();
        let active = self.active.take();
        self.start()?;
        for (id, v) in values {
            HostedPlugin::set_param(self, id, v);
        }
        if let Some((rate, frames)) = active {
            HostedPlugin::activate(self, rate, frames)?;
        }
        Ok(())
    }

    fn start(&mut self) -> Result<(), HostError> {
        let fail = |what: &str, e: io::Error| err(format!("couldn't {what}: {e}"));
        let program = match &self.sandbox.helper {
            Some(p) => p.clone(),
            None => std::env::current_exe().map_err(|e| fail("find the helper program", e))?,
        };
        let listener =
            TcpListener::bind(("127.0.0.1", 0)).map_err(|e| fail("open a local socket", e))?;
        let port = listener
            .local_addr()
            .map_err(|e| fail("open a local socket", e))?
            .port();
        let token = token();
        let mut child = Command::new(&program)
            .env(child::ENV, format!("{port}:{token}"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|e| fail(&format!("start {}", program.display()), e))?;
        // wait for it to call back, without blocking forever
        listener
            .set_nonblocking(true)
            .map_err(|e| fail("open a local socket", e))?;
        let deadline = Instant::now() + self.sandbox.load_timeout;
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(fail("hear from the helper", e));
                }
            }
            if let Ok(Some(status)) = child.try_wait() {
                return Err(err(format!(
                    "the helper exited before starting ({status}); does its main call \
                     ichos_host::scan_helper_main first?"
                )));
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err("the helper didn't start in time"));
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        let setup = |s: &TcpStream| -> io::Result<()> {
            s.set_nonblocking(false)?;
            s.set_nodelay(true)?;
            s.set_read_timeout(Some(self.sandbox.load_timeout))?;
            s.set_write_timeout(Some(self.sandbox.load_timeout))
        };
        if let Err(e) = setup(&stream) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(fail("talk to the helper", e));
        }
        let conn = self.conn.get_mut();
        conn.link = Some(Link { child, stream });
        conn.crashed = None;
        // the helper proves it's ours
        let tag = conn.receive()?;
        if tag != wire::OK || conn.msg.string().ok().as_deref() != Some(token.as_str()) {
            if let Some(link) = conn.link.take() {
                link.kill();
            }
            return Err(err("something else answered on the helper's socket"));
        }
        conn.out.start(wire::LOAD).description(&self.description);
        match conn.call()? {
            wire::LOADED => {}
            wire::FAILED => {
                let e = conn.failure();
                if let Some(link) = conn.link.take() {
                    link.kill();
                }
                return Err(e);
            }
            other => return Err(conn.crash(format!("an unexpected answer ({other})"))),
        }
        let m = &mut conn.msg;
        let read = (|| -> io::Result<_> {
            let description = m.description()?;
            let channels = (m.u32()? as usize, m.u32()? as usize, m.u32()? as usize);
            let latency = m.u32()?;
            let n = m.u32()?;
            let mut params = Vec::new();
            let mut values = HashMap::new();
            for _ in 0..n.min(100_000) {
                let p = m.param()?;
                values.insert(p.id, m.f64()?);
                params.push(p);
            }
            Ok((description, channels, latency, params, values))
        })();
        let (description, channels, latency, params, values) =
            read.map_err(|e| conn.crash(format!("a bad answer: {e}")))?;
        self.description = description;
        self.channels = channels;
        self.latency = latency;
        self.params = params;
        self.values = values;
        Ok(())
    }

    /// Runs a main-thread call with the longer timeout.
    fn slow<R>(&self, f: impl FnOnce(&mut Conn) -> R) -> R {
        let mut conn = self.conn.borrow_mut();
        conn.set_timeout(self.sandbox.load_timeout);
        let r = f(&mut conn);
        if self.active.is_some() {
            conn.set_timeout(self.sandbox.process_timeout);
        }
        r
    }
}

/// A token the helper echoes, so nothing else can pose as it.
fn token() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.write_u32(std::process::id());
    let a = h.finish();
    h.write_u64(a);
    format!("{a:016x}{:016x}", h.finish())
}

fn silence(outputs: &mut [&mut [f32]], frames: usize) {
    for out in outputs.iter_mut() {
        let n = frames.min(out.len());
        out[..n].fill(0.0);
    }
}

impl HostedPlugin for Sandboxed {
    fn description(&self) -> &PluginDescription {
        &self.description
    }

    fn channels(&self) -> (usize, usize, usize) {
        self.channels
    }

    fn params(&self) -> Vec<HostParam> {
        self.params.clone()
    }

    fn param(&self, id: u32) -> Option<f64> {
        self.values.get(&id).copied()
    }

    fn set_param(&mut self, id: u32, value: f64) {
        if let Some(v) = self.values.get_mut(&id) {
            *v = value;
        }
        if self.active.is_some() {
            // sent with the next block, as for in-process plugins
            if self.pending.len() < self.pending.capacity() {
                self.pending.push((id, value));
            }
        } else {
            let conn = self.conn.get_mut();
            if conn.link.is_some() {
                conn.out.start(wire::SET_PARAM).u32(id).f64(value);
                let _ = conn.call_ok();
            }
        }
    }

    fn param_text(&self, id: u32, value: f64) -> Option<String> {
        self.slow(|conn| {
            conn.out.start(wire::PARAM_TEXT).u32(id).f64(value);
            match conn.call() {
                Ok(wire::TEXT) => {
                    let some = conn.msg.bool().ok()?;
                    let text = conn.msg.string().ok()?;
                    some.then_some(text)
                }
                _ => None,
            }
        })
    }

    fn activate(&mut self, sample_rate: f64, max_frames: usize) -> Result<(), HostError> {
        let latency = self.slow(|conn| {
            conn.out
                .start(wire::ACTIVATE)
                .f64(sample_rate)
                .u32(max_frames as u32);
            conn.call_ok()?;
            Ok::<_, HostError>(conn.msg.u32().ok())
        })?;
        self.latency = latency.unwrap_or(self.latency);
        self.active = Some((sample_rate, max_frames));
        // room for a whole block either way, so processing doesn't allocate
        let (i, s, o) = self.channels;
        let audio = (i + s + o) * max_frames * 4;
        let conn = self.conn.get_mut();
        conn.out = Out::with_capacity(audio + (1 << 17));
        conn.msg = In::with_capacity(audio + (1 << 17));
        conn.set_timeout(self.sandbox.process_timeout);
        Ok(())
    }

    fn deactivate(&mut self) {
        if self.active.take().is_some() {
            self.slow(|conn| {
                if conn.link.is_some() {
                    conn.out.start(wire::DEACTIVATE);
                    let _ = conn.call_ok();
                }
            });
        }
    }

    fn latency(&self) -> u32 {
        self.latency
    }

    fn process(
        &mut self,
        buffers: ProcessBuffers<'_, '_>,
        events: &[Event],
        transport: Transport,
    ) -> Result<(), HostError> {
        let frames = buffers.frames;
        self.events.clear();
        let conn = self.conn.get_mut();
        if conn.link.is_none() || self.active.is_none() {
            silence(buffers.outputs, frames);
            return Err(conn.stopped());
        }
        conn.out
            .start(wire::PROCESS)
            .u32(frames as u32)
            .transport(&transport)
            .audio(buffers.inputs.iter().copied(), frames)
            .audio(buffers.sidechain.iter().copied(), frames)
            .events(events)
            .u32(self.pending.len() as u32);
        for &(id, v) in &self.pending {
            conn.out.u32(id).f64(v);
        }
        self.pending.clear();
        match conn.call() {
            Ok(wire::PROCESSED) => {}
            Ok(wire::FAILED) => {
                silence(buffers.outputs, frames);
                return Err(conn.failure());
            }
            Ok(other) => {
                silence(buffers.outputs, frames);
                return Err(conn.crash(format!("an unexpected answer ({other})")));
            }
            Err(e) => {
                silence(buffers.outputs, frames);
                return Err(e);
            }
        }
        let m = &mut conn.msg;
        let (events, changes, values) = (&mut self.events, &mut self.changes, &mut self.values);
        let read = (|| -> io::Result<(Result<(), String>, u32)> {
            let ok = m.bool()?;
            let result = if ok { Ok(()) } else { Err(m.string()?) };
            m.audio(buffers.outputs, frames)?;
            m.events(events)?;
            for _ in 0..m.u32()? {
                let change = m.change()?;
                if let ParamChange::Set(id, v) = change
                    && let Some(slot) = values.get_mut(&id)
                {
                    *slot = v;
                }
                if changes.len() < 4096 {
                    changes.push(change);
                }
            }
            Ok((result, m.u32()?))
        })();
        match read {
            Ok((result, latency)) => {
                self.latency = latency;
                result.map_err(err)
            }
            Err(e) => {
                silence(buffers.outputs, frames);
                Err(conn.crash(format!("a bad answer: {e}")))
            }
        }
    }

    fn output_events(&self) -> &[Event] {
        &self.events
    }

    fn take_param_changes(&mut self) -> Vec<ParamChange> {
        std::mem::take(&mut self.changes)
    }

    fn save_state(&mut self) -> Result<Vec<u8>, HostError> {
        self.slow(|conn| {
            conn.out.start(wire::SAVE_STATE);
            match conn.call()? {
                wire::STATE => conn
                    .msg
                    .bytes()
                    .map(<[u8]>::to_vec)
                    .map_err(|e| conn.crash(format!("a bad answer: {e}"))),
                wire::FAILED => Err(conn.failure()),
                other => Err(conn.crash(format!("an unexpected answer ({other})"))),
            }
        })
    }

    fn load_state(&mut self, state: &[u8]) -> Result<(), HostError> {
        self.slow(|conn| {
            conn.out.start(wire::LOAD_STATE).bytes(state);
            conn.call_ok()
        })
    }

    fn has_editor(&self) -> bool {
        false
    }

    fn open_editor(&mut self, _parent: ParentWindow) -> Result<(u32, u32), EditorError> {
        Err(EditorError(
            "sandboxed plugins can't show their editor yet".into(),
        ))
    }

    fn close_editor(&mut self) {}

    fn can_resize_editor(&self) -> bool {
        false
    }

    fn resize_editor(&mut self, _width: u32, _height: u32) -> Option<(u32, u32)> {
        None
    }

    fn idle(&mut self) {
        // notice a helper that died between blocks
        let conn = self.conn.get_mut();
        let exited = conn
            .link
            .as_mut()
            .and_then(|l| l.child.try_wait().ok().flatten());
        if let Some(status) = exited {
            conn.crash(format!("the plugin's helper exited ({status})"));
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A helper running `script`, once it has printed a line.
    fn helper(script: &str) -> Link {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut child = Command::new("/bin/sh")
            .args(["-c", script])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        let out = child.stdout.take().unwrap();
        io::BufRead::read_line(&mut io::BufReader::new(out), &mut line).unwrap();
        Link { child, stream }
    }

    #[test]
    fn only_a_helper_that_ended_by_itself_says_so() {
        assert_eq!(helper("echo; exec sleep 60").kill(), None, "it was hanging");

        let mut crashed = helper("echo; kill -ABRT $$");
        let _ = crashed.child.wait();
        let status = crashed.kill().expect("it crashed");
        assert!(status.to_string().contains('6'), "{status}");
        assert!(crashed_by_itself(&status));
    }
}
