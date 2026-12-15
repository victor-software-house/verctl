//! Declarative Tier 2 (`bundle`) and Tier 3 (`xcode`) macOS packaging runner.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use verctl_core::config::{MacosAppSource, MacosPackage};

use super::{AssetsPlan, MatrixTarget, RawStaged, expand_one, macos_signing, staging, target_ctx};

mod bundle;
mod mobileconfig;
mod pkg;
mod verify;
mod xcode;
mod xml;

/// The signed `.app` that the bundle or Xcode step produced.
struct BuiltApp<'a> {
    path: &'a Path,
    name: &'a str,
    bundle_id: &'a str,
}

/// Builds, signs, notarizes, verifies, and stages all outputs for a target
/// declaring `assets.<id>.macos`.
///
/// # Errors
///
/// Returns an error when any custom build step, bundle/Xcode build, installer
/// packaging, notarization, `.mobileconfig` signing, verification assertion,
/// or staging step fails. No file is staged into `root` if verification fails.
pub(super) fn build_and_verify(
    plan: &AssetsPlan,
    target: &MatrixTarget,
    macos: &MacosPackage,
    outputs: &[RawStaged],
    root: &Path,
) -> Result<Vec<PathBuf>> {
    let ctx = target_ctx(plan, target);
    if plan.has_custom_recipe(&target.id) {
        staging::run_recipe(plan, target, root, &ctx)?;
    }

    let work_dir = root.join(format!(".verctl-macos-{}", target.id));
    if work_dir.exists() {
        fs::remove_dir_all(&work_dir)
            .with_context(|| format!("remove stale {}", work_dir.display()))?;
    }
    fs::create_dir_all(&work_dir).with_context(|| format!("create {}", work_dir.display()))?;

    let result = run_pipeline(plan, target, macos, outputs, root, &work_dir, &ctx);
    let cleanup =
        fs::remove_dir_all(&work_dir).with_context(|| format!("remove {}", work_dir.display()));
    let staged = result?;
    cleanup?;
    Ok(staged)
}

fn run_pipeline(
    plan: &AssetsPlan,
    target: &MatrixTarget,
    macos: &MacosPackage,
    outputs: &[RawStaged],
    root: &Path,
    work_dir: &Path,
    ctx: &BTreeMap<&str, String>,
) -> Result<Vec<PathBuf>> {
    let commands = plan.commands_of(&target.id)?;
    let source = macos
        .source()
        .context("assets.<id>.macos requires either `bundle` or `xcode`")?;
    let (app, app_name, bundle_id) = match source {
        MacosAppSource::Bundle(spec) => {
            let app = bundle::build_bundle(spec, root, work_dir, ctx, commands)?;
            (app, spec.app_name.as_str(), spec.bundle_id.as_str())
        }
        MacosAppSource::Xcode(spec) => {
            let app = xcode::build_xcode(spec, root, work_dir, ctx, commands)?;
            (app, spec.resolved_app_name(), spec.bundle_id.as_str())
        }
    };

    let packaged = if let Some(pkg_spec) = &macos.pkg {
        pkg::build_and_notarize_pkg(
            pkg_spec,
            &app,
            app_name,
            &plan.version,
            root,
            work_dir,
            commands,
        )?
    } else {
        pkg::notarize_app_only(&app, app_name, work_dir, commands)?
    };

    let mobileconfig_path = if let Some(mc_spec) = &macos.mobileconfig {
        let built = BuiltApp {
            path: &app,
            name: app_name,
            bundle_id,
        };
        Some(mobileconfig::build_and_sign(
            mc_spec,
            &built,
            macos.app_identity(),
            root,
            work_dir,
            commands,
        )?)
    } else {
        None
    };

    let mut produced: BTreeMap<String, PathBuf> = BTreeMap::new();
    if let Some(pkg_path) = &packaged.pkg
        && let Some(name) = pkg_path.file_name().and_then(|part| part.to_str())
    {
        produced.insert(name.to_owned(), pkg_path.clone());
    }
    if let Some(zip_path) = &packaged.app_zip
        && let Some(name) = zip_path.file_name().and_then(|part| part.to_str())
    {
        produced.insert(name.to_owned(), zip_path.clone());
    }
    if let Some(mc_path) = &mobileconfig_path
        && let Some(name) = mc_path.file_name().and_then(|part| part.to_str())
    {
        produced.insert(name.to_owned(), mc_path.clone());
    }

    let sign_override = plan.sign_override_of(&target.id);
    let mut to_stage = Vec::with_capacity(outputs.len());
    for entry in outputs {
        let src = produced
            .get(&entry.asset)
            .cloned()
            .unwrap_or_else(|| root.join(expand_one(&entry.file, ctx)));
        macos_signing::sign_and_verify_raw(&src, sign_override, ctx, commands)?;
        to_stage.push((src, root.join(&entry.asset), entry.key.as_str()));
    }

    if let Some(verify_spec) = &macos.verify {
        verify::run_verify(verify_spec, &app, packaged.pkg.as_deref(), commands)?;
    }

    let mut staged = Vec::with_capacity(to_stage.len());
    for (src, dest, key) in to_stage {
        staging::stage_raw(root, &src, &dest, key)?;
        staged.push(dest);
    }
    Ok(staged)
}

#[cfg(test)]
mod tests;
