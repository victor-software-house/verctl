//! macOS Developer ID signing, notarization, and post-build verification for
//! release assets.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

use anyhow::{Context, Result, bail, ensure};
use ctl_core::formatdoc;
use serde::Deserialize;
use tempfile::TempDir;
use verctl_core::process;

use super::commands::Commands;
use super::expand;

/// Environment variable naming the `.p8` App Store Connect API key file.
pub(super) const NOTARY_KEY_PATH: &str = "NOTARY_KEY_PATH";
/// Environment variable naming the App Store Connect API key ID.
pub(super) const NOTARY_KEY_ID: &str = "NOTARY_KEY_ID";
/// Environment variable naming the App Store Connect API issuer UUID.
pub(super) const NOTARY_ISSUER_ID: &str = "NOTARY_ISSUER_ID";
/// Environment variable naming the Developer ID Team ID when exported by
/// `actions/macos-signing`.
pub(super) const MACOS_TEAM_ID: &str = "MACOS_TEAM_ID";

const DEVELOPER_ID_APPLICATION: &str = "Developer ID Application";
pub(super) const SIGN_TIMEOUT: Duration = Duration::from_mins(2);
pub(super) const NOTARY_TIMEOUT: Duration = Duration::from_mins(15);

/// Mach-O 32-bit, 64-bit, and fat universal binary magic numbers (big and
/// little endian).
const MACH_O_MAGICS: [[u8; 4]; 8] = [
    [0xfe, 0xed, 0xfa, 0xce],
    [0xce, 0xfa, 0xed, 0xfe],
    [0xfe, 0xed, 0xfa, 0xcf],
    [0xcf, 0xfa, 0xed, 0xfe],
    [0xca, 0xfe, 0xba, 0xbe],
    [0xbe, 0xba, 0xfe, 0xca],
    [0xca, 0xfe, 0xba, 0xbf],
    [0xbf, 0xba, 0xfe, 0xca],
];

/// Notary API credentials read from the runner environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NotaryCredentials {
    pub(super) key_path: String,
    pub(super) key_id: String,
    pub(super) issuer_id: String,
}

impl NotaryCredentials {
    /// Reads all three notary variables from the process environment, failing
    /// fast with no ad-hoc fallback when any is unset or blank.
    pub(super) fn from_env() -> Result<Self> {
        Self::from_lookup(|name| env::var(name).ok())
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let read = |name: &str| -> Result<String> {
            let value = get(name).unwrap_or_default();
            let trimmed = value.trim();
            ensure!(
                !trimmed.is_empty(),
                "{name} is unset or empty: macos_signing requires Developer ID notarization credentials with no ad-hoc fallback"
            );
            Ok(trimmed.to_owned())
        };
        Ok(Self {
            key_path: read(NOTARY_KEY_PATH)?,
            key_id: read(NOTARY_KEY_ID)?,
            issuer_id: read(NOTARY_ISSUER_ID)?,
        })
    }
}

/// Builds a stock `cargo rustc` argv that embeds `abs_plist` into the target
/// binary's Mach-O `__TEXT,__info_plist` section without overriding
/// `.cargo/config.toml` or environment rustflags.
pub(super) fn cargo_rustc_info_plist_argv(
    package: &str,
    triple: &str,
    bin: &str,
    abs_plist: &Path,
) -> Result<Vec<String>> {
    let plist = path_str(abs_plist, "info_plist")?;
    let link_arg = format!("link-arg=-Wl,-sectcreate,__TEXT,__info_plist,{plist}");
    Ok(process::argv(&[
        "cargo",
        "rustc",
        "--release",
        "--locked",
        "--target",
        triple,
        "-p",
        package,
        "--bin",
        bin,
        "--",
        "-C",
        &link_arg,
    ]))
}

/// Collects regular executable Mach-O binaries under `dir` from `entries`,
/// descending into any directory entry so `Pack::Files` archives sign every
/// shipped Mach-O binary while skipping scripts and data files.
pub(super) fn collect_executables(dir: &Path, entries: &[String]) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in entries {
        collect_from_path(&dir.join(entry), &mut found)?;
    }
    Ok(found)
}

