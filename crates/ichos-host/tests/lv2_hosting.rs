//! LV2 hosting, against a plugin built from C here: a stereo gain with a
//! sidechain, MIDI through, a latency port, a bypass (`lv2:enabled`) port,
//! a worker and state. And against Ichos's own Poly Synth bundle, when it
//! has been built.

use ichos_core::audio_thread::{self, GuardedAllocator};
use ichos_core::{Event, EventKind, Transport};
use ichos_host::{HostedPlugin, PluginFormat, ProcessBuffers, describe, load, plugin_files};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

#[global_allocator]
static ALLOC: GuardedAllocator = GuardedAllocator(std::alloc::System);

const PLUGIN: &str = r#"
#include <stdint.h>
#include <stdbool.h>
#include <string.h>
#include <stdlib.h>
typedef struct { const char *uri; void *data; } feature_t;
typedef struct { void *handle; uint32_t (*map)(void *, const char *); } map_t;
typedef struct { void *handle; uint32_t (*schedule_work)(void *, uint32_t, const void *); } schedule_t;
typedef uint32_t (*respond_t)(void *, uint32_t, const void *);
typedef struct {
    uint32_t (*work)(void *, respond_t, void *, uint32_t, const void *);
    uint32_t (*work_response)(void *, uint32_t, const void *);
    uint32_t (*end_run)(void *);
} worker_t;
typedef uint32_t (*store_t)(void *, uint32_t, const void *, size_t, uint32_t, uint32_t);
typedef const void *(*retrieve_t)(void *, uint32_t, size_t *, uint32_t *, uint32_t *);
typedef struct {
    uint32_t (*save)(void *, store_t, void *, uint32_t, const feature_t *const *);
    uint32_t (*restore)(void *, retrieve_t, void *, uint32_t, const feature_t *const *);
} state_t;
typedef struct {
    const char *uri;
    void *(*instantiate)(const void *, double, const char *, const feature_t *const *);
    void (*connect_port)(void *, uint32_t, void *);
    void (*activate)(void *);
    void (*run)(void *, uint32_t);
    void (*deactivate)(void *);
    void (*cleanup)(void *);
    const void *(*extension_data)(const char *);
} descriptor_t;
typedef struct { uint32_t size, type; } atom_t;
typedef struct { int64_t frames; atom_t body; } atom_event_t;

typedef struct {
    float *in[2], *side, *out[2], *gain, *latency, *enabled;
    atom_t *midi_in, *midi_out;
    uint32_t midi_type, seq_type, int_type, last_key_urid;
    schedule_t *schedule;
    int32_t last_key, working;
    double rate;
} plug_t;

