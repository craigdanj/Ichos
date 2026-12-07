use ichos_core::wrapper::ParamTable;
use ichos_core::{Plugin, PluginKind};
use ichos_params::Param;
use std::fmt::Write;

/// The LV2 URI for `P`, derived from its ID.
pub fn plugin_uri<P: Plugin>() -> String {
    format!("urn:ichos:{}", P::INFO.id)
}

/// Port indices, in the order the TTL declares them.
#[derive(Debug, Clone)]
pub(crate) struct Layout {
    pub audio_in: std::ops::Range<u32>,
    pub sidechain: std::ops::Range<u32>,
    pub audio_out: std::ops::Range<u32>,
    pub midi_in: Option<u32>,
    pub midi_out: Option<u32>,
    pub params: std::ops::Range<u32>,
    pub latency: u32,
}

impl Layout {
    pub fn new<P: Plugin>(param_count: usize) -> Self {
        let i = P::INFO;
        let mut n = 0u32;
        let mut take = |count: u32| {
            let r = n..n + count;
            n += count;
            r
        };
        let audio_in = take(i.input_channels);
        let sidechain = take(i.sidechain_channels);
        let audio_out = take(i.output_channels);
        let midi_in = i.wants_midi.then(|| take(1).start);
        let midi_out = i.produces_midi.then(|| take(1).start);
        let params = take(param_count as u32);
        let latency = take(1).start;
        Self {
            audio_in,
            sidechain,
            audio_out,
            midi_in,
            midi_out,
            params,
            latency,
        }
    }

    pub fn port_count(&self) -> u32 {
        self.latency + 1
    }
}

