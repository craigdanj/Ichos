//! Plugins in helper processes, against a small CLAP plugin built from C
//! here: it halves its input, crashes when the input reaches 100 and hangs
//! when it reaches 50.

use ichos_core::Transport;
use ichos_core::audio_thread::{self, GuardedAllocator};
use ichos_host::graph::{Graph, Processor};
use ichos_host::sandbox::{Sandbox, Sandboxed};
use ichos_host::{HostedPlugin, ProcessBuffers, describe};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator(std::alloc::System);

const PLUGIN: &str = r#"
#include <stdint.h>
#include <stdbool.h>
#include <string.h>
#include <stdlib.h>
#include <unistd.h>
typedef struct { uint32_t major, minor, revision; } version_t;
typedef struct {
    version_t clap_version;
    const char *id, *name, *vendor, *url, *manual_url, *support_url, *version, *description;
    const char *const *features;
} descriptor_t;
typedef struct { float **data32; double **data64; uint32_t channel_count, latency; uint64_t constant_mask; } audio_buffer_t;
typedef struct {
    int64_t steady_time;
    uint32_t frames_count;
    const void *transport;
    const audio_buffer_t *audio_inputs;
    audio_buffer_t *audio_outputs;
    uint32_t audio_inputs_count, audio_outputs_count;
    const void *in_events, *out_events;
} process_t;
typedef struct plugin {
    const descriptor_t *desc;
    void *data;
    bool (*init)(const struct plugin *);
    void (*destroy)(const struct plugin *);
    bool (*activate)(const struct plugin *, double, uint32_t, uint32_t);
    void (*deactivate)(const struct plugin *);
    bool (*start_processing)(const struct plugin *);
    void (*stop_processing)(const struct plugin *);
    void (*reset)(const struct plugin *);
    int32_t (*process)(const struct plugin *, const process_t *);
    const void *(*get_extension)(const struct plugin *, const char *);
    void (*on_main_thread)(const struct plugin *);
} plugin_t;
typedef struct { uint32_t id; char name[256]; uint32_t flags, channel_count; const char *port_type; uint32_t in_place_pair; } port_info_t;
typedef struct {
    uint32_t (*count)(const plugin_t *, bool);
    bool (*get)(const plugin_t *, uint32_t, bool, port_info_t *);
} audio_ports_t;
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

static const char *const features[] = {"audio-effect", NULL};
static const descriptor_t desc = {{1, 2, 0}, "com.example.fragile", "Fragile", "Example", "", "", "", "1.0", "", features};

static bool p_init(const plugin_t *p) { return true; }
static void p_destroy(const plugin_t *p) { free((void *)p); }
static bool p_activate(const plugin_t *p, double r, uint32_t a, uint32_t b) { return true; }
static void p_nothing(const plugin_t *p) {}
static bool p_start(const plugin_t *p) { return true; }
static int32_t p_process(const plugin_t *p, const process_t *pr) {
    float x = pr->audio_inputs[0].data32[0][0];
    if (x >= 100.0f) abort();
    if (x >= 50.0f) sleep(5);
    for (uint32_t c = 0; c < 2; c++)
        for (uint32_t i = 0; i < pr->frames_count; i++)
            pr->audio_outputs[0].data32[c][i] = 0.5f * pr->audio_inputs[0].data32[c][i];
    return 1;
}
static uint32_t ports_count(const plugin_t *p, bool in) { return 1; }
static bool ports_get(const plugin_t *p, uint32_t i, bool in, port_info_t *info) {
    memset(info, 0, sizeof *info);
    info->id = in ? 0 : 1;
    strcpy(info->name, in ? "In" : "Out");
    info->flags = 1;
    info->channel_count = 2;
    info->port_type = "stereo";
    info->in_place_pair = 0xffffffff;
    return true;
}
static const audio_ports_t ports = {ports_count, ports_get};
static const void *p_ext(const plugin_t *p, const char *id) { return strcmp(id, "clap.audio-ports") == 0 ? &ports : NULL; }

