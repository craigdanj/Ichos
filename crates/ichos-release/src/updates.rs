use crate::text;
use ichos_core::{PluginInfo, user_config_dir};
use std::cmp::Ordering;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds between looks.
const EVERY: u64 = 24 * 60 * 60;
/// Longest answer that's read.
const MAX_ANSWER: usize = 64 * 1024;

/// A version newer than this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub version: String,
    /// The page to get it from, always `https`.
    pub url: String,
    /// What's new, in a line.
    pub notes: String,
}

impl Update {
    /// Opens the page in the user's browser.
    pub fn open(&self) {
        let mut command = if cfg!(target_os = "macos") {
            Command::new("/usr/bin/open")
        } else if cfg!(windows) {
            let mut c = Command::new("rundll32.exe");
            c.arg("url.dll,FileProtocolHandler");
            c
        } else {
            Command::new("xdg-open")
        };
        command.arg(&self.url).stdin(Stdio::null());
        match command.stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
            // not left behind as a zombie
            Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
            Err(e) => log::warn!("couldn't open {}: {e}", self.url),
        }
    }

    /// From what the maker's server says, if it makes sense.
    fn read(answer: &str) -> Option<Self> {
        let get = |key| text::get(answer, key).unwrap_or("");
        let (version, url) = (get("version"), get("url"));
        let fine = version.starts_with(|c: char| c.is_ascii_digit())
            && url.starts_with("https://")
            && !url.contains(|c: char| c.is_whitespace() || c.is_control());
        fine.then(|| Self {
            version: version.into(),
            url: url.into(),
            notes: get("notes").into(),
        })
    }
}

/// Tells the user when there's a new version of the plugin.
///
/// Once a day at most, it reads a small text file from your website, over
/// `https` and in the background:
///
/// ```text
/// version = 1.3.0
/// url = https://example.com/loud
/// notes = Two new amps, and it uses half as much CPU.
/// ```
///
/// If that's newer than the version running, your editor can say so. Nothing
/// is downloaded or installed, and nothing about the user or the plugin is
/// sent, though your server does see their internet address, as with any page.
///
/// ```no_run
/// # use ichos_core::PluginInfo;
/// # const INFO: PluginInfo = PluginInfo::effect();
/// use ichos_release::Updates;
///
/// // when the editor opens
/// let updates = Updates::new(&INFO, "https://example.com/loud/version.txt");
/// updates.look();
///
/// // each time it's drawn
/// if let Some(update) = updates.available() {
///     println!("Version {} is out: {}", update.version, update.notes);
///     // a "Get it" button calls update.open(), a "Skip" button updates.skip()
/// }
/// ```
///
/// Let people switch it off, with [`set_enabled`](Self::set_enabled). That and
/// what they skipped are kept for next time, for all instances.
#[derive(Debug, Clone)]
pub struct Updates {
    version: &'static str,
    /// Where the answer is, and how to get it.
    url: String,
    fetch: fn(&str) -> Option<String>,
    file: Option<PathBuf>,
    state: Arc<Mutex<State>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct State {
    enabled: bool,
    /// Seconds since 1970.
    looked: u64,
    skipped: String,
    newest: Option<Update>,
}

impl State {
    fn read(saved: &str) -> Self {
        Self {
            enabled: text::get(saved, "enabled") != Some("no"),
            looked: text::get(saved, "looked")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
            skipped: text::get(saved, "skipped").unwrap_or("").into(),
            newest: Update::read(saved),
        }
    }

    fn text(&self) -> String {
        let mut t = text::line("enabled", if self.enabled { "yes" } else { "no" });
        t += &text::line("looked", &self.looked.to_string());
        t += &text::line("skipped", &self.skipped);
        if let Some(u) = &self.newest {
            t += &text::line("version", &u.version);
            t += &text::line("url", &u.url);
            t += &text::line("notes", &u.notes);
        }
        t
    }
}

impl Updates {
    /// For the plugin with this `info`, whose newest version is told of at
    /// `url`. Reads what was found before; to look for newer ones, call
    /// [`look`](Self::look). Not for the audio thread.
    pub fn new(info: &PluginInfo, url: impl Into<String>) -> Self {
        let file = user_config_dir(info).map(|d| d.join("updates.txt"));
        Self::at(info.version, url.into(), file, fetch)
    }

