//! Crash reports: when a plugin's code panics, what happened is written to a
//! file that its user can send to whoever made it.
//!
//! This is on by itself in every plugin and app. Nothing is ever sent: the
//! report is a text file, to be read before it's passed on. An editor can point
//! out that there is one with [`crash_reports`].
//!
//! It covers panics (a slice index out of range, an `unwrap` of `None`), which
//! is how nearly all bugs in Rust code show. Memory errors in `unsafe` code or
//! C libraries end the whole host, whose own crash report covers them.
//!
//! Set `ICHOS_CRASH_REPORTS` to a folder to have reports written there instead,
//! or to `off` for none. Under `cargo` (tests, `cargo run`), none are written
//! unless that's set, as the panic is in the terminal.

use crate::PluginInfo;
use crate::preset::file_name;
use std::backtrace::Backtrace;
use std::fmt::Write;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};
use std::time::{SystemTime, UNIX_EPOCH};

/// Reports kept in a folder; older ones make way.
const KEPT: usize = 20;
/// Most reports from one run, each from another place in the code.
const PER_RUN: usize = 5;

/// The folder a plugin's reports are in:
///
/// * macOS: `~/Library/Logs/<vendor>/<name>` (the Console app shows them)
/// * Windows: `%LOCALAPPDATA%\<vendor>\<name>\Crashes`
/// * Linux and others: `$XDG_STATE_HOME/<vendor>/<name>/crashes`
///   (`~/.local/state/…` by default)
pub fn crash_report_dir(info: &PluginInfo) -> Option<PathBuf> {
    let home = || env("HOME");
    let (base, last) = if cfg!(target_os = "macos") {
        (home()?.join("Library/Logs"), "")
    } else if cfg!(target_os = "windows") {
        (env("LOCALAPPDATA")?, "Crashes")
    } else {
        let state = env("XDG_STATE_HOME").or_else(|| Some(home()?.join(".local/state")));
        (state?, "crashes")
    };
    let dir = base.join(file_name(info.vendor)).join(file_name(info.name));
    Some(if last.is_empty() { dir } else { dir.join(last) })
}

/// The reports there are for a plugin, newest first. Their names say when:
/// `Crash 2026-12-26 14-03-12.txt`, in UTC.
pub fn crash_reports(info: &PluginInfo) -> Vec<PathBuf> {
    crash_report_dir(info).map_or(Vec::new(), |dir| reports_in(&dir))
}

fn env(name: &str) -> Option<PathBuf> {
    let value = std::env::var_os(name).filter(|v| !v.is_empty());
    value.map(PathBuf::from)
}

fn reports_in(dir: &Path) -> Vec<PathBuf> {
    let ours = |p: &PathBuf| {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        name.starts_with("Crash ") && name.ends_with(".txt")
    };
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(ours)
        .collect();
    // the names sort by time
    found.sort_unstable_by(|a, b| b.cmp(a));
    found
}

/// Where reports go, or `None` for nowhere.
fn target(info: &PluginInfo) -> Option<PathBuf> {
    match env("ICHOS_CRASH_REPORTS") {
        Some(v) if v.as_os_str() == "off" => None,
        Some(folder) => Some(folder),
        None if std::env::var_os("CARGO").is_some() => None,
        None => crash_report_dir(info),
    }
}

/// Writes a report at each panic from here on. For the format wrappers;
/// `format` is theirs.
pub fn install(info: PluginInfo, format: &'static str) {
    static ONCE: Once = Once::new();
    // a plugin's library has a standard library of its own, so this hook is the
    // plugin's alone and goes when it's unloaded
    ONCE.call_once(|| {
        let Some(dir) = target(&info) else {
            return;
        };
        if std::thread::panicking() {
            return;
        }
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic| {
            on_panic(&info, format, &dir, panic);
            before(panic);
        }));
    });
}

/// Nothing in here may panic: that would end the host.
fn on_panic(info: &PluginInfo, format: &'static str, dir: &Path, panic: &PanicHookInfo<'_>) {
    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let audio = crate::audio_thread::is_audio_thread();
    crate::audio_thread::allow(|| {
        let place = panic
            .location()
            .map_or("unknown".into(), ToString::to_string);
        {
            let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
            if seen.len() >= PER_RUN || seen.contains(&place) {
                return;
            }
            seen.push(place.clone());
        }
        let payload = panic.payload();
        let message = payload
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "no message".into());
        let thread = if audio {
            "the audio thread, in process()".into()
        } else {
            let thread = std::thread::current();
            thread.name().unwrap_or("unnamed").to_string()
        };
        let crash = Crash {
            info: *info,
            format,
            message,
            place,
            thread,
            time: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            backtrace: Backtrace::force_capture(),
        };
        let dir = dir.to_path_buf();
        // finding the names for a backtrace takes a while: the host's other
        // sound shouldn't have to wait for it
        if audio && cfg!(panic = "unwind") {
            let write = move || crash.save(&dir);
            let _ = std::thread::Builder::new().spawn(write);
        } else {
            crash.save(&dir);
        }
    });
}

struct Crash {
    info: PluginInfo,
    format: &'static str,
    message: String,
    place: String,
    thread: String,
    /// Seconds since 1970.
    time: u64,
    backtrace: Backtrace,
}

