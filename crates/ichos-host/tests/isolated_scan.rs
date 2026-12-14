//! Scanning in helper processes, against small CLAP libraries built from C
//! here: one that works, one that crashes while loading, one that hangs, one
//! that prints to standard output, and a file that isn't a library.

use ichos_host::{IsolatedScan, PluginFormat, ScanFailure};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const PLUGIN: &str = r#"
#include <stdint.h>
#include <stdbool.h>
#include <string.h>
#include <stdlib.h>
#include <stdio.h>
#include <unistd.h>
typedef struct { uint32_t major, minor, revision; } version_t;
typedef struct {
    version_t clap_version;
    const char *id, *name, *vendor, *url, *manual_url, *support_url, *version, *description;
    const char *const *features;
} descriptor_t;
typedef struct factory {
    uint32_t (*count)(const struct factory *);
    const descriptor_t *(*descriptor)(const struct factory *, uint32_t);
    const void *(*create)(const struct factory *, const void *, const char *);
} factory_t;
typedef struct {
    version_t clap_version;
    bool (*init)(const char *);
    void (*deinit)(void);
    const void *(*get_factory)(const char *);
} entry_t;
static const char *const features[] = {"instrument", "synthesizer", NULL};
static const descriptor_t desc = {{1, 2, 0}, "com.example.tab\tsynth", "Tab\tSynth", "Example", "", "", "", "1.0", "", features};
static uint32_t count(const factory_t *f) { return 1; }
static const descriptor_t *descriptor(const factory_t *f, uint32_t i) { return i == 0 ? &desc : NULL; }
static const void *create(const factory_t *f, const void *h, const char *id) { return NULL; }
static const factory_t factory = {count, descriptor, create};
static bool init(const char *path) {
#if MODE == 1
    abort();
#elif MODE == 2
    sleep(100);
#elif MODE == 3
    printf("hello from a chatty plugin\n\x01ichos-scan\tplugin\tbogus\n");
    fflush(stdout);
#endif
    return true;
}
static void deinit(void) {}
static const void *get_factory(const char *id) { return strcmp(id, "clap.plugin-factory") == 0 ? &factory : NULL; }
__attribute__((visibility("default"))) const entry_t clap_entry = {{1, 2, 0}, init, deinit, get_factory};
"#;

fn build(dir: &Path, name: &str, mode: u32) -> Option<PathBuf> {
    let src = dir.join(format!("{name}.c"));
    let out = dir.join(format!("{name}.clap"));
    std::fs::write(&src, PLUGIN).unwrap();
    let ok = Command::new("cc")
        .args(["-shared", "-fPIC", &format!("-DMODE={mode}"), "-o"])
        .arg(&out)
        .arg(&src)
        .status()
        .is_ok_and(|s| s.success());
    ok.then_some(out)
}

#[test]
fn crashing_and_hanging_plugins_are_reported_not_fatal() {
    if cfg!(target_os = "windows") {
        return;
    }
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("isolated-scan");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let Some(good) = build(&dir, "good", 0) else {
        eprintln!("no C compiler: skipping");
        return;
    };
    let crash = build(&dir, "crash", 1).unwrap();
    let hang = build(&dir, "hang", 2).unwrap();
    let chatty = build(&dir, "chatty", 3).unwrap();
    let junk = dir.join("junk.clap");
    std::fs::write(&junk, b"not a library").unwrap();

    let start = Instant::now();
    let report = IsolatedScan::new()
        .helper(env!("CARGO_BIN_EXE_ichos-scan-helper"))
        .timeout(Duration::from_secs(3))
        .scan(std::slice::from_ref(&dir));
    // the hang is cut off at the timeout, while the others run alongside it
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "took {:?}",
        start.elapsed()
    );

    // the good and chatty plugins, with tabs in their text intact and the
    // chatty one's own output ignored
    let mut found: Vec<_> = report
        .plugins
        .iter()
        .map(|p| (p.path.clone(), p.name.clone()))
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            (chatty.clone(), "Tab\tSynth".to_owned()),
            (good.clone(), "Tab\tSynth".to_owned())
        ]
    );
    let p = &report.plugins[0];
    assert_eq!(
        (
            p.format,
            p.id.as_str(),
            p.vendor.as_str(),
            p.version.as_str(),
            p.instrument
        ),
        (
            PluginFormat::Clap,
            "com.example.tab\tsynth",
            "Example",
            "1.0",
            true
        )
    );

    let why = |path: &Path| {
        report
            .failures
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, w)| w.clone())
    };
    assert!(
        matches!(why(&crash), Some(ScanFailure::Crashed(_))),
        "{:?}",
        why(&crash)
    );
    assert_eq!(why(&hang), Some(ScanFailure::TimedOut));
    assert!(
        matches!(why(&junk), Some(ScanFailure::Error(_))),
        "{:?}",
        why(&junk)
    );
    assert_eq!(report.failures.len(), 3);
    // describing the good one in this process agrees
    assert_eq!(
        &ichos_host::describe(&good).unwrap()[0],
        report.plugins.iter().find(|p| p.path == good).unwrap()
    );

    // a helper that can't start fails every file, without panicking
    let report = IsolatedScan::new()
        .helper(dir.join("no-such-helper"))
        .scan_files(&[good]);
    assert!(matches!(&report.failures[..], [(_, ScanFailure::Error(_))]));
}
