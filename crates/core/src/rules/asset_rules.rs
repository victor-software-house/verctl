//! Pure asset target naming, built-in target metadata, and generated-file path
//! validation rules shared by configuration validation and asset planning.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::{AssetTarget, Assets, RawOutput};
use crate::macos_rules;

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
    spec.os.as_deref().or(known.map(|known| known.os))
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

/// Whether `triple` targets musl libc.
#[must_use]
pub fn is_musl_triple(triple: &str) -> bool {
    triple.ends_with("-musl")
}

/// Whether a target builds a Windows executable.
#[must_use]
pub fn is_windows_target(os: Option<&str>, triple: Option<&str>) -> bool {
    os == Some("windows") || triple.is_some_and(|value| value.contains("-windows-"))
}

/// Default archive format for target `id` when `format` is omitted.
#[must_use]
pub fn default_format(id: &str, os: Option<&str>, triple: Option<&str>) -> AssetFormat {
    let known = KNOWN.iter().find(|known| known.id == id);
    let resolved_os = os.or(known.map(|known| known.os));
    let resolved_triple = triple.or(known.map(|known| known.triple));
    if is_windows_target(resolved_os, resolved_triple) {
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
    template
        .unwrap_or(DEFAULT_TARBALL)
        .replace("{bin}", bin)
        .replace("{version}", version)
        .replace("{os}", os)
        .replace("{arch}", arch)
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
    if (raw_file.contains("{os}") && os.is_none())
        || (raw_file.contains("{arch}") && arch.is_none())
        || (raw_file.contains("{triple}") && triple.is_none())
    {
        return None;
    }
    let expanded = raw_file
        .replace("{bin}", bin)
        .replace("{version}", version)
        .replace("{id}", id)
        .replace("{os}", os.unwrap_or(""))
        .replace("{arch}", arch.unwrap_or(""))
        .replace("{triple}", triple.unwrap_or(""));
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
    if (template.contains("{os}") && mapped_os.is_none())
        || (template.contains("{arch}") && arch.is_none())
    {
        return None;
    }
    Some(
        template
            .replace("{bin}", bin)
            .replace("{version}", version)
            .replace("{id}", id)
            .replace("{os}", mapped_os.unwrap_or(""))
            .replace("{arch}", arch.unwrap_or("")),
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
            let default_template = match (spec.format, musl) {
                (AssetFormat::Zip, true) => DEFAULT_MUSL_ZIP,
                (AssetFormat::Zip, false) => DEFAULT_ZIP,
                (AssetFormat::TarGz, true) => DEFAULT_MUSL_TARBALL,
                (AssetFormat::TarGz, false) => DEFAULT_TARBALL,
                (AssetFormat::Raw, _) => return None,
            };
            Some(
                default_template
                    .replace("{bin}", bin)
                    .replace("{version}", version)
                    .replace("{os}", os)
                    .replace("{arch}", arch),
            )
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
    let os = spec.os.as_deref().or(known.map(|known| known.os))?;
    let arch = spec.arch.as_deref().or(known.map(|known| known.arch))?;
    Some((os, arch))
}

/// The target triple a target builds for: its own, else its built-in record's.
#[must_use]
pub fn triple<'a>(id: &str, spec: &'a AssetTarget) -> Option<&'a str> {
    let known = KNOWN.iter().find(|known| known.id == id);
    spec.triple.as_deref().or(known.map(|known| known.triple))
}

