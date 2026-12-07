fn main() {
    if let Err(e) = ichos::standalone::run::<poly_synth::PolySynth>() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
