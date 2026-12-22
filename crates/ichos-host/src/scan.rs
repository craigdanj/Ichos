use crate::{PluginDescription, PluginFormat, describe};
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Standard plugin folders for this OS, CLAP, VST3 then LV2, plus
/// `CLAP_PATH`, `VST3_PATH` and `LV2_PATH` if set.
pub fn standard_paths() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut paths = Vec::new();
    for var in ["CLAP_PATH", "VST3_PATH", "LV2_PATH"] {
        if let Some(list) = std::env::var_os(var) {
            paths.extend(std::env::split_paths(&list));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(h) = &home {
            paths.push(h.join("Library/Audio/Plug-Ins/CLAP"));
            paths.push(h.join("Library/Audio/Plug-Ins/VST3"));
        }
        paths.push("/Library/Audio/Plug-Ins/CLAP".into());
        paths.push("/Library/Audio/Plug-Ins/VST3".into());
        if let Some(h) = &home {
            paths.push(h.join("Library/Audio/Plug-Ins/LV2"));
        }
        paths.push("/Library/Audio/Plug-Ins/LV2".into());
    }
    #[cfg(target_os = "windows")]
    {
        let _ = &home;
        if let Some(common) = std::env::var_os("COMMONPROGRAMFILES").map(PathBuf::from) {
            paths.push(common.join("CLAP"));
            paths.push(common.join("VST3"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            paths.push(local.join("Programs/Common/CLAP"));
            paths.push(local.join("Programs/Common/VST3"));
        }
        if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
            paths.push(appdata.join("LV2"));
        }
        if let Some(common) = std::env::var_os("COMMONPROGRAMFILES").map(PathBuf::from) {
            paths.push(common.join("LV2"));
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Some(h) = &home {
            paths.push(h.join(".clap"));
            paths.push(h.join(".vst3"));
            paths.push(h.join(".lv2"));
        }
        paths.extend(
            [
                "/usr/lib/clap",
                "/usr/local/lib/clap",
                "/usr/lib/vst3",
                "/usr/local/lib/vst3",
                "/usr/lib/lv2",
                "/usr/local/lib/lv2",
            ]
            .map(PathBuf::from),
        );
    }
    paths
}

/// Finds every plugin in the standard folders, and on macOS the system's
/// Audio Units.
///
/// This loads each library to read its metadata, in this process: a plugin
/// that crashes while loading takes the caller down with it. Hosts should
/// use [`IsolatedScan`] instead.
pub fn scan() -> Vec<PluginDescription> {
    let found = scan_paths(&standard_paths());
    #[cfg(target_os = "macos")]
    let found = [found, crate::audio_units()].concat();
    found
}

/// Finds every plugin under `roots` (searched recursively, bundles not
/// entered), in this process (see [`scan`]).
pub fn scan_paths(roots: &[PathBuf]) -> Vec<PluginDescription> {
    plugin_files(roots)
        .iter()
        .filter_map(|f| describe(f).ok())
        .flatten()
        .collect()
}

/// Every `.clap` file and `.vst3` and `.lv2` bundle under `roots`, sorted.
pub fn plugin_files(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for root in roots {
        collect(root, &mut files, 0);
    }
    files.sort();
    files.dedup();
    files
}

/// The environment variable that marks a process as a scan helper.
const HELPER_ENV: &str = "ICHOS_SCAN_HELPER";
/// Starts each line of a helper's answer, so anything a plugin prints to
/// standard output itself is ignored.
const MARK: &str = "\u{1}ichos-scan\t";

/// Why a plugin file couldn't be scanned.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScanFailure {
    /// The helper process crashed loading it: the plugin would have taken
    /// the host down. The text describes the exit (a signal or code).
    Crashed(String),
    /// It took longer than [`IsolatedScan::timeout`] and was stopped.
    TimedOut,
    /// It loaded but isn't a usable plugin, or the helper couldn't start.
    Error(String),
}

impl std::fmt::Display for ScanFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Crashed(how) => write!(f, "crashed while loading ({how})"),
            Self::TimedOut => f.write_str("didn't finish loading in time"),
            Self::Error(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for ScanFailure {}

/// What an [`IsolatedScan`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanReport {
    pub plugins: Vec<PluginDescription>,
    /// Files that failed, and why. Keep this list to skip (or flag) them
    /// next time.
    pub failures: Vec<(PathBuf, ScanFailure)>,
}

/// Scans plugins in helper processes, so a plugin that crashes or hangs
/// while loading can't take the host down: it's reported in
/// [`ScanReport::failures`] instead.
///
/// Each plugin file is read by its own short-lived helper, several at a
/// time. The helper is a program that calls [`scan_helper_main`]: by
/// default the host's own executable, started again (so the host must call
/// [`scan_helper_main`] first thing in `main`), or the `ichos-scan-helper`
/// binary this crate ships, given with [`helper`](Self::helper).
///
/// ```no_run
/// // first thing in main: returns at once unless started as a helper
/// ichos_host::scan_helper_main();
/// // later
/// let report = ichos_host::IsolatedScan::new().scan(&ichos_host::standard_paths());
/// for (path, why) in &report.failures {
///     eprintln!("skipped {}: {why}", path.display());
/// }
/// ```
#[derive(Debug, Clone)]
pub struct IsolatedScan {
    helper: Option<PathBuf>,
    timeout: Duration,
    jobs: usize,
}

impl Default for IsolatedScan {
    fn default() -> Self {
        Self::new()
    }
}

impl IsolatedScan {
    /// Helpers from the host's own executable, 30 seconds each, as many at
    /// once as there are cores (at most 8).
    pub fn new() -> Self {
        let jobs = std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .min(8);
        Self {
            helper: None,
            timeout: Duration::from_secs(30),
            jobs,
        }
    }

    /// Runs this program as the helper instead of the host's executable.
    pub fn helper(mut self, program: impl Into<PathBuf>) -> Self {
        self.helper = Some(program.into());
        self
    }

    /// How long one plugin file may take before its helper is stopped.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// How many helpers run at once.
    pub fn jobs(mut self, jobs: usize) -> Self {
        self.jobs = jobs.max(1);
        self
    }

    /// Scans every plugin under `roots` (as [`scan_paths`] finds them).
    /// Audio Units aren't files: add [`audio_units`](crate::audio_units),
    /// which runs no plugin code, on macOS.
    pub fn scan(&self, roots: &[PathBuf]) -> ScanReport {
        self.scan_files(&plugin_files(roots))
    }

    /// Scans these `.clap` files and `.vst3` bundles.
    pub fn scan_files(&self, files: &[PathBuf]) -> ScanReport {
        let program = match self
            .helper
            .clone()
            .map(Ok)
            .unwrap_or_else(std::env::current_exe)
        {
            Ok(p) => p,
            Err(e) => {
                let why = ScanFailure::Error(format!("no helper program: {e}"));
                return ScanReport {
                    plugins: Vec::new(),
                    failures: files.iter().map(|f| (f.clone(), why.clone())).collect(),
                };
            }
        };
        let next = Arc::new(Mutex::new(0usize));
        let results: Arc<Mutex<Vec<Option<FileResult>>>> =
            Arc::new(Mutex::new(vec![None; files.len()]));
        std::thread::scope(|scope| {
            for _ in 0..self.jobs.min(files.len()) {
                let (next, results, program) = (next.clone(), results.clone(), &program);
                scope.spawn(move || {
                    loop {
                        let i = {
                            let mut n = next.lock().unwrap_or_else(|e| e.into_inner());
                            let i = *n;
                            *n += 1;
                            i
                        };
                        let Some(file) = files.get(i) else { break };
                        let result = scan_one(program, file, self.timeout);
                        results.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(result);
                    }
                });
            }
        });
        let mut report = ScanReport::default();
        let results = std::mem::take(&mut *results.lock().unwrap_or_else(|e| e.into_inner()));
        for (file, result) in files.iter().zip(results) {
            match result.unwrap_or_else(|| Err(ScanFailure::Error("not scanned".into()))) {
                Ok(found) => report.plugins.extend(found),
                Err(why) => report.failures.push((file.clone(), why)),
            }
        }
        report
    }
}

type FileResult = Result<Vec<PluginDescription>, ScanFailure>;

/// Runs one helper on `file` and reads its answer.
fn scan_one(program: &Path, file: &Path, timeout: Duration) -> FileResult {
    let mut child = Command::new(program)
        .env(HELPER_ENV, "1")
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| {
            ScanFailure::Error(format!(
                "couldn't start the helper {}: {e}",
                program.display()
            ))
        })?;
    // read the answer on its own thread, so a chatty plugin can't fill the pipe
    let stdout = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        BufReader::new(stdout)
            .split(b'\n')
            .map_while(Result::ok)
            .filter_map(|l| {
                String::from_utf8(l)
                    .ok()?
                    .strip_prefix(MARK)
                    .map(str::to_owned)
            })
            .collect::<Vec<String>>()
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ScanFailure::TimedOut);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(ScanFailure::Error(format!("lost the helper: {e}"))),
        }
    };
    let lines = reader.join().unwrap_or_default();
    let mut found = Vec::new();
    let mut done = false;
    for line in &lines {
        let fields: Vec<String> = line.split('\t').map(unescape).collect();
        match fields.first().map(String::as_str) {
            Some("plugin") if fields.len() == 8 => found.push(PluginDescription {
                format: match fields[1].as_str() {
                    "vst3" => PluginFormat::Vst3,
                    "lv2" => PluginFormat::Lv2,
                    "au" => PluginFormat::Au,
                    _ => PluginFormat::Clap,
                },
                path: PathBuf::from(OsString::from(&fields[2])),
                id: fields[3].clone(),
                name: fields[4].clone(),
                vendor: fields[5].clone(),
                version: fields[6].clone(),
                instrument: fields[7] == "1",
            }),
            Some("error") => {
                return Err(ScanFailure::Error(
                    fields.get(1).cloned().unwrap_or_default(),
                ));
            }
            Some("done") => done = true,
            _ => {}
        }
    }
    if done && status.success() {
        Ok(found)
    } else {
        Err(ScanFailure::Crashed(describe_exit(status)))
    }
}