fn collect_from_path(path: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    let meta = fs::symlink_metadata(path).with_context(|| format!("inspect {}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        let mut children: Vec<PathBuf> = fs::read_dir(path)
            .with_context(|| format!("read {}", path.display()))?
            .map(|entry| entry.map(|item| item.path()))
            .collect::<io::Result<Vec<_>>>()
            .with_context(|| format!("list {}", path.display()))?;
        children.sort();
        for child in children {
            collect_from_path(&child, found)?;
        }
        return Ok(());
    }
    if meta.is_file() && (meta.permissions().mode() & 0o111 != 0) && is_mach_o(path)? {
        found.push(path.to_path_buf());
    }
    Ok(())
}

/// Returns whether `path` starts with a Mach-O or universal binary magic
/// header.
pub(super) fn is_mach_o(path: &Path) -> Result<bool> {
    let mut file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    let mut header = [0_u8; 4];
    let mut read = 0;
    while read < header.len() {
        let chunk = file
            .read(&mut header[read..])
            .with_context(|| format!("read header of {}", path.display()))?;
        if chunk == 0 {
            return Ok(false);
        }
        read += chunk;
    }
    Ok(MACH_O_MAGICS.contains(&header))
}

/// Signs every archive binary, submits all of them in a single notarization
/// archive, and verifies every binary's hardened-runtime signature before
/// packing.
pub(super) fn sign_and_notarize_archive(
    binaries: &[PathBuf],
    sign_override: Option<&[String]>,
    ctx: &BTreeMap<&str, String>,
    commands: &Commands,
) -> Result<()> {
    let creds = NotaryCredentials::from_env()?;
    ensure!(
        !binaries.is_empty(),
        "macos_signing found no executable binaries to sign"
    );
    for binary in binaries {
        let binary_str = path_str(binary, "binary")?;
        if let Some(override_argv) = sign_override {
            let mut sign_ctx = ctx.clone();
            sign_ctx.insert("binary", binary_str.to_owned());
            let argv = expand(override_argv, &sign_ctx);
            commands
                .inherit(&argv, SIGN_TIMEOUT)
                .context("assets.<id>.sign")?;
        } else {
            let argv = default_codesign_argv(binary)?;
            commands.inherit(&argv, SIGN_TIMEOUT).context("codesign")?;
        }
    }
    notarize_binaries(binaries, &creds, commands)?;
    for binary in binaries {
        verify_signed_binary(binary, commands)?;
    }
    Ok(())
}

/// Runs any custom `sign` override for a `format: raw` asset, then verifies
/// its signature and Gatekeeper status by file extension before staging.
pub(super) fn sign_and_verify_raw(
    src: &Path,
    sign_override: Option<&[String]>,
    ctx: &BTreeMap<&str, String>,
    commands: &Commands,
) -> Result<()> {
    if let Some(override_argv) = sign_override {
        let file_str = path_str(src, "raw file")?;
        let mut sign_ctx = ctx.clone();
        sign_ctx.insert("file", file_str.to_owned());
        let argv = expand(override_argv, &sign_ctx);
        commands
            .inherit(&argv, NOTARY_TIMEOUT)
            .context("assets.<id>.sign")?;
    }
    ensure!(
        src.is_file(),
        "raw asset {} is missing before macOS signing verification",
        src.display()
    );
    let name = src
        .file_name()
        .and_then(|part| part.to_str())
        .with_context(|| format!("raw asset {} has a non-UTF-8 file name", src.display()))?;
    let path = Path::new(name);
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pkg"))
    {
        for argv in pkg_verify_argvs(src)? {
            commands
                .inherit(&argv, SIGN_TIMEOUT)
                .with_context(|| format!("verify {}", src.display()))?;
        }
        return Ok(());
    }
    if name.to_ascii_lowercase().ends_with(".app.zip") {
        return verify_app_zip(src, commands);
    }
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("mobileconfig"))
    {
        return verify_mobileconfig(src, commands);
    }
    bail!(
        "{} is unsupported for signed raw verification; expected .pkg, .app.zip, or .mobileconfig",
        src.display()
    )
}