static void *instantiate(const void *d, double rate, const char *bundle, const feature_t *const *f) {
    plug_t *p = calloc(1, sizeof *p);
    map_t *map = NULL;
    for (; *f; f++) {
        if (!strcmp((*f)->uri, "http://lv2plug.in/ns/ext/urid#map")) map = (*f)->data;
        if (!strcmp((*f)->uri, "http://lv2plug.in/ns/ext/worker#schedule")) p->schedule = (*f)->data;
    }
    if (!map || !p->schedule) { free(p); return NULL; }
    p->midi_type = map->map(map->handle, "http://lv2plug.in/ns/ext/midi#MidiEvent");
    p->seq_type = map->map(map->handle, "http://lv2plug.in/ns/ext/atom#Sequence");
    p->int_type = map->map(map->handle, "http://lv2plug.in/ns/ext/atom#Int");
    p->last_key_urid = map->map(map->handle, "urn:example:last-key");
    p->last_key = -1;
    p->rate = rate;
    return p;
}
static void connect_port(void *h, uint32_t port, void *data) {
    plug_t *p = h;
    switch (port) {
        case 0: p->in[0] = data; break;
        case 1: p->in[1] = data; break;
        case 2: p->side = data; break;
        case 3: p->out[0] = data; break;
        case 4: p->out[1] = data; break;
        case 5: p->gain = data; break;
        case 6: p->latency = data; break;
        case 7: p->midi_in = data; break;
        case 8: p->midi_out = data; break;
        case 9: p->enabled = data; break;
    }
}
static void run(void *h, uint32_t n) {
    plug_t *p = h;
    float g = *p->enabled > 0.5f ? *p->gain : 1.0f;
    for (uint32_t i = 0; i < n; i++)
        for (int c = 0; c < 2; c++)
            p->out[c][i] = g * p->in[c][i] + p->side[i];
    *p->latency = 32;
    // MIDI through, and remember the last key through the worker
    uint32_t cap = p->midi_out->size;
    uint8_t *out = (uint8_t *)(p->midi_out + 1) + 8;
    uint32_t used = 8;
    uint8_t *in = (uint8_t *)(p->midi_in + 1) + 8;
    uint8_t *end = (uint8_t *)(p->midi_in + 1) + p->midi_in->size;
    while (in + sizeof(atom_event_t) <= end) {
        atom_event_t *e = (atom_event_t *)in;
        uint32_t step = sizeof(atom_event_t) + ((e->body.size + 7) & ~7u);
        if (used + step <= cap) { memcpy(out, e, step); out += step; used += step; }
        uint8_t *m = (uint8_t *)(e + 1);
        if (e->body.type == p->midi_type && (m[0] & 0xF0) == 0x90) {
            int32_t key = m[1];
            p->working = 1;
            p->schedule->schedule_work(p->schedule->handle, 4, &key);
        }
        in += step;
    }
    p->midi_out->type = p->seq_type;
    p->midi_out->size = used;
    memset(p->midi_out + 1, 0, 8);
}
static uint32_t work(void *h, respond_t respond, void *handle, uint32_t size, const void *data) {
    return respond(handle, size, data);
}
static uint32_t work_response(void *h, uint32_t size, const void *data) {
    plug_t *p = h;
    p->last_key = *(const int32_t *)data;
    return 0;
}
static uint32_t end_run(void *h) { ((plug_t *)h)->working = 0; return 0; }
static const worker_t worker = {work, work_response, end_run};
static uint32_t save(void *h, store_t store, void *sh, uint32_t flags, const feature_t *const *f) {
    plug_t *p = h;
    return store(sh, p->last_key_urid, &p->last_key, 4, p->int_type, 3);
}
static uint32_t restore(void *h, retrieve_t retrieve, void *sh, uint32_t flags, const feature_t *const *f) {
    plug_t *p = h;
    size_t size; uint32_t type, fl;
    const int32_t *v = retrieve(sh, p->last_key_urid, &size, &type, &fl);
    if (v && size == 4 && type == p->int_type) p->last_key = *v;
    return 0;
}
static const state_t state = {save, restore};
static const void *extension_data(const char *uri) {
    if (!strcmp(uri, "http://lv2plug.in/ns/ext/worker#interface")) return &worker;
    if (!strcmp(uri, "http://lv2plug.in/ns/ext/state#interface")) return &state;
    return NULL;
}
static void cleanup(void *h) { free(h); }
static const descriptor_t desc = {"urn:example:gain", instantiate, connect_port, NULL, run, NULL, cleanup, extension_data};
__attribute__((visibility("default"))) const descriptor_t *lv2_descriptor(uint32_t i) { return i == 0 ? &desc : NULL; }
__attribute__((visibility("default"))) int32_t last_key(void *h) { return ((plug_t *)h)->last_key; }
"#;

const MANIFEST: &str = r#"
@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
<urn:example:gain> a lv2:Plugin ; lv2:binary <gain.so> ; rdfs:seeAlso <gain.ttl> .
"#;

const TTL: &str = r#"
@prefix atom: <http://lv2plug.in/ns/ext/atom#> .
@prefix doap: <http://usefulinc.com/ns/doap#> .
@prefix foaf: <http://xmlns.com/foaf/0.1/> .
@prefix lv2: <http://lv2plug.in/ns/lv2core#> .
@prefix midi: <http://lv2plug.in/ns/ext/midi#> .
@prefix pprops: <http://lv2plug.in/ns/ext/port-props#> .
@prefix urid: <http://lv2plug.in/ns/ext/urid#> .
@prefix work: <http://lv2plug.in/ns/ext/worker#> .
@prefix state: <http://lv2plug.in/ns/ext/state#> .

