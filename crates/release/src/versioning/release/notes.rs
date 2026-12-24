//! Changelog heading parsing, GitHub compare URL resolution, heading depth
//! shifting, and declarative GitHub Release body rendering via
//! `github-release.jinja`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use semver::Version;
use verctl_core::bump;
use verctl_core::changelog::{
    self, GithubReleaseInput, GithubReleasePackage, GithubReleaseSection, is_valid_iso_date,
};
use verctl_core::config::Config;
use verctl_core::env::github_server_url;
use verctl_core::repo::parse_remote_on;
use verctl_git as git;

use super::{changelog_section_for, changelog_versions};
use crate::prepare::PlanEntry;

/// Parsed metadata from a `CHANGELOG.md` level-2 heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadingMeta<'a> {
    /// Version string (with optional package prefix and link brackets
    /// stripped).
    pub version: &'a str,
    /// Optional compare URL embedded in `[<version>](<url>)`.
    pub compare_url: Option<&'a str>,
    /// Optional valid ISO `YYYY-MM-DD` date after ` - `.
    pub date: Option<&'a str>,
}

/// Parse a `## ...` changelog heading for package `name`, supporting bare,
/// named, compare-linked, and dated Keep a Changelog headings.
#[must_use]
pub fn parse_heading_meta<'a>(line: &'a str, name: &str) -> Option<HeadingMeta<'a>> {
    let rest = line.trim().strip_prefix("## ")?.trim();
    let without_name = rest
        .strip_prefix(name)
        .and_then(|after| after.strip_prefix(' '))
        .map_or(rest, str::trim_start);
    parse_heading_tail(without_name)
}

/// Extract the semver [`Version`] from any `## ...` changelog heading,
/// regardless of optional package name prefix, Markdown compare link, or
/// trailing ISO `YYYY-MM-DD` date.
#[must_use]
pub fn parse_heading_version(line: &str) -> Option<Version> {
    let rest = line.trim().strip_prefix("## ")?.trim();
    let (without_date, _) = strip_iso_date(rest);
    let version_part = if let Some((before_url, _)) = without_date
        .strip_suffix(')')
        .and_then(|trimmed| trimmed.rsplit_once("]("))
        && let Some(open) = before_url.rfind('[')
        && (open == 0
            || before_url
                .get(..open)
                .and_then(|prefix| prefix.chars().next_back())
                .is_some_and(char::is_whitespace))
        && let Some(linked) = without_date.get(open..)
    {
        linked
    } else {
        without_date.split_whitespace().last()?
    };
    let meta = parse_heading_tail(version_part)?;
    Version::parse(meta.version).ok()
}

fn strip_iso_date(text: &str) -> (&str, Option<&str>) {
    match text.rsplit_once(" - ") {
        Some((left, candidate_date)) if is_valid_iso_date(candidate_date.trim()) => {
            (left.trim(), Some(candidate_date.trim()))
        }
        _ => (text, None),
    }
}

fn parse_heading_tail(without_name: &str) -> Option<HeadingMeta<'_>> {
    let (version_part, date) = strip_iso_date(without_name);
    let (version, compare_url) = if let Some(inner) = version_part.strip_prefix('[')
        && let Some((ver, after_bracket)) = inner.split_once("](")
        && let Some(url) = after_bracket.strip_suffix(')')
    {
        (ver.trim(), (!url.is_empty()).then_some(url))
    } else {
        (version_part, None)
    };
    if version.is_empty() {
        return None;
    }
    Some(HeadingMeta {
        version,
        compare_url,
        date,
    })
}

/// Extract a valid ISO `YYYY-MM-DD` date from an existing `CHANGELOG.md`
/// section heading for `(name, version)` when present.
#[must_use]
pub fn heading_date_for<'a>(body: &'a str, name: &str, version: &str) -> Option<&'a str> {
    body.lines()
        .filter_map(|line| parse_heading_meta(line, name))
        .find(|meta| meta.version == version)
        .and_then(|meta| meta.date)
}

/// Compute GitHub compare URLs (`.../compare/<prev_tag>...<next_tag>`) for
/// every entry in `plan` when the repository has a GitHub `origin` remote and
/// a prior version exists.
#[must_use]
pub fn compare_urls_for(
    config: &Config,
    root: &Path,
    plan: &[PlanEntry],
) -> BTreeMap<String, String> {
    compare_urls_from(config, root, root, plan)
}

/// Like [`compare_urls_for`], reading the Git `origin` remote from `repo_dir`
/// while reading existing `CHANGELOG.md` files from `tree_root` (used during
/// scratch-directory replay in `check versions`).
#[must_use]
pub fn compare_urls_from(
    config: &Config,
    repo_dir: &Path,
    tree_root: &Path,
    plan: &[PlanEntry],
) -> BTreeMap<String, String> {
    let server = github_server_url();
    let Ok(repo) = git::origin_url(repo_dir).and_then(|url| parse_remote_on(&url, &server)) else {
        return BTreeMap::new();
    };
    let base_url = format!("{server}/{}/{}/compare", repo.owner, repo.name);
    let mut urls = BTreeMap::new();
    for entry in plan {
        let Ok(spec) = config.find(&entry.name) else {
            continue;
        };
        let prev_version = previous_compare_version(
            &spec.changelog_path(tree_root),
            &entry.name,
            &entry.from,
            &entry.to,
        );
        let Some(previous) = prev_version else {
            continue;
        };
        if bump::unreleased(&previous) {
            continue;
        }
        let Ok(prev_tag) = config.tags.render(&previous, Some(&entry.name)) else {
            continue;
        };
        let Ok(next_tag) = config.tags.render(&entry.to, Some(&entry.name)) else {
            continue;
        };
        if prev_tag != next_tag {
            urls.insert(
                entry.name.clone(),
                format!("{base_url}/{prev_tag}...{next_tag}"),
            );
        }
    }
    urls
}

