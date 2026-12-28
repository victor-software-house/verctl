//! Version PR body rendering and safe multi-stage Markdown truncation under
//! GitHub's 65,536-character pull request body limit.
//!
//! All Markdown structure lives declaratively in
//! `crates/core/templates/version-pr.md.jinja` and
//! `version-pr-plain.md.jinja` rendered through [`verctl_core::changelog`].
//! This module handles truncation budgets and parsing of the hidden promotion
//! marker.

use std::collections::BTreeSet;

use anyhow::Result;
use semver::Version;
use verctl_core::{
    changelog::{
        StructuredVersionPrInput, VersionPrBodyInput, VersionPrPackageRow,
        render_structured_version_pr_body, render_structured_version_pr_body_template,
        render_version_pr_body,
    },
    fragment::Bump,
};

use super::RenderedRelease;
use crate::prepare::PlanEntry;

/// The most characters GitHub accepts in a pull request body.
///
/// A longer body fails with "body is too long (maximum is 65536 characters)"
/// when the pull request is created or updated, as in the REST API's
/// `POST /repos/{owner}/{repo}/pulls`.
pub const PR_BODY_LIMIT: usize = 65_536;

/// Target character budget for multi-stage structured Version PR truncation,
/// leaving generous headroom below [`PR_BODY_LIMIT`].
const STRUCTURED_BODY_BUDGET: usize = 60_000;

/// Two newlines (`\n\n`) separating kept changelog text from the template's
/// truncation note.
const CUT_SEPARATOR_LEN: usize = 2;

/// Hidden HTML marker prefix emitted by `version-pr.md.jinja` for promotion
/// Version PRs.
const PROMOTE_MARKER_PREFIX: &str = "<!-- verctl:promote:";

/// Hidden HTML marker suffix closing [`PROMOTE_MARKER_PREFIX`].
const PROMOTE_MARKER_SUFFIX: &str = " -->";

/// The plain PR body rendered through `version-pr-plain.md.jinja` and safely
/// truncated under [`PR_BODY_LIMIT`].
///
/// # Errors
///
/// Returns an error when rendering the stock template fails.
pub fn pr_body(changelog: &str) -> Result<String> {
    pr_body_with_promoted(changelog, &[])
}

/// Like [`pr_body`], passing `promoted` package names to
/// `version-pr-plain.md.jinja` so `close_stale_pr_for` keeps an open promotion
/// Version PR alive across unrelated default-branch pushes.
///
/// # Errors
///
/// Returns an error when rendering the stock template fails.
pub fn pr_body_with_promoted(changelog: &str, promoted: &[String]) -> Result<String> {
    let names = normalized_promoted(promoted);
    let body = changelog.trim();
    let full = render_version_pr_body(&VersionPrBodyInput {
        changelog: body,
        truncated: false,
        promoted: &names,
    })?;
    if body.is_empty() || full.chars().count() <= PR_BODY_LIMIT {
        return Ok(full);
    }
    let shell_len = render_version_pr_body(&VersionPrBodyInput {
        changelog: "",
        truncated: true,
        promoted: &names,
    })?
    .chars()
    .count();
    let cut_budget = PR_BODY_LIMIT.saturating_sub(shell_len + CUT_SEPARATOR_LEN);
    let budget_end = body
        .char_indices()
        .nth(cut_budget)
        .map_or(body.len(), |(index, _)| index);
    let kept = body
        .get(..cut_point(body, budget_end))
        .unwrap_or(body)
        .trim_end();
    render_version_pr_body(&VersionPrBodyInput {
        changelog: kept,
        truncated: true,
        promoted: &names,
    })
}

/// Render a structured Version PR body via `version-pr.md.jinja` (or a custom
/// `template`), applying multi-stage truncation to stay within GitHub's
/// 65,536-character pull request body limit.
///
/// Stage 1 keeps the full package bump table, lifted breaking changes and
/// highlights, prerelease rollup counts, and per-package changelog previews.
/// Stage 2 drops the per-package previews while keeping the summary table and
/// callouts when Stage 1 exceeds 60,000 characters.
/// Stage 3 applies line- and fence-safe truncation if Stage 2 still exceeds
/// [`PR_BODY_LIMIT`].
///
/// # Errors
///
/// Returns an error when parsing or rendering the template fails.
pub fn structured_pr_body(
    rendered: &RenderedRelease,
    plan: &[PlanEntry],
    promoted: &[String],
    template: Option<&str>,
) -> Result<String> {
    let names = normalized_promoted(promoted);
    let rows = build_package_rows(plan, &rendered.breaking_packages);
    let prerelease_tag = plan.iter().find_map(|entry| {
        let ver = Version::parse(&entry.to).ok()?;
        let pre = ver.pre.as_str();
        (!pre.is_empty()).then(|| pre.split('.').next().unwrap_or(pre).to_owned())
    });
    let mode_banner_owned = if names.is_empty() {
        prerelease_tag.map(|tag| format!("Prerelease train active (`{tag}`)."))
    } else {
        Some("Promoting prerelease to stable.".to_owned())
    };
    let mode_banner = mode_banner_owned.as_deref();
    let stage_one = render_structured(
        template,
        &StructuredVersionPrInput {
            mode_banner,
            packages: &rows,
            breaking: &rendered.breaking,
            highlights: &rendered.highlights,
            rollup: rendered.rollup.as_ref(),
            sections: &rendered.sections,
            omit_details: false,
            truncated: false,
            promoted: &names,
        },
    )?;
    if stage_one.chars().count() <= STRUCTURED_BODY_BUDGET {
        return Ok(stage_one);
    }
    let stage_two = render_structured(
        template,
        &StructuredVersionPrInput {
            mode_banner,
            packages: &rows,
            breaking: &rendered.breaking,
            highlights: &rendered.highlights,
            rollup: rendered.rollup.as_ref(),
            sections: &rendered.sections,
            omit_details: true,
            truncated: true,
            promoted: &names,
        },
    )?;
    if stage_two.chars().count() <= PR_BODY_LIMIT {
        return Ok(stage_two);
    }
    pr_body_with_promoted(&stage_two, &names)
}

