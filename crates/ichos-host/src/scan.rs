use crate::{PluginDescription, describe};
use std::path::{Path, PathBuf};

/// Standard plugin folders for this OS, CLAP then VST3, plus `CLAP_PATH` and
/// `VST3_PATH` if set.
pub fn standard_paths() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut paths = Vec::new();
    for var in ["CLAP_PATH", "VST3_PATH"] {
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
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Some(h) = &home {
            paths.push(h.join(".clap"));
            paths.push(h.join(".vst3"));
        }
        paths.extend(
            [
                "/usr/lib/clap",
                "/usr/local/lib/clap",
                "/usr/lib/vst3",
                "/usr/local/lib/vst3",
            ]
            .map(PathBuf::from),
        );
    }
    paths
}

/// Finds every plugin in the standard folders.
///
/// This loads each library to read its metadata, in this process.
pub fn scan() -> Vec<PluginDescription> {
    scan_paths(&standard_paths())
}

/// Finds every plugin under `roots` (searched recursively, bundles not entered).
pub fn scan_paths(roots: &[PathBuf]) -> Vec<PluginDescription> {
    let mut files = Vec::new();
    for root in roots {
        collect(root, &mut files, 0);
    }
    files.sort();
    files.dedup();
    files
        .iter()
        .filter_map(|f| describe(f).ok())
        .flatten()
        .collect()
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
            Some("clap") | Some("vst3") => out.push(path),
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
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn standard_paths_cover_both_formats() {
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
    }
}
