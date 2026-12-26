//! `cargo ichos installer`: one file to give to people, that puts the
//! plugins where every DAW looks. A `.pkg` on macOS, made with Apple's own
//! tools; a setup program on Windows, made with Inno Setup.

use crate::bundle::{Bundle, Package, bundle, cargo, fresh, package, xml};
use crate::{Format, Options, Result, tools};
use serde_json::Value;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

/// How to sign the installer (macOS).
#[derive(Default)]
pub(crate) struct Signing {
    /// "Developer ID Application: …", for the plugins inside.
    pub plugins: Option<String>,
    /// "Developer ID Installer: …", for the `.pkg` itself.
    pub installer: Option<String>,
    /// The keychain profile to notarize the `.pkg` with.
    pub notarize: Option<String>,
}

impl Signing {
    /// Apple refuses to notarize anything only half signed, after minutes of
    /// building and uploading: say so first.
    pub(crate) fn check(&self) -> Result<()> {
        let any = self.plugins.is_some() || self.installer.is_some() || self.notarize.is_some();
        if any && !cfg!(target_os = "macos") {
            return Err("signing is only implemented for macOS (on Windows use signtool)".into());
        }
        if self.notarize.is_some() && (self.plugins.is_none() || self.installer.is_none()) {
            return Err(
                "--notarize needs both --identity (your \"Developer ID Application\") and \
                 --installer-identity (your \"Developer ID Installer\")"
                    .into(),
            );
        }
        Ok(())
    }
}

/// What the installer says about itself.
struct About {
    name: String,
    vendor: String,
    version: String,
    id: String,
    /// The `license-file` of `Cargo.toml`, shown before installing.
    license: Option<PathBuf>,
}

pub(crate) fn installer(opts: &Options, signing: &Signing) -> Result<PathBuf> {
    signing.check()?;
    if !cfg!(any(target_os = "macos", target_os = "windows")) {
        return Err(
            "installers are for macOS and Windows; on Linux, share the bundles that \
             `cargo ichos bundle` makes in an archive"
                .into(),
        );
    }
    let compiler = if cfg!(target_os = "windows") {
        Some(inno_setup()?)
    } else {
        None
    };
    let pkg = package(&opts.package)?;
    let about = about(&pkg)?;
    let bundles = bundle(opts)?;
    let work = pkg.target_dir.join("ichos-installer").join(&pkg.name);
    fresh(&work)?;
    std::fs::create_dir_all(&work).map_err(|e| format!("{}: {e}", work.display()))?;
    let out = pkg.target_dir.join("bundled");
    match compiler {
        Some(compiler) => windows(&compiler, &about, &bundles, &work, &out),
        None => mac(&about, &bundles, &work, &out, opts.universal, signing),
    }
}

fn about(pkg: &Package) -> Result<About> {
    let out = Command::new(cargo())
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .output()
        .map_err(|e| format!("couldn't run cargo metadata: {e}"))?;
    let meta: Value = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let this = meta["packages"]
        .as_array()
        .and_then(|ps| ps.iter().find(|p| p["name"] == *pkg.name))
        .ok_or("the package has gone")?;
    let license = match (
        this["license_file"].as_str(),
        this["manifest_path"].as_str(),
    ) {
        (Some(file), Some(manifest)) => {
            let path = Path::new(manifest).with_file_name("").join(file);
            if !path.is_file() {
                return Err(format!(
                    "the license-file in Cargo.toml isn't there: {}",
                    path.display()
                ));
            }
            Some(path)
        }
        _ => None,
    };
    Ok(About {
        name: pkg.bundle_name.clone(),
        vendor: this["metadata"]["ichos"]["vendor"]
            .as_str()
            .unwrap_or(&pkg.bundle_name)
            .to_owned(),
        version: pkg.version.clone(),
        id: pkg.bundle_id.clone(),
        license,
    })
}

/// What a format is called, in an id and to people.
fn names(format: Format) -> (&'static str, &'static str) {
    match format {
        Format::Clap => ("clap", "CLAP"),
        Format::Vst3 => ("vst3", "VST3"),
        Format::Lv2 => ("lv2", "LV2"),
        Format::Au => ("au", "Audio Unit"),
    }
}

