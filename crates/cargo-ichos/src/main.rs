//! `cargo ichos`: run, build, bundle, install, validate and sign Ichos
//! plugins, and make installers for them.
//!
//! ```text
//! cargo ichos new <name> [--template synth|effect|distortion|midi-effect] [--gui egui|vello] [--ichos-path <path>]
//! cargo ichos dev [package] [--release] [--features <list>] [--bin <app>] [-- <app options>]
//! cargo ichos bundle <package> [--format clap,vst3,lv2,au | all] [--release] [--universal] [--features <list>]
//! cargo ichos install <package> [--format ...] [--release] [--universal] [--features <list>]
//! cargo ichos validate <package> [--format ...] [--release] [--universal] [--features <list>]
//! cargo ichos sign <package> --identity <id> [--notarize <keychain-profile>]   (macOS)
//! cargo ichos installer <package> [--format ...] [--universal] [--features <list>]   (macOS, Windows)
//!     [--identity <id>] [--installer-identity <id>] [--notarize <keychain-profile>]
//! cargo ichos license new-keys <file> | make --key <file> --product <id> --name <name> ...
//! ```
//!
//! Bundles go to `target/bundled/`. The bundle name comes from
//! `[package.metadata.ichos] name = "..."`, or the package name.

#![allow(unsafe_code)] // Loading the built plugin to read its LV2 metadata.

mod au;
mod bundle;
mod dev;
mod installer;
mod license;
mod new;
mod tools;

use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Format {
    Clap,
    Vst3,
    Lv2,
    Au,
}

impl Format {
    fn parse_list(s: &str) -> Result<Vec<Format>> {
        if s == "all" {
            return Ok(Self::defaults());
        }
        s.split(',')
            .map(|f| match f.trim() {
                "clap" => Ok(Format::Clap),
                "vst3" => Ok(Format::Vst3),
                "lv2" => Ok(Format::Lv2),
                "au" => Ok(Format::Au),
                other => Err(format!(
                    "unknown format {other:?} (clap, vst3, lv2, au, all)"
                )),
            })
            .collect()
    }

    /// Every format that makes sense on this OS.
    fn defaults() -> Vec<Format> {
        let mut f = vec![Format::Clap, Format::Vst3];
        if cfg!(target_os = "linux") {
            f.push(Format::Lv2);
        }
        if cfg!(target_os = "macos") {
            f.push(Format::Au);
        }
        f
    }
}

pub(crate) struct Options {
    pub package: String,
    pub formats: Vec<Format>,
    /// `--format` was given, so every format in it is required.
    pub formats_given: bool,
    pub release: bool,
    /// macOS: build arm64 and x86_64 and merge them into one binary.
    pub universal: bool,
    /// Cargo features to build the plugin with, as `--features` takes them.
    pub features: Option<String>,
}

pub(crate) type Result<T> = std::result::Result<T, String>;

const USAGE: &str = "\
cargo ichos new <name> [--template synth|effect|distortion|midi-effect] [--gui egui|vello] [--ichos-path <path>]
cargo ichos dev [package] [--release] [--features <list>] [--bin <app>] [-- <app options>]
cargo ichos bundle <package> [--format clap,vst3,lv2,au | all] [--release] [--universal] [--features <list>]
cargo ichos install <package> [--format ...] [--release] [--universal] [--features <list>]
cargo ichos validate <package> [--format ...] [--release] [--universal] [--features <list>]
cargo ichos sign <package> --identity <codesign identity> [--notarize <keychain profile>] [--universal]
cargo ichos installer <package> [--format ...] [--universal] [--features <list>]
    [--identity <codesign identity>] [--installer-identity <identity>] [--notarize <keychain profile>]
cargo ichos license new-keys <file> | make --key <file> --product <id> --name <name> ...";

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // `cargo ichos ...` runs us as `cargo-ichos ichos ...`.
    if args.first().map(String::as_str) == Some("ichos") {
        args.remove(0);
    }
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn take_value(args: &mut Vec<String>, flag: &str) -> Result<Option<String>> {
    match args.iter().position(|a| a == flag) {
        Some(i) if i + 1 < args.len() => {
            let v = args.remove(i + 1);
            args.remove(i);
            Ok(Some(v))
        }
        Some(_) => Err(format!("{flag} needs a value")),
        None => Ok(None),
    }
}

fn take_flag(args: &mut Vec<String>, flag: &str) -> bool {
    match args.iter().position(|a| a == flag) {
        Some(i) => {
            args.remove(i);
            true
        }
        None => false,
    }
}

