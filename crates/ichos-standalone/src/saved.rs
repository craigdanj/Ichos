//! The standalone app's state between launches: parameters, MIDI learn links
//! and the plugin's own state (such as the path of a loaded file), in the same
//! format plugin hosts save.

use ichos_core::wrapper::{ParamTable, load_state, save_state};
use ichos_core::{PluginInfo, PluginState};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

/// Where the app keeps `info`'s plugin state, following each platform's
/// convention for app settings:
///
/// * macOS: `~/Library/Application Support/<vendor>/<name>/state.ichosstate`
/// * Windows: `%APPDATA%\<vendor>\<name>\state.ichosstate`
/// * Linux and others: `$XDG_CONFIG_HOME/<vendor>/<name>/state.ichosstate`
///   (`~/.config/…` by default)
pub fn default_state_path(info: &PluginInfo) -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(target_os = "macos") {
        env("HOME")?.join("Library/Application Support")
    } else if cfg!(target_os = "windows") {
        env("APPDATA")?
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))?
    };
    Some(
        base.join(file_name(info.vendor))
            .join(file_name(info.name))
            .join("state.ichosstate"),
    )
}

/// `name` made safe as a file name on every platform.
fn file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "Untitled".into()
    } else {
        trimmed.into()
    }
}

/// A plugin's state, kept in a file between launches of the standalone app.
pub struct SavedState {
    path: PathBuf,
    table: Arc<ParamTable>,
    custom: Option<Arc<dyn PluginState>>,
    /// What the file holds, so unchanged state isn't written again.
    written: Mutex<Vec<u8>>,
}

impl std::fmt::Debug for SavedState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SavedState")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl SavedState {
    /// State for the parameters in `table` and the plugin's own `custom`
    /// state ([`Plugin::state`](ichos_core::Plugin::state)), kept at `path`.
    pub fn new(
        path: impl Into<PathBuf>,
        table: Arc<ParamTable>,
        custom: Option<Arc<dyn PluginState>>,
    ) -> Self {
        Self {
            path: path.into(),
            table,
            custom,
            written: Mutex::new(Vec::new()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Restores the saved state, if there is any. Call before
    /// [`Plugin::prepare`](ichos_core::Plugin::prepare), so a loader the
    /// plugin state names (a sample, an impulse response) starts at the
    /// right sample rate. `Ok(false)`: nothing saved yet.
    pub fn restore(&self) -> std::io::Result<bool> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        if !load_state(&self.table, self.custom.as_deref(), &bytes) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "not a state this plugin can read",
            ));
        }
        *self.written.lock().unwrap_or_else(|e| e.into_inner()) = bytes;
        Ok(true)
    }

    /// Writes the current state if it changed since it was last written or
    /// restored. Returns whether it wrote. The file is replaced in one step,
    /// so a crash never leaves half a state.
    pub fn save(&self) -> std::io::Result<bool> {
        let bytes = save_state(&self.table, self.custom.as_deref());
        let mut written = self.written.lock().unwrap_or_else(|e| e.into_inner());
        if *written == bytes {
            return Ok(false);
        }
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, &bytes)?;
        std::fs::rename(&tmp, &self.path)?;
        *written = bytes;
        Ok(true)
    }

    /// Saves every `every` while the returned [`Autosave`] lives (so a crash
    /// loses little), and once more when it's dropped or
    /// [finished](Autosave::finish).
    pub fn autosave(self: &Arc<Self>, every: Duration) -> Autosave {
        let (stop, stopped) = mpsc::channel::<()>();
        let state = self.clone();
        let thread = std::thread::Builder::new()
            .name("ichos-autosave".into())
            .spawn(move || {
                while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(every) {
                    if let Err(e) = state.save() {
                        eprintln!("warning: couldn't save {}: {e}", state.path.display());
                    }
                }
                state.save().map(|_| ())
            })
            .ok();
        Autosave {
            stop: Some(stop),
            thread,
        }
    }
}

