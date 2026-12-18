//! Audio Unit (AUv2) builds for Logic Pro and GarageBand, via the free-audio
//! clap-wrapper project, which hosts the CLAP build inside an AU shell.
//!
//! Needs macOS with Xcode command-line tools, CMake and git. The AU's
//! four-character codes come from `[package.metadata.ichos]`:
//! `au-type` ("aumu" instrument / "aufx" effect / "aumi" MIDI effect), `au-subtype` and
//! `au-manufacturer` (each exactly four ASCII characters).

use crate::Result;
use crate::bundle::Package;
use std::path::{Path, PathBuf};

/// Checks the tools the AU build needs, before anything is built.
pub(crate) fn check_tools() -> Result<()> {
    if !cfg!(target_os = "macos") {
        return Err("AU plugins can only be built on macOS".into());
    }
    let missing: Vec<&str> = ["cmake", "git"]
        .into_iter()
        .filter(|t| !crate::tools::on_path(t))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the AU build needs {} (brew install cmake; git comes with `xcode-select --install`)",
            missing.join(" and ")
        ))
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn build(
    _pkg: &Package,
    _clap: &Path,
    _out: &Path,
    _universal: bool,
) -> Result<PathBuf> {
    Err("AU plugins can only be built on macOS".into())
}

#[cfg(target_os = "macos")]
pub(crate) fn build(pkg: &Package, clap: &Path, out: &Path, universal: bool) -> Result<PathBuf> {
    use std::process::Command;

    let codes = au_codes(pkg)?;
    let work = out.join("au-build").join(&pkg.name);
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let cmake = format!(
        r#"cmake_minimum_required(VERSION 3.21)
project({name}_au LANGUAGES C CXX OBJC OBJCXX)
set(CMAKE_OSX_DEPLOYMENT_TARGET 10.15)
# Apple's AudioUnitSDK (fetched by clap-wrapper) is C++17.
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
include(FetchContent)
set(CLAP_WRAPPER_DOWNLOAD_DEPENDENCIES TRUE)
set(CLAP_WRAPPER_BUILD_AUV2 TRUE)
# clap-wrapper v0.18.0, pinned by commit (the version the AU build is tested with).
FetchContent_Declare(clap-wrapper GIT_REPOSITORY https://github.com/free-audio/clap-wrapper.git GIT_TAG c3a2531a5e66572b4246fc64271e2103d0de37bb)
FetchContent_MakeAvailable(clap-wrapper)
add_library({name}_au MODULE)
target_add_auv2_wrapper(
    TARGET {name}_au
    OUTPUT_NAME "{bundle}"
    BUNDLE_IDENTIFIER "{id}.au"
    BUNDLE_VERSION "{version}"
    MANUFACTURER_NAME "{manufacturer_name}"
    MANUFACTURER_CODE "{manufacturer}"
    SUBTYPE_CODE "{subtype}"
    INSTRUMENT_TYPE "{au_type}"
    MACOS_EMBEDDED_CLAP_LOCATION "{clap}"
)
"#,
        name = pkg.name.replace('-', "_"),
        bundle = pkg.bundle_name,
        id = pkg.bundle_id,
        version = pkg.version,
        manufacturer_name = codes.manufacturer_name,
        manufacturer = codes.manufacturer,
        subtype = codes.subtype,
        au_type = codes.au_type,
        clap = clap.display(),
    );
    std::fs::write(work.join("CMakeLists.txt"), cmake).map_err(|e| e.to_string())?;
    let run = |args: &[&str]| -> Result<()> {
        let status = Command::new("cmake")
            .args(args)
            .current_dir(&work)
            .status()
            .map_err(|e| format!("cmake: {e}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("cmake {} failed", args.join(" ")))
        }
    };
    let built = work
        .join("build")
        .join(format!("{}.component", pkg.bundle_name));
    // clap-wrapper copies its Info.plist (with the AudioComponents entry) into
    // the bundle only when the component links, but every configure rewrites
    // it from CMake's default template. Removing the old component makes each
    // build relink, so the plist is always clap-wrapper's.
    if built.exists() {
        std::fs::remove_dir_all(&built).map_err(|e| format!("{}: {e}", built.display()))?;
    }
    // Set on every configure, since CMake caches it: empty means the host's arch.
    let archs = if universal {
        "-DCMAKE_OSX_ARCHITECTURES=arm64;x86_64"
    } else {
        "-DCMAKE_OSX_ARCHITECTURES="
    };
    run(&["-B", "build", "-DCMAKE_BUILD_TYPE=Release", archs])?;
    run(&["--build", "build", "--config", "Release"])?;
    let plist = std::fs::read_to_string(built.join("Contents/Info.plist")).unwrap_or_default();
    if !plist.contains("<key>AudioComponents</key>") {
        return Err(format!(
            "{} has no AudioComponents entry in its Info.plist, so hosts won't find it",
            built.display()
        ));
    }
    let dest = out.join(format!("{}.component", pkg.bundle_name));
    if dest.exists() {
        std::fs::remove_dir_all(&dest).map_err(|e| e.to_string())?;
    }
    let status = Command::new("cp")
        .args(["-R"])
        .arg(&built)
        .arg(&dest)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err(format!("couldn't find the built AU at {}", built.display()));
    }
    // The embedded .clap is already signed; seal the component around it.
    crate::bundle::ad_hoc_sign(&dest)?;
    Ok(dest)
}

#[cfg(target_os = "macos")]
struct Codes {
    au_type: String,
    subtype: String,
    manufacturer: String,
    manufacturer_name: String,
}

#[cfg(target_os = "macos")]
fn au_codes(pkg: &Package) -> Result<Codes> {
    let out = std::process::Command::new(crate::bundle::cargo())
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .output()
        .map_err(|e| e.to_string())?;
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let ichos = meta["packages"]
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["name"] == pkg.name.as_str()))
        .map(|p| p["metadata"]["ichos"].clone())
        .unwrap_or_default();
    let code = |key: &str| -> Result<String> {
        let v = ichos[key].as_str().ok_or_else(|| {
            format!("set [package.metadata.ichos] {key} = \"xxxx\" to build an AU")
        })?;
        if v.len() == 4 && v.is_ascii() {
            Ok(v.to_string())
        } else {
            Err(format!("{key} must be exactly 4 ASCII characters"))
        }
    };
    Ok(Codes {
        au_type: code("au-type")?,
        subtype: code("au-subtype")?,
        manufacturer: code("au-manufacturer")?,
        manufacturer_name: ichos["vendor"].as_str().unwrap_or("Ichos").to_string(),
    })
}
