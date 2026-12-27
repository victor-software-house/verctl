//! Ergonomic interactive `release bootstrap` and `release trust` support for
//! npm-compatible packages (package-manager-agnostic: `bun`, `pnpm`, `npm`,
//! `yarn`).
//!
//! Uses a single browser web-auth login (`POST /-/v1/login`) per registry,
//! with zero pre-minted static npm tokens required.
//! Packs and validates tarballs with the resolved
//! [`verctl_core::publisher_spec::NpmPacker`], handles `401` 2FA OTP
//! challenges, waits for packument and tarball visibility, and registers
//! GitHub Actions OIDC trusted publishers with spacing between `/trust` calls.

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use std::{env, thread};

use anyhow::{Context, Result, bail};
use verctl_core::config::Config;
use verctl_github::Repo;
use verctl_registry::npm::{
    GithubTrustedPublisher, NpmPublishOutcome, NpmTrustEnsure, NpmWebSession, PackedNpmPackage,
    pack_publish_document_with,
};
use verctl_registry::{self as registry, Check};

use crate::first_publish::{self, Row, State};
use crate::publisher::{self, NpmUpload};
use crate::registry_check::Crate;
use crate::{Writes, publish};

/// Minimum delay between consecutive `/trust` calls against the same npm
/// registry to avoid `429` burst limits on `registry.npmjs.org`.
const TRUST_CALL_SPACING: Duration = Duration::from_secs(2);

/// One npm-registry package discovered from `.config/ver.toml` whose registry
/// supports npm OIDC trusted publishing (excludes GitHub Packages).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NpmPackage {
    /// Package name as `package.json` spells it.
    pub(crate) name: String,
    /// Current manifest version.
    pub(crate) version: String,
    /// Path to `package.json`.
    pub(crate) manifest: PathBuf,
    /// Manifest path relative to the repository root, as `.config/ver.toml`
    /// declares it.
    pub(crate) config_path: PathBuf,
    /// Human-readable publisher label (`bun`, `pnpm`, `npm`, `yarn`).
    pub(crate) label: String,
    /// Resolved npm upload settings.
    pub(crate) npm: NpmUpload,
    /// Packument + tarball readiness check.
    pub(crate) check: Check,
}

/// Discover every package in `config` targeting an OIDC-capable npm registry
/// (excluding `https://npm.pkg.github.com`, which authenticates via
/// `GITHUB_TOKEN` rather than npm OIDC trusted publishers).
pub(crate) fn discover_npm_packages(config: &Config, root: &Path) -> Result<Vec<NpmPackage>> {
    let plan = publish::plan(config, root)?;
    let mut found = Vec::new();
    for entry in &plan.packages {
        let spec = config.find(&entry.name)?;
        for upload in publisher::uploads(config, spec, root, entry)? {
            let Some(npm) = upload.npm else {
                continue;
            };
            if npm.registry.trim_end_matches('/') == "https://npm.pkg.github.com" {
                continue;
            }
            found.push(NpmPackage {
                name: upload.name,
                version: upload.version,
                manifest: upload.manifest,
                config_path: spec.path.clone(),
                label: entry.label.clone(),
                npm,
                check: upload.check,
            });
        }
    }
    Ok(found)
}

/// Filter `packages` to those named in `names`, or return all when `names` is
/// empty.
pub(crate) fn select_npm<'a>(packages: &'a [NpmPackage], names: &[String]) -> Vec<&'a NpmPackage> {
    packages
        .iter()
        .filter(|pkg| names.is_empty() || names.contains(&pkg.name))
        .collect()
}

/// Validate that every requested name matches either a discovered crates.io
/// crate or an OIDC-capable npm package, preserving the crates.io-only error
/// wording when the repository has no npm packages.
pub(crate) fn validate_selected_names(
    crates: &[Crate],
    npm_packages: &[NpmPackage],
    names: &[String],
) -> Result<()> {
    let unknown: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| {
            crates.iter().all(|c| c.name != *name) && npm_packages.iter().all(|p| p.name != *name)
        })
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    if npm_packages.is_empty() {
        first_publish::select(crates, names)?;
    }
    let known: Vec<&str> = crates
        .iter()
        .map(|c| c.name.as_str())
        .chain(npm_packages.iter().map(|p| p.name.as_str()))
        .collect();
    bail!(
        "no package named {} goes to crates.io or npm from this repository; its packages are {}",
        unknown.join(", "),
        if known.is_empty() { "none".to_owned() } else { known.join(", ") },
    )
}

/// Register GitHub Actions OIDC trusted publishers for every package in
/// `packages`.
///
/// Under `--dry-run`, makes zero network requests and returns
/// [`State::WouldAdd`] for each selected package.
///
/// # Errors
///
/// Returns an error if authenticating with an npm registry fails.
pub(crate) fn trust_npm(
    packages: &[&NpmPackage],
    repository: &Repo,
    workflow: &str,
    mode: Writes,
    explicit_token: Option<&str>,
) -> Result<Vec<Row>> {
    trust_npm_with(
        packages,
        repository,
        workflow,
        mode,
        explicit_token,
        TRUST_CALL_SPACING,
        |purpose, url| {
            open_browser_url(purpose, url);
            Ok(())
        },
    )
}

