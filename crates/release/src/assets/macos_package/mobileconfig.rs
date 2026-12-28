//! `.mobileconfig` configuration profile rendering and CMS signing.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use verctl_core::{
    config::{MacosMobileconfig, MobileconfigMode},
    process,
};

use super::xml::{
    extract_team_identifier_from_codesign, plist_buddy_key_path,
    render_servicemanagement_mobileconfig,
};
use crate::assets::macos_signing::{SIGN_TIMEOUT, codesign_display_argv, path_str};

/// Builds the `plutil -lint` argv for validating a plist file.
///
/// # Errors
///
/// Returns an error when `plist` is not valid UTF-8.
pub(super) fn plutil_lint_argv(plist: &Path) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "plutil",
        "-lint",
        path_str(plist, "mobileconfig plist")?,
    ]))
}

/// Builds the `security cms -S` argv for signing a `.mobileconfig` profile.
///
/// # Errors
///
/// Returns an error when either path is not valid UTF-8.
pub(super) fn cms_sign_argv(identity: &str, input: &Path, output: &Path) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "security",
        "cms",
        "-S",
        "-N",
        identity,
        "-i",
        path_str(input, "unsigned mobileconfig")?,
        "-o",
        path_str(output, "signed mobileconfig")?,
    ]))
}

/// Reads the verified 10-character `TeamIdentifier` from the signed `.app`,
/// renders the configured `.mobileconfig` plist, validates it with `plutil
/// -lint`, and CMS-signs it with `security cms -S -N <app_identity>`.
///
/// # Errors
///
/// Returns an error when the signed `.app` lacks a valid `TeamIdentifier`, the
/// template file is missing, `PlistBuddy` / `plutil` / `security` fails, or
/// the rendered plist is invalid.
pub(super) fn build_and_sign(
    mc: &MacosMobileconfig,
    app: &Path,
    app_name: &str,
    bundle_id: &str,
    app_identity: &str,
    root: &Path,
    work_dir: &Path,
) -> Result<PathBuf> {
    let display = codesign_display_argv(app)?;
    let output = process::run_captured(&display, &[], SIGN_TIMEOUT)
        .with_context(|| format!("inspect TeamIdentifier on {}", app.display()))?;
    let team_id = extract_team_identifier_from_codesign(&output.stdout, &output.stderr)?;

    let unsigned = work_dir.join("unsigned.mobileconfig");
    let mode = mc
        .mode()
        .context("invalid macos.mobileconfig configuration")?;
    match mode {
        MobileconfigMode::Template {
            template,
            team_key_path,
        } => {
            let src = root.join(template);
            ensure!(
                src.is_file(),
                "macos.mobileconfig.template: {} is not a file",
                src.display()
            );
            fs::copy(&src, &unsigned)
                .with_context(|| format!("copy {} to {}", src.display(), unsigned.display()))?;
            let key_path = plist_buddy_key_path(team_key_path)?;
            let cmd = format!("Set {key_path} {team_id}");
            let patch = process::argv(&[
                "/usr/libexec/PlistBuddy",
                "-c",
                &cmd,
                path_str(&unsigned, "unsigned mobileconfig")?,
            ]);
            process::run_inherit(&patch, SIGN_TIMEOUT)
                .with_context(|| format!("PlistBuddy patch {key_path}"))?;
        }
        MobileconfigMode::ServiceManagement { display_name } => {
            let uuid_cmd = process::argv(&["uuidgen"]);
            let profile_uuid = process::run_limited(&uuid_cmd, &[], SIGN_TIMEOUT)
                .context("uuidgen profile UUID")?
                .trim()
                .to_owned();
            let payload_uuid = process::run_limited(&uuid_cmd, &[], SIGN_TIMEOUT)
                .context("uuidgen payload UUID")?
                .trim()
                .to_owned();
            let xml = render_servicemanagement_mobileconfig(
                app_name,
                bundle_id,
                &team_id,
                display_name,
                &profile_uuid,
                &payload_uuid,
            )?;
            fs::write(&unsigned, xml).with_context(|| format!("write {}", unsigned.display()))?;
        }
    }

    let lint = plutil_lint_argv(&unsigned)?;
    process::run_inherit(&lint, SIGN_TIMEOUT).context("plutil -lint mobileconfig")?;

    let signed = work_dir.join(mc.resolved_name(app_name));
    let sign = cms_sign_argv(app_identity, &unsigned, &signed)?;
    process::run_inherit(&sign, SIGN_TIMEOUT).context("security cms -S mobileconfig")?;
    Ok(signed)
}
