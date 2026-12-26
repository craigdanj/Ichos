//! `cargo ichos dev` on a tiny app that notes when it opens and quits.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// `LISTENS`: quits when its input closes, like an `ichos-standalone` app.
/// Otherwise once a file called `close` exists.
const APP: &str = r#"
use std::io::Write;
const VERSION: u32 = VERSION_HERE;
const LISTENS: bool = LISTENS_HERE;
fn note(what: &str) {
    let mut log = std::fs::OpenOptions::new().append(true).create(true).open("log").unwrap();
    writeln!(log, "{what} {VERSION} {}", include_str!("../name.txt").trim()).unwrap();
}
fn main() {
    assert_eq!(std::env::args().nth(1).as_deref(), Some("--fresh"));
    note("opened");
    if LISTENS {
        std::io::copy(&mut std::io::stdin(), &mut std::io::sink()).unwrap();
    } else {
        while !std::path::Path::new("close").exists() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    note("quit");
}
"#;

struct Dev {
    dir: PathBuf,
    child: Child,
}

impl Dev {
    /// Waits for the last lines of the app's log to be `lines`.
    fn expect(&mut self, lines: &[&str]) {
        let deadline = Instant::now() + Duration::from_secs(90);
        loop {
            let log = std::fs::read_to_string(self.dir.join("log")).unwrap_or_default();
            let all: Vec<&str> = log.lines().collect();
            if all.ends_with(lines) {
                return;
            }
            let status = self.child.try_wait().unwrap();
            assert!(status.is_none() || lines.last().unwrap().starts_with("quit"));
            assert!(
                Instant::now() < deadline,
                "wanted {lines:?} last in {all:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Checks that nothing happens for a while.
    fn expect_nothing(&self, a_while: Duration) {
        let log = || std::fs::read_to_string(self.dir.join("log")).unwrap();
        let before = log();
        std::thread::sleep(a_while);
        assert_eq!(log(), before);
    }

    fn write(&self, file: &str, text: &str) {
        write(&self.dir, file, text);
    }

    fn app(&self, version: u32, listens: bool) {
        self.write("src/main.rs", &app(version, listens));
    }
}

impl Drop for Dev {
    fn drop(&mut self) {
        // so that no app is left waiting, whatever failed
        let _ = std::fs::write(self.dir.join("close"), "");
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn app(version: u32, listens: bool) -> String {
    APP.replace("VERSION_HERE", &version.to_string())
        .replace("LISTENS_HERE", &listens.to_string())
}

fn write(dir: &Path, file: &str, text: &str) {
    let path = dir.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn saving_a_file_opens_the_new_version() {
    // a space in the path, as in "Dawn of Drums"
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("dev app");
    let _ = std::fs::remove_dir_all(&dir);
    write(
        &dir,
        "Cargo.toml",
        "[package]\nname = \"tiny\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n",
    );
    write(&dir, "name.txt", "a");
    write(&dir, "src/main.rs", &app(1, true));
    let child = Command::new(env!("CARGO_BIN_EXE_cargo-ichos"))
        .args(["ichos", "dev", "--", "--fresh"])
        .current_dir(&dir)
        .env("CARGO_TARGET_DIR", dir.join("target"))
        // these are for this test, not the app
        .env_remove("RUSTFLAGS")
        .stdin(Stdio::null())
        .spawn()
        .unwrap();
    let mut dev = Dev { dir, child };
    dev.expect(&["opened 1 a"]);

    dev.app(2, true);
    dev.expect(&["quit 1 a", "opened 2 a"]);

    // a file that isn't code, but is built in
    dev.write("name.txt", "b");
    dev.expect(&["quit 2 a", "opened 2 b"]);

    // a mistake leaves the last version open; so does an unrelated file
    dev.write("src/main.rs", "fn main() { oops }");
    dev.write("notes.txt", "unrelated");
    dev.expect_nothing(Duration::from_secs(3));

    // one that doesn't quit when asked is left for the user to close
    dev.app(3, false);
    dev.expect(&["quit 2 b", "opened 3 b"]);
    dev.app(4, true);
    dev.expect_nothing(Duration::from_secs(6));
    dev.write("close", "");
    dev.expect(&["quit 3 b", "opened 4 b"]);

    // stopping `dev` ends the app too, after it has saved
    dev.child.kill().unwrap();
    dev.expect(&["quit 4 b"]);
}