/// LV2 symbols must match `[A-Za-z_][A-Za-z0-9_]*` and be unique.
fn symbol(id: &str, used: &mut Vec<String>) -> String {
    let mut s: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if s.is_empty() || s.starts_with(|c: char| c.is_ascii_digit()) {
        s.insert(0, '_');
    }
    let mut unique = s.clone();
    let mut n = 2;
    while used.contains(&unique) {
        unique = format!("{s}_{n}");
        n += 1;
    }
    used.push(unique.clone());
    unique
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Generates `manifest.ttl` and the plugin's own `.ttl` for a bundle whose
/// binary is called `binary`.
pub fn ttl<P: Plugin>(binary: &str) -> (String, String) {
    let uri = plugin_uri::<P>();
    let stem = ttl_name::<P>();
    let manifest = format!(
        "@prefix lv2: <http://lv2plug.in/ns/lv2core#> .\n\
         @prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\n\
         <{uri}>\n    a lv2:Plugin ;\n    lv2:binary <{binary}> ;\n    rdfs:seeAlso <{stem}.ttl> .\n"
    );

    let plugin = P::default();
    let (table, _params) = ParamTable::for_plugin(plugin.params());
    let layout = Layout::new::<P>(table.len());
    let info = P::INFO;
    let class = match info.kind {
        PluginKind::Instrument => "lv2:InstrumentPlugin",
        PluginKind::Effect => "lv2:Plugin",
    };

    let mut t = String::new();
    t.push_str(
        "@prefix atom: <http://lv2plug.in/ns/ext/atom#> .\n\
         @prefix doap: <http://usefulinc.com/ns/doap#> .\n\
         @prefix foaf: <http://xmlns.com/foaf/0.1/> .\n\
         @prefix lv2: <http://lv2plug.in/ns/lv2core#> .\n\
         @prefix midi: <http://lv2plug.in/ns/ext/midi#> .\n\
         @prefix pprops: <http://lv2plug.in/ns/ext/port-props#> .\n\
         @prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         @prefix urid: <http://lv2plug.in/ns/ext/urid#> .\n\
         @prefix units: <http://lv2plug.in/ns/extensions/units#> .\n\n",
    );
    let _ = writeln!(
        t,
        "<{uri}>\n    a {class} ;\n    doap:name \"{}\" ;",
        escape(info.name)
    );
    let _ = writeln!(
        t,
        "    doap:license <https://opensource.org/licenses/MIT> ;"
    );
    let _ = writeln!(
        t,
        "    doap:maintainer [ foaf:name \"{}\" ] ;",
        escape(info.vendor)
    );
    let _ = writeln!(t, "    lv2:optionalFeature lv2:hardRTCapable ;");
    if info.wants_midi || info.produces_midi {
        let _ = writeln!(t, "    lv2:requiredFeature urid:map ;");
    }

    let mut ports = Vec::new();
    let mut used = Vec::new();
    let audio = |ports: &mut Vec<String>,
                 used: &mut Vec<String>,
                 index: u32,
                 input: bool,
                 name: &str,
                 side: bool| {
        let dir = if input {
            "lv2:InputPort"
        } else {
            "lv2:OutputPort"
        };
        let sym = symbol(&name.to_lowercase(), used);
        let extra = if side {
            " ;\n        lv2:portProperty lv2:isSideChain"
        } else {
            ""
        };
        ports.push(format!(
            "    [\n        a lv2:AudioPort , {dir} ;\n        lv2:index {index} ;\n        lv2:symbol \"{sym}\" ;\n        lv2:name \"{name}\"{extra}\n    ]"
        ));
    };
    for (n, i) in layout.audio_in.clone().enumerate() {
        audio(
            &mut ports,
            &mut used,
            i,
            true,
            &format!("In {}", n + 1),
            false,
        );
    }
    for (n, i) in layout.sidechain.clone().enumerate() {
        audio(
            &mut ports,
            &mut used,
            i,
            true,
            &format!("Sidechain {}", n + 1),
            true,
        );
    }
    for (n, i) in layout.audio_out.clone().enumerate() {
        audio(
            &mut ports,
            &mut used,
            i,
            false,
            &format!("Out {}", n + 1),
            false,
        );
    }
    for (index, input) in [(layout.midi_in, true), (layout.midi_out, false)] {
        let Some(index) = index else { continue };
        let dir = if input {
            "lv2:InputPort"
        } else {
            "lv2:OutputPort"
        };
        let sym = symbol(if input { "midi_in" } else { "midi_out" }, &mut used);
        let designation = if input {
            " ;\n        lv2:designation lv2:control"
        } else {
            ""
        };
        ports.push(format!(
            "    [\n        a atom:AtomPort , {dir} ;\n        atom:bufferType atom:Sequence ;\n        atom:supports midi:MidiEvent ;\n        lv2:index {index} ;\n        lv2:symbol \"{sym}\" ;\n        lv2:name \"MIDI {}\"{designation}\n    ]",
            if input { "In" } else { "Out" }
        ));
    }
    for (n, port) in layout.params.clone().enumerate() {
        let Some(p) = table.get(n) else { continue };
        ports.push(control_port(p, port, table.is_bypass(p.hash()), &mut used));
    }
    ports.push(format!(
        "    [\n        a lv2:ControlPort , lv2:OutputPort ;\n        lv2:index {} ;\n        lv2:symbol \"latency\" ;\n        lv2:name \"Latency\" ;\n        lv2:designation lv2:latency ;\n        lv2:portProperty lv2:reportsLatency , lv2:integer ;\n        lv2:minimum 0 ;\n        lv2:maximum 192000 ;\n        units:unit units:frame\n    ]",
        layout.latency
    ));
    let _ = writeln!(t, "    lv2:port\n{} .", ports.join(" ,\n"));
    (manifest, t)
}

fn control_port(p: &dyn Param, index: u32, bypass: bool, used: &mut Vec<String>) -> String {
    let sym = symbol(p.id(), used);
    if bypass {
        // LV2's standard bypass is "enabled", the opposite way round.
        return format!(
            "    [\n        a lv2:ControlPort , lv2:InputPort ;\n        lv2:index {index} ;\n        lv2:symbol \"{sym}\" ;\n        lv2:name \"Enabled\" ;\n        lv2:designation lv2:enabled ;\n        lv2:portProperty lv2:toggled , lv2:integer ;\n        lv2:default 1 ;\n        lv2:minimum 0 ;\n        lv2:maximum 1\n    ]"
        );
    }
    let (min, max, default) = (
        p.plain_of(0.0),
        p.plain_of(1.0),
        p.plain_of(p.default_normalized()),
    );
    let mut props = Vec::new();
    let mut scale_points = String::new();
    if let Some(steps) = p.step_count() {
        props.push("lv2:integer".to_string());
        if steps == 1 && p.format_normalized(1.0) == "On" {
            props.push("lv2:toggled".into());
        } else if p.format_normalized(0.0).parse::<f32>().is_err() {
            props.push("lv2:enumeration".into());
            let points: Vec<String> = (0..=steps)
                .map(|i| {
                    let n = i as f32 / steps as f32;
                    format!(
                        "[ rdfs:label \"{}\" ; rdf:value {} ]",
                        escape(&p.format_normalized(n)),
                        p.plain_of(n)
                    )
                })
                .collect();
            scale_points = format!(" ;\n        lv2:scalePoint {}", points.join(" , "));
        }
    }
    let props = if props.is_empty() {
        String::new()
    } else {
        format!(" ;\n        lv2:portProperty {}", props.join(" , "))
    };
    let fmt = |v: f32| {
        if v.fract() == 0.0 {
            format!("{v:.1}")
        } else {
            format!("{v}")
        }
    };
    format!(
        "    [\n        a lv2:ControlPort , lv2:InputPort ;\n        lv2:index {index} ;\n        lv2:symbol \"{sym}\" ;\n        lv2:name \"{}\" ;\n        lv2:default {} ;\n        lv2:minimum {} ;\n        lv2:maximum {}{props}{scale_points}\n    ]",
        escape(p.name()),
        fmt(default),
        fmt(min),
        fmt(max)
    )
}

/// The plugin TTL's file name, without extension.
pub(crate) fn ttl_name<P: Plugin>() -> String {
    let mut used = Vec::new();
    symbol(P::INFO.name, &mut used)
}