fn previous_compare_version(
    changelog_path: &Path,
    name: &str,
    from: &str,
    to: &str,
) -> Option<String> {
    let promoting = Version::parse(from).is_ok_and(|ver| !ver.pre.is_empty())
        && Version::parse(to).is_ok_and(|ver| ver.pre.is_empty());
    if promoting && let Ok(existing) = fs::read_to_string(changelog_path) {
        for listed in changelog_versions(&existing, name) {
            if Version::parse(listed).is_ok_and(|ver| ver.pre.is_empty()) {
                return Some(listed.to_owned());
            }
        }
    }
    (!bump::unreleased(from)).then(|| from.to_owned())
}

/// Artifact verification posture attached to a GitHub Release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseArtifacts {
    /// No release binary tarballs or packslip bundle.
    None,
    /// Declared binary tarballs without a packslip manifest.
    Assets,
    /// Declared binary tarballs signed in `packslip.sigstore.json`.
    Packslip,
}

/// Render a structured GitHub Release body through `github-release.jinja` (or
/// `config.release_notes.template`) from the repository's `CHANGELOG.md`
/// sections at `root`.
///
/// # Errors
///
/// Returns an error when a custom `release_notes.template` cannot be read or
/// rendering fails.
pub fn render_github_release_notes(
    config: &Config,
    root: &Path,
    packages: &[(&str, &str)],
    artifacts: ReleaseArtifacts,
) -> Result<String> {
    let mut sections = Vec::new();
    let mut compare_url: Option<String> = None;
    for &(name, version) in packages {
        let Ok(spec) = config.find(name) else {
            continue;
        };
        let Ok(raw_changelog) = fs::read_to_string(spec.changelog_path(root)) else {
            continue;
        };
        let Some(section) = changelog_section_for(&raw_changelog, name, version) else {
            continue;
        };
        let mut lines = section.lines();
        if let Some(first_line) = lines.next() {
            if compare_url.is_none()
                && let Some(meta) = parse_heading_meta(first_line, name)
            {
                compare_url = meta.compare_url.map(str::to_owned);
            }
            if compare_url.is_none() {
                compare_url = fallback_compare_url(config, root, &raw_changelog, name, version);
            }
            let body_after_heading: String = lines.collect::<Vec<_>>().join("\n");
            let body = if packages.len() == 1 {
                shift_release_headings(body_after_heading.trim())
            } else {
                body_after_heading.trim().to_owned()
            };
            sections.push(GithubReleaseSection {
                name: name.to_owned(),
                version: version.to_owned(),
                body,
            });
        }
    }
    let pkg_rows: Vec<GithubReleasePackage> = packages
        .iter()
        .map(|&(name, version)| GithubReleasePackage {
            name: name.to_owned(),
            version: version.to_owned(),
        })
        .collect();
    let input = GithubReleaseInput {
        summary: None,
        highlights: &[],
        sections: &sections,
        packages: &pkg_rows,
        has_packslip: artifacts == ReleaseArtifacts::Packslip,
        has_assets: artifacts == ReleaseArtifacts::Assets,
        compare_url: compare_url.as_deref(),
    };
    if let Some(path) = &config.release_notes.template {
        let full = root.join(path);
        let custom = fs::read_to_string(&full)
            .with_context(|| format!("read release notes template {}", full.display()))?;
        changelog::render_github_release_template(&custom, &input)
    } else {
        changelog::render_github_release(&input)
    }
}

fn fallback_compare_url(
    config: &Config,
    root: &Path,
    changelog: &str,
    name: &str,
    version: &str,
) -> Option<String> {
    let server = github_server_url();
    let repo = git::origin_url(root)
        .ok()
        .and_then(|url| parse_remote_on(&url, &server).ok())?;
    let versions = changelog_versions(changelog, name);
    let pos = versions.iter().position(|&listed| listed == version)?;
    let is_stable = Version::parse(version).is_ok_and(|ver| ver.pre.is_empty());
    let previous = versions
        .get(pos + 1..)
        .unwrap_or_default()
        .iter()
        .copied()
        .find(|listed| !is_stable || Version::parse(listed).is_ok_and(|ver| ver.pre.is_empty()))
        .or_else(|| versions.get(pos + 1).copied())?;
    let prev_tag = config.tags.render(previous, Some(name)).ok()?;
    let next_tag = config.tags.render(version, Some(name)).ok()?;
    (prev_tag != next_tag).then(|| {
        format!(
            "{server}/{}/{}/compare/{prev_tag}...{next_tag}",
            repo.owner, repo.name
        )
    })
}

/// Shift Markdown subheadings (`###` -> `##`, `####` -> `###`) outside fenced
/// code blocks so GitHub Release notes start at level-2 category headings.
fn shift_release_headings(body: &str) -> String {
    let mut out = Vec::new();
    let mut in_fence = false;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            out.push(line.to_owned());
            continue;
        }
        if !in_fence && let Some(rest) = line.strip_prefix("### ") {
            out.push(format!("## {rest}"));
        } else if !in_fence && let Some(rest) = line.strip_prefix("#### ") {
            out.push(format!("### {rest}"));
        } else {
            out.push(line.to_owned());
        }
    }
    out.join("\n")
}
