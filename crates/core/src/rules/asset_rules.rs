//! Pure asset target naming, built-in target metadata, and generated-file path
//! validation rules shared by configuration validation and asset planning.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::{AssetTarget, Assets, RawOutput};
use crate::macos_rules;

mod generated;

pub use generated::{
    components, expand_one, generated_problem, overlaps, plain_parts, unsafe_path,
};

/// Output format of an asset target under `assets.<id>.format`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub enum AssetFormat {
    /// A gzip-compressed tar archive (`.tar.gz`).
    #[default]
    TarGz,
    /// A zip archive (`.zip`).
    Zip,
    /// One existing file staged as-is without archiving.
    Raw,
}

impl AssetFormat {
    /// The word a configuration file writes for this format.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TarGz => "tar.gz",
            Self::Zip => "zip",
            Self::Raw => "raw",
        }
    }
}

impl fmt::Display for AssetFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for AssetFormat {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl TryFrom<String> for AssetFormat {
    type Error = String;

    fn try_from(word: String) -> Result<Self, Self::Error> {
        match word.as_str() {
            "tar.gz" => Ok(Self::TarGz),
            "zip" => Ok(Self::Zip),
            "raw" => Ok(Self::Raw),
            other => Err(format!(
                "assets format must be tar.gz, zip, or raw, not {other:?}"
            )),
        }
    }
}

/// macOS Developer ID signing mode under `assets.<id>.macos_signing`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
#[non_exhaustive]
pub enum MacosSigning {
    /// Leave macOS signing and verification off.
    #[default]
    None,
    /// Developer ID Application signing and notarization for executables and
    /// `.app.zip` bundles.
    App,
    /// Developer ID Application and Developer ID Installer signing for `.pkg`
    /// installers and companion macOS raw assets.
    Installer,
}

impl MacosSigning {
    /// The word a configuration file and workflow matrix write for this mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::App => "app",
            Self::Installer => "installer",
        }
    }

    /// Whether signing and verification are turned on for this target.
    #[must_use]
    pub const fn is_enabled(self) -> bool {
        !matches!(self, Self::None)
    }
}

impl fmt::Display for MacosSigning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for MacosSigning {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl TryFrom<String> for MacosSigning {
    type Error = String;

    fn try_from(word: String) -> Result<Self, Self::Error> {
        match word.as_str() {
            "none" => Ok(Self::None),
            "app" => Ok(Self::App),
            "installer" => Ok(Self::Installer),
            other => Err(format!(
                "macos_signing must be none, app, or installer, not {other:?}"
            )),
        }
    }
}

/// Raw file extensions verified under non-`none` `macos_signing`.
pub const SIGNED_RAW_EXTENSIONS: [&str; 3] = [".pkg", ".app.zip", ".mobileconfig"];

/// Whether `name` ends in one of [`SIGNED_RAW_EXTENSIONS`].
#[must_use]
pub fn is_supported_signed_raw_extension(name: &str) -> bool {
    SIGNED_RAW_EXTENSIONS.iter().any(|ext| name.ends_with(ext))
}

/// The resolved operating system of target `id`: its own `os`, else its
/// built-in record's.
#[must_use]
pub fn target_os<'a>(id: &str, spec: &'a AssetTarget) -> Option<&'a str> {
    let known = KNOWN.iter().find(|known| known.id == id);
    spec.os.as_deref().or_else(|| known.map(|known| known.os))
}

/// The placeholders an `assets.<id>.file` path may use.
pub const RAW_FILE_PLACEHOLDERS: [&str; 6] =
    ["{bin}", "{version}", "{id}", "{os}", "{arch}", "{triple}"];

/// The first cross-field problem across `targets`, or `None` when every target
/// is sound.
#[must_use]
pub fn targets_problem(targets: &BTreeMap<String, AssetTarget>) -> Option<String> {
    for (id, spec) in targets {
        if let Some(problem) = target_format_problem(id, spec) {
            return Some(problem);
        }
        if let Some(problem) = target_macos_signing_problem(id, spec) {
            return Some(problem);
        }
        if let Some(problem) = macos_rules::macos_package_problem(id, spec) {
            return Some(problem);
        }
    }
    None
}

fn validate_raw_file_path(file: &Path, key: &str) -> Option<String> {
    let text = file.to_string_lossy();
    let rest = RAW_FILE_PLACEHOLDERS
        .iter()
        .fold(text.to_string(), |rest, placeholder| {
            rest.replace(placeholder, "")
        });
    if rest.contains(['{', '}']) {
        return Some(format!(
            "{key} has a '{{' or '}}' that is not {}",
            RAW_FILE_PLACEHOLDERS.join(", ")
        ));
    }
    if text.ends_with('/') || file.file_name().is_none() {
        return Some(format!("{key} must name a file, not a directory"));
    }
    None
}