fn notarize_binaries(
    binaries: &[PathBuf],
    creds: &NotaryCredentials,
    commands: &Commands,
) -> Result<()> {
    let temp = TempDir::new().context("create notary temporary directory")?;
    let zip = temp.path().join("notarize.zip");
    let source = match binaries {
        [single] => single.clone(),
        many => {
            let stage = temp.path().join("payload");
            fs::create_dir(&stage).with_context(|| format!("create {}", stage.display()))?;
            for (index, binary) in many.iter().enumerate() {
                let name = binary
                    .file_name()
                    .and_then(|part| part.to_str())
                    .with_context(|| format!("binary {} has no file name", binary.display()))?;
                let dest = stage.join(format!("{index}-{name}"));
                fs::copy(binary, &dest)
                    .with_context(|| format!("stage {} for notarization", binary.display()))?;
            }
            stage
        }
    };
    let ditto = ditto_zip_argv(&source, &zip)?;
    commands
        .inherit(&ditto, SIGN_TIMEOUT)
        .context("ditto archive for notarization")?;
    let names = binaries
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    submit_notary_archive(&zip, &names, creds, commands)
}

/// Submits `archive` (`.pkg` or `.zip`) to Apple notarization, failing with
/// the notary log when status is not `"Accepted"`.
pub(super) fn notarize_archive_file(
    archive: &Path,
    creds: &NotaryCredentials,
    commands: &Commands,
) -> Result<()> {
    let label = archive.display().to_string();
    submit_notary_archive(archive, &label, creds, commands)
}

fn submit_notary_archive(
    archive: &Path,
    label: &str,
    creds: &NotaryCredentials,
    commands: &Commands,
) -> Result<()> {
    let submit = notary_submit_argv(archive, creds)?;
    let stdout = commands
        .limited(&submit, NOTARY_TIMEOUT)
        .context("xcrun notarytool submit")?;
    let result = parse_notary_result(&stdout)?;
    if result.status != "Accepted" {
        let log = result
            .id
            .as_deref()
            .and_then(|id| {
                let argv = notary_log_argv(id, creds);
                commands.limited(&argv, SIGN_TIMEOUT).ok()
            })
            .unwrap_or_default();
        let trimmed = log.trim();
        if trimmed.is_empty() {
            bail!(
                "notarization failed for {label} with status {:?}",
                result.status
            );
        }
        bail!(
            "{}",
            formatdoc! {"
                notarization failed for {label} with status {status:?}:
                {trimmed}
            ", status = result.status}
            .trim_end()
        );
    }
    Ok(())
}

fn verify_signed_binary(binary: &Path, commands: &Commands) -> Result<()> {
    let verify = codesign_verify_argv(binary)?;
    commands
        .inherit(&verify, SIGN_TIMEOUT)
        .with_context(|| format!("codesign verify {}", binary.display()))?;
    let display = codesign_display_argv(binary)?;
    let output = commands
        .captured(&display, SIGN_TIMEOUT)
        .with_context(|| format!("codesign inspect {}", binary.display()))?;
    verify_codesign_streams(&output.stdout, &output.stderr, binary)
}

fn verify_app_zip(src: &Path, commands: &Commands) -> Result<()> {
    let temp = TempDir::new().context("create app verification directory")?;
    let unzip = ditto_unzip_argv(src, temp.path())?;
    commands
        .inherit(&unzip, SIGN_TIMEOUT)
        .with_context(|| format!("unpack {}", src.display()))?;
    let app = find_app_bundle(temp.path())?;
    for argv in app_verify_argvs(&app)? {
        commands
            .inherit(&argv, SIGN_TIMEOUT)
            .with_context(|| format!("verify {}", app.display()))?;
    }
    Ok(())
}

fn find_app_bundle(dir: &Path) -> Result<PathBuf> {
    let mut bundles = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("read {}", dir.display()))? {
        let entry = entry.with_context(|| format!("read entry in {}", dir.display()))?;
        let path = entry.path();
        if path.is_dir() && path.extension().is_some_and(|ext| ext == "app") {
            bundles.push(path);
        }
    }
    ensure!(
        bundles.len() == 1,
        "expected exactly one .app bundle in unpacked archive {}, found {}",
        dir.display(),
        bundles.len()
    );
    bundles
        .into_iter()
        .next()
        .context("missing .app bundle after count check")
}