static uint32_t count(const factory_t *f) { return 1; }
static const descriptor_t *descriptor(const factory_t *f, uint32_t i) { return i == 0 ? &desc : NULL; }
static const void *create(const factory_t *f, const void *h, const char *id) {
    if (strcmp(id, desc.id) != 0) return NULL;
    plugin_t *p = calloc(1, sizeof *p);
    p->desc = &desc;
    p->init = p_init; p->destroy = p_destroy; p->activate = p_activate; p->deactivate = p_nothing;
    p->start_processing = p_start; p->stop_processing = p_nothing; p->reset = p_nothing;
    p->process = p_process; p->get_extension = p_ext; p->on_main_thread = p_nothing;
    return p;
}
static const factory_t factory = {count, descriptor, create};
static bool init(const char *path) { return true; }
static void deinit(void) {}
static const void *get_factory(const char *id) { return strcmp(id, "clap.plugin-factory") == 0 ? &factory : NULL; }
__attribute__((visibility("default"))) const entry_t clap_entry = {{1, 2, 0}, init, deinit, get_factory};
"#;

/// The plugin, compiled once: the tests run side by side, and rewriting the
/// file while another one loads it can hang the system's loader.
fn build() -> Option<PathBuf> {
    static BUILT: OnceLock<Option<PathBuf>> = OnceLock::new();
    BUILT.get_or_init(compile).clone()
}

fn compile() -> Option<PathBuf> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sandbox");
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("fragile.c");
    let out = dir.join("fragile.clap");
    std::fs::write(&src, PLUGIN).unwrap();
    let ok = Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(&out)
        .arg(&src)
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        eprintln!("skipped: no C compiler");
    }
    ok.then_some(out)
}

fn sandbox() -> Sandbox {
    Sandbox::new()
        .helper(env!("CARGO_BIN_EXE_ichos-scan-helper"))
        .process_timeout(Duration::from_millis(300))
}

fn load() -> Option<Sandboxed> {
    let file = build()?;
    let found = describe(&file).expect("describe");
    Some(sandbox().load(&found[0]).expect("load in a helper"))
}

/// One block of `x` on both channels; returns the left output.
fn block(p: &mut dyn HostedPlugin, x: f32, frames: usize) -> (Result<(), String>, Vec<f32>) {
    let input = vec![x; frames];
    let (mut l, mut r) = (vec![9.0; frames], vec![9.0; frames]);
    let ins: [&[f32]; 2] = [&input, &input];
    let mut outs: [&mut [f32]; 2] = [&mut l, &mut r];
    let result = p.process(
        ProcessBuffers {
            frames,
            inputs: &ins,
            sidechain: &[],
            outputs: &mut outs,
        },
        &[],
        Transport::default(),
    );
    (result.map_err(|e| e.0), l)
}

#[test]
fn a_sandboxed_plugin_processes_like_a_loaded_one() {
    let Some(mut p) = load() else { return };
    assert_eq!(p.description().name, "Fragile");
    assert_eq!(p.channels(), (2, 0, 2));
    assert_ne!(p.helper_id(), Some(std::process::id()));
    p.activate(48_000.0, 512).unwrap();
    let (r, out) = block(&mut p, 0.8, 512);
    assert_eq!(r, Ok(()));
    assert!(out.iter().all(|&s| s == 0.4));

    // a round trip, measured
    let start = Instant::now();
    for _ in 0..200 {
        assert!(block(&mut p, 0.2, 256).0.is_ok());
    }
    let each = start.elapsed() / 200;
    eprintln!("a 256-frame stereo block through the helper: {each:?}");
    assert!(each < Duration::from_millis(5), "{each:?} a block");
}