fn target_format_problem(id: &str, spec: &AssetTarget) -> Option<String> {
    if spec.tarball.is_some() && spec.name.is_some() {
        return Some(format!(
            "assets.{id}.tarball cannot be set beside name; use name"
        ));
    }
    if spec.tarball.is_some() && spec.format != AssetFormat::TarGz {
        return Some(format!(
            "assets.{id}.tarball only applies to format: tar.gz; use name instead"
        ));
    }
    if spec.format == AssetFormat::Raw {
        if spec.files.is_some() {
            return Some(format!(
                "assets.{id}.files cannot be set when format is raw; use file or outputs instead"
            ));
        }
        if let Some(outputs) = &spec.outputs {
            if spec.external {
                return Some(format!(
                    "assets.{id}.outputs cannot be set when external is true; declare one external target per file"
                ));
            }
            if outputs.is_empty() {
                return Some(format!(
                    "assets.{id}.outputs must declare at least one output"
                ));
            }
            if spec.file.is_some() {
                return Some(format!(
                    "assets.{id}.outputs cannot be set beside file; use one or the other"
                ));
            }
            if spec.name.is_some() {
                return Some(format!(
                    "assets.{id}.outputs cannot be set beside name; set name on each output entry instead"
                ));
            }
            for (index, output) in outputs.iter().enumerate() {
                let key = format!("assets.{id}.outputs[{index}].file");
                if let Some(problem) = validate_raw_file_path(&output.file, &key) {
                    return Some(problem);
                }
            }
        } else {
            if !spec.external && spec.file.is_none() && spec.macos.is_none() {
                return Some(format!(
                    "assets.{id}.file (or outputs) is required when format is raw and external is false"
                ));
            }
            if spec.external && spec.file.is_none() && spec.name.is_none() {
                return Some(format!(
                    "assets.{id}.name is required when format is raw, external is true, and file is omitted"
                ));
            }
        }
    } else {
        if spec.file.is_some() {
            return Some(format!("assets.{id}.file only applies when format is raw"));
        }
        if spec.outputs.is_some() {
            return Some(format!(
                "assets.{id}.outputs only applies when format is raw"
            ));
        }
    }
    if let Some(file) = &spec.file
        && let Some(problem) = validate_raw_file_path(file, &format!("assets.{id}.file"))
    {
        return Some(problem);
    }
    None
}

fn target_macos_signing_problem(id: &str, spec: &AssetTarget) -> Option<String> {
    if spec.macos_signing.is_enabled() {
        let os = target_os(id, spec);
        if !matches!(os, Some("darwin" | "macos")) {
            return Some(format!(
                "assets.{id}.macos_signing is valid only for macOS targets (os: darwin or macos)"
            ));
        }
        if spec.format == AssetFormat::Raw && !spec.external {
            if let Some(outputs) = &spec.outputs {
                for (index, output) in outputs.iter().enumerate() {
                    let text = output.file.to_string_lossy();
                    if !is_supported_signed_raw_extension(&text) {
                        return Some(format!(
                            "assets.{id}.outputs[{index}].file ({text}) is unsupported for signed raw verification; expected .pkg, .app.zip, or .mobileconfig"
                        ));
                    }
                }
            } else if let Some(file) = &spec.file {
                let text = file.to_string_lossy();
                if !is_supported_signed_raw_extension(&text) {
                    return Some(format!(
                        "assets.{id}.file ({text}) is unsupported for signed raw verification; expected .pkg, .app.zip, or .mobileconfig"
                    ));
                }
            }
        }
    }
    if spec.info_plist.is_some() {
        if !spec.macos_signing.is_enabled() {
            return Some(format!(
                "assets.{id}.info_plist requires macos_signing to be app or installer"
            ));
        }
        if spec.format == AssetFormat::Raw {
            return Some(format!(
                "assets.{id}.info_plist cannot be set when format is raw"
            ));
        }
    }
    if let Some(argv) = &spec.sign {
        if !spec.macos_signing.is_enabled() {
            return Some(format!(
                "assets.{id}.sign requires macos_signing to be app or installer"
            ));
        }
        if argv.is_empty() {
            return Some(format!(
                "assets.{id}.sign must declare at least one argument"
            ));
        }
    }
    None
}