    fn at(
        version: &'static str,
        url: String,
        file: Option<PathBuf>,
        fetch: fn(&str) -> Option<String>,
    ) -> Self {
        let saved = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok());
        Self {
            version,
            url,
            fetch,
            file,
            state: Arc::new(Mutex::new(State::read(&saved.unwrap_or_default()))),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn change(&self, f: impl FnOnce(&mut State)) {
        let mut state = self.state();
        f(&mut state);
        if let Some(file) = &self.file {
            if let Err(e) = text::save(file, &state.text()) {
                log::warn!("couldn't save {}: {e}", file.display());
            }
        }
    }

    /// Looks for a new version in the background, unless that's switched off
    /// or was done within a day.
    pub fn look(&self) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.look_at(now);
    }

    fn look_at(&self, now: u64) -> Option<std::thread::JoinHandle<()>> {
        {
            let state = self.state();
            // a clock that was wrong shouldn't stop it for good
            let lately = now >= state.looked && now - state.looked < EVERY;
            if !state.enabled || lately {
                return None;
            }
        }
        // written down first: other instances needn't look, nor this one again
        // soon if it fails
        self.change(|s| s.looked = now);
        let this = self.clone();
        let look = move || {
            if let Some(update) = (this.fetch)(&this.url).and_then(|a| Update::read(&a)) {
                this.change(|s| s.newest = Some(update));
            }
        };
        let thread = std::thread::Builder::new().name("updates".into());
        thread.spawn(look).ok()
    }

    /// The new version, if there is one, that the user didn't skip. Cheap
    /// enough for every frame.
    pub fn available(&self) -> Option<Update> {
        let state = self.state();
        let newest = state.newest.as_ref().filter(|_| state.enabled)?;
        let newer = compare(&newest.version, self.version).is_gt();
        (newer && newest.version != state.skipped).then(|| newest.clone())
    }

    /// Says no more about the version that's available.
    pub fn skip(&self) {
        self.change(|s| {
            if let Some(newest) = &s.newest {
                s.skipped = newest.version.clone();
            }
        });
    }

    pub fn enabled(&self) -> bool {
        self.state().enabled
    }

    /// Whether to look at all.
    pub fn set_enabled(&self, enabled: bool) {
        self.change(|s| s.enabled = enabled);
    }
}

/// Orders versions such as `1.10.2`, and `1.2.0-beta.3`, which comes before
/// `1.2.0`.
fn compare(a: &str, b: &str) -> Ordering {
    fn part(p: &str) -> (bool, u64, &str) {
        // words come after numbers, as in "beta" and "1"
        p.parse().map_or((true, 0, p), |n| (false, n, ""))
    }
    let split = |v: &str| {
        // what's after a + doesn't count
        let v = v.split('+').next().unwrap_or("").to_string();
        match v.split_once('-') {
            Some((v, pre)) => (v.to_string(), Some(pre.to_string())),
            None => (v, None),
        }
    };
    let ((a, a_pre), (b, b_pre)) = (split(a), split(b));
    let (mut x, mut y) = (a.split('.'), b.split('.'));
    loop {
        let order = match (x.next(), y.next()) {
            (None, None) => break,
            // 1.2 is 1.2.0
            (x, y) => part(x.unwrap_or("0")).cmp(&part(y.unwrap_or("0"))),
        };
        if order.is_ne() {
            return order;
        }
    }
    match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => a.split('.').map(part).cmp(b.split('.').map(part)),
    }
}