<urn:example:gain> a lv2:Plugin , lv2:AmplifierPlugin ;
    doap:name "Example Gain" ;
    doap:maintainer [ foaf:name "Example Co" ] ;
    lv2:minorVersion 2 ; lv2:microVersion 5 ;
    lv2:requiredFeature urid:map , work:schedule ;
    lv2:extensionData work:interface , state:interface ;
    lv2:port [ a lv2:AudioPort , lv2:InputPort ; lv2:index 0 ; lv2:symbol "in_l" ; lv2:name "In L" ] ,
        [ a lv2:AudioPort , lv2:InputPort ; lv2:index 1 ; lv2:symbol "in_r" ; lv2:name "In R" ] ,
        [ a lv2:AudioPort , lv2:InputPort ; lv2:index 2 ; lv2:symbol "side" ; lv2:name "Side" ;
          lv2:portProperty lv2:isSideChain ] ,
        [ a lv2:AudioPort , lv2:OutputPort ; lv2:index 3 ; lv2:symbol "out_l" ; lv2:name "Out L" ] ,
        [ a lv2:AudioPort , lv2:OutputPort ; lv2:index 4 ; lv2:symbol "out_r" ; lv2:name "Out R" ] ,
        [ a lv2:ControlPort , lv2:InputPort ; lv2:index 5 ; lv2:symbol "gain" ; lv2:name "Gain" ;
          lv2:default 1.0 ; lv2:minimum 0.01 ; lv2:maximum 100.0 ; lv2:portProperty pprops:logarithmic ] ,
        [ a lv2:ControlPort , lv2:OutputPort ; lv2:index 6 ; lv2:symbol "latency" ; lv2:name "Latency" ;
          lv2:designation lv2:latency ] ,
        [ a atom:AtomPort , lv2:InputPort ; atom:bufferType atom:Sequence ; atom:supports midi:MidiEvent ;
          lv2:index 7 ; lv2:symbol "midi_in" ; lv2:name "MIDI In" ] ,
        [ a atom:AtomPort , lv2:OutputPort ; atom:bufferType atom:Sequence ; atom:supports midi:MidiEvent ;
          lv2:index 8 ; lv2:symbol "midi_out" ; lv2:name "MIDI Out" ] ,
        [ a lv2:ControlPort , lv2:InputPort ; lv2:index 9 ; lv2:symbol "enabled" ; lv2:name "Enabled" ;
          lv2:default 1 ; lv2:minimum 0 ; lv2:maximum 1 ; lv2:portProperty lv2:toggled ;
          lv2:designation lv2:enabled ] .
"#;

/// The plugin, compiled once: the tests run side by side, and rewriting the
/// file while another one loads it can hang the system's loader.
fn build() -> Option<PathBuf> {
    static BUILT: OnceLock<Option<PathBuf>> = OnceLock::new();
    BUILT.get_or_init(compile).clone()
}

fn compile() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("lv2 hosting");
    let bundle = root.join("Example Gain.lv2");
    std::fs::create_dir_all(&bundle).unwrap();
    std::fs::write(bundle.join("manifest.ttl"), MANIFEST).unwrap();
    std::fs::write(bundle.join("gain.ttl"), TTL).unwrap();
    let src = root.join("gain.c");
    std::fs::write(&src, PLUGIN).unwrap();
    let ok = Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(bundle.join("gain.so"))
        .arg(&src)
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        eprintln!("skipped: no C compiler");
    }
    ok.then_some(root)
}

fn note(time: u32, key: u8) -> Event {
    Event::new(
        time,
        EventKind::NoteOn {
            channel: 0,
            key,
            velocity: 0.5,
            note_id: -1,
        },
    )
}

/// One block: `x` in both inputs, `side` in the sidechain; returns the
/// left output.
fn block(p: &mut dyn HostedPlugin, x: f32, side: f32, events: &[Event]) -> Vec<f32> {
    let (n, input, sc) = (64, vec![x; 64], vec![side; 64]);
    let (mut l, mut r) = (vec![9.0; n], vec![9.0; n]);
    let ins: [&[f32]; 2] = [&input, &input];
    let sides: [&[f32]; 1] = [&sc];
    let mut outs: [&mut [f32]; 2] = [&mut l, &mut r];
    p.process(
        ProcessBuffers {
            frames: n,
            inputs: &ins,
            sidechain: &sides,
            outputs: &mut outs,
        },
        events,
        Transport::default(),
    )
    .unwrap();
    l
}