/// The default tarball name template when a target sets none.
pub const DEFAULT_TARBALL: &str = "{bin}_{version}_{os}_{arch}.tar.gz";

/// The default tarball name template for musl targets when a target sets none.
pub const DEFAULT_MUSL_TARBALL: &str = "{bin}_{version}_{os}_{arch}_musl.tar.gz";

/// The default zip archive name template when a `format: zip` target sets none.
pub const DEFAULT_ZIP: &str = "{bin}_{version}_{os}_{arch}.zip";

/// The default zip archive name template for musl targets when a `format: zip`
/// target sets none.
pub const DEFAULT_MUSL_ZIP: &str = "{bin}_{version}_{os}_{arch}_musl.zip";

/// Default zip archive name template for `-windows-gnu` targets when unset.
pub const DEFAULT_WINDOWS_GNU_ZIP: &str = "{bin}_{version}_{os}_{arch}_gnu.zip";

/// Default tarball name template for `-windows-gnu` targets when unset.
pub const DEFAULT_WINDOWS_GNU_TARBALL: &str = "{bin}_{version}_{os}_{arch}_gnu.tar.gz";

/// Whether `triple` targets musl libc.
#[must_use]
pub fn is_musl_triple(triple: &str) -> bool {
    triple.ends_with("-musl")
}

/// Whether `triple` targets Windows MinGW/GNU.
#[must_use]
pub fn is_windows_gnu_triple(triple: &str) -> bool {
    triple.ends_with("-windows-gnu")
}

/// Whether a target builds a Windows executable.
#[must_use]
pub fn is_windows_target(os: Option<&str>, triple: Option<&str>) -> bool {
    os == Some("windows") || triple.is_some_and(|value| value.contains("-windows-"))
}

/// Default archive format for target `id` when `format` is omitted.
#[must_use]
pub fn default_format(id: &str, tarball: Option<&str>) -> AssetFormat {
    if tarball.is_none()
        && KNOWN
            .iter()
            .any(|known| known.id == id && known.os == "windows")
    {
        AssetFormat::Zip
    } else {
        AssetFormat::TarGz
    }
}

/// The placeholders an `assets.generated` path may use.
pub const GENERATED_PLACEHOLDERS: [&str; 5] = ["{bin}", "{id}", "{os}", "{arch}", "{triple}"];

/// A platform built into verctl. A repo that wants the usual values writes
/// only its name. Every field is a default the repo may override.
#[derive(Clone, Copy, Debug)]
pub struct DeclaredTargets {
    /// Target identifier, such as `darwin-arm64`.
    pub id: &'static str,
    /// Default runner labels.
    pub labels: &'static [&'static str],
    /// Operating system name.
    pub os: &'static str,
    /// CPU architecture name.
    pub arch: &'static str,
    /// Rust target triple.
    pub triple: &'static str,
}

/// Built-in target defaults.
pub const KNOWN: &[DeclaredTargets] = &[
    DeclaredTargets {
        id: "darwin-arm64",
        labels: &["xcode-27"],
        os: "darwin",
        arch: "arm64",
        triple: "aarch64-apple-darwin",
    },
    DeclaredTargets {
        id: "linux-x64",
        labels: &["ubuntu-26.04"],
        os: "linux",
        arch: "x64",
        triple: "x86_64-unknown-linux-gnu",
    },
    DeclaredTargets {
        id: "linux-arm64",
        labels: &["ubuntu-26.04-arm"],
        os: "linux",
        arch: "arm64",
        triple: "aarch64-unknown-linux-gnu",
    },
    DeclaredTargets {
        id: "linux-x64-musl",
        labels: &["ubuntu-26.04"],
        os: "linux",
        arch: "x64",
        triple: "x86_64-unknown-linux-musl",
    },
    DeclaredTargets {
        id: "linux-arm64-musl",
        labels: &["ubuntu-26.04-arm"],
        os: "linux",
        arch: "arm64",
        triple: "aarch64-unknown-linux-musl",
    },
    DeclaredTargets {
        id: "windows-x64",
        labels: &["windows-2025"],
        os: "windows",
        arch: "x64",
        triple: "x86_64-pc-windows-msvc",
    },
    DeclaredTargets {
        id: "windows-arm64",
        labels: &["windows-11-arm"],
        os: "windows",
        arch: "arm64",
        triple: "aarch64-pc-windows-msvc",
    },
    DeclaredTargets {
        id: "windows-x64-gnu",
        labels: &["ubuntu-26.04"],
        os: "windows",
        arch: "x64",
        triple: "x86_64-pc-windows-gnu",
    },
];

