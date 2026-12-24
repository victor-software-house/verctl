//! Tier 2 (`bundle`) macOS `.app` bundle assembly and signing.

use std::collections::BTreeMap;
#[cfg(unix)]
use std::fs::Permissions;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::{env, fs};

use anyhow::{Context, Result, ensure};
use verctl_core::asset_rules::expand_one;
use verctl_core::config::MacosBundle;
use verctl_core::process;

use super::super::macos_signing::{SIGN_TIMEOUT, path_str};

/// Environment variable pointing to an installed `.provisionprofile` file.
pub(super) const MACOS_PROFILE_PATH: &str = "MACOS_PROFILE_PATH";

/// Builds the `lipo -archs` argv used to confirm the binary targets `arm64`.
///
/// # Errors
///
/// Returns an error when `binary` is not valid UTF-8.
pub(super) fn lipo_archs_argv(binary: &Path) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "lipo",
        "-archs",
        path_str(binary, "binary")?,
    ]))
}

/// Verifies `lipo -archs` output contains `arm64` and rejects x86-only builds.
///
/// # Errors
///
/// Returns an error naming the detected architectures when `arm64` is absent.
pub(super) fn check_arm64_archs(archs_output: &str, binary: &Path) -> Result<()> {
    let archs: Vec<&str> = archs_output.split_whitespace().collect();
    ensure!(
        archs.contains(&"arm64"),
        "macos.bundle.binary {} targets {:?}; expected arm64",
        binary.display(),
        archs
    );
    Ok(())
}

/// Builds the `xcrun actool` argv for compiling `icon_catalog` into
/// `resources`.
///
/// # Errors
///
/// Returns an error when any path is not valid UTF-8.
pub(super) fn actool_argv(
    bundle: &MacosBundle,
    catalog: &Path,
    resources: &Path,
    partial_plist: &Path,
) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "xcrun",
        "actool",
        "--compile",
        path_str(resources, "Resources")?,
        "--app-icon",
        &bundle.icon_name,
        "--platform",
        "macosx",
        "--minimum-deployment-target",
        &bundle.deployment_target,
        "--output-partial-info-plist",
        path_str(partial_plist, "partial Info.plist")?,
        path_str(catalog, "icon_catalog")?,
    ]))
}

/// Builds the `codesign` argv for signing a Tier 2 binary or `.app` bundle.
///
/// # Errors
///
/// Returns an error when any path is not valid UTF-8.
pub(super) fn codesign_argv(
    target: &Path,
    identity: &str,
    entitlements: Option<&Path>,
) -> Result<Vec<String>> {
    let mut args = vec![
        "codesign".to_owned(),
        "--force".to_owned(),
        "--options".to_owned(),
        "runtime".to_owned(),
        "--timestamp".to_owned(),
        "--sign".to_owned(),
        identity.to_owned(),
    ];
    if let Some(ent) = entitlements {
        args.push("--entitlements".to_owned());
        args.push(path_str(ent, "entitlements")?.to_owned());
    }
    args.push(path_str(target, "bundle target")?.to_owned());
    Ok(args)
}