#[test]
fn an_lv2_plugin_is_found_described_and_run() {
    let Some(root) = build() else { return };
    let files = plugin_files(std::slice::from_ref(&root));
    assert_eq!(files.len(), 1, "{files:?}");
    let found = describe(&files[0]).unwrap();
    let d = &found[0];
    assert_eq!(d.format, PluginFormat::Lv2);
    assert_eq!(
        (
            d.id.as_str(),
            d.name.as_str(),
            d.vendor.as_str(),
            d.version.as_str()
        ),
        ("urn:example:gain", "Example Gain", "Example Co", "2.5")
    );
    assert!(!d.instrument);

    let mut p = load(d).unwrap();
    assert_eq!(p.channels(), (2, 1, 2));
    let params = p.params();
    let names: Vec<_> = params.iter().map(|p| (p.name.as_str(), p.bypass)).collect();
    assert_eq!(names, [("Gain", false), ("Enabled", true)]);
    let gain = &params[0];
    assert!(
        (gain.default - 0.5).abs() < 1e-6,
        "1.0 is half way, logarithmically"
    );

    p.activate(44_100.0, 256).unwrap();
    assert_eq!(block(&mut *p, 0.5, 0.0, &[])[0], 0.5);
    assert_eq!(p.latency(), 32);

    p.set_param(gain.id, 0.75); // 10x
    assert_eq!(p.param_text(gain.id, 0.75).as_deref(), Some("10.00"));
    let out = block(&mut *p, 0.5, 0.25, &[]);
    assert!((out[0] - 5.25).abs() < 1e-4, "{}", out[0]);

    // bypassed: the plugin's own gain is skipped
    let bypass = params[1].id;
    p.set_param(bypass, 1.0);
    assert_eq!(p.param(bypass), Some(1.0));
    assert_eq!(block(&mut *p, 0.5, 0.0, &[])[0], 0.5);
    p.set_param(bypass, 0.0);

    // MIDI goes through, and the worker records the key
    block(&mut *p, 0.0, 0.0, &[note(3, 60), note(10, 67)]);
    let echoed: Vec<_> = p.output_events().iter().map(|e| e.time).collect();
    assert_eq!(echoed, [3, 10]);

    // state: the control values and the plugin's own (the last key)
    let saved = p.save_state().unwrap();
    p.set_param(gain.id, 0.0);
    block(&mut *p, 0.0, 0.0, &[note(0, 40)]);
    p.load_state(&saved).unwrap();
    assert!((p.param(gain.id).unwrap() - 0.75).abs() < 1e-6);
    let again = p.save_state().unwrap();
    assert_eq!(again, saved, "the plugin got its last key (67) back");
    assert!(p.load_state(b"junk").is_err());

    // a new sample rate makes a new instance, keeping the state
    p.deactivate();
    p.activate(96_000.0, 512).unwrap();
    assert_eq!(p.save_state().unwrap(), saved);
    let out = block(&mut *p, 0.5, 0.0, &[]);
    assert!((out[0] - 5.0).abs() < 1e-4);
}

#[test]
fn running_an_lv2_plugin_does_not_allocate() {
    let Some(root) = build() else { return };
    let mut p = load(&describe(root.join("Example Gain.lv2")).unwrap()[0]).unwrap();
    let gain = p.params()[0].id;
    p.activate(48_000.0, 64).unwrap();
    audio_thread::set_mode(audio_thread::GuardMode::Warn);
    assert!(audio_thread::is_installed());

    let input = [0.5f32; 64];
    let (mut l, mut r) = ([0.0f32; 64], [0.0f32; 64]);
    let notes = [note(3, 60), note(10, 67)];
    let before = audio_thread::violations();
    for i in 0..50 {
        let _scope = audio_thread::enter();
        p.set_param(gain, f64::from(i) / 50.0);
        p.process(
            ProcessBuffers {
                frames: 64,
                inputs: &[&input, &input],
                sidechain: &[&input],
                outputs: &mut [&mut l, &mut r],
            },
            &notes,
            Transport::default(),
        )
        .unwrap();
        assert_eq!(p.output_events().len(), 2);
    }
    assert_eq!(audio_thread::violations(), before);
}

#[test]
fn ichos_poly_synth_plays_as_lv2() {
    let bundle =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/bundled/Ichos Poly Synth.lv2");
    if !bundle.exists() {
        eprintln!("skipped: build the Poly Synth example's LV2 bundle first");
        return;
    }
    let found = describe(&bundle).unwrap();
    let d = &found[0];
    assert!(d.instrument);
    assert_eq!(d.name, "Ichos Poly Synth");
    let mut p = load(d).unwrap();
    assert_eq!(p.channels(), (0, 0, 2));
    assert!(p.params().iter().any(|p| p.name == "Cutoff"));
    p.activate(48_000.0, 512).unwrap();
    let mut peak = 0.0f32;
    for i in 0..20 {
        let (mut l, mut r) = (vec![0.0; 512], vec![0.0; 512]);
        let mut outs: [&mut [f32]; 2] = [&mut l, &mut r];
        let events = if i == 0 {
            vec![note(0, 60)]
        } else {
            Vec::new()
        };
        p.process(
            ProcessBuffers {
                frames: 512,
                inputs: &[],
                sidechain: &[],
                outputs: &mut outs,
            },
            &events,
            Transport::default(),
        )
        .unwrap();
        peak = l.iter().fold(peak, |m, s| m.max(s.abs()));
    }
    assert!(peak > 0.01, "a note sounds (peak {peak})");
    let state = p.save_state().unwrap();
    p.load_state(&state).unwrap();
}
