//! GitHub Actions step-output writers for package and vendored asset matrices.

use std::path::Path;

use anyhow::{Context, Result};
use ctl_core::formatdoc;
use serde::Serialize;
use verctl_core::config::{Attest, MacosSigning};
use verctl_github as github;

use super::AssetsPlan;

/// The matrix GitHub sees: the job name, machine labels, and macOS signing
/// mode, nothing else. `os`, `arch`, and `triple` stay on this side of the
/// boundary.
#[derive(Serialize)]
pub(super) struct GithubRow {
    pub(super) id: String,
    pub(super) labels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) macos_signing: Option<MacosSigning>,
}

#[derive(Serialize)]
struct GithubMatrix {
    include: Vec<GithubRow>,
}

pub(super) struct MatrixOutput<'a> {
    pub(super) has_assets: bool,
    pub(super) tag: &'a str,
    pub(super) include: Vec<GithubRow>,
    pub(super) extra: &'a str,
}

/// Appends `has_assets`, `tag`, the GitHub-facing matrix, `version`,
/// `packslip`, `packslip-attest`, and `assets-attest` to the step output file
/// `path`. `packslip` is the manifest path, empty when none is set.
/// `packslip-attest` is `true`, `link`, or `false`, and empty when the config
/// sets no `packslip`, so a workflow signs only when it is not empty.
/// `assets-attest` is the effective attestation mode (`packslip.attest` or
/// standalone `assets.attest`), empty when neither is set.
///
/// # Errors
///
/// Returns an error when the matrix cannot be encoded as JSON, or when the
/// file at `path` cannot be opened or written.
pub fn write_github_output(plan: &AssetsPlan, path: &Path) -> Result<()> {
    let include: Vec<GithubRow> = plan
        .matrix
        .include
        .iter()
        .filter(|row| !plan.is_external(&row.id))
        .map(|row| GithubRow {
            id: row.id.clone(),
            labels: row.labels.clone(),
            macos_signing: Some(plan.macos_signing_of(&row.id)),
        })
        .collect();
    let has_assets = !include.is_empty();
    let manifest = plan
        .packslip
        .as_ref()
        .and_then(|packslip| packslip.manifest.as_deref())
        .unwrap_or_default();
    let packslip_attest = plan
        .packslip
        .as_ref()
        .map_or("", |packslip| packslip.attest.as_str());
    let assets_attest = plan.attest_mode().map_or("", Attest::as_str);
    let extra = formatdoc! {"
        version={version}
        packslip={manifest}
        packslip-attest={packslip_attest}
        assets-attest={assets_attest}
    ", version = plan.version};
    write_matrix_output(
        path,
        MatrixOutput {
            has_assets,
            tag: &plan.tag,
            include,
            extra: &extra,
        },
    )
}

/// One writer for both kinds of set, so a workflow reads `has_assets`, `tag`,
/// and `matrix` the same way from either.
pub(super) fn write_matrix_output(path: &Path, output: MatrixOutput<'_>) -> Result<()> {
    let MatrixOutput {
        has_assets,
        tag,
        include,
        extra,
    } = output;
    let encoded = serde_json::to_string(&GithubMatrix { include }).context("encode matrix")?;
    let body = formatdoc! {"
        has_assets={has_assets}
        tag={tag}
        matrix={encoded}
    "};
    github::write_output(path, &format!("{body}{extra}"))
}
