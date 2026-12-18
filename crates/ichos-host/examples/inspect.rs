//! Loads a plugin and puts it through its paces.
//!
//! `cargo run -p ichos-host --example inspect -- <plugin.clap|plugin.vst3> [--all] [--editor <x11-window-id>]`
//!
//! A file can hold several plugins; `--all` inspects each, not just the first.

use ichos_core::{Event, EventKind, ParentWindow, Transport};
use ichos_host::{ProcessBuffers, describe, load};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let path = args
        .get(1)
        .ok_or("usage: inspect <plugin> [--all] [--editor <x11-window-id>]")?;
    let found = describe(path)?;
    let count = if args.iter().any(|a| a == "--all") {
        found.len()
    } else {
        1
    };
    if found.is_empty() {
        return Err("no plugins in that file".into());
    }
    let mut failed = 0;
    for desc in &found[..count] {
        if let Err(e) = inspect(desc, &args) {
            println!("FAILED: {e}");
            failed += 1;
        }
    }
    if count > 1 {
        println!("{} of {count} plugins passed", count - failed);
    }
    if failed > 0 {
        Err(format!("{failed} failed").into())
    } else {
        Ok(())
    }
}

fn inspect(
    desc: &ichos_host::PluginDescription,
    args: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "{} by {} ({:?}, instrument: {}, id {})",
        desc.name, desc.vendor, desc.format, desc.instrument, desc.id
    );

    let mut plugin = load(desc)?;
    let (ins, side, outs) = plugin.channels();
    println!("channels: {ins} in, {side} sidechain, {outs} out");
    let params = plugin.params();
    println!("{} parameters:", params.len());
    for p in &params {
        let value = plugin.param(p.id).unwrap_or(0.0);
        let text = plugin.param_text(p.id, value).unwrap_or_default();
        println!(
            "  {:>10} {:<12} = {text}{}",
            p.id,
            p.name,
            if p.bypass { " (bypass)" } else { "" }
        );
    }

    plugin.activate(48_000.0, 512)?;
    let mut rms = 0.0f64;
    let mut out = vec![vec![0.0f32; 512]; outs];
    let input = vec![vec![0.25f32; 512]; ins];
    let sidechain = vec![vec![0.0f32; 512]; side];
    for block in 0..40 {
        let events = if block == 0 && desc.instrument {
            vec![Event::new(
                10,
                EventKind::NoteOn {
                    channel: 0,
                    key: 57,
                    velocity: 0.9,
                    note_id: -1,
                },
            )]
        } else {
            Vec::new()
        };
        let ins: Vec<&[f32]> = input.iter().map(Vec::as_slice).collect();
        let side: Vec<&[f32]> = sidechain.iter().map(Vec::as_slice).collect();
        let mut outs: Vec<&mut [f32]> = out.iter_mut().map(Vec::as_mut_slice).collect();
        let transport = Transport {
            playing: true,
            tempo: Some(120.0),
            position_samples: Some(block * 512),
            ..Default::default()
        };
        plugin.process(
            ProcessBuffers {
                frames: 512,
                inputs: &ins,
                sidechain: &side,
                outputs: &mut outs,
            },
            &events,
            transport,
        )?;
        rms += out
            .iter()
            .flat_map(|c| c.iter())
            .map(|s| (*s as f64).powi(2))
            .sum::<f64>();
    }
    let rms = (rms / (40.0 * 512.0 * outs.max(1) as f64)).sqrt();
    println!(
        "rendered 40 blocks, output RMS {rms:.4}, all finite: {}",
        out.iter().flatten().all(|s| s.is_finite())
    );

    if let Some(p) = params
        .iter()
        .find(|p| !p.bypass && p.steps == 0 && p.automatable)
    {
        plugin.set_param(p.id, 0.123);
        // Changes made while active reach the processor in the next block.
        let mut outs: Vec<&mut [f32]> = out.iter_mut().map(Vec::as_mut_slice).collect();
        let ins: Vec<&[f32]> = input.iter().map(Vec::as_slice).collect();
        plugin.process(
            ProcessBuffers {
                frames: 64,
                inputs: &ins,
                sidechain: &[],
                outputs: &mut outs,
            },
            &[],
            Transport::default(),
        )?;
        let state = plugin.save_state()?;
        plugin.set_param(p.id, 0.9);
        plugin.load_state(&state)?;
        let back = plugin.param(p.id).unwrap_or(-1.0);
        println!(
            "state: {} bytes, '{}' restored to {back:.3} (expected 0.123)",
            state.len(),
            p.name
        );
    }

    if let Some(i) = args.iter().position(|a| a == "--editor") {
        let id = u64::from_str_radix(args[i + 1].trim_start_matches("0x"), 16)?;
        let (w, h) = plugin.open_editor(ParentWindow::X11(id))?;
        println!("editor open at {w}x{h}");
        for _ in 0..120 {
            plugin.idle();
            std::thread::sleep(std::time::Duration::from_millis(33));
        }
        plugin.close_editor();
        println!("editor closed");
    }
    plugin.deactivate();
    println!("done");
    Ok(())
}