fn verify_mobileconfig(src: &Path, commands: &Commands) -> Result<()> {
    let src_str = path_str(src, "mobileconfig")?;
    let decode = process::argv(&["security", "cms", "-D", "-i", src_str]);
    let decoded = commands
        .limited(&decode, SIGN_TIMEOUT)
        .with_context(|| format!("decode CMS envelope {}", src.display()))?;
    ensure!(
        !decoded.trim().is_empty(),
        "decoded mobileconfig {} is empty",
        src.display()
    );

    let temp = TempDir::new().context("create mobileconfig verification directory")?;
    let signer = temp.path().join("signer.pem");
    let signer_str = path_str(&signer, "signer certificate")?;
    let cms_verify = process::argv(&[
        "openssl",
        "cms",
        "-verify",
        "-inform",
        "DER",
        "-in",
        src_str,
        "-noverify",
        "-signer",
        signer_str,
        "-out",
        "/dev/null",
    ]);
    commands
        .inherit(&cms_verify, SIGN_TIMEOUT)
        .with_context(|| format!("verify CMS signature on {}", src.display()))?;

    let verify_cert = process::argv(&["security", "verify-cert", "-c", signer_str]);
    commands
        .inherit(&verify_cert, SIGN_TIMEOUT)
        .with_context(|| format!("verify signer certificate chain for {}", src.display()))?;

    let subject_argv = process::argv(&["openssl", "x509", "-in", signer_str, "-noout", "-subject"]);
    let subject = commands
        .limited(&subject_argv, SIGN_TIMEOUT)
        .with_context(|| format!("read signer subject for {}", src.display()))?;
    let signer_team = extract_cert_team_id(&subject).with_context(|| {
        format!(
            "signer certificate for {} lacks an OU Team ID in subject {subject:?}",
            src.display()
        )
    })?;
    let expected_team = resolve_expected_team_id(commands)?;
    ensure!(
        signer_team == expected_team,
        "mobileconfig {} signer Team ID {signer_team:?} does not match expected Developer ID Team ID {expected_team:?}",
        src.display()
    );
    Ok(())
}

