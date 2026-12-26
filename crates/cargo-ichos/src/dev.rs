//! `cargo ichos dev`: runs a plugin's standalone app, and rebuilds and
//! reopens it each time a file it's made from is saved.
//!
//! The app is asked to quit by closing its standard input, which
//! `ichos-standalone` listens for when `ICHOS_DEV` is set: it saves its
//! settings first, so the new version opens with the knobs where they were.
//! An app that doesn't listen is never killed (it may hold unsaved work);
//! the new version opens once the user closes it.

use crate::bundle::cargo;
use crate::{Result, USAGE, take_flag, take_value};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime};

/// How often to look for changed files.
const POLL: Duration = Duration::from_millis(300);
/// How long an app gets to save and quit before it's left to the user.
const QUIT: Duration = Duration::from_secs(3);

pub(crate) fn run(mut args: Vec<String>) -> Result<()> {
    let app_args = match args.iter().position(|a| a == "--") {
        Some(i) => {
            let rest = args.split_off(i + 1);
            args.pop();
            rest
        }
        None => Vec::new(),
    };
    let release = take_flag(&mut args, "--release");
    let features = take_value(&mut args, "--features")?;
    let bin = take_value(&mut args, "--bin")?;
    if let Some(flag) = args.iter().find(|a| a.starts_with('-')) {
        return Err(format!(
            "unknown option {flag:?} for dev (the app's own options go after --)\n{USAGE}"
        ));
    }
    let meta = metadata()?;
    let project = Project::find(&meta, args.first().map(String::as_str), bin.as_deref())?;
    let mut build = vec!["-p".into(), project.package.clone()];
    build.extend(["--bin".into(), project.bin.clone()]);
    if release {
        build.push("--release".into());
    }
    if let Some(features) = features {
        build.extend(["--features".into(), features]);
    }

    let mut files = Files::new(&project);
    let mut app = App::new(&project, app_args);
    loop {
        let mut seen = files.scan();
        match self::build(&project.bin, &build)? {
            Some(built) => {
                files.learn(&built.exe, &mut seen);
                app.show(built)?;
            }
            None if app.child.is_some() => say("that didn't build; the last version stays open"),
            None => say("that didn't build; save a file to try again"),
        }
        let changed = loop {
            std::thread::sleep(POLL);
            app.tick()?;
            if files.changed(&seen).is_some() {
                files.settle();
                // an editor's temporary file may have come and gone
                if let Some(path) = files.changed(&seen) {
                    break path;
                }
            }
        };
        say(&format!("{} changed", project.short(&changed)));
    }
}

fn say(message: &str) {
    eprintln!("[ichos dev] {message}");
}

