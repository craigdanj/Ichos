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
    /// Above zero while the host renders offline.
    pub free_wheel: u32,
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
        // last, so that older sessions' port numbers still fit
        let free_wheel = take(1).start;
        Self {
            audio_in,
            sidechain,
            audio_out,
            midi_in,
            midi_out,
            params,
            latency,
            free_wheel,
        }
    }

    pub fn port_count(&self) -> u32 {
        self.free_wheel + 1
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
    let mut manifest = format!(
        "@prefix lv2: <http://lv2plug.in/ns/lv2core#> .\n\
         @prefix pset: <http://lv2plug.in/ns/ext/presets#> .\n\
         @prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\n\
         <{uri}>\n    a lv2:Plugin ;\n    lv2:binary <{binary}> ;\n    rdfs:seeAlso <{stem}.ttl> .\n"
    );

    let mut plugin = P::default();
    let has_editor = plugin.editor().is_some();
    let custom = plugin.state();
    let (table, _params) = ParamTable::for_plugin(plugin.params());
    let layout = Layout::new::<P>(table.len());
    let info = P::INFO;
    let class = match info.kind {
        PluginKind::Instrument => "lv2:InstrumentPlugin",
        PluginKind::Effect => "lv2:Plugin",
        PluginKind::MidiEffect => "lv2:MIDIPlugin",
        _ => "lv2:Plugin",
    };

    let mut t = String::new();
    t.push_str(
        "@prefix atom: <http://lv2plug.in/ns/ext/atom#> .\n\
         @prefix doap: <http://usefulinc.com/ns/doap#> .\n\
         @prefix foaf: <http://xmlns.com/foaf/0.1/> .\n\
         @prefix lv2: <http://lv2plug.in/ns/lv2core#> .\n\
         @prefix midi: <http://lv2plug.in/ns/ext/midi#> .\n\
         @prefix pg: <http://lv2plug.in/ns/ext/port-groups#> .\n\
         @prefix pprops: <http://lv2plug.in/ns/ext/port-props#> .\n\
         @prefix pset: <http://lv2plug.in/ns/ext/presets#> .\n\
         @prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .\n\
         @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
         @prefix state: <http://lv2plug.in/ns/ext/state#> .\n\
         @prefix ui: <http://lv2plug.in/ns/extensions/ui#> .\n\
         @prefix urid: <http://lv2plug.in/ns/ext/urid#> .\n\
         @prefix units: <http://lv2plug.in/ns/extensions/units#> .\n\
         @prefix xsd: <http://www.w3.org/2001/XMLSchema#> .\n\n",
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
    // for MIDI and for saving state (parameters, MIDI learn, the plugin's own)
    let _ = writeln!(t, "    lv2:requiredFeature urid:map ;");
    let _ = writeln!(t, "    lv2:extensionData state:interface ;");
    if has_editor {
        let _ = writeln!(t, "    ui:ui <{}> ;", crate::ui::ui_uri::<P>());
    }

    let mut ports = Vec::new();
    let mut used = Vec::new();
    let audio = |ports: &mut Vec<String>,
                 used: &mut Vec<String>,
                 index: u32,
                 input: bool,
                 name: &str,
                 side: bool,
                 role: Option<&str>| {
        let dir = if input {
            "lv2:InputPort"
        } else {
            "lv2:OutputPort"
        };
        let sym = symbol(&name.to_lowercase(), used);
        let mut extra = String::new();
        if side {
            extra.push_str(" ;\n        lv2:portProperty lv2:isSideChain");
        }
        if let Some(role) = role {
            let _ = write!(extra, " ;\n        lv2:designation pg:{role}");
        }
        ports.push(format!(
            "    [\n        a lv2:AudioPort , {dir} ;\n        lv2:index {index} ;\n        lv2:symbol \"{sym}\" ;\n        lv2:name \"{name}\"{extra}\n    ]"
        ));
    };
    // ports of a layout the plugin named get its speakers' names and roles
    let speakers = |layout: ichos_core::ChannelLayout, set: bool| {
        move |n: usize| {
            let speaker = layout.speakers().get(n).copied().filter(|_| set);
            let label = speaker
                .map(|s| s.short_name())
                .filter(|l| !l.is_empty() && *l != "ACN");
            (label, speaker.and_then(|s| s.lv2_role()))
        }
    };
    let ins = speakers(
        info.input_layout(),
        info.input_layout != ichos_core::ChannelLayout::Auto,
    );
    let outs = speakers(
        info.output_layout(),
        info.output_layout != ichos_core::ChannelLayout::Auto,
    );
    for (n, i) in layout.audio_in.clone().enumerate() {
        let (label, role) = ins(n);
        let name = label.map_or_else(|| format!("In {}", n + 1), |l| format!("In {l}"));
        audio(&mut ports, &mut used, i, true, &name, false, role);
    }
    for (n, i) in layout.sidechain.clone().enumerate() {
        audio(
            &mut ports,
            &mut used,
            i,
            true,
            &format!("Sidechain {}", n + 1),
            true,
            None,
        );
    }
    for (n, i) in layout.audio_out.clone().enumerate() {
        let (label, role) = outs(n);
        let name = label.map_or_else(|| format!("Out {}", n + 1), |l| format!("Out {l}"));
        audio(&mut ports, &mut used, i, false, &name, false, role);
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
    let mut symbols = Vec::new();
    for (n, port) in layout.params.clone().enumerate() {
        let Some(p) = table.get(n) else { continue };
        let sym = symbol(p.first_id(), &mut used);
        ports.push(control_port(p, port, table.is_bypass(p.hash()), &sym));
        symbols.push(sym);
    }
    ports.push(format!(
        "    [\n        a lv2:ControlPort , lv2:OutputPort ;\n        lv2:index {} ;\n        lv2:symbol \"{}\" ;\n        lv2:name \"Latency\" ;\n        lv2:designation lv2:latency ;\n        lv2:portProperty lv2:reportsLatency , lv2:integer ;\n        lv2:minimum 0 ;\n        lv2:maximum 192000 ;\n        units:unit units:frame\n    ]",
        layout.latency,
        symbol("latency", &mut used)
    ));
    ports.push(format!(
        "    [\n        a lv2:ControlPort , lv2:InputPort ;\n        lv2:index {} ;\n        lv2:symbol \"{}\" ;\n        lv2:name \"Free wheeling\" ;\n        lv2:designation lv2:freeWheeling ;\n        lv2:portProperty lv2:toggled , lv2:integer , pprops:notOnGUI ;\n        lv2:default 0 ;\n        lv2:minimum 0 ;\n        lv2:maximum 1\n    ]",
        layout.free_wheel,
        symbol("free_wheel", &mut used)
    ));
    let _ = writeln!(t, "    lv2:port\n{} .", ports.join(" ,\n"));

    if has_editor {
        let class = if cfg!(target_os = "macos") {
            "ui:CocoaUI"
        } else if cfg!(target_os = "windows") {
            "ui:WindowsUI"
        } else {
            "ui:X11UI"
        };
        let _ = writeln!(
            t,
            "\n<{}>\n    a {class} ;\n    ui:binary <{binary}> ;\n    \
             lv2:requiredFeature ui:parent , <http://lv2plug.in/ns/ext/instance-access> ;\n    \
             lv2:optionalFeature ui:resize , ui:touch , ui:idleInterface ;\n    \
             lv2:extensionData ui:idleInterface .",
            crate::ui::ui_uri::<P>()
        );
    }

    // factory presets, for the host's preset menu
    for (n, preset) in P::factory_presets().iter().enumerate() {
        let Ok(values) = preset.values(table.params()) else {
            continue;
        };
        let preset_uri = format!("{uri}#preset-{n}");
        let _ = writeln!(
            manifest,
            "\n<{preset_uri}>\n    a pset:Preset ;\n    lv2:appliesTo <{uri}> ;\n    rdfs:seeAlso <{stem}.ttl> ."
        );
        let ports: Vec<String> = values
            .iter()
            .enumerate()
            .filter_map(|(i, &v)| {
                let p = table.get(i)?;
                let plain = if table.is_bypass(p.hash()) {
                    1.0
                } else {
                    p.host_plain_of(v)
                };
                Some(format!(
                    "[ lv2:symbol \"{}\" ; pset:value {plain:?} ]",
                    symbols.get(i)?
                ))
            })
            .collect();
        let _ = write!(
            t,
            "\n<{preset_uri}>\n    a pset:Preset ;\n    lv2:appliesTo <{uri}> ;\n    rdfs:label \"{}\" ;\n    lv2:port {}",
            escape(&preset.name),
            ports.join(" ,\n        ")
        );
        // the plugin's own state rides along under its own key, so loading a
        // preset leaves MIDI learn links alone
        if let (Some(state), Some(_)) = (&preset.state, &custom) {
            let _ = write!(
                t,
                " ;\n    state:state [ <{}> \"{}\"^^xsd:base64Binary ]",
                crate::instance::PRESET_STATE_KEY,
                base64(state)
            );
        }
        t.push_str(" .\n");
    }
    (manifest, t)
}

fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn control_port(p: &dyn Param, index: u32, bypass: bool, sym: &str) -> String {
    if bypass {
        // LV2's standard bypass is "enabled", the opposite way round.
        return format!(
            "    [\n        a lv2:ControlPort , lv2:InputPort ;\n        lv2:index {index} ;\n        lv2:symbol \"{sym}\" ;\n        lv2:name \"Enabled\" ;\n        lv2:designation lv2:enabled ;\n        lv2:portProperty lv2:toggled , lv2:integer ;\n        lv2:default 1 ;\n        lv2:minimum 0 ;\n        lv2:maximum 1\n    ]"
        );
    }
    let (min, max, default) = (
        p.host_plain_of(0.0),
        p.host_plain_of(1.0),
        p.host_plain_of(p.default_normalized()),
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

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_core::{Buffer, ChannelLayout, PluginInfo, ProcessContext, ProcessStatus};
    use ichos_params::{FloatParam, FloatRange, NoParams, Params};
    use std::sync::Arc;

    #[derive(Default)]
    struct Bed;
    impl Plugin for Bed {
        const INFO: PluginInfo = PluginInfo {
            name: "Bed",
            id: "dev.ichos.test.bed",
            ..PluginInfo::effect()
        }
        .with_layouts(ChannelLayout::Stereo, ChannelLayout::Surround51);
        type Params = NoParams;
        fn params(&self) -> Arc<NoParams> {
            Arc::new(NoParams)
        }
        fn process(&mut self, _: &mut Buffer<'_, '_>, _: &mut ProcessContext<'_>) -> ProcessStatus {
            ProcessStatus::Normal
        }
    }

    /// Its parameters are called what the wrapper's own ports are.
    struct Clash(Arc<ClashParams>);
    struct ClashParams([FloatParam; 3]);
    impl Params for ClashParams {
        fn list(&self) -> Vec<&dyn Param> {
            self.0.iter().map(|p| p as &dyn Param).collect()
        }
    }
    impl Default for Clash {
        fn default() -> Self {
            let range = FloatRange::Linear { min: 0.0, max: 1.0 };
            let param = |id| FloatParam::new(id, id, 0.0, range);
            let [a, b] = ["latency", "free_wheel"].map(param);
            // percent now, and "wet" up to 1 in version 1
            let percent = FloatRange::Linear {
                min: 0.0,
                max: 100.0,
            };
            let mix = FloatParam::new("mix", "Mix", 50.0, percent)
                .renamed_from(&["wet"])
                .rescaled_in(2, range, |v| v * 100.0, |v| v / 100.0);
            Self(Arc::new(ClashParams([a, b, mix])))
        }
    }
    impl Plugin for Clash {
        const INFO: PluginInfo = PluginInfo {
            name: "Clash",
            id: "dev.ichos.test.clash",
            ..PluginInfo::effect()
        };
        type Params = ClashParams;
        fn params(&self) -> Arc<ClashParams> {
            self.0.clone()
        }
        fn process(&mut self, _: &mut Buffer<'_, '_>, _: &mut ProcessContext<'_>) -> ProcessStatus {
            ProcessStatus::Normal
        }
    }

    #[test]
    fn no_two_ports_share_a_symbol() {
        let (_, plugin) = ttl::<Clash>("clash.so");
        let symbols = plugin.split("lv2:symbol \"").skip(1);
        let mut symbols: Vec<&str> = symbols.filter_map(|s| s.split('"').next()).collect();
        assert!(symbols.contains(&"latency") && symbols.contains(&"free_wheel"));
        let count = symbols.len();
        symbols.sort_unstable();
        symbols.dedup();
        assert_eq!(symbols.len(), count, "{symbols:?}");
    }

    #[test]
    fn a_renamed_and_rescaled_parameter_keeps_its_port() {
        let (_, plugin) = ttl::<Clash>("clash.so");
        let at = plugin.find("lv2:symbol \"wet\"").expect("the first name");
        let port = &plugin[at..at + plugin[at..].find(']').unwrap()];
        for line in [
            "name \"Mix\"",
            "default 0.5 ",
            "minimum 0.0 ",
            "maximum 1.0",
        ] {
            assert!(port.contains(&format!("lv2:{line}")), "{line}: {port}");
        }
    }

    #[test]
    fn surround_ports_carry_speaker_roles() {
        let (_, plugin) = ttl::<Bed>("bed.so");
        assert!(plugin.contains("@prefix pg:"));
        assert!(plugin.contains("lv2:name \"In L\" ;\n        lv2:designation pg:left"));
        assert!(
            plugin
                .contains("lv2:name \"Out LFE\" ;\n        lv2:designation pg:lowFrequencyEffects")
        );
        assert!(plugin.contains("lv2:designation pg:rearRight"));
        assert_eq!(
            plugin.matches("a lv2:AudioPort , lv2:OutputPort").count(),
            6
        );
    }
}
