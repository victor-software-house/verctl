//! `.pkg` installer assembly, single-ticket notarization, and stapling.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use verctl_core::config::MacosPkg;
use verctl_core::process;

use super::super::commands::Commands;
use super::super::macos_signing::{
    NOTARY_TIMEOUT, NotaryCredentials, SIGN_TIMEOUT, ditto_zip_argv, notarize_archive_file,
    path_str,
};
use super::bundle::{copy_with_mode, create_dir_0755};
use super::xml::render_distribution_xml;

/// Outputs written by [`build_and_notarize_pkg`] or [`notarize_app_only`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PackagedOutputs {
    /// Path to the notarized and stapled `.pkg`, if built.
    pub(super) pkg: Option<PathBuf>,
    /// Path to the zipped stapled `.app.zip`, if built.
    pub(super) app_zip: Option<PathBuf>,
}

/// Builds the `pkgbuild --analyze` argv.
///
/// # Errors
///
/// Returns an error when any path is not valid UTF-8.
pub(super) fn pkgbuild_analyze_argv(
    payload_root: &Path,
    component_plist: &Path,
) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "pkgbuild",
        "--analyze",
        "--root",
        path_str(payload_root, "payload root")?,
        path_str(component_plist, "component plist")?,
    ]))
}

/// Builds the `pkgbuild` component package argv.
///
/// # Errors
///
/// Returns an error when any path is not valid UTF-8.
pub(super) fn pkgbuild_argv(
    pkg: &MacosPkg,
    payload_root: &Path,
    component_plist: &Path,
    version: &str,
    scripts_dir: Option<&Path>,
    component_pkg: &Path,
) -> Result<Vec<String>> {
    let mut args = process::argv(&[
        "pkgbuild",
        "--root",
        path_str(payload_root, "payload root")?,
        "--component-plist",
        path_str(component_plist, "component plist")?,
        "--identifier",
        &pkg.identifier,
        "--version",
        version,
        "--ownership",
        "recommended",
    ]);
    if let Some(scripts) = scripts_dir {
        args.push("--scripts".to_owned());
        args.push(path_str(scripts, "scripts_dir")?.to_owned());
    }
    args.push(path_str(component_pkg, "component pkg")?.to_owned());
    Ok(args)
}

/// Builds the `productbuild` signed installer package argv.
///
/// # Errors
///
/// Returns an error when any path is not valid UTF-8.
pub(super) fn productbuild_argv(
    pkg: &MacosPkg,
    distribution_xml: &Path,
    package_path: &Path,
    resources_dir: Option<&Path>,
    output_pkg: &Path,
) -> Result<Vec<String>> {
    let mut args = process::argv(&[
        "productbuild",
        "--distribution",
        path_str(distribution_xml, "Distribution XML")?,
        "--package-path",
        path_str(package_path, "package path")?,
        "--sign",
        &pkg.installer_identity,
        "--timestamp",
    ]);
    if let Some(resources) = resources_dir {
        args.push("--resources".to_owned());
        args.push(path_str(resources, "resources_dir")?.to_owned());
    }
    args.push(path_str(output_pkg, "output pkg")?.to_owned());
    Ok(args)
}

/// Builds the `xcrun stapler staple` argv.
///
/// # Errors
///
/// Returns an error when `target` is not valid UTF-8.
pub(super) fn stapler_staple_argv(target: &Path) -> Result<Vec<String>> {
    Ok(process::argv(&[
        "xcrun",
        "stapler",
        "staple",
        path_str(target, "staple target")?,
    ]))
}

/// Assembles a non-relocatable `.pkg`, submits it once to Apple notarization,
/// staples both the `.pkg` and the `.app` from that single ticket, and
/// optionally creates `<app_name>.app.zip`.
///
/// # Errors
///
/// Returns an error when any configured file or directory is missing,
/// `pkgbuild`/`productbuild`/`notarytool`/`stapler`/`ditto` fails, or notary
/// credentials are unset.
pub(super) fn build_and_notarize_pkg(
    pkg: &MacosPkg,
    app: &Path,
    app_name: &str,
    version: &str,
    root: &Path,
    work_dir: &Path,
    commands: &Commands,
) -> Result<PackagedOutputs> {
    let creds = NotaryCredentials::from_env()?;
    let payload_root = work_dir.join("payload");
    let applications = payload_root.join("Applications");
    create_dir_0755(&applications)?;

    let staged_app = applications.join(format!("{app_name}.app"));
    let copy_app = process::argv(&[
        "ditto",
        path_str(app, "app bundle")?,
        path_str(&staged_app, "staged app bundle")?,
    ]);
    commands
        .inherit(&copy_app, SIGN_TIMEOUT)
        .context("ditto .app into pkg payload")?;

    for extra in &pkg.extra_payload {
        let src = root.join(&extra.src);
        ensure!(
            src.is_file(),
            "macos.pkg.extra_payload: {} is not a file",
            src.display()
        );
        let mode = u32::from_str_radix(&extra.mode, 8)
            .with_context(|| format!("parse octal mode {:?}", extra.mode))?;
        copy_with_mode(&src, &payload_root.join(&extra.dest), mode)?;
    }

    let component_plist = resolve_component_plist(pkg, root, &payload_root, work_dir, commands)?;

    let scripts_dir =
        resolve_optional_dir(pkg.scripts_dir.as_deref(), root, "macos.pkg.scripts_dir")?;
    let resources_dir = resolve_optional_dir(
        pkg.resources_dir.as_deref(),
        root,
        "macos.pkg.resources_dir",
    )?;

    let component_pkg_name = format!("{app_name}-component.pkg");
    let component_pkg = work_dir.join(&component_pkg_name);
    let build_component = pkgbuild_argv(
        pkg,
        &payload_root,
        &component_plist,
        version,
        scripts_dir.as_deref(),
        &component_pkg,
    )?;
    commands
        .inherit(&build_component, SIGN_TIMEOUT)
        .context("pkgbuild")?;

    let distribution_xml =
        resolve_distribution_xml(pkg, app_name, &component_pkg_name, root, work_dir)?;

    let output_pkg = work_dir.join(pkg.resolved_pkg_name(app_name));
    let build_product = productbuild_argv(
        pkg,
        &distribution_xml,
        work_dir,
        resources_dir.as_deref(),
        &output_pkg,
    )?;
    commands
        .inherit(&build_product, SIGN_TIMEOUT)
        .context("productbuild")?;

    notarize_archive_file(&output_pkg, &creds, commands)?;

    let staple_pkg = stapler_staple_argv(&output_pkg)?;
    commands
        .inherit(&staple_pkg, NOTARY_TIMEOUT)
        .context("staple .pkg")?;
    let staple_app = stapler_staple_argv(app)?;
    commands
        .inherit(&staple_app, NOTARY_TIMEOUT)
        .context("staple .app")?;

    let app_zip = if pkg.app_zip {
        let zip_path = work_dir.join(format!("{app_name}.app.zip"));
        let ditto = ditto_zip_argv(app, &zip_path)?;
        commands
            .inherit(&ditto, SIGN_TIMEOUT)
            .context("ditto stapled .app.zip")?;
        Some(zip_path)
    } else {
        None
    };

    Ok(PackagedOutputs {
        pkg: Some(output_pkg),
        app_zip,
    })
}