/// Testable core of [`trust_npm`] with injectable spacing and browser hook.
pub(crate) fn trust_npm_with<F>(
    packages: &[&NpmPackage],
    repository: &Repo,
    workflow: &str,
    mode: Writes,
    explicit_token: Option<&str>,
    spacing: Duration,
    mut open_browser: F,
) -> Result<Vec<Row>>
where
    F: FnMut(&str, &str) -> Result<()>,
{
    if packages.is_empty() {
        return Ok(Vec::new());
    }
    if mode.is_dry_run() {
        return Ok(packages
            .iter()
            .map(|pkg| Row::of(&pkg.name, State::WouldAdd))
            .collect());
    }
    let target = GithubTrustedPublisher {
        repository: repository.to_string(),
        workflow: workflow.to_owned(),
        environment: None,
    };
    let mut rows = Vec::with_capacity(packages.len());
    for (registry_url, group) in group_by_registry(packages) {
        let mut session = start_session(registry_url, explicit_token, &mut open_browser)?;
        for (idx, pkg) in group.iter().enumerate() {
            if idx > 0 && !spacing.is_zero() {
                thread::sleep(spacing);
            }
            rows.push(ensure_trust_row(&mut session, &pkg.name, &target));
        }
    }
    Ok(rows)
}

/// Bootstrap initial versions and OIDC trusted publishers for every npm package
/// in `packages`:
///
/// 1. Pack & validate every tarball locally with its resolved JS package
///    manager (`bun`, `pnpm`, `npm`, `yarn`).
/// 2. Under `--dry-run`, stop here with `would publish` / `WouldAdd` rows.
/// 3. Log in once per registry through browser web auth (or use
///    `explicit_token` when provided).
/// 4. Upload each package serially (handling 2FA OTP browser approval and
///    `409`/`403` already-published idempotence), wait for packument + tarball
///    readiness, and register the GitHub Actions OIDC trusted publisher entry.
pub(crate) fn bootstrap_npm(
    packages: &[&NpmPackage],
    repository: &Repo,
    workflow: &str,
    mode: Writes,
    explicit_token: Option<&str>,
) -> Result<(Vec<publish::Row>, Vec<Row>)> {
    if packages.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let mut packed_all = Vec::with_capacity(packages.len());
    for pkg in packages {
        let packed = pack_publish_document_with()
            .packer(pkg.npm.packer)
            .manifest_path(&pkg.manifest)
            .expected_name(&pkg.name)
            .expected_version(&pkg.version)
            .access(pkg.npm.access.as_str())
            .registry(&pkg.npm.registry)
            .dist_tag(&pkg.npm.dist_tag)
            .call()?;
        packed_all.push((*pkg, packed));
    }
    bootstrap_packed_npm()
        .packed_all(&packed_all)
        .repository(repository)
        .workflow(workflow)
        .mode(mode)
        .maybe_explicit_token(explicit_token)
        .listing_delays(&registry::LISTING_DELAYS)
        .spacing(TRUST_CALL_SPACING)
        .open_browser(|purpose, url| {
            open_browser_url(purpose, url);
            Ok(())
        })
        .call()
}

/// Testable core of [`bootstrap_npm`] operating over already-packed tarballs
/// with injectable listing delays, `/trust` spacing, and browser hook.
#[bok::builder]
pub(crate) fn bootstrap_packed_npm<F>(
    packed_all: &[(&NpmPackage, PackedNpmPackage)],
    repository: &Repo,
    workflow: &str,
    mode: Writes,
    explicit_token: Option<&str>,
    listing_delays: &[Duration],
    spacing: Duration,
    open_browser: F,
) -> Result<(Vec<publish::Row>, Vec<Row>)>
where
    F: FnMut(&str, &str) -> Result<()>,
{
    let mut open_browser = open_browser;
    if packed_all.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    if mode.is_dry_run() {
        let pub_rows = packed_all
            .iter()
            .map(|(pkg, _)| publish::Row {
                name: pkg.name.clone(),
                version: pkg.version.clone(),
                via: pkg.label.clone(),
                note: Some("would bootstrap".to_owned()),
            })
            .collect();
        let trust_rows = packed_all
            .iter()
            .map(|(pkg, _)| Row::of(&pkg.name, State::WouldAdd))
            .collect();
        return Ok((pub_rows, trust_rows));
    }
    let target = GithubTrustedPublisher {
        repository: repository.to_string(),
        workflow: workflow.to_owned(),
        environment: None,
    };
    let mut pub_rows = Vec::with_capacity(packed_all.len());
    let mut trust_rows = Vec::with_capacity(packed_all.len());
    let mut by_registry: BTreeMap<&str, Vec<(&NpmPackage, &PackedNpmPackage)>> = BTreeMap::new();
    for (pkg, packed) in packed_all {
        by_registry
            .entry(pkg.npm.registry.as_str())
            .or_default()
            .push((*pkg, packed));
    }
    for (registry_url, group) in by_registry {
        let mut session = start_session(registry_url, explicit_token, &mut open_browser)?;
        let session_token = session.token().to_owned();
        let env = [("NPM_TOKEN", session_token.as_str())];
        for (idx, (pkg, packed)) in group.iter().enumerate() {
            let note = upload_bootstrap_package(&mut session, pkg, packed, &env, listing_delays)?;
            pub_rows.push(publish::Row {
                name: pkg.name.clone(),
                version: pkg.version.clone(),
                via: pkg.label.clone(),
                note,
            });
            if idx > 0 && !spacing.is_zero() {
                thread::sleep(spacing);
            }
            trust_rows.push(ensure_trust_row(&mut session, &pkg.name, &target));
        }
    }
    Ok((pub_rows, trust_rows))
}

