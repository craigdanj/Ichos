//! The audio-thread guard with its allocator installed, as the `ichos` crate
//! installs it in debug builds. One test, since the mode is process-wide.

use ichos_core::audio_thread::{self, GuardMode, GuardedAllocator};
use ichos_core::wrapper::{ParamTable, Shell};
use ichos_core::{Buffer, Plugin, PluginInfo, ProcessContext, ProcessStatus, Transport, render};
use ichos_params::NoParams;
use std::sync::Arc;

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator::system();

/// Passes audio through; allocates (and frees) a Vec in process when `leaky`,
/// or only inside `allow` when `polite`.
#[derive(Default)]
struct Test {
    leaky: bool,
    polite: bool,
}

impl Plugin for Test {
    const INFO: PluginInfo = PluginInfo {
        name: "Test",
        vendor: "Ichos",
        id: "dev.ichos.test.guard",
        input_channels: 1,
        output_channels: 1,
        ..PluginInfo::effect()
    };
    type Params = NoParams;
    fn params(&self) -> Arc<NoParams> {
        Arc::new(NoParams)
    }
    fn process(
        &mut self,
        buffer: &mut Buffer<'_, '_>,
        _: &mut ProcessContext<'_>,
    ) -> ProcessStatus {
        if self.leaky {
            let v = std::hint::black_box(vec![0.5f32; buffer.frames()]);
            buffer.channel_mut(0)[0] = v[0];
        }
        if self.polite {
            audio_thread::allow(|| drop(std::hint::black_box(vec![1u8; 16])));
        }
        buffer.channel_mut(0).fill(0.25);
        ProcessStatus::Normal
    }
}

fn shell(plugin: Test) -> Shell<Test> {
    let (table, _) = ParamTable::for_plugin(plugin.params());
    let mut shell = Shell::new(plugin, Arc::new(table));
    assert!(shell.prepare(48_000.0, 64, true));
    shell
}

#[test]
fn catches_allocations_in_process() {
    // allocating outside process is fine, and the allocator is live
    let _fine = std::hint::black_box(vec![1u8; 100]);
    assert!(audio_thread::is_installed());
    let start = audio_thread::violations();

    // a clean plugin, and one that allocates only on purpose: nothing
    audio_thread::set_mode(GuardMode::Panic);
    render(&mut Test::default(), 48_000.0, 64, 1000, &[]);
    render(
        &mut Test {
            polite: true,
            ..Test::default()
        },
        48_000.0,
        64,
        1000,
        &[],
    );
    assert_eq!(audio_thread::violations(), start);

    // warn: each block's allocation and free counted, the render carries on
    audio_thread::set_mode(GuardMode::Warn);
    let out = render(
        &mut Test {
            leaky: true,
            ..Test::default()
        },
        48_000.0,
        64,
        640,
        &[],
    );
    assert_eq!(out[0], vec![0.25; 640]);
    assert_eq!(audio_thread::violations(), start + 2 * 10);

    // panic: render fails as soon as process returns
    audio_thread::set_mode(GuardMode::Panic);
    let failed = std::panic::catch_unwind(|| {
        render(
            &mut Test {
                leaky: true,
                ..Test::default()
            },
            48_000.0,
            64,
            640,
            &[],
        )
    });
    let message = failed.unwrap_err();
    let message = message.downcast_ref::<&str>().copied().unwrap_or_default();
    assert!(message.contains("real-time violation"), "{message}");
    assert!(
        !audio_thread::is_audio_thread(),
        "the scope is closed after the panic"
    );

    // in a wrapper (the same shell CLAP, VST3, LV2 and AU use): the plugin
    // is silenced, as after any panic in process, and the host carries on
    let mut s = shell(Test {
        leaky: true,
        ..Test::default()
    });
    s.begin(32);
    s.run(Transport::default());
    assert!(s.failed());
    assert_eq!(s.output(0), &[0.0; 32]);
    let mut clean = shell(Test::default());
    clean.begin(32);
    clean.run(Transport::default());
    assert!(!clean.failed());
    assert_eq!(clean.output(0), &[0.25; 32]);

    // off: still counted (an editor can show it) but nothing else happens
    audio_thread::set_mode(GuardMode::Off);
    let before = audio_thread::violations();
    render(
        &mut Test {
            leaky: true,
            ..Test::default()
        },
        48_000.0,
        64,
        64,
        &[],
    );
    assert_eq!(audio_thread::violations(), before + 2);
    assert!(audio_thread::total_violations() >= before + 2);

    // and ichos's own blocking calls are caught too
    audio_thread::set_mode(GuardMode::Warn);
    let undo = ichos_core::UndoHistory::default();
    let before = audio_thread::violations();
    {
        let _scope = audio_thread::enter();
        audio_thread::allow(|| undo.can_undo());
        let _ = undo.can_undo();
    }
    assert!(audio_thread::violations() > before);
}
