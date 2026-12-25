//! Parameter changes pass between the host and a CLAP plugin without
//! allocating on the audio thread, against a small plugin built from C
//! here: it sends every change it gets straight back.

use ichos_core::Transport;
use ichos_core::audio_thread::{self, GuardedAllocator};
use ichos_host::{HostedPlugin, ParamChange, ProcessBuffers, describe, load};
use std::path::{Path, PathBuf};
use std::process::Command;

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator(std::alloc::System);

const PLUGIN: &str = r#"
#include <stdint.h>
#include <stdbool.h>
#include <string.h>
#include <stdlib.h>
typedef struct { uint32_t major, minor, revision; } version_t;
typedef struct {
    version_t clap_version;
    const char *id, *name, *vendor, *url, *manual_url, *support_url, *version, *description;
    const char *const *features;
} descriptor_t;
typedef struct { uint32_t size, time; uint16_t space_id, type; uint32_t flags; } header_t;
typedef struct in_events {
    void *ctx;
    uint32_t (*size)(const struct in_events *);
    const header_t *(*get)(const struct in_events *, uint32_t);
} in_events_t;
typedef struct out_events {
    void *ctx;
    bool (*try_push)(const struct out_events *, const header_t *);
} out_events_t;
typedef struct {
    int64_t steady_time;
    uint32_t frames_count;
    const void *transport, *audio_inputs;
    void *audio_outputs;
    uint32_t audio_inputs_count, audio_outputs_count;
    const in_events_t *in_events;
    const out_events_t *out_events;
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
typedef struct {
    uint32_t id, flags;
    void *cookie;
    char name[256], module[1024];
    double min, max, def;
} param_info_t;
typedef struct {
    uint32_t (*count)(const plugin_t *);
    bool (*get_info)(const plugin_t *, uint32_t, param_info_t *);
    bool (*get_value)(const plugin_t *, uint32_t, double *);
    bool (*value_to_text)(const plugin_t *, uint32_t, double, char *, uint32_t);
    bool (*text_to_value)(const plugin_t *, uint32_t, const char *, double *);
    void (*flush)(const plugin_t *, const in_events_t *, const out_events_t *);
} params_t;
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
static const descriptor_t desc = {{1, 2, 0}, "com.example.echo", "Echo", "Example", "", "", "", "1.0", "", features};

static bool p_init(const plugin_t *p) { return true; }
static void p_destroy(const plugin_t *p) { free((void *)p); }
static bool p_activate(const plugin_t *p, double r, uint32_t a, uint32_t b) { return true; }
static void p_nothing(const plugin_t *p) {}
static bool p_start(const plugin_t *p) { return true; }
static void p_flush(const plugin_t *p, const in_events_t *in, const out_events_t *out) {
    for (uint32_t i = 0; i < in->size(in); i++) out->try_push(out, in->get(in, i));
}
static int32_t p_process(const plugin_t *p, const process_t *pr) {
    p_flush(p, pr->in_events, pr->out_events);
    return 1;
}
static uint32_t params_count(const plugin_t *p) { return 1; }
static bool params_info(const plugin_t *p, uint32_t i, param_info_t *info) {
    memset(info, 0, sizeof *info);
    info->id = 7;
    strcpy(info->name, "Gain");
    info->max = 10.0;
    return true;
}
static bool params_value(const plugin_t *p, uint32_t id, double *v) { *v = 0; return true; }
static const params_t params = {params_count, params_info, params_value, NULL, NULL, p_flush};
static const void *p_ext(const plugin_t *p, const char *id) { return strcmp(id, "clap.params") == 0 ? &params : NULL; }

static uint32_t count(const factory_t *f) { return 1; }
static const descriptor_t *descriptor(const factory_t *f, uint32_t i) { return i == 0 ? &desc : NULL; }
static const void *create(const factory_t *f, const void *h, const char *id) {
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

fn build() -> Option<PathBuf> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("clap-params");
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("echo.c");
    let out = dir.join("echo.clap");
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

#[test]
fn parameter_changes_do_not_allocate() {
    let Some(file) = build() else { return };
    let found = describe(&file).expect("describe");
    let mut p: Box<dyn HostedPlugin> = load(&found[0]).expect("load");
    p.activate(48_000.0, 64).expect("activate");
    audio_thread::set_mode(audio_thread::GuardMode::Warn);
    assert!(audio_thread::is_installed());

    let before = audio_thread::violations();
    for i in 0..50u32 {
        let v = f64::from(i) / 50.0;
        {
            let _scope = audio_thread::enter();
            // automation: a few changes, then the block they are for
            for k in 0..4 {
                p.set_param(7, if k == 3 { v } else { 0.0 });
            }
            let buffers = ProcessBuffers {
                frames: 64,
                inputs: &[],
                sidechain: &[],
                outputs: &mut [],
            };
            p.process(buffers, &[], Transport::default()).unwrap();
        }
        // the main thread picks them up, as a host does between blocks
        let got = p.take_param_changes();
        assert_eq!(got.len(), 4);
        assert!(matches!(got[3], ParamChange::Set(7, x) if (x - v).abs() < 1e-9));
        assert!(p.take_param_changes().is_empty());
    }
    assert_eq!(audio_thread::violations(), before);
}
