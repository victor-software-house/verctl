//! Version PR body rendering and safe multi-stage Markdown truncation under
//! GitHub's 65,536-character pull request body limit.
//!
//! All Markdown structure lives declaratively in
//! `crates/core/templates/version-pr.md.jinja` and
//! `version-pr-plain.md.jinja` rendered through [`verctl_core::changelog`].
//! This module handles truncation budgets and parsing of the hidden graduation
//! marker.

use std::collections::BTreeSet;

use anyhow::Result;
use semver::Version;
use verctl_core::changelog::{
    StructuredVersionPrInput, VersionPrBodyInput, VersionPrPackageRow,
    render_structured_version_pr_body, render_structured_version_pr_body_template,
    render_version_pr_body,
};
use verctl_core::fragment::Bump;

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

/// Hidden HTML marker prefix emitted by `version-pr.jinja` for graduation
/// Version PRs.
const GRADUATE_MARKER_PREFIX: &str = "<!-- verctl:graduate:";

/// Hidden HTML marker suffix closing [`GRADUATE_MARKER_PREFIX`].
const GRADUATE_MARKER_SUFFIX: &str = " -->";

/// The plain PR body rendered through `version-pr.jinja` and safely truncated
/// under [`PR_BODY_LIMIT`].
///
/// # Errors
///
/// Returns an error when rendering the stock `version-pr.jinja` template
/// fails.
pub fn pr_body(changelog: &str) -> Result<String> {
    pr_body_with_graduated(changelog, &[])
}

/// Like [`pr_body`], passing `graduated` package names to `version-pr.jinja`
/// so `close_stale_pr_for` keeps an open graduation Version PR alive across
/// unrelated default-branch pushes.
///
/// # Errors
///
/// Returns an error when rendering the stock `version-pr.jinja` template
/// fails.
pub fn pr_body_with_graduated(changelog: &str, graduated: &[String]) -> Result<String> {
    let names = normalized_graduated(graduated);
    let body = changelog.trim();
    let full = render_version_pr_body(&VersionPrBodyInput {
        changelog: body,
        truncated: false,
        graduated: &names,
    })?;
    if body.is_empty() || full.chars().count() <= PR_BODY_LIMIT {
        return Ok(full);
    }
    let shell_len = render_version_pr_body(&VersionPrBodyInput {
        changelog: "",
        truncated: true,
        graduated: &names,
    })?
    .chars()
    .count();
    let cut_budget = PR_BODY_LIMIT.saturating_sub(shell_len + CUT_SEPARATOR_LEN);
    let budget_end = body
        .char_indices()
        .nth(cut_budget)
        .map_or(body.len(), |(index, _)| index);
    let kept = body[..cut_point(body, budget_end)].trim_end();
    render_version_pr_body(&VersionPrBodyInput {
        changelog: kept,
        truncated: true,
        graduated: &names,
    })
}

/// Render a structured Version PR body via `version-pr.jinja` (or a custom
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
    graduated: &[String],
    template: Option<&str>,
) -> Result<String> {
    let names = normalized_graduated(graduated);
    let rows = build_package_rows(plan, &rendered.breaking_packages);
    let prerelease_tag = plan.iter().find_map(|entry| {
        let ver = Version::parse(&entry.to).ok()?;
        let pre = ver.pre.as_str();
        (!pre.is_empty()).then(|| pre.split('.').next().unwrap_or(pre).to_owned())
    });
    let mode_banner_owned = if !names.is_empty() {
        Some("Graduating prerelease to stable.".to_owned())
    } else {
        prerelease_tag.map(|tag| format!("Prerelease train active (`{tag}`)."))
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
            graduated: &names,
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
            graduated: &names,
        },
    )?;
    if stage_two.chars().count() <= PR_BODY_LIMIT {
        return Ok(stage_two);
    }
    pr_body_with_graduated(&stage_two, &names)
}

fn render_structured(
    template: Option<&str>,
    input: &StructuredVersionPrInput<'_>,
) -> Result<String> {
    match template {
        Some(custom) => render_structured_version_pr_body_template(custom, input),
        None => render_structured_version_pr_body(input),
    }
}

fn build_package_rows(
    plan: &[PlanEntry],
    breaking_packages: &BTreeSet<String>,
) -> Vec<VersionPrPackageRow> {
    plan.iter()
        .map(|entry| {
            let from_pre = Version::parse(&entry.from).is_ok_and(|ver| !ver.pre.is_empty());
            let to_pre = Version::parse(&entry.to).is_ok_and(|ver| !ver.pre.is_empty());
            let bump = if from_pre && !to_pre && entry.bump == Bump::None {
                "graduate".to_owned()
            } else if to_pre && entry.bump == Bump::None {
                "prerelease".to_owned()
            } else {
                entry.bump.as_str().to_owned()
            };
            let status = if from_pre && !to_pre {
                "graduating"
            } else if to_pre {
                "prerelease"
            } else if breaking_packages.contains(&entry.name) {
                "breaking"
            } else {
                "stable"
            };
            VersionPrPackageRow {
                name: entry.name.clone(),
                from: entry.from.clone(),
                to: entry.to.clone(),
                bump,
                status: status.to_owned(),
            }
        })
        .collect()
}

fn normalized_graduated(graduated: &[String]) -> Vec<String> {
    let mut names: Vec<String> = graduated
        .iter()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty())
        .collect();
    names.sort_unstable();
    names.dedup();
    names
}

/// Extract package names listed in a `<!-- verctl:graduate:... -->` marker
/// from a pull request body.
#[must_use]
pub fn graduated_packages_in_body(body: &str) -> Vec<String> {
    let Some(start) = body.rfind(GRADUATE_MARKER_PREFIX) else {
        return Vec::new();
    };
    let rest = &body[start + GRADUATE_MARKER_PREFIX.len()..];
    let Some(end) = rest.find(GRADUATE_MARKER_SUFFIX) else {
        return Vec::new();
    };
    rest[..end]
        .split(',')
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
    while let Some(last) = body[..cut].trim_end().lines().next_back() {
        if !is_heading(last) {
            break;
        }
        cut = body[..cut].trim_end().len() - last.len();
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
    let hashes = text.chars().take_while(|&c| c == '#').count();
    (1..=6).contains(&hashes)
        && text[hashes..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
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
    let run = text.chars().take_while(|&c| c == marker).count();
    let after = &text[run..];
    match open {
        None => (run >= 3 && !(marker == '`' && after.contains('`'))).then_some((marker, run)),
        Some((open_marker, open_run)) => {
            let closes = marker == open_marker && run >= open_run && after.is_empty();
            if closes { None } else { open }
        }
    }
}