fn upload_bootstrap_package(
    session: &mut NpmWebSession<'_>,
    pkg: &NpmPackage,
    packed: &PackedNpmPackage,
    env: &[(&str, &str)],
    listing_delays: &[Duration],
) -> Result<Option<String>> {
    let coord = format!("{}@{}", pkg.name, pkg.version);
    if pkg.check.lists("", &pkg.version, env).unwrap_or(false) {
        return Ok(Some("already".to_owned()));
    }
    match session.publish(packed)? {
        NpmPublishOutcome::Published => {
            registry::wait_listed(&pkg.check, "", &coord, &pkg.version, env, listing_delays)?;
            Ok(None)
        }
        NpmPublishOutcome::AlreadyPublished => {
            registry::wait_listed(&pkg.check, "", &coord, &pkg.version, env, listing_delays)?;
            Ok(Some("already".to_owned()))
        }
        NpmPublishOutcome::RateLimited {
            retry_after: _,
            retry_at: _,
            detail,
        } => bail!(
            "npm bootstrap for {coord} remained rate-limited: {}",
            detail.unwrap_or_else(|| "429 Too Many Requests".to_owned())
        ),
        NpmPublishOutcome::OtpRequired(_) => {
            bail!("npm bootstrap for {coord}: unexpected unresolved OTP state")
        }
    }
}

fn ensure_trust_row(
    session: &mut NpmWebSession<'_>,
    name: &str,
    target: &GithubTrustedPublisher,
) -> Row {
    let state = match session.ensure_github_trust(name, target) {
        Ok(NpmTrustEnsure::Created) => State::Added,
        Ok(NpmTrustEnsure::AlreadyConfigured) => State::AlreadySet,
        Err(error) => State::Failed {
            message: format!("{name}: {error:#}"),
        },
    };
    Row::of(name, state)
}

fn group_by_registry<'a>(packages: &[&'a NpmPackage]) -> BTreeMap<&'a str, Vec<&'a NpmPackage>> {
    let mut grouped: BTreeMap<&str, Vec<&NpmPackage>> = BTreeMap::new();
    for pkg in packages {
        grouped
            .entry(pkg.npm.registry.as_str())
            .or_default()
            .push(*pkg);
    }
    grouped
}

fn start_session<'a, F>(
    registry_url: &'a str,
    explicit_token: Option<&str>,
    open_browser: &'a mut F,
) -> Result<NpmWebSession<'a>>
where
    F: FnMut(&str, &str) -> Result<()>,
{
    if let Some(token) = explicit_token.filter(|val| !val.is_empty()) {
        return Ok(NpmWebSession::with_token(
            registry_url,
            token.to_owned(),
            open_browser,
        ));
    }
    let host = hostname_label();
    NpmWebSession::login(registry_url, &host, open_browser)
        .map(|session| {
            session.with_warning_sink(|message| {
                let _ = writeln!(io::stderr(), "verctl: warning: {message}");
            })
        })
        .with_context(|| format!("npm interactive web login for {registry_url}"))
}

fn hostname_label() -> String {
    env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "verctl".to_owned())
}

/// Print the approval URL to stderr and launch the system browser best-effort.
fn open_browser_url(purpose: &str, url: &str) {
    let mut stderr = io::stderr();
    let _ = writeln!(stderr, "verctl: approve {purpose} in your browser:");
    let _ = writeln!(stderr, "  {url}");
    let opener = if cfg!(target_os = "macos") {
        Some("open")
    } else if cfg!(target_os = "linux") {
        Some("xdg-open")
    } else {
        None
    };
    if let Some(bin) = opener {
        let _ = Command::new(bin)
            .arg(url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

#[cfg(test)]
mod tests;