fn metadata() -> Result<Value> {
    let out = Command::new(cargo())
        .args(["metadata", "--format-version", "1"])
        .output()
        .map_err(|e| format!("couldn't run cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())
}

/// What to build, and where its sources are.
#[derive(Debug)]
struct Project {
    package: String,
    bin: String,
    /// The package's folder.
    dir: PathBuf,
    target_dir: PathBuf,
    /// The `Cargo.toml`s of the package and the local packages it uses, and
    /// the workspace's lock file.
    manifests: Vec<PathBuf>,
}

impl Project {
    /// The package `name`, or the one in the current folder, and its app.
    fn find(meta: &Value, name: Option<&str>, bin: Option<&str>) -> Result<Self> {
        let packages = meta["packages"].as_array().ok_or("no packages")?;
        let by_id = |id: &Value| packages.iter().find(|p| p["id"] == *id);
        let members = || {
            let ids = meta["workspace_members"].as_array().into_iter().flatten();
            ids.filter_map(by_id)
        };
        let package = match name {
            Some(name) => members()
                .find(|p| p["name"] == name)
                .ok_or_else(|| format!("no package named {name:?} in this workspace"))?,
            None => by_id(&meta["resolve"]["root"])
                .or_else(|| members().next().filter(|_| members().count() == 1))
                .ok_or("which package? This folder has several: cargo ichos dev <package>")?,
        };
        let name = package["name"].as_str().unwrap_or_default();

        let bins: Vec<&str> = package["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| {
                let kinds = t["kind"].as_array();
                kinds.is_some_and(|k| k.iter().any(|k| k == "bin"))
            })
            .filter_map(|t| t["name"].as_str())
            .collect();
        let bin = match (bin, &bins[..]) {
            (Some(bin), _) if bins.contains(&bin) => bin,
            (Some(bin), _) => {
                return Err(format!("{name} has no app {bin:?}, only {bins:?}"));
            }
            (None, []) => {
                return Err(format!(
                    "{name} has no standalone app to run: add a src/main.rs that calls \
                     ichos::standalone::run"
                ));
            }
            (None, [only]) => only,
            (None, _) => package["default_run"]
                .as_str()
                .or_else(|| bins.iter().copied().find(|b| *b == name))
                .ok_or_else(|| format!("{name} has several apps; pick one with --bin: {bins:?}"))?,
        };

        // the local packages it uses, through any number of others
        let nodes = meta["resolve"]["nodes"].as_array();
        let mut wanted = vec![&package["id"]];
        let mut manifests = Vec::new();
        let mut done = BTreeSet::new();
        while let Some(id) = wanted.pop() {
            let Some(local) = by_id(id).filter(|p| p["source"].is_null()) else {
                continue;
            };
            if !done.insert(id.as_str()) {
                continue;
            }
            manifests.extend(local["manifest_path"].as_str().map(PathBuf::from));
            let node = nodes.and_then(|n| n.iter().find(|n| n["id"] == *id));
            wanted.extend(
                node.and_then(|n| n["dependencies"].as_array())
                    .into_iter()
                    .flatten(),
            );
        }
        let dir = manifests
            .first()
            .and_then(|m| m.parent())
            .ok_or("the package has no folder")?
            .to_owned();
        if let Some(root) = meta["workspace_root"].as_str() {
            manifests.push(Path::new(root).join("Cargo.lock"));
        }
        Ok(Self {
            package: name.to_owned(),
            bin: bin.to_owned(),
            dir,
            target_dir: meta["target_directory"].as_str().unwrap_or("target").into(),
            manifests,
        })
    }

    /// `path` as seen from the package.
    fn short(&self, path: &Path) -> String {
        path.strip_prefix(&self.dir)
            .unwrap_or(path)
            .display()
            .to_string()
    }
}

struct Built {
    exe: PathBuf,
    /// There was nothing to build: it's the same as before.
    fresh: bool,
}

/// Builds the app. `None` when it doesn't compile; cargo has said why.
fn build(bin: &str, args: &[String]) -> Result<Option<Built>> {
    let out = Command::new(cargo())
        .args(["build", "--message-format", "json-render-diagnostics"])
        .args(args)
        .stderr(Stdio::inherit())
        .output()
        .map_err(|e| format!("couldn't run cargo build: {e}"))?;
    if !out.status.success() {
        return Ok(None);
    }
    let messages = String::from_utf8_lossy(&out.stdout);
    find_app(&messages, bin)
        .map(Some)
        .ok_or_else(|| format!("cargo didn't say where it put {bin}"))
}

/// The app `bin` among cargo's build messages.
fn find_app(messages: &str, bin: &str) -> Option<Built> {
    messages
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == bin)
        .find_map(|m| {
            Some(Built {
                exe: m["executable"].as_str()?.into(),
                fresh: m["fresh"] == true,
            })
        })
}

/// When a file was last written and its size, or `None` if it isn't there.
type Stamp = Option<(SystemTime, u64)>;
type Stamps = BTreeMap<PathBuf, Stamp>;

fn stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// The files the app is made from.
struct Files {
    known: BTreeSet<PathBuf>,
    /// Searched each time: a file may be new, or named only in code that
    /// doesn't compile yet.
    sources: Vec<PathBuf>,
    target_dir: PathBuf,
}

impl Files {
    fn new(project: &Project) -> Self {
        let folders = project.manifests.iter().filter_map(|m| m.parent());
        Self {
            sources: folders.map(|d| d.join("src")).collect(),
            known: project.manifests.iter().cloned().collect(),
            target_dir: project.target_dir.clone(),
        }
    }

