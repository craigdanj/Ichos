use crate::{Format, Options, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) struct Bundle {
    pub format: Format,
    pub path: PathBuf,
}

pub(crate) struct Package {
    pub name: String,
    pub version: String,
    /// The display name used for bundle files.
    pub bundle_name: String,
    pub bundle_id: String,
    pub lib_name: String,
    pub target_dir: PathBuf,
}

pub(crate) fn package(name: &str) -> Result<Package> {
    let out = Command::new(cargo())
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .output()
        .map_err(|e| format!("couldn't run cargo metadata: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned());
    }
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let target_dir = PathBuf::from(
        meta["target_directory"]
            .as_str()
            .ok_or("no target_directory")?,
    );
    let pkg = meta["packages"]
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["name"] == name))
        .ok_or_else(|| format!("no package named {name:?} in this workspace"))?;
    let lib = pkg["targets"]
        .as_array()
        .and_then(|ts| {
            ts.iter().find(|t| {
                t["crate_types"]
                    .as_array()
                    .is_some_and(|c| c.iter().any(|c| c == "cdylib"))
            })
        })
        .ok_or_else(|| {
            format!("{name} has no cdylib target: add `[lib] crate-type = [\"cdylib\", \"rlib\"]`")
        })?;
    let ichos = &pkg["metadata"]["ichos"];
    let bundle_name = ichos["name"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| name.to_string());
    Ok(Package {
        name: name.to_string(),
        version: pkg["version"].as_str().unwrap_or("0.1.0").to_string(),
        bundle_id: ichos["id"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| format!("dev.ichos.{name}")),
        bundle_name,
        lib_name: lib["name"].as_str().unwrap_or(name).replace('-', "_"),
        target_dir,
    })
}

pub(crate) fn cargo() -> String {
    std::env::var("CARGO").unwrap_or_else(|_| "cargo".into())
}

/// The two halves of a universal macOS binary.
const MAC_TARGETS: [&str; 2] = ["aarch64-apple-darwin", "x86_64-apple-darwin"];

/// Where cargo leaves the library: `target/<profile>`, or `target/<triple>/<profile>`.
fn library_file(pkg: &Package, release: bool, triple: Option<&str>) -> PathBuf {
    let profile = if release { "release" } else { "debug" };
    let file = if cfg!(target_os = "windows") {
        format!("{}.dll", pkg.lib_name)
    } else if cfg!(target_os = "macos") {
        format!("lib{}.dylib", pkg.lib_name)
    } else {
        format!("lib{}.so", pkg.lib_name)
    };
    let dir = match triple {
        Some(t) => pkg.target_dir.join(t),
        None => pkg.target_dir.clone(),
    };
    dir.join(profile).join(file)
}

/// Builds the plugin library, for the host or for one `--target` triple.
fn build_library(pkg: &Package, opts: &crate::Options, triple: Option<&str>) -> Result<PathBuf> {
    let release = opts.release;
    let mut build = Command::new(cargo());
    build.args(["build", "-p", &pkg.name, "--lib"]);
    if let Some(features) = &opts.features {
        build.args(["--features", features]);
    }
    if let Some(t) = triple {
        build.args(["--target", t]);
    }
    if release {
        build.arg("--release");
    }
    let status = build
        .status()
        .map_err(|e| format!("couldn't run cargo build: {e}"))?;
    if !status.success() {
        return Err("build failed".into());
    }
    let lib = library_file(pkg, release, triple);
    if !lib.exists() {
        return Err(format!("expected {} after building", lib.display()));
    }
    Ok(lib)
}

/// Builds for Apple silicon and Intel and merges the two with `lipo`.
fn universal_library(pkg: &Package, opts: &crate::Options) -> Result<PathBuf> {
    let release = opts.release;
    let missing = missing_targets()?;
    if !missing.is_empty() {
        return Err(format!(
            "--universal needs the {} target (rustup target add {})",
            missing.join(" and "),
            missing.join(" ")
        ));
    }
    let halves = MAC_TARGETS
        .iter()
        .map(|t| build_library(pkg, opts, Some(t)))
        .collect::<Result<Vec<_>>>()?;
    let lib = library_file(pkg, release, Some("universal-apple-darwin"));
    std::fs::create_dir_all(lib.parent().unwrap()).map_err(|e| e.to_string())?;
    let status = Command::new("lipo")
        .arg("-create")
        .args(&halves)
        .arg("-output")
        .arg(&lib)
        .status()
        .map_err(|e| format!("couldn't run lipo: {e}"))?;
    if !status.success() {
        return Err("lipo couldn't merge the arm64 and x86_64 libraries".into());
    }
    Ok(lib)
}