fn resolve_expected_team_id(commands: &Commands) -> Result<String> {
    if let Ok(team) = env::var(MACOS_TEAM_ID) {
        let trimmed = team.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_owned());
        }
    }
    let find_cert = process::argv(&[
        "security",
        "find-certificate",
        "-c",
        DEVELOPER_ID_APPLICATION,
        "-p",
    ]);
    let pem = commands
        .limited(&find_cert, SIGN_TIMEOUT)
        .context("read Developer ID Application certificate from keychain")?;
    ensure!(
        !pem.trim().is_empty(),
        "no Developer ID Application certificate found in keychain and {MACOS_TEAM_ID} is unset"
    );
    let subject_argv = process::argv(&["openssl", "x509", "-noout", "-subject"]);
    let subject = commands
        .filter(&subject_argv, &pem)
        .context("parse Developer ID Application certificate subject")?;
    extract_cert_team_id(&subject).with_context(|| {
        format!("Developer ID Application certificate lacks an OU Team ID in subject {subject:?}")
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct NotarySubmission {
    status: String,
    #[serde(default)]
    id: Option<String>,
}

fn parse_notary_result(json: &str) -> Result<NotarySubmission> {
    serde_json::from_str(json).context("parse xcrun notarytool JSON output")
}

fn verify_codesign_streams(stdout: &str, stderr: &str, target: &Path) -> Result<()> {
    let lines = || stdout.lines().chain(stderr.lines());
    ensure!(
        !lines().any(|line| line.contains("Signature=adhoc")),
        "{} carries an ad-hoc signature; Developer ID Application signing is required",
        target.display()
    );
    let has_runtime = lines().any(|line| line.contains("flags=") && line.contains("runtime"));
    ensure!(
        has_runtime,
        "{} is missing hardened runtime flags in codesign inspection output",
        target.display()
    );
    Ok(())
}

fn extract_cert_team_id(subject: &str) -> Option<String> {
    let body = subject
        .trim()
        .strip_prefix("subject=")
        .unwrap_or(subject)
        .trim();
    for segment in body.split([',', '/']) {
        let trimmed = segment.trim();
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim() == "OU" {
            let team = value.trim();
            if !team.is_empty() {
                return Some(team.to_owned());
            }
        }
    }
    None
}

fn default_codesign_argv(binary: &Path) -> Result<Vec<String>> {
    let path = path_str(binary, "binary")?;
    Ok(process::argv(&[
        "codesign",
        "--force",
        "--options",
        "runtime",
        "--timestamp",
        "--sign",
        DEVELOPER_ID_APPLICATION,
        path,
    ]))
}

pub(super) fn ditto_zip_argv(src: &Path, zip_dest: &Path) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "ditto",
        "-c",
        "-k",
        "--keepParent",
        path_str(src, "binary")?,
        path_str(zip_dest, "notary zip")?,
    ]))
}

fn ditto_unzip_argv(zip_path: &Path, dest_dir: &Path) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "ditto",
        "-x",
        "-k",
        path_str(zip_path, "app zip")?,
        path_str(dest_dir, "unpack directory")?,
    ]))
}

fn notary_submit_argv(zip_path: &Path, creds: &NotaryCredentials) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "xcrun",
        "notarytool",
        "submit",
        path_str(zip_path, "notary zip")?,
        "--key",
        &creds.key_path,
        "--key-id",
        &creds.key_id,
        "--issuer",
        &creds.issuer_id,
        "--wait",
        "--output-format",
        "json",
    ]))
}

fn notary_log_argv(submission_id: &str, creds: &NotaryCredentials) -> Vec<String> {
    process::argv(&[
        "xcrun",
        "notarytool",
        "log",
        submission_id,
        "--key",
        &creds.key_path,
        "--key-id",
        &creds.key_id,
        "--issuer",
        &creds.issuer_id,
    ])
}

fn codesign_verify_argv(binary: &Path) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "codesign",
        "--verify",
        "--strict",
        "--verbose=2",
        path_str(binary, "binary")?,
    ]))
}

pub(super) fn codesign_display_argv(binary: &Path) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "codesign",
        "-dv",
        path_str(binary, "binary")?,
    ]))
}

fn pkg_verify_argvs(pkg: &Path) -> Result<[Vec<String>; 3]> {
    let path = path_str(pkg, "pkg")?;
    Ok([
        process::argv(&["pkgutil", "--check-signature", path]),
        process::argv(&["spctl", "--assess", "-vv", "--type", "install", path]),
        process::argv(&["xcrun", "stapler", "validate", path]),
    ])
}

fn app_verify_argvs(app: &Path) -> Result<[Vec<String>; 3]> {
    let path = path_str(app, "app bundle")?;
    Ok([
        process::argv(&[
            "codesign",
            "--verify",
            "--strict",
            "--deep",
            "--verbose=2",
            path,
        ]),
        process::argv(&["spctl", "--assess", "-vv", "--type", "execute", path]),
        process::argv(&["xcrun", "stapler", "validate", path]),
    ])
}

pub(super) fn path_str<'a>(path: &'a Path, label: &str) -> Result<&'a str> {
    path.to_str()
        .with_context(|| format!("{label} path {} is not valid UTF-8", path.display()))
}

#[cfg(test)]
mod tests;