#[test]
fn processing_through_the_helper_doesnt_allocate() {
    let Some(mut p) = load() else { return };
    assert!(audio_thread::is_installed());
    p.activate(48_000.0, 512).unwrap();
    let input = vec![0.25f32; 512];
    let (mut l, mut r) = (vec![0.0; 512], vec![0.0; 512]);
    assert!(block(&mut p, 0.25, 512).0.is_ok()); // warm up
    let before = audio_thread::violations();
    for frames in [512, 64, 333, 1, 512] {
        let _guard = audio_thread::enter();
        let ins: [&[f32]; 2] = [&input[..frames], &input[..frames]];
        let mut outs: [&mut [f32]; 2] = [&mut l[..frames], &mut r[..frames]];
        p.process(
            ProcessBuffers {
                frames,
                inputs: &ins,
                sidechain: &[],
                outputs: &mut outs,
            },
            &[],
            Transport::default(),
        )
        .unwrap();
    }
    assert_eq!(audio_thread::violations(), before);
    assert_eq!(l[0], 0.125);
}

#[test]
fn a_crash_goes_silent_and_restarts() {
    let Some(mut p) = load() else { return };
    p.activate(48_000.0, 512).unwrap();
    let first = p.helper_id();
    let (r, out) = block(&mut p, 100.0, 64);
    let why = r.unwrap_err();
    // Windows may hold on to a crashed process while it writes a report
    let held = cfg!(windows) && why.contains("stopped responding");
    assert!(why.contains("exited") || held, "{why}");
    assert!(out.iter().all(|&s| s == 0.0), "outputs are silent");
    assert!(p.crashed().is_some());
    // later blocks stay silent without asking the helper
    assert!(block(&mut p, 0.5, 64).0.is_err());

    p.restart().unwrap();
    assert!(p.crashed().is_none());
    assert_ne!(p.helper_id(), first);
    let (r, out) = block(&mut p, 0.5, 64);
    assert_eq!(r, Ok(()));
    assert_eq!(out[0], 0.25);
}

#[test]
fn a_hang_is_cut_off_at_the_timeout() {
    let Some(mut p) = load() else { return };
    p.activate(48_000.0, 512).unwrap();
    let start = Instant::now();
    let (r, out) = block(&mut p, 50.0, 64);
    let took = start.elapsed();
    assert!(r.unwrap_err().contains("stopped responding"));
    assert!(out.iter().all(|&s| s == 0.0));
    assert!(took < Duration::from_secs(2), "took {took:?}");
}

#[test]
fn a_sandboxed_plugin_fits_in_a_graph() {
    let Some(p) = load() else { return };
    let mut graph = Graph::new(2, 2);
    let a = graph.add(Box::new(p) as Box<dyn HostedPlugin>);
    graph.connect_all(Graph::INPUT, a).unwrap();
    graph.connect_all(a, Graph::OUTPUT).unwrap();
    Processor::activate(&mut graph, 48_000.0, 128).unwrap();
    let (r, out) = block_graph(&mut graph, 0.5);
    assert!(r.is_ok());
    assert_eq!(out[0], 0.25);
}

fn block_graph(g: &mut Graph, x: f32) -> (Result<(), String>, Vec<f32>) {
    let input = vec![x; 128];
    let (mut l, mut r) = (vec![0.0; 128], vec![0.0; 128]);
    let ins: [&[f32]; 2] = [&input, &input];
    let mut outs: [&mut [f32]; 2] = [&mut l, &mut r];
    let res = g.process(&ins, &mut outs, &[], Transport::default());
    (res.map_err(|e| e.0), l)
}

#[test]
fn a_helper_that_isnt_one_is_an_error() {
    let Some(file) = build() else { return };
    let found = describe(&file).unwrap();
    let e = Sandbox::new()
        .helper(if cfg!(windows) {
            "hostname.exe"
        } else {
            "/usr/bin/true"
        })
        .load_timeout(Duration::from_secs(5))
        .load(&found[0])
        .unwrap_err();
    assert!(e.0.contains("exited before starting"), "{e}");
}