fn render_structured(
    template: Option<&str>,
    input: &StructuredVersionPrInput<'_>,
) -> Result<String> {
    template.map_or_else(
        || render_structured_version_pr_body(input),
        |custom| render_structured_version_pr_body_template(custom, input),
    )
}

fn build_package_rows(
    plan: &[PlanEntry],
    breaking_packages: &BTreeSet<String>,
) -> Vec<VersionPrPackageRow> {
    plan.iter()
        .map(|entry| {
            let from_pre = Version::parse(&entry.from).is_ok_and(|ver| !ver.pre.is_empty());
            let to_pre = Version::parse(&entry.to).is_ok_and(|ver| !ver.pre.is_empty());
            let bump = match entry.bump {
                Bump::None if from_pre && !to_pre => "promote",
                Bump::None if to_pre => "prerelease",
                Bump::None | Bump::Patch | Bump::Minor | Bump::Major => entry.bump.as_str(),
            };
            let status = match (from_pre, to_pre, breaking_packages.contains(&entry.name)) {
                (true, false, _) => "promoting",
                (_, true, _) => "prerelease",
                (_, false, true) => "breaking",
                (_, false, false) => "stable",
            };
            VersionPrPackageRow::builder()
                .name(entry.name.as_str())
                .from(entry.from.as_str())
                .to(entry.to.as_str())
                .bump(bump)
                .status(status)
                .build()
        })
        .collect()
}

fn normalized_promoted(promoted: &[String]) -> Vec<String> {
    let mut names: Vec<String> = promoted
        .iter()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// Extract package names listed in a `<!-- verctl:promote:... -->` marker
/// from a pull request body.
#[must_use]
pub fn promoted_packages_in_body(body: &str) -> Vec<String> {
    let Some((_, rest)) = body.rsplit_once(PROMOTE_MARKER_PREFIX) else {
        return Vec::new();
    };
    let Some((list, _)) = rest.split_once(PROMOTE_MARKER_SUFFIX) else {
        return Vec::new();
    };
    list.split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The byte offset at which to cut `body` so that what stays is whole lines
/// ending at or before `budget_end`, or `0` when no line boundary is safe.
fn cut_point(body: &str, budget_end: usize) -> usize {
    let mut fence = None;
    let mut cut = 0;
    let mut start = 0;
    for line in body.split_inclusive('\n') {
        if start > budget_end {
            break;
        }
        if start > 0 && fence.is_none() {
            cut = start;
        }
        fence = fence_after(fence, line);
        start += line.len();
    }
    while let Some(trimmed) = body.get(..cut).map(str::trim_end)
        && let Some(last) = trimmed.lines().next_back()
    {
        if !is_heading(last) {
            break;
        }
        cut = trimmed.len() - last.len();
    }
    cut
}

/// Whether `line` is an ATX heading: one to six `#`, then a space or the end
/// of the line, indented by at most three spaces.
fn is_heading(line: &str) -> bool {
    let line = line.trim_end();
    let text = line.trim_start_matches(' ');
    if line.len() - text.len() > 3 {
        return false;
    }
    let after_hashes = text.trim_start_matches('#');
    let hashes = text.len() - after_hashes.len();
    (1..=6).contains(&hashes) && after_hashes.chars().next().is_none_or(char::is_whitespace)
}

/// An open fenced code block: its fence character and the fence's length.
type Fence = (char, usize);

/// The fenced code block that is open after `line`, given the one open before
/// it.
fn fence_after(open: Option<Fence>, line: &str) -> Option<Fence> {
    let text = line.trim();
    let Some(marker) = text.chars().next().filter(|&c| c == '`' || c == '~') else {
        return open;
    };
    let after = text.trim_start_matches(marker);
    let run = text.len() - after.len();
    match open {
        None => (run >= 3 && !(marker == '`' && after.contains('`'))).then_some((marker, run)),
        Some((open_marker, open_run)) => {
            let closes = marker == open_marker && run >= open_run && after.is_empty();
            if closes { None } else { open }
        }
    }
}