impl Crash {
    fn save(&self, dir: &Path) {
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
        let (date, time) = date_time(self.time);
        let name = format!("Crash {date} {}", time.replace(':', "-"));
        // two within a second
        let path = (1..100)
            .map(|n| match n {
                1 => dir.join(format!("{name}.txt")),
                n => dir.join(format!("{name} ({n}).txt")),
            })
            .find(|p| !p.exists());
        if let Some(path) = path {
            if std::fs::write(&path, self.text()).is_ok() && self.format == "app" {
                eprintln!("a crash report was saved to {}", path.display());
            }
        }
        for old in reports_in(dir).iter().skip(KEPT) {
            let _ = std::fs::remove_file(old);
        }
    }

    fn text(&self) -> String {
        let info = &self.info;
        let (date, time) = date_time(self.time);
        let mut t = format!("{} {} stopped working\n\n", info.name, info.version);
        let to = if info.url.is_empty() {
            info.vendor
        } else {
            info.url
        };
        let _ = write!(
            t,
            "Please send this file to {to}, with what you were doing at the time.\n\
             It hasn't been sent anywhere. It has no sounds or projects in it, but\n\
             have a look through it before you do.\n\n"
        );
        let host = std::env::current_exe().map_or("unknown".into(), |p| p.display().to_string());
        for (what, value) in [
            ("What", self.message.as_str()),
            ("Where", &self.place),
            ("Thread", &self.thread),
            ("When", &format!("{date} {time} UTC")),
            (
                "Plugin",
                &format!("{} ({}), {}", info.name, info.id, self.format),
            ),
            ("Inside", &host),
            ("System", &system()),
            ("Ichos", env!("CARGO_PKG_VERSION")),
        ] {
            // a message can have several lines
            let value = value.replace('\n', "\n         ");
            let _ = writeln!(t, "{what:<8} {value}");
        }
        let _ = write!(t, "\nHow it got there:\n{}\n", self.backtrace);
        // people's names are in the names of their home folders
        for home in ["HOME", "USERPROFILE"].iter().filter_map(|v| env(v)) {
            let home = home.display().to_string();
            if home.len() > 3 {
                t = t.replace(&home, "~");
            }
        }
        t
    }
}

fn system() -> String {
    let read = |path: &str| std::fs::read_to_string(path).unwrap_or_default();
    let version = if cfg!(target_os = "macos") {
        let plist = read("/System/Library/CoreServices/SystemVersion.plist");
        let after = plist.split_once("<key>ProductVersion</key>");
        after
            .and_then(|(_, t)| t.split_once("<string>")?.1.split_once("</string>"))
            .map(|(v, _)| v.to_string())
    } else {
        read("/etc/os-release")
            .lines()
            .find_map(|l| l.strip_prefix("PRETTY_NAME="))
            .map(|v| v.trim_matches('"').to_string())
    };
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    match version {
        Some(v) => format!("{os} {v}, {arch}"),
        None => format!("{os}, {arch}"),
    }
}

/// `2026-12-26` and `14:03:12`, from seconds since 1970.
pub fn date_time(seconds: u64) -> (String, String) {
    let (days, s) = (seconds / 86_400, seconds % 86_400);
    // years that start in March have the leap day last, and 400 of them
    // always have as many days
    let days = days + 719_468;
    let (era, day) = (days / 146_097, days % 146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let (month, next) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = era * 400 + year + next;
    (
        format!("{year:04}-{month:02}-{date:02}"),
        format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crash(message: &str, time: u64) -> Crash {
        Crash {
            info: PluginInfo {
                name: "Loud",
                vendor: "Us",
                id: "us.loud",
                version: "1.2.3",
                url: "",
                ..PluginInfo::effect()
            },
            format: "CLAP",
            message: message.into(),
            place: "src/lib.rs:3:5".into(),
            thread: "main".into(),
            time,
            backtrace: Backtrace::force_capture(),
        }
    }

    #[test]
    fn dates_are_right() {
        for (s, date, time) in [
            (0, "1970-01-01", "00:00:00"),
            (951_782_400, "2000-02-29", "00:00:00"),
            (1_798_293_792, "2026-12-26", "14:03:12"),
            (4_107_542_399, "2100-02-28", "23:59:59"),
            (4_107_542_400, "2100-03-01", "00:00:00"),
        ] {
            assert_eq!(date_time(s), (date.into(), time.into()));
        }
    }

    #[test]
    fn a_report_says_what_happened_but_not_to_whom() {
        let home = env(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
        let home = home.map_or("/nobody".into(), |h| h.display().to_string());
        let text = crash(&format!("no file {home}/x.wav\nsorry"), 60).text();
        for part in [
            "Loud 1.2.3 stopped working",
            "send this file to Us",
            "sorry",
            "Where    src/lib.rs:3:5",
            "1970-01-01 00:01:00 UTC",
            "Loud (us.loud), CLAP",
            "crash::tests::a_report_says", // from the backtrace
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        assert!(!text.contains(&home) || home == "/nobody", "{text}");
    }

    #[test]
    fn only_the_newest_reports_are_kept() {
        let dir = std::env::temp_dir().join(format!("ichos-crash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("notes.txt"), "not ours").unwrap();
        for n in 0..KEPT as u64 + 3 {
            crash("x", 1_000_000_000 + n).save(&dir);
        }
        crash("again", 1_000_000_000 + KEPT as u64 + 2).save(&dir);
        let reports = reports_in(&dir);
        assert_eq!(reports.len(), KEPT);
        assert!(reports[0].to_string_lossy().ends_with(".txt"));
        assert!(dir.join("notes.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
