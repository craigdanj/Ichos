//! A ready-made scan helper for `ichos_host::IsolatedScan::helper`: ship it
//! next to your host, if you'd rather not start the host's own executable
//! as the helper.

fn main() {
    ichos_host::scan_helper_main();
    eprintln!("ichos-scan-helper: started by ichos_host::IsolatedScan, not by hand");
    std::process::exit(2);
}