fn file_name(path: &Path) -> Result<String> {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| format!("bad path {}", path.display()))
}

fn write(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Runs a tool quietly: what it printed is only worth reading if it failed.
fn quietly(command: &mut Command) -> Result<()> {
    let tool = command.get_program().to_string_lossy().into_owned();
    let out = command.output().map_err(|e| format!("{tool}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    Err(format!(
        "{tool} failed:\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ))
}

// macOS

fn mac_folder(format: Format) -> &'static str {
    match format {
        Format::Clap => "/Library/Audio/Plug-Ins/CLAP",
        Format::Vst3 => "/Library/Audio/Plug-Ins/VST3",
        Format::Lv2 => "/Library/Audio/Plug-Ins/LV2",
        Format::Au => "/Library/Audio/Plug-Ins/Components",
    }
}

fn mac(
    about: &About,
    bundles: &[Bundle],
    work: &Path,
    out: &Path,
    universal: bool,
    signing: &Signing,
) -> Result<PathBuf> {
    if let Some(identity) = &signing.plugins {
        for b in bundles {
            tools::sign(b, identity, None)?;
        }
    }
    // one package per format, so people can leave some out
    let packages = work.join("packages");
    std::fs::create_dir_all(&packages).map_err(|e| e.to_string())?;
    for b in bundles {
        let (id, _) = names(b.format);
        let name = file_name(&b.path)?;
        let root = work.join(id);
        tools::copy_recursive(&b.path, &root.join(&name))?;
        let mut build = Command::new("pkgbuild");
        build.arg("--root").arg(&root);
        // an LV2 is a plain folder to macOS, not a bundle
        if b.format != Format::Lv2 {
            let plist = work.join(format!("{id}.plist"));
            write(&plist, &component_plist(&name))?;
            build.arg("--component-plist").arg(&plist);
        }
        quietly(
            build
                .args(["--identifier", &format!("{}.{id}.pkg", about.id)])
                .args(["--version", &about.version])
                .args(["--install-location", mac_folder(b.format)])
                .arg(packages.join(format!("{id}.pkg"))),
        )?;
    }
    let resources = work.join("resources");
    std::fs::create_dir_all(&resources).map_err(|e| e.to_string())?;
    let license = match &about.license {
        Some(path) => {
            // Installer goes by the ending; LICENSE and LICENSE.md are text
            let ending = path.extension().and_then(|e| e.to_str());
            let ending = ending.filter(|e| ["rtf", "html"].contains(e));
            let ending = ending.unwrap_or("txt");
            let name = format!("license.{ending}");
            tools::copy_recursive(path, &resources.join(&name))?;
            Some(name)
        }
        None => None,
    };
    // Intel plugins run on Apple silicon too, in a DAW opened with Rosetta
    let archs = if cfg!(target_arch = "aarch64") && !universal {
        println!("note: this installer is for Apple silicon only; add --universal for Intel Macs");
        "arm64"
    } else {
        "arm64,x86_64"
    };
    let formats: Vec<Format> = bundles.iter().map(|b| b.format).collect();
    let distribution = work.join("distribution.xml");
    write(
        &distribution,
        &distribution_xml(about, &formats, license.as_deref(), archs),
    )?;
    let path = out.join(format!("{} {}.pkg", about.name, about.version));
    fresh(&path)?;
    let mut build = Command::new("productbuild");
    build
        .arg("--distribution")
        .arg(&distribution)
        .arg("--package-path")
        .arg(&packages)
        .arg("--resources")
        .arg(&resources);
    if let Some(identity) = &signing.installer {
        build.args(["--timestamp", "--sign", identity]);
    }
    quietly(build.arg(&path))?;
    if let Some(profile) = &signing.notarize {
        tools::notarize(&path, &path, profile)?;
    }
    Ok(path)
}

/// Without this, Installer updates whatever copy of the plugin Spotlight
/// finds first (one in a `target` folder, say) instead of installing it.
fn component_plist(bundle: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<array>
    <dict>
        <key>RootRelativeBundlePath</key><string>{}</string>
        <key>BundleIsRelocatable</key><false/>
        <key>BundleIsVersionChecked</key><false/>
        <key>BundleHasStrictIdentifier</key><false/>
        <key>BundleOverwriteAction</key><string>upgrade</string>
    </dict>
</array>
</plist>
"#,
        xml(bundle)
    )
}

fn distribution_xml(
    about: &About,
    formats: &[Format],
    license: Option<&str>,
    archs: &str,
) -> String {
    let (mut lines, mut choices) = (String::new(), String::new());
    for &format in formats {
        let (id, title) = names(format);
        let package = xml(&format!("{}.{id}.pkg", about.id));
        let version = xml(&about.version);
        _ = writeln!(lines, r#"        <line choice="{id}"/>"#);
        _ = writeln!(
            choices,
            r#"    <choice id="{id}" title="{title}"><pkg-ref id="{package}"/></choice>
    <pkg-ref id="{package}" version="{version}">{id}.pkg</pkg-ref>"#
        );
    }
    let license = license.map_or(String::new(), |file| {
        format!("    <license file=\"{file}\"/>\n")
    });
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<installer-gui-script minSpecVersion="2">
    <title>{}</title>
{license}    <options customize="allow" require-scripts="false" hostArchitectures="{archs}"/>
    <domains enable_anywhere="false" enable_currentUserHome="true" enable_localSystem="true"/>
    <choices-outline>
{lines}    </choices-outline>
{choices}</installer-gui-script>
"#,
        xml(&about.name)
    )
}

// Windows

/// Inno Setup's compiler, which its own installer doesn't put on the path.
fn inno_setup() -> Result<PathBuf> {
    if tools::on_path("iscc") {
        return Ok("iscc".into());
    }
    ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .flat_map(|dir| {
            ["Inno Setup 6", "Inno Setup 7", "Programs/Inno Setup 6"]
                .map(|v| dir.join(v).join("ISCC.exe"))
        })
        .find(|p| p.is_file())
        .ok_or_else(|| {
            "installers for Windows are made with Inno Setup, which isn't installed: \
             get it from https://jrsoftware.org/isdl.php"
                .into()
        })
}

fn windows(
    compiler: &Path,
    about: &About,
    bundles: &[Bundle],
    work: &Path,
    out: &Path,
) -> Result<PathBuf> {
    let script = work.join("setup.iss");
    let output = format!("{} {} Setup", about.name, about.version);
    // with a byte order mark, so it's read as UTF-8
    let text = format!("\u{feff}{}", inno_script(about, bundles, out, &output)?);
    write(&script, &text)?;
    let path = out.join(format!("{output}.exe"));
    fresh(&path)?;
    quietly(Command::new(compiler).arg("/Q").arg(&script))?;
    Ok(path)
}

fn inno_script(about: &About, bundles: &[Bundle], out: &Path, output: &str) -> Result<String> {
    // Windows wants four numbers: 1.2.0-beta.1 is 1.2.0
    let numbers = about.version.split(['-', '+']).next().unwrap_or("0");
    let mut script = format!(
        r#"[Setup]
AppId={id}
AppName={name}
AppVersion={version}
AppPublisher={vendor}
VersionInfoVersion={numbers}
DefaultDirName={{autopf}}\{vendor}\{name}
DisableDirPage=yes
DisableProgramGroupPage=yes
UninstallDisplayName={name}
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
OutputDir={out}
OutputBaseFilename={output}
"#,
        id = inno(&about.id),
        name = inno(&about.name),
        version = inno(&about.version),
        vendor = inno(&about.vendor),
        out = inno(&out.display().to_string()),
        output = inno(output),
    );
    if let Some(license) = &about.license {
        _ = writeln!(
            script,
            "LicenseFile={}",
            inno(&license.display().to_string())
        );
    }
    let (mut components, mut files, mut old) = (String::new(), String::new(), String::new());
    for b in bundles {
        let (id, title) = names(b.format);
        let folder = match b.format {
            Format::Clap => "CLAP",
            Format::Vst3 => "VST3",
            Format::Lv2 => "LV2",
            Format::Au => return Err("Audio Units are for macOS".into()),
        };
        let name = quoted(&file_name(&b.path)?);
        let source = quoted(&b.path.display().to_string());
        _ = writeln!(
            components,
            r#"Name: "{id}"; Description: "{title}"; Types: full custom"#
        );
        let dest = format!(r"{{commoncf64}}\{folder}");
        if b.path.is_dir() {
            _ = writeln!(
                files,
                r#"Source: "{source}\*"; DestDir: "{dest}\{name}"; Components: {id}; Flags: ignoreversion recursesubdirs"#
            );
            // the last version's files, which this one may not have
            _ = writeln!(
                old,
                r#"Type: filesandordirs; Name: "{dest}\{name}"; Components: {id}"#
            );
        } else {
            _ = writeln!(
                files,
                r#"Source: "{source}"; DestDir: "{dest}"; Components: {id}; Flags: ignoreversion"#
            );
        }
    }
    _ = write!(
        script,
        r#"
[Types]
Name: "full"; Description: "Every format"
Name: "custom"; Description: "Choose formats"; Flags: iscustom

[Components]
{components}
[InstallDelete]
{old}
[Files]
{files}"#
    );
    Ok(script)
}

/// `{` starts a constant in Inno Setup.
fn inno(text: &str) -> String {
    text.replace('{', "{{")
}

/// The same, inside quotes.
fn quoted(text: &str) -> String {
    inno(text).replace('"', "\"\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some_plugin() -> About {
        About {
            name: "Salt & {Pepper}".into(),
            vendor: "Me".into(),
            version: "1.2.0-beta.1".into(),
            id: "com.me.salt".into(),
            license: Some("/p/LICENSE.txt".into()),
        }
    }

    #[test]
    fn half_signed_isnt_notarized() {
        let mut signing = Signing::default();
        assert!(signing.check().is_ok());
        signing.notarize = Some("profile".into());
        assert!(signing.check().is_err());
        signing.plugins = Some("Developer ID Application: Me".into());
        assert!(signing.check().is_err());
        signing.installer = Some("Developer ID Installer: Me".into());
        assert_eq!(signing.check().is_ok(), cfg!(target_os = "macos"));
    }

    #[test]
    fn the_mac_installer_offers_each_format() {
        let formats = [Format::Clap, Format::Au];
        let text = distribution_xml(&some_plugin(), &formats, Some("license.txt"), "arm64");
        assert!(text.contains("<title>Salt &amp; {Pepper}</title>"));
        assert!(text.contains(r#"<license file="license.txt"/>"#));
        for (id, title) in [("clap", "CLAP"), ("au", "Audio Unit")] {
            assert!(text.contains(&format!(r#"<line choice="{id}"/>"#)));
            assert!(text.contains(&format!(r#"<choice id="{id}" title="{title}">"#)));
            assert!(text.contains(&format!(">{id}.pkg</pkg-ref>")));
        }
        assert!(!text.contains("vst3"));
    }

    #[test]
    fn the_windows_script() {
        let dir = std::env::temp_dir().join(format!("ichos-iss-{}", std::process::id()));
        let vst3 = dir.join("Salt.vst3");
        std::fs::create_dir_all(&vst3).unwrap();
        let bundle = |format, path| Bundle { format, path };
        let bundles = [
            bundle(Format::Vst3, vst3),
            bundle(Format::Clap, dir.join("Salt.clap")),
        ];
        let text = inno_script(&some_plugin(), &bundles, Path::new("out"), "Salt Setup").unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        for line in [
            "AppName=Salt & {{Pepper}",
            "AppVersion=1.2.0-beta.1",
            "VersionInfoVersion=1.2.0",
            r"DefaultDirName={autopf}\Me\Salt & {{Pepper}",
            "LicenseFile=/p/LICENSE.txt",
            r#"Type: filesandordirs; Name: "{commoncf64}\VST3\Salt.vst3"; Components: vst3"#,
        ] {
            assert!(text.lines().any(|l| l == line), "no {line:?} in:\n{text}");
        }
        assert!(text.contains(r#"DestDir: "{commoncf64}\VST3\Salt.vst3"; Components: vst3"#));
        assert!(text.contains(r#"DestDir: "{commoncf64}\CLAP"; Components: clap"#));
        let au = [bundle(Format::Au, "Salt.component".into())];
        assert!(inno_script(&some_plugin(), &au, Path::new("out"), "x").is_err());
    }
}