/// Assembles `<work_dir>/<app_name>.app` with world-readable (`0755`/`0644`)
/// permissions matching `umask 022` and signs both executable and bundle.
///
/// # Errors
///
/// Returns an error when the binary is missing or not `arm64`, any declared
/// file is missing, or `actool` / `codesign` fails.
pub(super) fn build_bundle(
    bundle: &MacosBundle,
    root: &Path,
    work_dir: &Path,
    ctx: &BTreeMap<&str, String>,
) -> Result<PathBuf> {
    let binary_rel = expand_one(&bundle.binary, ctx);
    let binary = root.join(&binary_rel);
    ensure!(
        binary.is_file(),
        "macos.bundle.binary: {} is missing after build",
        binary.display()
    );
    let lipo = lipo_archs_argv(&binary)?;
    let archs = process::run_limited(&lipo, &[], SIGN_TIMEOUT)
        .with_context(|| format!("lipo -archs {}", binary.display()))?;
    check_arm64_archs(&archs, &binary)?;

    let app = work_dir.join(format!("{}.app", bundle.app_name));
    let contents = app.join("Contents");
    let macos_dir = contents.join("MacOS");
    let resources_dir = contents.join("Resources");
    create_dir_0755(&macos_dir)?;
    create_dir_0755(&resources_dir)?;

    let binary_name = binary
        .file_name()
        .context("macos.bundle.binary has no file name")?;
    let dest_binary = macos_dir.join(binary_name);
    copy_with_mode(&binary, &dest_binary, 0o755)?;

    let plist_src = root.join(&bundle.info_plist);
    ensure!(
        plist_src.is_file(),
        "macos.bundle.info_plist: {} is not a file",
        plist_src.display()
    );
    copy_with_mode(&plist_src, &contents.join("Info.plist"), 0o644)?;

    if let Some(catalog_rel) = &bundle.icon_catalog {
        let catalog = root.join(catalog_rel);
        ensure!(
            catalog.exists(),
            "macos.bundle.icon_catalog: {} does not exist",
            catalog.display()
        );
        let partial = work_dir.join("assetcatalog_generated_info.plist");
        let argv = actool_argv(bundle, &catalog, &resources_dir, &partial)?;
        process::run_inherit(&argv, SIGN_TIMEOUT).context("xcrun actool")?;
    }

    embed_provisioning_profile(bundle, &contents)?;

    if !bundle.launch_agents.is_empty() {
        let agents_dir = contents.join("Library").join("LaunchAgents");
        create_dir_0755(&agents_dir)?;
        for agent_rel in &bundle.launch_agents {
            let src = root.join(agent_rel);
            ensure!(
                src.is_file(),
                "macos.bundle.launch_agents: {} is not a file",
                src.display()
            );
            let name = src.file_name().context("launch agent has no file name")?;
            copy_with_mode(&src, &agents_dir.join(name), 0o644)?;
        }
    }

    let entitlements = bundle.entitlements.as_ref().map(|rel| root.join(rel));
    if let Some(ent) = &entitlements {
        ensure!(
            ent.is_file(),
            "macos.bundle.entitlements: {} is not a file",
            ent.display()
        );
    }

    let sign_bin = codesign_argv(&dest_binary, &bundle.app_identity, entitlements.as_deref())?;
    process::run_inherit(&sign_bin, SIGN_TIMEOUT).context("codesign bundle binary")?;
    let sign_app = codesign_argv(&app, &bundle.app_identity, entitlements.as_deref())?;
    process::run_inherit(&sign_app, SIGN_TIMEOUT).context("codesign .app bundle")?;
    Ok(app)
}

fn embed_provisioning_profile(bundle: &MacosBundle, contents: &Path) -> Result<()> {
    if bundle.embed_profile == Some(false) {
        return Ok(());
    }
    let profile_path = env::var(MACOS_PROFILE_PATH)
        .ok()
        .filter(|v| !v.trim().is_empty());
    match (bundle.embed_profile, profile_path) {
        (Some(true), None) => {
            anyhow::bail!(
                "macos.bundle.embed_profile is true, but {MACOS_PROFILE_PATH} is unset or empty"
            );
        }
        (_, Some(path)) => {
            let src = PathBuf::from(path.trim());
            ensure!(
                src.is_file(),
                "{MACOS_PROFILE_PATH} ({}) is not a file",
                src.display()
            );
            copy_with_mode(&src, &contents.join("embedded.provisionprofile"), 0o644)?;
        }
        (None | Some(false), None) => {}
    }
    Ok(())
}

pub(super) fn create_dir_0755(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    #[cfg(unix)]
    fs::set_permissions(dir, Permissions::from_mode(0o755))
        .with_context(|| format!("chmod 0755 {}", dir.display()))?;
    Ok(())
}

pub(super) fn copy_with_mode(src: &Path, dest: &Path, mode: u32) -> Result<()> {
    if let Some(parent) = dest.parent() {
        create_dir_0755(parent)?;
    }
    fs::copy(src, dest).with_context(|| format!("copy {} to {}", src.display(), dest.display()))?;
    #[cfg(unix)]
    fs::set_permissions(dest, Permissions::from_mode(mode))
        .with_context(|| format!("chmod {mode:o} {}", dest.display()))?;
    #[cfg(not(unix))]
    let _ = mode;
    Ok(())
}
