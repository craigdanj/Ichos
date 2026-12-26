//! A plugin that panics in `process` leaves a report, and the host goes on.

use ichos_core::wrapper::{ParamTable, Shell, report_crashes};
use ichos_core::*;
use ichos_params::NoParams;
use std::process::Command;
use std::sync::Arc;

#[derive(Default)]
struct Broken;

impl Plugin for Broken {
    const INFO: PluginInfo = PluginInfo {
        name: "Broken",
        vendor: "Test",
        id: "test.broken",
        url: "https://example.com/help",
        ..PluginInfo::effect()
    };
    type Params = NoParams;

    fn params(&self) -> Arc<NoParams> {
        Arc::new(NoParams)
    }

    fn process(&mut self, buffer: &mut Buffer, _: &mut ProcessContext) -> ProcessStatus {
        let empty: Vec<f32> = Vec::new();
        buffer.channel_mut(0)[0] = empty[buffer.frames()];
        ProcessStatus::Normal
    }
}

/// Runs in a process of its own: it changes how that one panics.
#[test]
#[ignore = "run by the test below"]
fn crash() {
    report_crashes(Broken::INFO, "CLAP");
    let mut shell = Shell::new(
        Broken,
        Arc::new(ParamTable::for_plugin(Arc::new(NoParams)).0),
    );
    assert!(shell.prepare(48_000.0, 64, true));
    for _ in 0..3 {
        shell.begin(64);
        shell.run(Transport::default());
        assert!(shell.failed());
    }
    // the report is written in the background
    std::thread::sleep(std::time::Duration::from_secs(2));
}

#[test]
fn a_crash_leaves_a_report() {
    let dir = std::env::temp_dir().join(format!("ichos-crashes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let run = |reports: &std::ffi::OsStr| {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "crash"])
            .env("ICHOS_CRASH_REPORTS", reports)
            .output()
            .unwrap()
            .status;
        assert!(status.success(), "the host goes on");
    };
    run(dir.as_os_str());
    let reports: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
    assert_eq!(reports.len(), 1, "one crash, one report");
    let text = std::fs::read_to_string(reports[0].path()).unwrap();
    for part in [
        "Broken 0.1.0 stopped working",
        "https://example.com/help",
        "index out of bounds: the len is 0 but the index is 64",
        "crash_reports.rs:",
        "the audio thread, in process()",
        "Broken (test.broken), CLAP",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
    // the backtrace, where each system writes names in its own way
    let ours = |l: &str| l.contains("crash_reports::") && l.contains("::process");
    assert!(text.lines().any(ours), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
    run("off".as_ref());
    assert!(!dir.exists());
}
