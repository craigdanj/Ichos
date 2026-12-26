use crate::bundle::Bundle;
use crate::{Format, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The per-user plugin folder for a format.
fn user_folder(format: Format) -> Result<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let path = match (
        format,
        cfg!(target_os = "macos"),
        cfg!(target_os = "windows"),
    ) {
        (Format::Clap, true, _) => home.map(|h| h.join("Library/Audio/Plug-Ins/CLAP")),
        (Format::Vst3, true, _) => home.map(|h| h.join("Library/Audio/Plug-Ins/VST3")),
        (Format::Au, true, _) => home.map(|h| h.join("Library/Audio/Plug-Ins/Components")),
        (Format::Clap, _, true) => local.map(|l| l.join("Programs/Common/CLAP")),
        (Format::Vst3, _, true) => local.map(|l| l.join("Programs/Common/VST3")),
        (Format::Clap, false, false) => home.map(|h| h.join(".clap")),
        (Format::Vst3, false, false) => home.map(|h| h.join(".vst3")),
        (Format::Lv2, false, false) => home.map(|h| h.join(".lv2")),
        _ => None,
    };
    path.ok_or_else(|| format!("no install folder for {format:?} on this OS"))
}

pub(crate) fn copy_recursive(from: &Path, to: &Path) -> Result<()> {
    if from.is_dir() {
        std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
        for entry in std::fs::read_dir(from).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            copy_recursive(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(from, to)
            .map(|_| ())
            .map_err(|e| format!("{}: {e}", to.display()))
    }
}

pub(crate) fn install(bundle: &Bundle) -> Result<PathBuf> {
    let folder = user_folder(bundle.format)?;
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let dest = folder.join(bundle.path.file_name().ok_or("bad bundle path")?);
    if dest.is_dir() {
        std::fs::remove_dir_all(&dest).map_err(|e| e.to_string())?;
    }
    copy_recursive(&bundle.path, &dest)?;
    Ok(dest)
}

pub(crate) fn on_path(tool: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths)
            .any(|p| p.join(tool).is_file() || p.join(format!("{tool}.exe")).is_file())
    })
}

fn run(tool: &str, args: &[&std::ffi::OsStr]) -> Result<bool> {
    println!(
        "$ {tool} {}",
        args.iter()
            .map(|a| a.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    );
    let status = Command::new(tool)
        .args(args)
        .status()
        .map_err(|e| format!("{tool}: {e}"))?;
    Ok(status.success())
}

/// Runs whichever validators are installed. Returns `false` if one fails;
/// a missing validator is reported and skipped.
pub(crate) fn validate(bundle: &Bundle) -> Result<bool> {
    struct Outcome {
        ok: bool,
        ran: bool,
    }
    fn try_tool(o: &mut Outcome, tool: &str, args: &[&std::ffi::OsStr], hint: &str) -> Result<()> {
        if on_path(tool) {
            o.ran = true;
            o.ok &= run(tool, args)?;
        } else {
            println!("skipping {tool} (not installed: {hint})");
        }
        Ok(())
    }
    let path = bundle.path.as_os_str();
    let mut o = Outcome {
        ok: true,
        ran: false,
    };
    match bundle.format {
        Format::Clap => try_tool(
            &mut o,
            "clap-validator",
            &["validate".as_ref(), path],
            "cargo install --git https://github.com/free-audio/clap-validator clap-validator",
        )?,
        Format::Vst3 => try_tool(
            &mut o,
            "validator",
            &[path],
            "build the `validator` target of the VST3 SDK",
        )?,
        Format::Lv2 => {
            let lv2_path = bundle
                .path
                .parent()
                .map(|p| p.as_os_str().to_owned())
                .unwrap_or_default();
            if on_path("lv2ls") {
                o.ran = true;
                println!("$ LV2_PATH={} lv2ls", lv2_path.to_string_lossy());
                let out = Command::new("lv2ls")
                    .env("LV2_PATH", &lv2_path)
                    .output()
                    .map_err(|e| e.to_string())?;
                let text = String::from_utf8_lossy(&out.stdout);
                println!("{text}");
                o.ok &= text.lines().count() > 0;
            } else {
                println!("skipping lilv checks (install lilv-utils)");
            }
            try_tool(
                &mut o,
                "lv2lint",
                &[path],
                "https://open-music-kontrollers.ch/lv2/lv2lint",
            )?;
        }
        Format::Au => try_tool(&mut o, "auval", &["-a".as_ref()], "auval comes with macOS")?,
    }
    if matches!(bundle.format, Format::Clap | Format::Vst3 | Format::Au) {
        try_tool(
            &mut o,
            "pluginval",
            &["--validate".as_ref(), path],
            "https://github.com/Tracktion/pluginval",
        )?;
    }
    if !o.ran {
        println!("no validators found for {}", bundle.path.display());
    }
    Ok(o.ok)
}

/// macOS: codesign with hardened runtime, then optionally notarize and staple.
pub(crate) fn sign(bundle: &Bundle, identity: &str, notary_profile: Option<&str>) -> Result<()> {
    if !cfg!(target_os = "macos") {
        return Err("signing is only implemented for macOS (on Windows use signtool)".into());
    }
    let path = bundle.path.as_os_str();
    let ok = run(
        "codesign",
        &[
            "--force".as_ref(),
            "--options".as_ref(),
            "runtime".as_ref(),
            "--timestamp".as_ref(),
            "--sign".as_ref(),
            identity.as_ref(),
            path,
        ],
    )?;
    if !ok {
        return Err(format!("codesign failed for {}", bundle.path.display()));
    }
    if let Some(profile) = notary_profile {
        let zip = bundle.path.with_extension("zip");
        if !run(
            "ditto",
            &[
                "-c".as_ref(),
                "-k".as_ref(),
                "--keepParent".as_ref(),
                path,
                zip.as_os_str(),
            ],
        )? {
            return Err("couldn't zip the bundle for notarization".into());
        }
        let notarized = notarize(&zip, &bundle.path, profile);
        let _ = std::fs::remove_file(&zip);
        notarized?;
    }
    println!("signed {}", bundle.path.display());
    Ok(())
}

/// Sends `file` to Apple and staples the result to `path`: the same file, or
/// the bundle zipped up in it.
pub(crate) fn notarize(file: &Path, path: &Path, profile: &str) -> Result<()> {
    let submitted = run(
        "xcrun",
        &[
            "notarytool".as_ref(),
            "submit".as_ref(),
            file.as_os_str(),
            "--keychain-profile".as_ref(),
            profile.as_ref(),
            "--wait".as_ref(),
        ],
    )?;
    let staple = ["stapler".as_ref(), "staple".as_ref(), path.as_os_str()];
    if !submitted || !run("xcrun", &staple)? {
        return Err(format!("notarization failed for {}", path.display()));
    }
    Ok(())
}
