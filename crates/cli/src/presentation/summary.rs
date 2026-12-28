//! GitHub Actions step summary rendering for `verctl release`, driven
//! declaratively by `crates/core/templates/step-summary.md.jinja`.

use std::{env, fs::OpenOptions, io::Write as _, path::Path};

use anyhow::{Context, Result};
use verctl::{
    changelog::{
        StepSummaryInput, StepSummaryOutcome, StepSummaryPackage, StepSummaryPrereq,
        render_step_summary,
    },
    publish::{self, Outcome},
};

/// Append the Markdown job summary for `run` to `$GITHUB_STEP_SUMMARY` when
/// set.
pub(crate) fn write_release_summary(run: &publish::Run) -> Result<()> {
    let Some((path, body)) = env::var_os("GITHUB_STEP_SUMMARY")
        .filter(|value| !value.is_empty())
        .map(|path| release_summary_markdown(run).map(|body| body.map(|text| (path, text))))
        .transpose()?
        .flatten()
    else {
        return Ok(());
    };
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .with_context(|| format!("open GITHUB_STEP_SUMMARY {}", Path::new(&path).display()))?;
    file.write_all(body.as_bytes())
        .context("write GITHUB_STEP_SUMMARY")
}

/// Markdown summary for GitHub Actions job summary pages, or `None` when
/// nothing was staged or released.
fn release_summary_markdown(run: &publish::Run) -> Result<Option<String>> {
    let outcome = match run.outcome {
        Outcome::NothingToRelease => return Ok(None),
        Outcome::AwaitingBootstrap => StepSummaryOutcome::AwaitingBootstrap,
        Outcome::DeferredToOidc => StepSummaryOutcome::DeferredToOidc,
        Outcome::Released => {
            if run.published.packages.is_empty() && run.published.releases.is_empty() {
                return Ok(None);
            }
            StepSummaryOutcome::Released
        }
    };
    let published_prereqs: Vec<StepSummaryPrereq> = run
        .published
        .packages
        .iter()
        .filter(|row| row.note.is_none())
        .map(|row| {
            StepSummaryPrereq::builder()
                .name(row.name.as_str())
                .version(row.version.as_str())
                .build()
        })
        .collect();
    let packages: Vec<StepSummaryPackage> = run
        .published
        .packages
        .iter()
        .map(|row| {
            StepSummaryPackage::builder()
                .name(row.name.as_str())
                .version(row.version.as_str())
                .via(row.via.as_str())
                .note(row.note.as_deref().unwrap_or_default())
                .build()
        })
        .collect();
    let rendered = render_step_summary(&StepSummaryInput {
        outcome,
        releases: &run.published.releases,
        published_prereqs: &published_prereqs,
        awaiting_bootstrap: &run.awaiting_bootstrap,
        packages: &packages,
    })?;
    Ok(Some(rendered))
}
