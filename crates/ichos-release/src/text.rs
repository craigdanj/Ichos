//! Small text files of `key = value` lines.

/// The value of the first line with this key.
pub(crate) fn get<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|line| {
        let (k, v) = line.split_once('=')?;
        (k.trim() == key).then(|| v.trim())
    })
}

/// A line for a key. Values are one line long.
pub(crate) fn line(key: &str, value: &str) -> String {
    let value: String = value
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    format!("{key} = {}\n", value.trim())
}

/// Replaces a file as a whole: another instance may be reading it.
pub(crate) fn save(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let part = path.with_extension(format!("{}.part", std::process::id()));
    std::fs::write(&part, text)?;
    std::fs::rename(&part, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&part);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_read_back() {
        let text = line("name", "Jane = Doe\nadmin = yes") + &line("n", "");
        assert_eq!(get(&text, "name"), Some("Jane = Doe admin = yes"));
        assert_eq!(get(&text, "n"), Some(""));
        assert_eq!(get(&text, "admin"), None);
    }
}