/// Comma-separated list of built-in target ids.
#[must_use]
pub fn known_ids() -> String {
    KNOWN
        .iter()
        .map(|known| known.id)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Replace `{key}` placeholders in `template` with their values in order.
fn replace_placeholders(template: &str, bindings: &[(&str, &str)]) -> String {
    bindings
        .iter()
        .fold(template.to_owned(), |acc, &(key, value)| {
            acc.replace(&format!("{{{key}}}"), value)
        })
}

/// Expand `{key}` placeholders in `template` using `bindings`, returning
/// `None` when `template` uses a placeholder whose value is `None`.
fn expand_placeholders(template: &str, bindings: &[(&str, Option<&str>)]) -> Option<String> {
    for &(key, value) in bindings {
        if value.is_none() && template.contains(&format!("{{{key}}}")) {
            return None;
        }
    }
    let mut expanded = template.to_owned();
    for &(key, value) in bindings {
        if let Some(replacement) = value {
            expanded = expanded.replace(&format!("{{{key}}}"), replacement);
        }
    }
    Some(expanded)
}

/// The file name of the tarball for a target at `version`: `template`, or
/// `{bin}_{version}_{os}_{arch}.tar.gz` when the target sets none, with
/// `macos` for `darwin`.
#[must_use]
pub fn tarball_name(
    template: Option<&str>,
    bin: &str,
    version: &str,
    os: &str,
    arch: &str,
) -> String {
    let os = if os == "darwin" { "macos" } else { os };
    replace_placeholders(
        template.unwrap_or(DEFAULT_TARBALL),
        &[
            ("bin", bin),
            ("version", version),
            ("os", os),
            ("arch", arch),
        ],
    )
}

fn raw_file_asset_name(
    raw_file: &str,
    id: &str,
    bin: &str,
    version: &str,
    os: Option<&str>,
    arch: Option<&str>,
    triple: Option<&str>,
) -> Option<String> {
    let expanded = expand_placeholders(
        raw_file,
        &[
            ("bin", Some(bin)),
            ("version", Some(version)),
            ("id", Some(id)),
            ("os", os),
            ("arch", arch),
            ("triple", triple),
        ],
    )?;
    Path::new(&expanded)
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_owned)
}

/// Expand a `{bin}`/`{version}`/`{id}`/`{os}`/`{arch}` asset name template,
/// returning `None` when a required `{os}` or `{arch}` value is missing.
fn expand_name_template(
    template: &str,
    id: &str,
    bin: &str,
    version: &str,
    mapped_os: Option<&str>,
    arch: Option<&str>,
) -> Option<String> {
    expand_placeholders(
        template,
        &[
            ("bin", Some(bin)),
            ("version", Some(version)),
            ("id", Some(id)),
            ("os", mapped_os),
            ("arch", arch),
        ],
    )
}

/// The uploaded file name for one [`RawOutput`] entry of target `id` at
/// `version`.
///
/// Returns `None` when a required placeholder (`{os}`, `{arch}`, or `{triple}`)
/// is missing on the target.
#[must_use]
pub fn raw_output_name(
    id: &str,
    output: &RawOutput,
    bin: &str,
    version: &str,
    os: Option<&str>,
    arch: Option<&str>,
    triple: Option<&str>,
) -> Option<String> {
    let mapped_os = os.map(|value| if value == "darwin" { "macos" } else { value });
    if let Some(template) = output.name.as_deref() {
        return expand_name_template(template, id, bin, version, mapped_os, arch);
    }
    raw_file_asset_name(output.file.to_str()?, id, bin, version, os, arch, triple)
}

/// All uploaded file names for target `id` at `version`, expanding `outputs`
/// on multi-file `raw` targets and returning the single asset name otherwise.
///
/// Returns `None` when `outputs` is empty or any required placeholder is
/// missing on the target.
#[must_use]
pub fn asset_names(
    id: &str,
    spec: &AssetTarget,
    bin: &str,
    version: &str,
    os: Option<&str>,
    arch: Option<&str>,
    triple: Option<&str>,
) -> Option<Vec<String>> {
    if let Some(outputs) = &spec.outputs {
        if outputs.is_empty() {
            return None;
        }
        return outputs
            .iter()
            .map(|output| raw_output_name(id, output, bin, version, os, arch, triple))
            .collect();
    }
    if let Some(macos) = &spec.macos {
        let derived = macos.derived_output_names();
        return (!derived.is_empty()).then_some(derived);
    }
    asset_name(id, spec, bin, version, os, arch, triple).map(|name| vec![name])
}

