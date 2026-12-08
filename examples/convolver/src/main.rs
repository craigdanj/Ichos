fn main() {
    if let Err(e) = ichos::standalone::run::<convolver::Convolver>() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
