//! The helper process: loads one plugin and runs it for the host.

use super::wire::{self, In, Out};
use crate::{HostedPlugin, ProcessBuffers};
use ichos_core::Event;
use std::io::{self, Read};
use std::net::TcpStream;
use std::time::Duration;

/// Marks a process as a plugin helper; holds the host's port and token.
pub(crate) const ENV: &str = "ICHOS_PLUGIN_HELPER";

/// How often the plugin's main-thread work runs while the host is quiet.
const IDLE: Duration = Duration::from_millis(30);

/// Runs the helper if this process is one, and exits when the host is done.
pub(crate) fn main_if_helper() {
    let Some(value) = std::env::var_os(ENV) else {
        return;
    };
    #[cfg(windows)]
    crash_at_once();
    let value = value.to_string_lossy().into_owned();
    let code = match value.split_once(':') {
        Some((port, token)) => match serve(port, token) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("ichos plugin helper: {e}");
                1
            }
        },
        None => 2,
    };
    std::process::exit(code);
}

/// Keeps Windows from reporting a crash of this process. It would hold the
/// process, and its connection, open meanwhile, so the host would take a
/// crashed plugin for one that hangs; the host says what happened instead.
#[cfg(windows)]
#[allow(unsafe_code)]
fn crash_at_once() {
    const SEM_FAILCRITICALERRORS: u32 = 0x0001;
    const SEM_NOGPFAULTERRORBOX: u32 = 0x0002;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetErrorMode(mode: u32) -> u32;
    }
    // SAFETY: takes no pointers, and any thread may call it
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
}

/// Reads from a stream with a read timeout, retrying the timeouts: safe,
/// since a read that times out has taken nothing.
struct Patient<'a>(&'a TcpStream);

impl Read for Patient<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match (&*self.0).read(buf) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                other => return other,
            }
        }
    }
}

struct Session {
    plugin: Option<Box<dyn HostedPlugin>>,
    inputs: Vec<Vec<f32>>,
    sidechain: Vec<Vec<f32>>,
    outputs: Vec<Vec<f32>>,
    events: Vec<Event>,
}

fn serve(port: &str, token: &str) -> io::Result<()> {
    let port: u16 = port
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "bad port"))?;
    let stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_nodelay(true)?;
    let mut out = Out::with_capacity(1 << 16);
    out.start(wire::OK).str(token);
    out.send(&mut &stream)?;
    stream.set_read_timeout(Some(IDLE))?;

    let mut msg = In::with_capacity(1 << 16);
    let mut s = Session {
        plugin: None,
        inputs: Vec::new(),
        sidechain: Vec::new(),
        outputs: Vec::new(),
        events: Vec::with_capacity(4096),
    };
    loop {
        // wait for the next request, doing the plugin's main-thread work
        let mut probe = [0u8; 1];
        match stream.peek(&mut probe) {
            Ok(0) => return Ok(()), // the host is gone
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                if let Some(p) = &mut s.plugin {
                    p.idle();
                }
                continue;
            }
            Err(e) => return Err(e),
        }
        let tag = msg.recv(&mut Patient(&stream))?;
        if tag == wire::QUIT {
            if let Some(p) = &mut s.plugin {
                p.deactivate();
            }
            return Ok(());
        }
        handle(tag, &mut msg, &mut out, &mut s);
        out.send(&mut &stream)?;
    }
}

fn failed(out: &mut Out, why: impl std::fmt::Display) {
    out.start(wire::FAILED).str(&why.to_string());
}

/// Answers one request into `out`.
fn handle(tag: u8, msg: &mut In, out: &mut Out, s: &mut Session) {
    if tag == wire::LOAD {
        match msg
            .description()
            .map_err(|e| e.to_string())
            .and_then(|d| crate::load(&d).map_err(|e| e.to_string()))
        {
            Ok(plugin) => {
                let params = plugin.params();
                let (i, sc, o) = plugin.channels();
                out.start(wire::LOADED)
                    .description(plugin.description())
                    .u32(i as u32)
                    .u32(sc as u32)
                    .u32(o as u32)
                    .u32(plugin.latency())
                    .u32(params.len() as u32);
                for p in &params {
                    out.param(p).f64(plugin.param(p.id).unwrap_or(p.default));
                }
                s.plugin = Some(plugin);
            }
            Err(e) => failed(out, e),
        }
        return;
    }
    let Some(plugin) = &mut s.plugin else {
        failed(out, "no plugin loaded");
        return;
    };
    let result: io::Result<()> = (|| {
        match tag {
            wire::ACTIVATE => {
                let rate = msg.f64()?;
                let frames = msg.u32()? as usize;
                match plugin.activate(rate, frames) {
                    Ok(()) => {
                        let (i, sc, o) = plugin.channels();
                        s.inputs = vec![vec![0.0; frames]; i];
                        s.sidechain = vec![vec![0.0; frames]; sc];
                        s.outputs = vec![vec![0.0; frames]; o];
                        out.start(wire::OK).u32(plugin.latency());
                    }
                    Err(e) => failed(out, e),
                }
            }
            wire::DEACTIVATE => {
                plugin.deactivate();
                out.start(wire::OK);
            }
            wire::SET_PARAM => {
                plugin.set_param(msg.u32()?, msg.f64()?);
                out.start(wire::OK);
            }
            wire::PARAM_TEXT => {
                let text = plugin.param_text(msg.u32()?, msg.f64()?);
                out.start(wire::TEXT)
                    .bool(text.is_some())
                    .str(text.as_deref().unwrap_or(""));
            }
            wire::SAVE_STATE => match plugin.save_state() {
                Ok(state) => {
                    out.start(wire::STATE).bytes(&state);
                }
                Err(e) => failed(out, e),
            },
            wire::LOAD_STATE => match plugin.load_state(msg.bytes()?) {
                Ok(()) => {
                    out.start(wire::OK);
                }
                Err(e) => failed(out, e),
            },
            wire::PROCESS => {
                let frames = msg.u32()? as usize;
                if s.outputs.first().is_some_and(|o| frames > o.len()) {
                    failed(out, "a block bigger than activated");
                    return Ok(());
                }
                let transport = msg.transport()?;
                msg.audio_into(&mut s.inputs, frames)?;
                msg.audio_into(&mut s.sidechain, frames)?;
                s.events.clear();
                msg.events(&mut s.events)?;
                for _ in 0..msg.u32()? {
                    plugin.set_param(msg.u32()?, msg.f64()?);
                }
                let ins: Vec<&[f32]> = s.inputs.iter().map(|c| &c[..frames]).collect();
                let side: Vec<&[f32]> = s.sidechain.iter().map(|c| &c[..frames]).collect();
                let mut outs: Vec<&mut [f32]> =
                    s.outputs.iter_mut().map(|c| &mut c[..frames]).collect();
                let r = plugin.process(
                    ProcessBuffers {
                        frames,
                        inputs: &ins,
                        sidechain: &side,
                        outputs: &mut outs,
                    },
                    &s.events,
                    transport,
                );
                out.start(wire::PROCESSED);
                match &r {
                    Ok(()) => out.bool(true),
                    Err(e) => out.bool(false).str(&e.0),
                };
                out.audio(outs.iter().map(|c| &**c), frames)
                    .events(plugin.output_events());
                let changes = plugin.take_param_changes();
                out.u32(changes.len() as u32);
                for c in &changes {
                    out.change(c);
                }
                out.u32(plugin.latency());
            }
            other => failed(out, format!("unknown request {other}")),
        }
        Ok(())
    })();
    if let Err(e) = result {
        failed(out, e);
    }
}
