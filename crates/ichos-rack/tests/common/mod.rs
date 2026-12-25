//! A CLAP plugin built from C for the rack's tests: it halves its input,
//! and crashes when the input reaches 100. `CHANNELS` 1 or 2.

#![allow(dead_code)]

use ichos_host::{PluginDescription, describe};
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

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
static const descriptor_t desc = {{1, 2, 0}, "com.example.half" NAME, "Half" NAME, "Example", "", "", "", "1.0", "", features};

static bool p_init(const plugin_t *p) { return true; }
static void p_destroy(const plugin_t *p) { free((void *)p); }
static bool p_activate(const plugin_t *p, double r, uint32_t a, uint32_t b) { return true; }
static void p_nothing(const plugin_t *p) {}
static bool p_start(const plugin_t *p) { return true; }
static int32_t p_process(const plugin_t *p, const process_t *pr) {
    if (pr->audio_inputs[0].data32[0][0] >= 100.0f) abort();
    for (uint32_t c = 0; c < CHANNELS; c++)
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
    info->channel_count = CHANNELS;
    info->port_type = CHANNELS == 1 ? "mono" : "stereo";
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

/// Builds the plugin with `channels` (1 or 2); `None` without a C compiler.
/// Compiled once each: the tests run side by side, and rewriting the file
/// while another one loads it can hang the system's loader.
pub fn half(channels: u32) -> Option<PluginDescription> {
    static BUILT: [OnceLock<Option<PluginDescription>>; 2] = [OnceLock::new(), OnceLock::new()];
    BUILT[channels as usize - 1]
        .get_or_init(|| compile(channels))
        .clone()
}

fn compile(channels: u32) -> Option<PluginDescription> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("rack");
    std::fs::create_dir_all(&dir).unwrap();
    let name = if channels == 1 { " mono" } else { "" };
    let src = dir.join(format!("half{channels}.c"));
    let out = dir.join(format!("half{channels}.clap"));
    std::fs::write(&src, PLUGIN).unwrap();
    let ok = Command::new("cc")
        .args([
            "-shared",
            "-fPIC",
            &format!("-DCHANNELS={channels}"),
            &format!("-DNAME=\"{name}\""),
            "-o",
        ])
        .arg(&out)
        .arg(&src)
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        eprintln!("skipped: no C compiler");
        return None;
    }
    Some(describe(&out).unwrap().remove(0))
}
