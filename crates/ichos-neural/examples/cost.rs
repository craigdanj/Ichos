//! How much of a core a capture takes: `cargo run --release -p ichos-neural
//! --example cost -- amp.nam`, or without a file, a network of the usual size.

use ichos_neural::AmpModel;
use std::time::Instant;

/// The standard network of the first generation, with weights that do little.
fn standard() -> String {
    let dilations = "[1,2,4,8,16,32,64,128,256,512]";
    let layers = |input, channels, head, bias| {
        format!(
            r#"{{"input_size":{input},"condition_size":1,"channels":{channels},"head_size":{head},
            "head_bias":{bias},"kernel_size":3,"dilations":{dilations},"activation":"Tanh","gated":false}}"#
        )
    };
    let weights = vec!["0.01"; 13_802].join(",");
    format!(
        r#"{{"version":"0.5.0","architecture":"WaveNet","weights":[{weights}],
        "config":{{"layers":[{},{}],"head":null,"head_scale":0.02}}}}"#,
        layers(1, 16, 8, false),
        layers(16, 8, 1, true),
    )
}

fn main() -> Result<(), ichos_neural::ModelError> {
    let mut model = match std::env::args().nth(1) {
        Some(path) => AmpModel::read(path.as_ref())?,
        None => AmpModel::from_json(&standard(), 1.0)?,
    };
    let rate = model.info().sample_rate;
    let mut audio: Vec<f32> = (0..(10.0 * rate) as usize)
        .map(|i| (i as f32 * 0.03).sin() * 0.3)
        .collect();
    let start = Instant::now();
    model.process(&mut audio);
    let part = start.elapsed().as_secs_f64() / 10.0;
    println!("{:.1} % of a core", part * 100.0);
    Ok(())
}
