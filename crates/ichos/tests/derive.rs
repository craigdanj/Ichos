use ichos::params::{BoolParam, FloatParam, FloatRange, IntParam, Params, validate};

#[derive(Params)]
struct Filter {
    cutoff: FloatParam,
    resonance: FloatParam,
}

#[derive(Params)]
struct Synth {
    voices: IntParam,
    #[param(nested)]
    filter: Filter,
    #[param(skip)]
    #[allow(dead_code)]
    cache: Vec<f32>,
    mono: BoolParam,
}

#[test]
fn derive_lists_fields_in_order_and_flattens_nested() {
    let synth = Synth {
        voices: IntParam::new("voices", "Voices", 8, 1..=16),
        filter: Filter {
            cutoff: FloatParam::new(
                "cutoff",
                "Cutoff",
                1000.0,
                FloatRange::skewed_around(20.0, 20_000.0, 1_000.0),
            ),
            resonance: FloatParam::new(
                "res",
                "Resonance",
                0.7,
                FloatRange::Linear {
                    min: 0.5,
                    max: 10.0,
                },
            ),
        },
        cache: Vec::new(),
        mono: BoolParam::new("mono", "Mono", false),
    };
    let ids: Vec<&str> = synth.list().iter().map(|p| p.id()).collect();
    assert_eq!(ids, ["voices", "cutoff", "res", "mono"]);
    validate(&synth).unwrap();
    assert_eq!(synth.find("res").unwrap().name(), "Resonance");
}