    /// Adds the files cargo lists for `exe`: every source and included file,
    /// of the package and of the local ones it uses.
    fn learn(&mut self, exe: &Path, seen: &mut Stamps) {
        let list = if cfg!(windows) {
            exe.with_extension("d")
        } else {
            let mut name = exe.as_os_str().to_owned();
            name.push(".d");
            name.into()
        };
        let Ok(text) = std::fs::read_to_string(list) else {
            return;
        };
        for path in dep_info(&text) {
            // what a build script generates changes with every build
            if path.starts_with(&self.target_dir) {
                continue;
            }
            seen.entry(path.clone()).or_insert_with(|| stamp(&path));
            self.known.insert(path);
        }
    }

    fn scan(&self) -> Stamps {
        let mut stamps: Stamps = self.known.iter().map(|p| (p.clone(), stamp(p))).collect();
        for dir in &self.sources {
            walk(dir, &mut stamps);
        }
        stamps
    }

    /// A file that's different, new or gone since `seen`.
    fn changed(&self, seen: &Stamps) -> Option<PathBuf> {
        let now = self.scan();
        let different = |(path, stamp): (&PathBuf, &Stamp)| {
            (seen.get(path) != Some(stamp)).then(|| path.clone())
        };
        now.iter()
            .find_map(different)
            .or_else(|| seen.keys().find(|p| !now.contains_key(*p)).cloned())
    }

    /// Waits for whatever is writing files to finish.
    fn settle(&self) {
        let mut last = self.scan();
        loop {
            std::thread::sleep(POLL / 2);
            let now = self.scan();
            if now == last {
                return;
            }
            last = now;
        }
    }
}

/// Every file under `dir`, but for hidden and backup ones.
fn walk(dir: &Path, stamps: &mut Stamps) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name.ends_with('~') {
            continue;
        }
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => walk(&path, stamps),
            _ => _ = stamps.insert(path.clone(), stamp(&path)),
        }
    }
}

/// The files in cargo's `<app>.d`: `app: file file…`, with spaces in names
/// written `\ `.
fn dep_info(text: &str) -> Vec<PathBuf> {
    let files = text
        .lines()
        .next()
        .and_then(|l| l.split_once(": "))
        .map_or("", |(_, files)| files);
    files
        .replace("\\ ", "\0")
        .split(' ')
        .filter(|f| !f.is_empty())
        .map(|f| f.replace('\0', " ").into())
        .collect()
}

/// The running app.
struct App {
    args: Vec<String>,
    dir: PathBuf,
    /// Where Windows runs it from: a running program can't be overwritten,
    /// so cargo couldn't build the next one.
    copies: PathBuf,
    child: Option<Child>,
    /// The version to open once the user closes this one.
    next: Option<PathBuf>,
}

impl App {
    fn new(project: &Project, args: Vec<String>) -> Self {
        Self {
            args,
            dir: project.dir.clone(),
            copies: project.target_dir.join("ichos-dev"),
            child: None,
            next: None,
        }
    }

    /// Opens a new version in place of the one that's open.
    fn show(&mut self, built: Built) -> Result<()> {
        self.tick()?;
        if self.child.is_some() {
            if built.fresh && self.next.is_none() {
                say("nothing changed in the app");
                return Ok(());
            }
            if !self.quit()? {
                say("built; close the app to open the new version");
                self.next = Some(built.exe);
                return Ok(());
            }
        }
        self.open(&built.exe)
    }

    fn open(&mut self, exe: &Path) -> Result<()> {
        let mut exe = exe.to_owned();
        if cfg!(windows) {
            let copy = self.copies.join(exe.file_name().unwrap_or_default());
            std::fs::create_dir_all(&self.copies)
                .and_then(|()| std::fs::copy(&exe, &copy))
                .map_err(|e| format!("couldn't copy the app to {}: {e}", copy.display()))?;
            exe = copy;
        }
        let mut command = Command::new(&exe);
        command
            .args(&self.args)
            .env("ICHOS_DEV", "1")
            // as `cargo run` does
            .env("CARGO_MANIFEST_DIR", &self.dir)
            .stdin(Stdio::piped());
        // Ctrl-C stops this program only. That closes the app's input, so it
        // saves its settings and quits too.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x200);
        let child = command
            .spawn()
            .map_err(|e| format!("couldn't start {}: {e}", exe.display()))?;
        self.child = Some(child);
        self.next = None;
        Ok(())
    }