/// Saves a [`SavedState`] in the background; see [`SavedState::autosave`].
#[derive(Debug)]
pub struct Autosave {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<std::io::Result<()>>>,
}

impl Autosave {
    /// Stops autosaving and saves one last time.
    pub fn finish(mut self) -> std::io::Result<()> {
        self.stop_and_save()
    }

    fn stop_and_save(&mut self) -> std::io::Result<()> {
        drop(self.stop.take());
        match self.thread.take().map(JoinHandle::join) {
            Some(Ok(result)) => result,
            Some(Err(_)) => Err(std::io::Error::other("the autosave thread panicked")),
            None => Ok(()),
        }
    }
}

impl Drop for Autosave {
    fn drop(&mut self) {
        let _ = self.stop_and_save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ichos_core::CcMapping;
    use ichos_params::{FloatParam, FloatRange, Param, Params};

    struct P {
        level: FloatParam,
    }
    impl Params for P {
        fn list(&self) -> Vec<&dyn Param> {
            vec![&self.level]
        }
    }

    #[derive(Default)]
    struct FilePath(Mutex<String>);
    impl PluginState for FilePath {
        fn save(&self) -> Vec<u8> {
            self.0.lock().unwrap().clone().into_bytes()
        }
        fn load(&self, data: &[u8]) -> bool {
            *self.0.lock().unwrap() = String::from_utf8_lossy(data).into_owned();
            true
        }
    }

    fn app() -> (Arc<P>, Arc<ParamTable>, Arc<FilePath>) {
        let p = Arc::new(P {
            level: FloatParam::new(
                "level",
                "Level",
                1.0,
                FloatRange::Linear {
                    min: 0.0,
                    max: 10.0,
                },
            ),
        });
        let table = Arc::new(ParamTable::new(p.clone()));
        (p, table, Arc::default())
    }

    #[test]
    fn state_survives_a_relaunch() {
        let dir = std::env::temp_dir().join(format!("ichos-saved-{}", std::process::id()));
        let path = dir.join("Acme/Synth/state.ichosstate");
        let _ = std::fs::remove_dir_all(&dir);

        // first launch: nothing saved; the user plays with it, then quits
        let (p, table, file) = app();
        let saved = Arc::new(SavedState::new(
            &path,
            table.clone(),
            Some(file.clone() as Arc<dyn PluginState>),
        ));
        assert!(!saved.restore().unwrap());
        let autosave = saved.autosave(Duration::from_secs(3600));
        p.level.set_plain(7.0);
        table.midi_map().map(CcMapping::new(0, 21, p.level.hash()));
        *file.0.lock().unwrap() = "/samples/kick.wav".into();
        autosave.finish().unwrap();
        assert!(path.exists());
        assert!(!saved.save().unwrap(), "unchanged: not written again");

        // second launch
        let (p, table, file) = app();
        let saved = SavedState::new(
            &path,
            table.clone(),
            Some(file.clone() as Arc<dyn PluginState>),
        );
        assert!(saved.restore().unwrap());
        assert_eq!(p.level.plain(), 7.0);
        assert_eq!(table.midi_map().mappings_for(p.level.hash()).len(), 1);
        assert_eq!(*file.0.lock().unwrap(), "/samples/kick.wav");
        assert!(!saved.save().unwrap());

        // a damaged file is reported, and leaves the defaults
        std::fs::write(&path, b"ICHS\x09\x00").unwrap();
        let (p, table, _) = app();
        assert!(SavedState::new(&path, table, None).restore().is_err());
        assert_eq!(p.level.plain(), 1.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn paths_follow_platform_conventions() {
        let info = PluginInfo {
            name: "Synth/X",
            vendor: "Acme",
            ..PluginInfo::instrument()
        };
        let path = default_state_path(&info).unwrap();
        assert!(
            path.ends_with("Acme/Synth_X/state.ichosstate")
                || path.ends_with(r"Acme\Synth_X\state.ichosstate")
        );
    }
}