/// The ids of two targets (or one target twice) that render one asset name,
/// with that name, or `None` when every output has its own.
#[must_use]
pub fn asset_name_clash(assets: &Assets, bin: &str) -> Option<(String, String, String)> {
    let mut seen: BTreeMap<String, &str> = BTreeMap::new();
    for (id, spec) in &assets.targets {
        let known = KNOWN.iter().find(|known| known.id == id);
        let os = spec.os.as_deref().or(known.map(|known| known.os));
        let arch = spec.arch.as_deref().or(known.map(|known| known.arch));
        let triple = spec.triple.as_deref().or(known.map(|known| known.triple));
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

/// The ids of two targets that render one tarball name, with that name, or
/// `None` when every target has its own.
#[must_use]
pub fn tarball_clash(assets: &Assets, bin: &str) -> Option<(String, String, String)> {
    asset_name_clash(assets, bin)
}

/// The first reason an `assets.generated` path of `assets` is wrong, in the
/// words the load reports, or `None` when every path is sound.
#[must_use]
pub fn generated_problem(assets: &Assets, bin: &str) -> Option<String> {
    if !assets.generated.is_empty()
        && !assets.targets.is_empty()
        && assets
            .targets
            .values()
            .all(|target| target.format == AssetFormat::Raw)
    {
        return Some(
            "assets.generated cannot be set when every assets target uses format: raw".to_owned(),
        );
    }
    for (at, entry) in assets.generated.iter().enumerate() {
        let rest = GENERATED_PLACEHOLDERS
            .iter()
            .fold(entry.path.clone(), |rest, placeholder| {
                rest.replace(placeholder, "")
            });
        if rest.contains(['{', '}']) {
            return Some(format!(
                "assets.generated[{at}].path {:?} has a '{{' or '}}' that is not {}",
                entry.path,
                GENERATED_PLACEHOLDERS.join(", ")
            ));
        }
    }
    for (id, spec) in &assets.targets {
        if spec.format == AssetFormat::Raw {
            continue;
        }
        let (Some((os, arch)), Some(triple)) = (platform(id, spec), triple(id, spec)) else {
            continue;
        };
        let ctx = BTreeMap::from([
            ("bin", bin.to_owned()),
            ("id", id.clone()),
            ("os", os.to_owned()),
            ("arch", arch.to_owned()),
            ("triple", triple.to_owned()),
        ]);
        let packed: Vec<String> = if assets.dir.is_some() {
            spec.files
                .as_ref()
                .unwrap_or(&assets.files)
                .iter()
                .map(|file| expand_one(&file.display().to_string(), &ctx))
                .collect()
        } else if is_windows_target(Some(os), Some(triple)) {
            vec![format!("{bin}.exe")]
        } else {
            vec![bin.to_owned()]
        };
        let mut seen: Vec<(usize, Vec<String>)> = Vec::new();
        for (at, entry) in assets.generated.iter().enumerate() {
            let expanded = expand_one(&entry.path, &ctx);
            let named = format!("assets.generated[{at}].path {:?} (target {id})", entry.path);
            if let Some(reason) = unsafe_path(&expanded) {
                return Some(format!("{named} {reason}"));
            }
            let parts = plain_parts(&expanded);
            if parts.is_empty() {
                return Some(format!("{named} names the tarball's directory, not a file"));
            }
            if let Some((other, _)) = seen.iter().find(|(_, taken)| overlaps(taken, &parts)) {
                return Some(format!(
                    "{named} equals, contains, or sits under assets.generated[{other}].path: each names its own file"
                ));
            }
            if let Some(file) = packed.iter().find(|file| {
                let taken = plain_parts(file);
                !taken.is_empty() && overlaps(&taken, &parts)
            }) {
                return Some(format!(
                    "{named} would replace {file:?}, which the tarball already packs"
                ));
            }
            seen.push((at, parts));
        }
    }
    None
}

/// Expand `{key}` placeholders in `part` using `ctx`.
#[must_use]
pub fn expand_one(part: &str, ctx: &BTreeMap<&str, String>) -> String {
    let mut out = part.to_owned();
    for (key, value) in ctx {
        out = out.replace(&format!("{{{key}}}"), value);
    }
    out
}

/// Why `path` could leave the tarball or name a file two ways, or `None`.
#[must_use]
pub fn unsafe_path(path: &str) -> Option<String> {
    if path.is_empty() {
        return Some("is empty".to_owned());
    }
    if path.starts_with('/') {
        return Some("is absolute: write it relative to the tarball's directory".to_owned());
    }
    if path.ends_with('/') {
        return Some("ends in /: it names a directory, not a file".to_owned());
    }
    let mut parts = path.split('/');
    if parts.clone().any(|part| part == "..") {
        return Some("has a .. component, which leaves the tarball's directory".to_owned());
    }
    if let Some(part) = parts.clone().find(|part| part.starts_with('-')) {
        return Some(format!(
            "has the component {part:?}, which starts with '-': tar would read it as an option"
        ));
    }
    parts
        .find(|part| {
            !part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        })
        .map(|part| {
            format!(
                "has the component {part:?}: use only ASCII letters, digits, '.', '_', and '-', so no spelling names one file two ways"
            )
        })
}

/// The components of `path` that name something: no `.`, and no empty one from
/// a repeated separator.
#[must_use]
pub fn components(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect()
}

/// [`components`] with ASCII case folded.
#[must_use]
pub fn plain_parts(path: &str) -> Vec<String> {
    components(path)
        .into_iter()
        .map(str::to_ascii_lowercase)
        .collect()
}

/// Whether one of the two component lists equals or begins with the other.
#[must_use]
pub fn overlaps(left: &[String], right: &[String]) -> bool {
    left.starts_with(right) || right.starts_with(left)
}
