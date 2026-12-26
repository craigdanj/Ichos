//! `cargo ichos license`: makes the keys and licenses for plugins that are sold.

use crate::Result;
use ichos_release::{License, SecretKey};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

pub(crate) const USAGE: &str = "\
cargo ichos license new-keys <file>
    Makes a secret key, saves it in <file> and prints the public key that goes
    in the plugin.
cargo ichos license public-key --key <file>
    Prints it again.
cargo ichos license make --key <file> --product <id>[,<id>...] --name <name>
        [--note <text>] [--expires <date>] [--updates-until <date>]
    Prints a license to send to the person. Dates are written as 2027-12-31.";

pub(crate) fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let usage = |why: String| format!("{why}\n{USAGE}");
    match args.next().as_deref() {
        Some("new-keys") => {
            let file = args.next().ok_or_else(|| usage("missing file".into()))?;
            new_keys(Path::new(&file))
        }
        Some("public-key") => {
            let options = Options::read(args).map_err(usage)?;
            println!("{}", options.secret()?.public());
            Ok(())
        }
        Some("make") => {
            let options = Options::read(args).map_err(usage)?;
            let license = options.license().map_err(usage)?;
            print!("{}", options.secret()?.license(&license));
            Ok(())
        }
        Some("--help" | "-h") | None => {
            println!("{USAGE}");
            Ok(())
        }
        Some(other) => Err(usage(format!("unknown command {other:?} for license"))),
    }
}

fn new_keys(file: &Path) -> Result<()> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("no random numbers: {e}"))?;
    let secret = SecretKey::from_random(bytes);
    let mut options = OpenOptions::new();
    // never over another key: licenses made with that would be lost
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut out = options
        .open(file)
        .map_err(|e| format!("{}: {e}", file.display()))?;
    writeln!(out, "{}", secret.text()).map_err(|e| format!("{}: {e}", file.display()))?;
    println!("{}", secret.public());
    eprintln!(
        "\nThat's the public key, for your plugin's LicenseTerms.\n\
         The secret key is in {}. Whoever has it can make licenses, so keep it out of\n\
         your repository. Keep a copy somewhere safe too: without it you can't make more.",
        file.display()
    );
    Ok(())
}

#[derive(Debug, Default)]
struct Options {
    key: Option<String>,
    products: Vec<String>,
    name: String,
    note: String,
    expires: Option<String>,
    updates_until: Option<String>,
}

impl Options {
    fn read(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let mut o = Self::default();
        while let Some(flag) = args.next() {
            let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
            match flag.as_str() {
                "--key" => o.key = Some(value),
                "--product" => o.products = value.split(',').map(|p| p.trim().into()).collect(),
                "--name" => o.name = value,
                "--note" => o.note = value,
                "--expires" => o.expires = Some(date(value)?),
                "--updates-until" => o.updates_until = Some(date(value)?),
                _ => return Err(format!("unknown option {flag:?}")),
            }
        }
        Ok(o)
    }

    fn secret(&self) -> Result<SecretKey> {
        let file = self.key.as_deref().ok_or("missing --key <file>")?;
        let text = std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?;
        SecretKey::read(&text).ok_or_else(|| format!("{file} has no secret key in it"))
    }

    fn license(&self) -> Result<License> {
        let (Some(first), false) = (self.products.first(), self.name.trim().is_empty()) else {
            return Err("a license needs a --product and a --name".into());
        };
        let mut license = License::new(&self.name, first);
        license.products.clone_from(&self.products);
        license.note.clone_from(&self.note);
        license.expires.clone_from(&self.expires);
        license.updates_until.clone_from(&self.updates_until);
        Ok(license)
    }
}

/// Dates are compared as text, so they have to be written the one way.
fn date(text: String) -> Result<String> {
    let parts: Vec<u32> = text.split('-').filter_map(|p| p.parse().ok()).collect();
    let fine = match parts[..] {
        [y, m, d] => {
            let written = format!("{y:04}-{m:02}-{d:02}");
            written == text && (1..=12).contains(&m) && (1..=31).contains(&d)
        }
        _ => false,
    };
    if fine {
        Ok(text)
    } else {
        Err(format!("{text:?} isn't a date such as 2027-12-31"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<Options> {
        Options::read(args.iter().map(ToString::to_string))
    }

    #[test]
    fn options_make_a_license() {
        let o = read(&[
            "--product",
            "us.a, us.b",
            "--name",
            "Jo",
            "--expires",
            "2027-02-28",
        ]);
        let license = o.unwrap().license().unwrap();
        assert_eq!(license.products, ["us.a", "us.b"]);
        assert_eq!(license.expires.as_deref(), Some("2027-02-28"));
        assert!(read(&["--name", "Jo"]).unwrap().license().is_err());
        for bad in ["2027-2-28", "28-02-2027", "2027-13-01", "soon", "2027-02"] {
            assert!(read(&["--expires", bad]).is_err(), "{bad}");
        }
        assert!(read(&["--nmae", "Jo"]).is_err() && read(&["--name"]).is_err());
    }

    #[test]
    fn keys_are_never_overwritten() {
        let file = std::env::temp_dir().join(format!("ichos-keys-{}", std::process::id()));
        let _ = std::fs::remove_file(&file);
        new_keys(&file).unwrap();
        let first = std::fs::read_to_string(&file).unwrap();
        assert!(SecretKey::read(&first).is_some());
        assert!(new_keys(&file).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), first);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "nobody else may read it");
        }
        let _ = std::fs::remove_file(&file);
    }
}