/// Reads a page with the system's own `curl`, which macOS and Windows have and
/// nearly every Linux: it knows the system's certificates and proxies.
fn fetch(url: &str) -> Option<String> {
    if !url.starts_with("https://") {
        log::warn!("not looking for updates at {url}: it has to be https");
        return None;
    }
    let mut curl = if cfg!(target_os = "macos") {
        Command::new("/usr/bin/curl")
    } else if cfg!(windows) {
        let windows = std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into());
        Command::new(PathBuf::from(windows).join("System32").join("curl.exe"))
    } else {
        Command::new("curl")
    };
    #[cfg(windows)]
    {
        // no console window
        std::os::windows::process::CommandExt::creation_flags(&mut curl, 0x0800_0000);
    }
    // the first: without the user's own settings
    curl.args(["--disable", "--silent", "--fail", "--location"])
        .args(["--proto", "=https", "--proto-redir", "=https"])
        .args(["--max-time", "20", "--max-redirs", "5"])
        .args(["--max-filesize", &MAX_ANSWER.to_string()])
        .args(["--user-agent", "updates", "--", url]);
    let out = curl.stdin(Stdio::null()).output();
    match out {
        Ok(out) if out.status.success() && out.stdout.len() <= MAX_ANSWER => {
            String::from_utf8(out.stdout).ok()
        }
        Ok(out) => {
            log::info!("no answer from {url} ({})", out.status);
            None
        }
        Err(e) => {
            log::info!("couldn't run curl: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    #[test]
    fn versions_are_ordered() {
        let sorted = [
            "0.9",
            "1.0.0-alpha",
            "1.0.0-beta.2",
            "1.0.0-beta.10",
            "1.0.0",
            "1.0.1",
            "1.2",
            "1.10",
            "2.0.0",
        ];
        for (i, a) in sorted.iter().enumerate() {
            for (j, b) in sorted.iter().enumerate() {
                assert_eq!(compare(a, b), i.cmp(&j), "{a} {b}");
            }
        }
        assert_eq!(compare("1.2", "1.2.0+mac"), Ordering::Equal);
    }

    static LOOKS: AtomicUsize = AtomicUsize::new(0);

    fn answer(url: &str) -> Option<String> {
        assert_eq!(url, "https://example.com/v.txt");
        LOOKS.fetch_add(1, SeqCst);
        let page = "version = 1.10.0\nurl = https://example.com/get\nnotes = Better = faster\n";
        Some(page.into())
    }

    #[test]
    fn looks_once_a_day_and_remembers() {
        let dir = std::env::temp_dir().join(format!("ichos-updates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let open = |version| {
            let url = "https://example.com/v.txt".to_string();
            Updates::at(version, url, Some(dir.join("a/updates.txt")), answer)
        };
        let look = |u: &Updates, now| u.look_at(now).map(|t| t.join().unwrap());
        let now = 1_000_000;

        let u = open("1.9.3");
        assert_eq!(u.available(), None);
        look(&u, now).unwrap();
        let update = u.available().unwrap();
        assert_eq!(
            (&*update.version, &*update.notes),
            ("1.10.0", "Better = faster")
        );
        assert!(look(&u, now + 5000).is_none());

        // another instance knows already, and doesn't look until tomorrow
        let other = open("1.9.3");
        assert_eq!(other.available(), Some(update));
        assert!(look(&other, now + 5000).is_none());
        look(&other, now + EVERY).unwrap();
        assert_eq!(LOOKS.load(SeqCst), 2);
        // or if the clock was put back
        look(&other, 5).unwrap();

        other.skip();
        assert_eq!(open("1.9.3").available(), None, "skipped");
        assert_eq!(open("1.10.0").available(), None, "up to date");
        other.set_enabled(false);
        let u = open("1.0.0");
        assert!(!u.enabled() && look(&u, now * 10).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_web_pages_are_opened() {
        for bad in [
            "",
            "version = 2\nurl = http://example.com",
            "version = 2\nurl = file:///etc/passwd",
            "version = 2\nurl = https://a b",
            "version = <html>\nurl = https://example.com",
        ] {
            assert_eq!(Update::read(bad), None, "{bad}");
        }
        assert_eq!(fetch("http://example.com"), None);
    }

    #[test]
    #[ignore = "needs the internet"]
    fn reads_a_real_page() {
        assert!(fetch("https://example.com").unwrap().contains("Example"));
        assert_eq!(fetch("https://example.com/no/such/page.txt"), None);
    }
}