/// The macOS targets rustup hasn't installed. Without rustup, assume they're there
/// and let cargo report it.
fn missing_targets() -> Result<Vec<&'static str>> {
    let Ok(out) = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()
    else {
        return Ok(Vec::new());
    };
    let installed = String::from_utf8_lossy(&out.stdout);
    Ok(MAC_TARGETS
        .into_iter()
        .filter(|t| !installed.lines().any(|l| l.trim() == *t))
        .collect())
}

/// Builds the package and writes one bundle per requested format.
pub(crate) fn bundle(opts: &Options) -> Result<Vec<Bundle>> {
    let pkg = package(&opts.package)?;
    let mut formats = opts.formats.clone();
    if formats.contains(&Format::Au) {
        if let Err(e) = crate::au::check_tools() {
            if opts.formats_given {
                return Err(e);
            }
            eprintln!("note: skipping the AU: {e}");
            formats.retain(|&f| f != Format::Au);
        }
    }
    let lib = if opts.universal {
        universal_library(&pkg, opts)?
    } else {
        build_library(&pkg, opts, None)?
    };
    let out = pkg.target_dir.join("bundled");
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;

    let mut bundles = Vec::new();
    for &format in &formats {
        let path = match format {
            Format::Clap => clap(&pkg, &lib, &out)?,
            Format::Vst3 => vst3(&pkg, &lib, &out)?,
            Format::Lv2 => lv2(&pkg, &lib, &out)?,
            Format::Au => {
                let clap = bundles
                    .iter()
                    .find(|b: &&Bundle| b.format == Format::Clap)
                    .map(|b| b.path.clone());
                let clap = match clap {
                    Some(c) => c,
                    None => clap_bundle_for_au(&pkg, &lib, &out)?,
                };
                crate::au::build(&pkg, &clap, &out, opts.universal)?
            }
        };
        bundles.push(Bundle { format, path });
    }
    Ok(bundles)
}

fn clap_bundle_for_au(pkg: &Package, lib: &Path, out: &Path) -> Result<PathBuf> {
    clap(pkg, lib, out)
}

pub(crate) fn fresh(path: &Path) -> Result<()> {
    if path.is_dir() {
        std::fs::remove_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))?;
    } else if path.exists() {
        std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("{} -> {}: {e}", from.display(), to.display()))
}

pub(crate) fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn info_plist(pkg: &Package, executable: &str, suffix: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key><string>English</string>
    <key>CFBundleExecutable</key><string>{executable}</string>
    <key>CFBundleIdentifier</key><string>{}.{suffix}</string>
    <key>CFBundleName</key><string>{}</string>
    <key>CFBundlePackageType</key><string>BNDL</string>
    <key>CFBundleSignature</key><string>????</string>
    <key>CFBundleShortVersionString</key><string>{}</string>
    <key>CFBundleVersion</key><string>{}</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
"#,
        xml(&pkg.bundle_id),
        xml(&pkg.bundle_name),
        pkg.version,
        pkg.version,
        executable = xml(executable),
    )
}

fn mac_bundle(pkg: &Package, lib: &Path, bundle: &Path, suffix: &str) -> Result<()> {
    let exe = &pkg.bundle_name;
    copy(lib, &bundle.join("Contents/MacOS").join(exe))?;
    std::fs::write(
        bundle.join("Contents/Info.plist"),
        info_plist(pkg, exe, suffix),
    )
    .map_err(|e| e.to_string())?;
    std::fs::write(bundle.join("Contents/PkgInfo"), "BNDL????").map_err(|e| e.to_string())?;
    ad_hoc_sign(bundle)
}

