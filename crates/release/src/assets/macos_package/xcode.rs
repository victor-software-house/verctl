//! Tier 3 (`xcode`) Xcode project generation, archive, and export.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{env, fs};

use anyhow::{Context, Result, ensure};
use verctl_core::config::MacosXcode;
use verctl_core::process;

use super::super::commands::Commands;
use super::super::expand;
use super::super::macos_signing::{MACOS_TEAM_ID, SIGN_TIMEOUT, path_str};
use super::xml::{render_export_options_plist, validate_team_id};

/// Environment variable naming the installed provisioning profile UUID.
pub(super) const MACOS_PROFILE_UUID: &str = "MACOS_PROFILE_UUID";

/// Resolves the project-generation command argv for `xcode` under `root`.
///
/// - `Some([])`: generation disabled (`None`).
/// - `Some(argv)`: custom command with placeholders expanded.
/// - `None`: defaults to `["xcodegen", "generate"]` when `project.yml` exists.
#[must_use]
pub(super) fn resolve_generate_cmd(
    xcode: &MacosXcode,
    root: &Path,
    ctx: &BTreeMap<&str, String>,
) -> Option<Vec<String>> {
    match &xcode.generate_cmd {
        Some(argv) if argv.is_empty() => None,
        Some(argv) => Some(expand(argv, ctx)),
        None => root
            .join("project.yml")
            .is_file()
            .then(|| process::argv(&["xcodegen", "generate"])),
    }
}

/// Builds the `xcodebuild archive` argv.
///
/// # Errors
///
/// Returns an error when any path is not valid UTF-8.
pub(super) fn archive_argv(
    xcode: &MacosXcode,
    project: &Path,
    archive_path: &Path,
    team_id: Option<&str>,
    profile_uuid: Option<&str>,
    ctx: &BTreeMap<&str, String>,
) -> Result<Vec<String>> {
    let mut args = process::argv(&[
        "xcodebuild",
        "archive",
        "-project",
        path_str(project, "xcode.project")?,
        "-scheme",
        &xcode.scheme,
        "-configuration",
        "Release",
        "-archivePath",
        path_str(archive_path, "xcarchive")?,
        "ARCHS=arm64",
        "ENABLE_HARDENED_RUNTIME=YES",
    ]);
    if let Some(team) = team_id {
        args.push(format!("{}={team}", xcode.team_setting));
    }
    if let Some(uuid) = profile_uuid {
        args.push(format!("{}={uuid}", xcode.profile_uuid_setting));
    }
    args.extend(expand(&xcode.archive_args, ctx));
    Ok(args)
}

/// Builds the `xcodebuild -exportArchive` argv.
///
/// # Errors
///
/// Returns an error when any path is not valid UTF-8.
pub(super) fn export_archive_argv(
    archive_path: &Path,
    export_options: &Path,
    export_dir: &Path,
) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "xcodebuild",
        "-exportArchive",
        "-archivePath",
        path_str(archive_path, "xcarchive")?,
        "-exportOptionsPlist",
        path_str(export_options, "ExportOptions.plist")?,
        "-exportPath",
        path_str(export_dir, "export directory")?,
    ]))
}

/// Runs optional project generation, `xcodebuild archive`, and
/// `xcodebuild -exportArchive`, returning `<work_dir>/export/<app_name>.app`.
///
/// # Errors
///
/// Returns an error when required signing environment variables are unset or
/// invalid, any command fails, or the exported `.app` bundle is missing.
pub(super) fn build_xcode(
    xcode: &MacosXcode,
    root: &Path,
    work_dir: &Path,
    ctx: &BTreeMap<&str, String>,
    commands: &Commands,
) -> Result<PathBuf> {
    if let Some(gen_cmd) = resolve_generate_cmd(xcode, root, ctx) {
        commands
            .inherit_in(&gen_cmd, root, SIGN_TIMEOUT)
            .context("xcode generate_cmd")?;
    }

    let project = root.join(&xcode.project);
    ensure!(
        project.exists(),
        "macos.xcode.project: {} does not exist",
        project.display()
    );

    let team_id = env::var(MACOS_TEAM_ID)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let profile_uuid = env::var(MACOS_PROFILE_UUID)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());

    let export_options = if let Some(rel) = &xcode.export_options {
        let path = root.join(rel);
        ensure!(
            path.is_file(),
            "macos.xcode.export_options: {} is not a file",
            path.display()
        );
        path
    } else {
        let team = team_id.as_deref().with_context(|| {
            format!(
                "{MACOS_TEAM_ID} is unset or empty: required to generate ExportOptions.plist when macos.xcode.export_options is omitted"
            )
        })?;
        let uuid = profile_uuid.as_deref().with_context(|| {
            format!(
                "{MACOS_PROFILE_UUID} is unset or empty: required to generate ExportOptions.plist when macos.xcode.export_options is omitted"
            )
        })?;
        let plist = render_export_options_plist(
            team,
            &xcode.bundle_id,
            uuid,
            &xcode.extra_profiles,
            xcode.icloud_environment,
        )?;
        let generated = work_dir.join("ExportOptions.plist");
        fs::write(&generated, plist).with_context(|| format!("write {}", generated.display()))?;
        generated
    };

    if let Some(team) = team_id.as_deref() {
        validate_team_id(team)?;
    }

    let app_name = xcode.resolved_app_name();
    let archive_path = work_dir.join(format!("{app_name}.xcarchive"));
    let export_dir = work_dir.join("export");
    fs::create_dir_all(&export_dir).with_context(|| format!("create {}", export_dir.display()))?;

    let archive = archive_argv(
        xcode,
        &project,
        &archive_path,
        team_id.as_deref(),
        profile_uuid.as_deref(),
        ctx,
    )?;
    commands
        .inherit_in(&archive, root, commands.build_timeout())
        .context("xcodebuild archive")?;

    let export = export_archive_argv(&archive_path, &export_options, &export_dir)?;
    commands
        .inherit_in(&export, root, commands.build_timeout())
        .context("xcodebuild -exportArchive")?;

    let app = export_dir.join(format!("{app_name}.app"));
    ensure!(
        app.is_dir(),
        "xcodebuild -exportArchive did not produce {}",
        app.display()
    );
    Ok(app)
}