fn options(mut args: Vec<String>) -> Result<(Options, Vec<String>)> {
    let format = take_value(&mut args, "--format")?;
    let formats_given = format.is_some();
    let formats = match format {
        Some(f) => Format::parse_list(&f)?,
        None => Format::defaults(),
    };
    let release = take_flag(&mut args, "--release");
    let universal = take_flag(&mut args, "--universal");
    let features = take_value(&mut args, "--features")?;
    if universal && !cfg!(target_os = "macos") {
        return Err("--universal builds macOS binaries, so it only works on macOS".into());
    }
    if args.is_empty() {
        return Err(format!("missing package name\n{USAGE}"));
    }
    let package = args.remove(0);
    Ok((
        Options {
            package,
            formats,
            formats_given,
            release,
            universal,
            features,
        },
        args,
    ))
}

fn run(mut args: Vec<String>) -> Result<()> {
    let command = if args.is_empty() {
        String::from("help")
    } else {
        args.remove(0)
    };
    match command.as_str() {
        "new" if args.iter().any(|a| a == "--help" || a == "-h") => {
            println!("{USAGE}");
            Ok(())
        }
        "new" => {
            // --instrument and --effect are the older spellings
            let mut template = new::Template::Synth;
            if take_flag(&mut args, "--effect") {
                template = new::Template::Effect;
            }
            take_flag(&mut args, "--instrument");
            if let Some(name) = take_value(&mut args, "--template")? {
                template = new::Template::parse(&name)?;
            }
            let gui = match take_value(&mut args, "--gui")? {
                Some(name) => new::Gui::parse(&name)?,
                None => new::Gui::Egui,
            };
            let ichos_path = take_value(&mut args, "--ichos-path")?.map(PathBuf::from);
            if let Some(flag) = args.iter().find(|a| a.starts_with('-')) {
                return Err(format!("unknown option {flag:?} for new\n{USAGE}"));
            }
            let name = args.first().ok_or("missing project name")?;
            new::create(name, template, gui, ichos_path.as_deref())
        }
        "dev"
            if args
                .iter()
                .take_while(|a| *a != "--")
                .any(|a| a == "--help" || a == "-h") =>
        {
            println!("{USAGE}");
            Ok(())
        }
        "license" => license::run(args.into_iter()),
        "dev" => dev::run(args),
        "bundle" => {
            let (opts, _) = options(args)?;
            let bundles = bundle::bundle(&opts)?;
            for b in bundles {
                println!("bundled {}", b.path.display());
            }
            Ok(())
        }
        "install" => {
            let (opts, _) = options(args)?;
            for b in bundle::bundle(&opts)? {
                let dest = tools::install(&b)?;
                println!("installed {}", dest.display());
            }
            Ok(())
        }
        "validate" => {
            let (opts, _) = options(args)?;
            let bundles = bundle::bundle(&opts)?;
            let mut failed = false;
            for b in &bundles {
                failed |= !tools::validate(b)?;
            }
            if failed {
                Err("validation failed".into())
            } else {
                Ok(())
            }
        }
        "sign" => {
            let (opts, mut rest) = options(args)?;
            let identity = take_value(&mut rest, "--identity")?.ok_or("--identity is required")?;
            let profile = take_value(&mut rest, "--notarize")?;
            for b in bundle::bundle(&opts)? {
                tools::sign(&b, &identity, profile.as_deref())?;
            }
            Ok(())
        }
        "installer" => {
            let signing = installer::Signing {
                plugins: take_value(&mut args, "--identity")?,
                installer: take_value(&mut args, "--installer-identity")?,
                notarize: take_value(&mut args, "--notarize")?,
            };
            let (mut opts, rest) = options(args)?;
            if let Some(extra) = rest.first() {
                return Err(format!("unknown option {extra:?} for installer\n{USAGE}"));
            }
            opts.release = true; // it's for other people
            let path = installer::installer(&opts, &signing)?;
            println!("made {}", path.display());
            Ok(())
        }
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            Ok(())
        }
        other => Err(format!("unknown command {other:?}\n{USAGE}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_formats_and_options() {
        assert_eq!(
            Format::parse_list("clap,vst3").unwrap(),
            vec![Format::Clap, Format::Vst3]
        );
        assert!(Format::parse_list("vst2").is_err());
        let (o, rest) = options(vec![
            "synth".into(),
            "--release".into(),
            "--format".into(),
            "lv2".into(),
            "x".into(),
        ])
        .unwrap();
        assert_eq!(
            (o.package.as_str(), o.release, o.formats.clone(), rest),
            ("synth", true, vec![Format::Lv2], vec!["x".to_string()])
        );
        assert!(o.formats_given);
        let (o, _) = options(vec!["synth".into()]).unwrap();
        assert!(!o.formats_given);
        assert!(!o.universal);
        assert_eq!(o.formats, Format::defaults());
        if cfg!(target_os = "macos") {
            assert!(
                options(vec!["synth".into(), "--universal".into()])
                    .unwrap()
                    .0
                    .universal
            );
        } else {
            assert!(options(vec!["synth".into(), "--universal".into()]).is_err());
        }
        assert!(options(vec![]).is_err());
    }
}