/// The uploaded file name for target `id` at `version`, respecting `format`,
/// `name`, `tarball`, and `file`.
///
/// Returns `None` when a required placeholder (`{os}`, `{arch}`, or `{triple}`)
/// or `file` path is missing on the target.
#[must_use]
pub fn asset_name(
    id: &str,
    spec: &AssetTarget,
    bin: &str,
    version: &str,
    os: Option<&str>,
    arch: Option<&str>,
    triple: Option<&str>,
) -> Option<String> {
    let mapped_os = os.map(|value| if value == "darwin" { "macos" } else { value });
    if let Some(template) = spec.name.as_deref().or(spec.tarball.as_deref()) {
        return expand_name_template(template, id, bin, version, mapped_os, arch);
    }
    match spec.format {
        AssetFormat::TarGz | AssetFormat::Zip => {
            let (Some(os), Some(arch)) = (mapped_os, arch) else {
                return None;
            };
            let musl = triple.is_some_and(is_musl_triple)
                && spec.triple.is_none()
                && KNOWN
                    .iter()
                    .any(|known| known.id == id && is_musl_triple(known.triple));
            let win_gnu = triple.is_some_and(is_windows_gnu_triple)
                && spec.triple.is_none()
                && KNOWN
                    .iter()
                    .any(|known| known.id == id && is_windows_gnu_triple(known.triple));
            let default_template = match (spec.format, musl, win_gnu) {
                (AssetFormat::Zip, true, _) => DEFAULT_MUSL_ZIP,
                (AssetFormat::Zip, false, true) => DEFAULT_WINDOWS_GNU_ZIP,
                (AssetFormat::Zip, false, false) => DEFAULT_ZIP,
                (AssetFormat::TarGz, true, _) => DEFAULT_MUSL_TARBALL,
                (AssetFormat::TarGz, false, true) => DEFAULT_WINDOWS_GNU_TARBALL,
                (AssetFormat::TarGz, false, false) => DEFAULT_TARBALL,
                (AssetFormat::Raw, _, _) => return None,
            };
            Some(replace_placeholders(
                default_template,
                &[
                    ("bin", bin),
                    ("version", version),
                    ("os", os),
                    ("arch", arch),
                ],
            ))
        }
        AssetFormat::Raw => {
            let raw_file = spec.file.as_ref()?.to_str()?;
            raw_file_asset_name(raw_file, id, bin, version, os, arch, triple)
        }
    }
}

/// The os and arch a target's tarball name renders: the target's own, else its
/// built-in record's.
#[must_use]
pub fn platform<'a>(id: &str, spec: &'a AssetTarget) -> Option<(&'a str, &'a str)> {
    let known = KNOWN.iter().find(|known| known.id == id);
    let os = spec.os.as_deref().or_else(|| known.map(|known| known.os))?;
    let arch = spec
        .arch
        .as_deref()
        .or_else(|| known.map(|known| known.arch))?;
    Some((os, arch))
}

/// The target triple a target builds for: its own, else its built-in record's.
#[must_use]
pub fn triple<'a>(id: &str, spec: &'a AssetTarget) -> Option<&'a str> {
    let known = KNOWN.iter().find(|known| known.id == id);
    spec.triple
        .as_deref()
        .or_else(|| known.map(|known| known.triple))
}

/// The ids of two targets (or one target twice) that render one asset name,
/// with that name, or `None` when every output has its own.
#[must_use]
pub fn asset_name_clash(assets: &Assets, bin: &str) -> Option<(String, String, String)> {
    let mut seen: BTreeMap<String, &str> = BTreeMap::new();
    for (id, spec) in &assets.targets {
        let known = KNOWN.iter().find(|known| known.id == id);
        let os = spec.os.as_deref().or_else(|| known.map(|known| known.os));
        let arch = spec
            .arch
            .as_deref()
            .or_else(|| known.map(|known| known.arch));
        let triple = spec
            .triple
            .as_deref()
            .or_else(|| known.map(|known| known.triple));
        let Some(resolved) = asset_names(id, spec, bin, "{version}", os, arch, triple) else {
            continue;
        };
        for name in resolved {
            if let Some(first) = seen.insert(name.clone(), id) {
                return Some((first.to_owned(), id.clone(), name));
            }
        }
    }
    None
}

/// The ids of two targets that render one tarball name, with that name.
#[must_use]
pub fn tarball_clash(assets: &Assets, bin: &str) -> Option<(String, String, String)> {
    asset_name_clash(assets, bin)
}