    /// Asks the app to quit. False if it's still open.
    fn quit(&mut self) -> Result<bool> {
        let Some(child) = &mut self.child else {
            return Ok(true);
        };
        // closed before: it isn't listening
        let asking = child.stdin.take().is_some();
        let deadline = Instant::now() + if asking { QUIT } else { Duration::ZERO };
        loop {
            if exited(child)?.is_some() {
                self.child = None;
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Notices that the app has closed.
    fn tick(&mut self) -> Result<()> {
        let Some(child) = &mut self.child else {
            return Ok(());
        };
        let Some(status) = exited(child)? else {
            return Ok(());
        };
        self.child = None;
        if let Some(next) = self.next.take() {
            return self.open(&next);
        }
        let how = if status.success() {
            "closed".to_owned()
        } else {
            format!("the app stopped ({status})")
        };
        say(&format!(
            "{how}; save a file to open it again, or press Ctrl-C to stop"
        ));
        Ok(())
    }
}

fn exited(child: &mut Child) -> Result<Option<ExitStatus>> {
    child
        .try_wait()
        .map_err(|e| format!("couldn't check on the app: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cargos_file_list() {
        let text =
            "/t/debug/my app: /p/src/lib.rs /p/a\\ b/kick.wav C:\\p\\src\\main.rs\n\n/x: /y\n";
        let files = dep_info(text);
        let expected = ["/p/src/lib.rs", "/p/a b/kick.wav", "C:\\p\\src\\main.rs"];
        assert_eq!(files, expected.map(PathBuf::from));
        assert!(dep_info("").is_empty());
    }

    #[test]
    fn the_app_is_found_among_the_messages() {
        let messages = r#"{"reason":"compiler-artifact","target":{"name":"synth","kind":["cdylib"]},"executable":null,"fresh":true}
not json
{"reason":"compiler-artifact","target":{"name":"synth","kind":["bin"]},"executable":"/t/synth","fresh":false}
{"reason":"build-finished","success":true}"#;
        let app = find_app(messages, "synth").unwrap();
        assert_eq!((app.exe, app.fresh), (PathBuf::from("/t/synth"), false));
        assert!(find_app(messages, "other").is_none());
    }

    fn package(name: &str, bins: &[&str], source: Option<&str>) -> Value {
        let targets: Vec<Value> = bins
            .iter()
            .map(|b| json!({"name": b, "kind": ["bin"]}))
            .chain([json!({"name": name, "kind": ["cdylib", "rlib"]})])
            .collect();
        json!({"id": name, "name": name, "source": source, "targets": targets,
            "default_run": null, "manifest_path": format!("/p/{name}/Cargo.toml")})
    }

    #[test]
    fn finds_the_package_its_app_and_what_it_uses() {
        let mut meta = json!({
            "packages": [
                package("synth", &["synth"], None),
                package("effect", &["effect", "tool"], None),
                package("dsp", &[], None),
                package("serde", &[], Some("registry")),
            ],
            "workspace_members": ["synth", "effect", "dsp"],
            "workspace_root": "/p",
            "target_directory": "/p/target",
            "resolve": {"root": null, "nodes": [
                {"id": "synth", "dependencies": ["dsp", "serde"]},
                {"id": "effect", "dependencies": []},
                {"id": "dsp", "dependencies": ["serde"]},
                {"id": "serde", "dependencies": []},
            ]},
        });
        let synth = Project::find(&meta, Some("synth"), None).unwrap();
        assert_eq!((&*synth.package, &*synth.bin), ("synth", "synth"));
        let files = ["/p/synth/Cargo.toml", "/p/dsp/Cargo.toml", "/p/Cargo.lock"];
        assert_eq!(synth.manifests, files.map(PathBuf::from));
        let app = |bin| Project::find(&meta, Some("effect"), bin).map(|p| p.bin);
        assert_eq!(
            app(None).unwrap(),
            "effect",
            "the one named like the package"
        );
        assert_eq!(app(Some("tool")).unwrap(), "tool");
        assert!(app(Some("nope")).unwrap_err().contains("tool"));
        let error = |name| Project::find(&meta, name, None).unwrap_err();
        assert!(error(Some("dsp")).contains("no standalone app"));
        assert!(error(Some("serde")).contains("no package"));
        assert!(error(None).contains("which package"));
        meta["resolve"]["root"] = json!("synth");
        assert_eq!(Project::find(&meta, None, None).unwrap().package, "synth");
    }
}
