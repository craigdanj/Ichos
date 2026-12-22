//! `ichos-rack`: a window for chaining plugins and playing them live.

fn main() {
    // this executable doubles as the helper sandboxed plugins run in
    ichos_host::scan_helper_main();
    eprintln!("ichos-rack: the window comes next");
}
