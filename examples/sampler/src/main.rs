fn main() {
    if let Err(e) = ichos::standalone::run::<sampler::Sampler>() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