/// Notarizes a standalone `.app` (when `macos.pkg` is omitted), staples the
/// `.app`, and writes `<app_name>.app.zip`.
///
/// # Errors
///
/// Returns an error when notary credentials are unset or `ditto`/`notarytool`/
/// `stapler` fails.
pub(super) fn notarize_app_only(
    app: &Path,
    app_name: &str,
    work_dir: &Path,
    commands: &Commands,
) -> Result<PackagedOutputs> {
    let creds = NotaryCredentials::from_env()?;
    let submit_zip = work_dir.join(format!("{app_name}-submit.app.zip"));
    let pre_ditto = ditto_zip_argv(app, &submit_zip)?;
    commands
        .inherit(&pre_ditto, SIGN_TIMEOUT)
        .context("ditto .app for notarization")?;

    notarize_archive_file(&submit_zip, &creds, commands)?;

    let staple_app = stapler_staple_argv(app)?;
    commands
        .inherit(&staple_app, NOTARY_TIMEOUT)
        .context("staple .app")?;

    let final_zip = work_dir.join(format!("{app_name}.app.zip"));
    let post_ditto = ditto_zip_argv(app, &final_zip)?;
    commands
        .inherit(&post_ditto, SIGN_TIMEOUT)
        .context("ditto stapled .app.zip")?;

    Ok(PackagedOutputs {
        pkg: None,
        app_zip: Some(final_zip),
    })
}

fn resolve_component_plist(
    pkg: &MacosPkg,
    root: &Path,
    payload_root: &Path,
    work_dir: &Path,
    commands: &Commands,
) -> Result<PathBuf> {
    if let Some(rel) = &pkg.component_plist {
        let path = root.join(rel);
        ensure!(
            path.is_file(),
            "macos.pkg.component_plist: {} is not a file",
            path.display()
        );
        return Ok(path);
    }
    let generated = work_dir.join("component.plist");
    let analyze = pkgbuild_analyze_argv(payload_root, &generated)?;
    commands
        .inherit(&analyze, SIGN_TIMEOUT)
        .context("pkgbuild --analyze")?;
    let set_non_relocatable = process::argv(&[
        "/usr/libexec/PlistBuddy",
        "-c",
        "Set :0:BundleIsRelocatable false",
        path_str(&generated, "component plist")?,
    ]);
    commands
        .inherit(&set_non_relocatable, SIGN_TIMEOUT)
        .context("PlistBuddy set BundleIsRelocatable=false")?;
    Ok(generated)
}

fn resolve_distribution_xml(
    pkg: &MacosPkg,
    app_name: &str,
    component_pkg_name: &str,
    root: &Path,
    work_dir: &Path,
) -> Result<PathBuf> {
    if let Some(rel) = &pkg.distribution_xml {
        let path = root.join(rel);
        ensure!(
            path.is_file(),
            "macos.pkg.distribution_xml: {} is not a file",
            path.display()
        );
        return Ok(path);
    }
    let generated = work_dir.join("Distribution.xml");
    let xml = render_distribution_xml(app_name, &pkg.identifier, component_pkg_name, &pkg.min_os);
    fs::write(&generated, xml).with_context(|| format!("write {}", generated.display()))?;
    Ok(generated)
}

fn resolve_optional_dir(rel: Option<&Path>, root: &Path, key: &str) -> Result<Option<PathBuf>> {
    let Some(rel) = rel else {
        return Ok(None);
    };
    let dir = root.join(rel);
    ensure!(dir.is_dir(), "{key}: {} is not a directory", dir.display());
    Ok(Some(dir))
}