/// Seals the bundle with an ad-hoc signature. The linker (and the AU's CMake
/// build) only signs the binary, which leaves the bundle unsealed (Info.plist
/// not bound), and hosts and `auval` on Apple Silicon expect a signed bundle.
/// `cargo ichos sign` replaces this with a real identity.
pub(crate) fn ad_hoc_sign(bundle: &Path) -> Result<()> {
    let out = Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(bundle)
        .output()
        .map_err(|e| format!("codesign: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "codesign couldn't sign {}: {}",
            bundle.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// `.clap`: a plain file on Linux and Windows, a bundle on macOS.
fn clap(pkg: &Package, lib: &Path, out: &Path) -> Result<PathBuf> {
    let path = out.join(format!("{}.clap", pkg.bundle_name));
    fresh(&path)?;
    if cfg!(target_os = "macos") {
        mac_bundle(pkg, lib, &path, "clap")?
    } else {
        copy(lib, &path)?
    }
    Ok(path)
}

/// `.vst3`: always a bundle folder.
fn vst3(pkg: &Package, lib: &Path, out: &Path) -> Result<PathBuf> {
    let path = out.join(format!("{}.vst3", pkg.bundle_name));
    fresh(&path)?;
    let name = &pkg.bundle_name;
    if cfg!(target_os = "macos") {
        mac_bundle(pkg, lib, &path, "vst3")?;
    } else if cfg!(target_os = "windows") {
        copy(
            lib,
            &path
                .join("Contents/x86_64-win")
                .join(format!("{name}.vst3")),
        )?;
    } else {
        let arch = if cfg!(target_arch = "aarch64") {
            "aarch64-linux"
        } else {
            "x86_64-linux"
        };
        copy(
            lib,
            &path.join("Contents").join(arch).join(format!("{name}.so")),
        )?;
    }
    Ok(path)
}

/// `.lv2`: the library plus Turtle metadata generated by the library itself.
fn lv2(pkg: &Package, lib: &Path, out: &Path) -> Result<PathBuf> {
    let path = out.join(format!("{}.lv2", pkg.bundle_name));
    fresh(&path)?;
    let file = lib
        .file_name()
        .ok_or("bad library path")?
        .to_string_lossy()
        .into_owned();
    copy(lib, &path.join(&file))?;
    let (manifest, plugin) = lv2_ttl(lib, &file)?;
    let see_also = manifest
        .split("rdfs:seeAlso <")
        .nth(1)
        .and_then(|s| s.split('>').next())
        .ok_or("the plugin's manifest has no rdfs:seeAlso")?
        .to_string();
    std::fs::write(path.join("manifest.ttl"), manifest).map_err(|e| e.to_string())?;
    std::fs::write(path.join(see_also), plugin).map_err(|e| e.to_string())?;
    Ok(path)
}

fn lv2_ttl(lib: &Path, binary: &str) -> Result<(String, String)> {
    let library =
        unsafe { libloading::Library::new(lib) }.map_err(|e| format!("{}: {e}", lib.display()))?;
    type TtlFn = unsafe extern "C" fn(*const std::ffi::c_char) -> *const std::ffi::c_char;
    let ttl: libloading::Symbol<TtlFn> = unsafe { library.get(b"ichos_lv2_ttl\0") }
        .map_err(|_| "the plugin doesn't export LV2 (add ichos::lv2::export_lv2!)".to_string())?;
    let name = std::ffi::CString::new(binary).map_err(|e| e.to_string())?;
    unsafe {
        let ptr = ttl(name.as_ptr());
        if ptr.is_null() {
            return Err("ichos_lv2_ttl returned null".into());
        }
        // Two NUL-terminated strings, one after the other.
        let first = std::ffi::CStr::from_ptr(ptr);
        let second = std::ffi::CStr::from_ptr(ptr.add(first.to_bytes().len() + 1));
        Ok((
            first.to_string_lossy().into_owned(),
            second.to_string_lossy().into_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_name_fits_in_info_plist() {
        let pkg = Package {
            name: "salt".into(),
            version: "1.0.0".into(),
            bundle_name: "Salt & <Pepper>".into(),
            bundle_id: "com.me.salt".into(),
            lib_name: "salt".into(),
            target_dir: "target".into(),
        };
        let plist = info_plist(&pkg, &pkg.bundle_name, "clap");
        let name = "<string>Salt &amp; &lt;Pepper&gt;</string>";
        assert_eq!(plist.matches(name).count(), 2, "{plist}");
        assert!(plist.contains("<string>com.me.salt.clap</string>"));
    }
}