fn describe_exit(status: std::process::ExitStatus) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return format!("signal {signal}");
        }
    }
    match status.code() {
        Some(code) => format!("exit code {code}"),
        None => "no exit code".into(),
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Makes this process a helper when an [`IsolatedScan`] or a
/// [`Sandbox`](crate::sandbox::Sandbox) started it: describes the plugin
/// file it was given, or runs the plugin, and exits. Otherwise returns at
/// once. Call it first thing in `main` of a host that
/// scans with its own executable, before anything else starts.
pub fn scan_helper_main() {
    // started by a `Sandbox`: run its plugin instead
    crate::sandbox::main_if_helper();
    if std::env::var_os(HELPER_ENV).is_none() {
        return;
    }
    let Some(file) = std::env::args_os().nth(1) else {
        std::process::exit(2);
    };
    let path = PathBuf::from(file);
    let answer = match describe(&path) {
        Ok(found) => found
            .iter()
            .map(|d| {
                let fields = [
                    match d.format {
                        PluginFormat::Vst3 => "vst3",
                        PluginFormat::Lv2 => "lv2",
                        PluginFormat::Au => "au",
                        _ => "clap",
                    }
                    .to_owned(),
                    d.path.to_string_lossy().into_owned(),
                    d.id.clone(),
                    d.name.clone(),
                    d.vendor.clone(),
                    d.version.clone(),
                    if d.instrument { "1" } else { "0" }.to_owned(),
                ];
                format!(
                    "{MARK}plugin\t{}\n",
                    fields
                        .iter()
                        .map(|f| escape(f))
                        .collect::<Vec<_>>()
                        .join("\t")
                )
            })
            .collect::<String>(),
        Err(e) => format!("{MARK}error\t{}\n", escape(&e.0)),
    };
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{answer}{MARK}done");
    let _ = out.flush();
    // leave without running the plugin library's own teardown, which is
    // where badly behaved plugins tend to crash after a successful scan
    std::process::exit(0);
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match path.extension().and_then(|e| e.to_str()) {
            Some("clap") | Some("vst3") | Some("lv2") => out.push(path),
            _ if path.is_dir() => collect(&path, out, depth + 1),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanning_missing_or_junk_folders_finds_nothing() {
        let dir = std::env::temp_dir().join(format!("ichos-scan-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub/Fake.vst3")).unwrap();
        std::fs::write(dir.join("sub/broken.clap"), b"not a library").unwrap();
        assert!(scan_paths(&[dir.clone(), dir.join("missing")]).is_empty());
        let mut found = Vec::new();
        collect(&dir, &mut found, 0);
        found.sort();
        assert_eq!(
            found,
            vec![dir.join("sub/Fake.vst3"), dir.join("sub/broken.clap")]
        );
        assert!(crate::describe(dir.join("sub/broken.clap")).is_err());
        assert!(crate::describe(dir.join("x.txt")).is_err());
        assert_eq!(plugin_files(std::slice::from_ref(&dir)).len(), 2);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn answers_survive_escaping() {
        for s in ["plain", "tab\there", "new\nline\r", "back\\slash\\t", ""] {
            assert_eq!(unescape(&escape(s)), s);
            assert!(!escape(s).contains(['\t', '\n']));
        }
    }

    #[test]
    fn standard_paths_cover_every_format() {
        let paths = standard_paths();
        assert!(
            paths
                .iter()
                .any(|p| p.to_string_lossy().to_lowercase().contains("clap"))
        );
        assert!(
            paths
                .iter()
                .any(|p| p.to_string_lossy().to_lowercase().contains("vst3"))
        );
        assert!(
            paths
                .iter()
                .any(|p| p.to_string_lossy().to_lowercase().contains("lv2"))
        );
    }
}
