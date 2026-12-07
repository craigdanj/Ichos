fn main() {
    if let Err(e) = ichos::standalone::run::<delay::Delay>() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
