//! GitHub Actions step summary rendering for `verctl release`.

use std::env;
use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::Path;

use anyhow::{Context, Result};
use ctl_core::formatdoc;
use verctl::publish;

/// Append the Markdown job summary for `run` to `$GITHUB_STEP_SUMMARY` when
/// set.
pub(crate) fn write_release_summary(run: &publish::Run) -> Result<()> {
    let Some(path) = env::var_os("GITHUB_STEP_SUMMARY").filter(|value| !value.is_empty()) else {
        return Ok(());
    };
    let Some(body) = release_summary_markdown(run) else {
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
fn release_summary_markdown(run: &publish::Run) -> Option<String> {
    match run.outcome {
        publish::Outcome::NothingToRelease => None,
        publish::Outcome::AwaitingBootstrap => {
            let mut drafts = String::new();
            for url in &run.published.releases {
                let _ = writeln!(drafts, "- Draft Release: {url}");
            }
            let published_prereqs: Vec<&publish::Row> = run
                .published
                .packages
                .iter()
                .filter(|row| row.note.as_deref() != Some("already"))
                .collect();
            let mut rows = String::new();
            for package in &published_prereqs {
                let _ = writeln!(
                    rows,
                    "| `{}` | published `{}` via OIDC |",
                    package.name, package.version
                );
            }
            for name in &run.awaiting_bootstrap {
                let _ = writeln!(rows, "| `{name}` | missing from crates.io |");
            }
            let lead = if published_prereqs.is_empty() {
                "Mutable draft Release staged at HEAD with all built assets; no crates published and no tag created."
            } else {
                "Mutable draft Release staged at HEAD with all built assets and eligible existing crates published via OIDC; no tag created."
            };
            Some(formatdoc! {"
                ### Release staged — awaiting first-publish bootstrap

                {lead}

                {drafts}
                | Crate | Status |
                |:--|:--|
                {rows}
                Run locally on the default branch to create the missing crates, register OIDC trusted publishing, and publish the staged draft:

                ```sh
                verctl release bootstrap
                ```
            "})
        }
        publish::Outcome::DeferredToOidc => {
            let mut drafts = String::new();
            for url in &run.published.releases {
                let _ = writeln!(drafts, "- Draft Release: {url}");
            }
            Some(formatdoc! {"
                ### Release deferred to OIDC CI

                Existing `trustpub_only` crates were left for OIDC trusted publishing, and the draft Release stays unpublished.

                {drafts}
                Rerun the release workflow in CI to publish the remaining crates and finalize the tag.
            "})
        }
        publish::Outcome::Released => {
            if run.published.packages.is_empty() && run.published.releases.is_empty() {
                return None;
            }
            let count = run.published.packages.len();
            let mut rows = String::new();
            for package in &run.published.packages {
                let note = package.note.as_deref().unwrap_or("");
                let _ = writeln!(
                    rows,
                    "| `{}` | `{}` | {} | {} |",
                    package.name, package.version, package.via, note
                );
            }
            let mut releases = String::new();
            for url in &run.published.releases {
                let _ = writeln!(releases, "- Release: {url}");
            }
            Some(formatdoc! {"
                <details>
                <summary>verctl published {count} package(s)</summary>

                | Package | Version | Via | Note |
                |:--|:--|:--|:--|
                {rows}
                {releases}
                </details>
            "})
        }
    }
}
