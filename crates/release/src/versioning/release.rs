use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
    iter,
    path::{Path, PathBuf},
    slice,
};

use anyhow::{Context, Result, ensure};
use bok::With;
use ctl_core::{formatdoc, text::StrExt};
use semver::Version;
pub use verctl_core::env::{
    VERSION_BRANCH_PREFIX, env_token, is_version_branch, resolve_token, try_env_token,
    version_branch,
};
use verctl_core::{
    changelog::{
        self, ChangelogGroupInput, ChangelogSectionInput, Dependency, ReleaseEntryInput,
        VersionPrRollup, VersionPrSection, neutralize_closing_keywords,
    },
    config::Config,
    fragment::{Bump, Fragment, Group},
};

use crate::prepare::PlanEntry;

mod body;
mod notes;
mod pr;
mod rollup;

pub use body::{
    PR_BODY_LIMIT, pr_body, pr_body_with_promoted, promoted_packages_in_body, structured_pr_body,
};
pub use notes::{
    HeadingMeta, ReleaseArtifacts, compare_urls_for, compare_urls_from, heading_date_for,
    parse_heading_meta, parse_heading_version, render_github_release_notes,
};
use pr::Origin;
pub use pr::{
    AutoMergeChange, AutoMergePlan, FragmentOrigin, PrAction, PrAutoMerge, PrOutcome,
    RecoveredFragment, VersionPr, close_stale_pr, close_stale_pr_for, credits, is_prerelease_only,
    open_or_update_pr, open_or_update_pr_with_auto_merge, open_or_update_pr_with_body,
    open_or_update_pr_with_promoted, origins, origins_from, origins_with,
    plan_prerelease_auto_merge, recovered_fragments, recovered_fragments_from,
};
pub use rollup::validate_supersedes_graph;

/// Every package's version in the released tree.
/// Each version is the one in the manifests now, with this release's bumps
/// applied over it.
#[must_use]
pub fn served_versions(
    root: &Path,
    config: &Config,
    planned: &[(String, String)],
) -> Vec<(String, String)> {
    let mut versions: Vec<(String, String)> = config
        .packages
        .iter()
        .filter_map(|spec| {
            let current = spec.current(config, root).ok()?;
            Some((spec.name.clone(), current.version))
        })
        .collect();
    for (name, version) in planned {
        if let Some(entry) = versions.iter_mut().find(|(package, _)| package == name) {
            entry.1.clone_from(version);
        } else {
            versions.push((name.clone(), version.clone()));
        }
    }
    versions
}

/// Fragments the version step consumes.
/// Those are each fragment that names a package in `plan`, and each fragment
/// that bumps nothing, such as one containing only `demo: none`.
/// No later Version PR would consume that second kind either.
#[must_use]
pub fn contributing_fragments<'a>(
    plan: &[PlanEntry],
    fragments: &'a [Fragment],
) -> Vec<&'a Fragment> {
    fragments
        .iter()
        .filter(|fragment| {
            fragment
                .packages
                .iter()
                .all(|package| package.bump == Bump::None)
                || fragment
                    .packages
                    .iter()
                    .any(|package| plan.iter().any(|entry| entry.name == package.name))
        })
        .collect()
}

/// Delete the fragment files once a Version PR has consumed them.
///
/// # Errors
///
/// Returns an error naming the first fragment file that cannot be deleted.
/// Fragments before it are already gone.
pub fn consume_fragments<'a, I>(fragments: I) -> Result<()>
where
    I: IntoIterator<Item = &'a Fragment>,
{
    for fragment in fragments {
        fs::remove_file(&fragment.path)
            .with_context(|| format!("delete {}", fragment.path.display()))?;
    }
    Ok(())
}

/// Rendering options for `CHANGELOG.md` sections and structured Version PR
/// previews.
#[derive(Debug, Clone, With)]
#[bok(const)]
pub struct SectionOptions<'a> {
    /// Optional ISO `YYYY-MM-DD` date written in each section heading.
    pub date: Option<&'a str>,
    /// Per-package GitHub compare URLs (`.../compare/<prev>...<next>`).
    pub compare_urls: &'a BTreeMap<String, String>,
    /// Optional editorial release summary from `.changeset/RELEASE_HEADER.md`.
    pub summary: Option<&'a str>,
    /// Optional custom `changelog-section.jinja` template source.
    pub template: Option<&'a str>,
}

/// Structured output of [`render_release_notes`] feeding both `CHANGELOG.md`
/// writes and the declarative `version-pr.jinja` template.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenderedRelease {
    /// Concatenated `CHANGELOG.md` sections for every planned package.
    pub changelog: String,
    /// Per-package changelog previews with closing keywords neutralized.
    pub sections: Vec<VersionPrSection>,
    /// Lifted breaking-change bullets across all planned packages.
    pub breaking: Vec<String>,
    /// Package names carrying at least one breaking entry in this release.
    pub breaking_packages: BTreeSet<String>,
    /// Lifted highlight bullets across all planned packages.
    pub highlights: Vec<String>,
    /// Aggregated promotion rollup counts when any package promoted to stable.
    pub rollup: Option<VersionPrRollup>,
}

/// [`changelog_sections_with`] with no references.
///
/// # Errors
///
/// Returns an error under the conditions of [`changelog_sections_with`].
pub fn changelog_sections(plan: &[PlanEntry], fragments: &[Fragment]) -> Result<String> {
    changelog_sections_with(plan, fragments, &FragmentOrigin::default())
}

/// One `## name version` section per plan entry, each fragment a bullet that
/// links where it came from when `origins` contains the origin.
///
/// # Errors
///
/// Returns an error when a fragment's entry cannot be rendered or no fragment
/// names the package of a plan entry.
pub fn changelog_sections_with(
    plan: &[PlanEntry],
    fragments: &[Fragment],
    origins: &FragmentOrigin,
) -> Result<String> {
    changelog_sections_with_dependencies(plan, fragments, origins, &BTreeMap::new())
}

/// Like [`changelog_sections_with`], also appending an `Updated dependencies:`
/// entry for each package in `dependencies`.
///
/// # Errors
///
/// Returns an error under the conditions of [`changelog_sections_with`], or
/// when rendering the dependency changelog template fails.
pub fn changelog_sections_with_dependencies(
    plan: &[PlanEntry],
    fragments: &[Fragment],
    origins: &FragmentOrigin,
    dependencies: &BTreeMap<String, Vec<Dependency>>,
) -> Result<String> {
    let empty_urls = BTreeMap::new();
    let options = SectionOptions {
        date: None,
        compare_urls: &empty_urls,
        summary: None,
        template: None,
    };
    Ok(render_release_notes(plan, fragments, origins, dependencies, &options)?.changelog)
}

/// Render every planned package's `CHANGELOG.md` section declaratively through
/// `changelog-section.jinja` while collecting structured Version PR data
/// (breaking changes, highlights, promotion rollup counts, and neutralized
/// per-package previews).
///
/// # Errors
///
/// Returns an error when `_.supersedes` contains a cycle, a template fails to
/// render, or a planned package produces no changelog bullets.
pub fn render_release_notes(
    plan: &[PlanEntry],
    fragments: &[Fragment],
    origins: &FragmentOrigin,
    dependencies: &BTreeMap<String, Vec<Dependency>>,
    options: &SectionOptions<'_>,
) -> Result<RenderedRelease> {
    validate_supersedes_graph(fragments)?;
    let mut changelog = String::new();
    let mut sections = Vec::new();
    let mut breaking = Vec::new();
    let mut breaking_packages = BTreeSet::new();
    let mut highlights = Vec::new();
    let mut rollup_totals = VersionPrRollup::default();
    let mut any_promoted = false;

    for entry in plan {
        let promoting = is_prerelease(&entry.from) && !is_prerelease(&entry.to);
        let matching: Vec<&Fragment> = fragments
            .iter()
            .filter(|fragment| {
                !fragment.summary.is_blank()
                    && fragment
                        .packages
                        .iter()
                        .any(|package| package.name == entry.name)
            })
            .collect();
        let resolved = if promoting {
            any_promoted = true;
            let rolled = rollup::resolve_promotion(&matching)?;
            rollup_totals.kept += rolled.stats.kept;
            rollup_totals.superseded += rolled.stats.superseded;
            rollup_totals.prerelease_only += rolled.stats.prerelease_only;
            rollup_totals
                .superseded_fragments
                .extend(rolled.stats.superseded_fragments);
            rollup_totals
                .omitted_stems
                .extend(rolled.stats.omitted_stems);
            rolled.entries
        } else {
            matching
                .into_iter()
                .map(|fragment| rollup::ResolvedEntry {
                    fragment,
                    summary: fragment.summary.as_str(),
                    superseded_paths: Vec::new(),
                })
                .collect()
        };

        let breaking_before = breaking.len();
        let mut entries =
            render_package_entries(entry, &resolved, origins, &mut breaking, &mut highlights)?;
        if breaking.len() > breaking_before {
            breaking_packages.insert(entry.name.clone());
        }
        if let Some(deps) = dependencies.get(&entry.name)
            && !deps.is_empty()
        {
            let line = changelog::render_dependencies(deps)?;
            entries.push(RenderedBullet {
                group: None,
                breaking: false,
                line: line.trim_end().to_owned(),
            });
        }
        ensure!(
            !entries.is_empty(),
            "no changelog body for package {}",
            entry.name
        );

        let (flat_entries, groups) = partition_entries(&entries);
        let section_input = ChangelogSectionInput {
            name: &entry.name,
            version: &entry.to,
            date: options.date,
            compare_url: options.compare_urls.get(&entry.name).map(String::as_str),
            summary: options.summary.filter(|text| !text.is_blank()),
            flat_entries: &flat_entries,
            groups: &groups,
        };
        let rendered_section = match options.template {
            Some(custom) => changelog::render_changelog_section_template(custom, &section_input)?,
            None => changelog::render_changelog_section(&section_input)?,
        };
        let trimmed = rendered_section.trim_end();
        changelog.push_str(&formatdoc! {"
            {trimmed}

        "});
        sections.push(
            VersionPrSection::builder()
                .name(entry.name.as_str())
                .from(entry.from.as_str())
                .to(entry.to.as_str())
                .body(neutralize_closing_keywords(trimmed))
                .build(),
        );
    }

    Ok(RenderedRelease {
        changelog,
        sections,
        breaking,
        breaking_packages,
        highlights,
        rollup: any_promoted.then_some(rollup_totals),
    })
}

fn is_prerelease(version: &str) -> bool {
    Version::parse(version).is_ok_and(|ver| !ver.pre.is_empty())
}

struct RenderedBullet {
    group: Option<Group>,
    breaking: bool,
    line: String,
}

fn render_package_entries(
    entry: &PlanEntry,
    resolved: &[rollup::ResolvedEntry<'_>],
    origins: &FragmentOrigin,
    breaking_out: &mut Vec<String>,
    highlights_out: &mut Vec<String>,
) -> Result<Vec<RenderedBullet>> {
    let mut rendered = Vec::new();
    for resolved_entry in resolved {
        let fragment = resolved_entry.fragment;
        let Some(named) = fragment
            .packages
            .iter()
            .find(|package| package.name == entry.name)
        else {
            continue;
        };
        let (pull_requests, commits) =
            collect_origins(origins, &fragment.path, &resolved_entry.superseded_paths);
        let lines: Vec<&str> = resolved_entry.summary.lines().collect();
        let paragraph_end = lines
            .iter()
            .position(|line| line.is_blank())
            .unwrap_or(lines.len());
        let (paragraph, rest) = lines.split_at(paragraph_end);
        let migration: Vec<String> = fragment
            .meta
            .migration
            .as_deref()
            .map_or_else(Vec::new, |text| {
                text.trim().lines().map(str::to_owned).collect()
            });
        let bullet = changelog::render_release_entry(&ReleaseEntryInput {
            scope: fragment.meta.scope.clone(),
            summary: paragraph.join("\n"),
            continuations: rest.iter().map(|line| (*line).to_owned()).collect(),
            pull_requests,
            commits,
            migration,
        })?;
        let trimmed = bullet.trim_end().to_owned();
        let is_breaking = named.breaking || fragment.group == Some(Group::Breaking);
        if is_breaking {
            breaking_out.push(neutralize_closing_keywords(&trimmed));
        }
        if fragment.meta.highlight {
            highlights_out.push(neutralize_closing_keywords(&trimmed));
        }
        rendered.push(RenderedBullet {
            group: fragment.group,
            breaking: named.breaking,
            line: trimmed,
        });
    }
    Ok(rendered)
}

fn collect_origins(
    origins: &FragmentOrigin,
    primary: &Path,
    superseded: &[&Path],
) -> (Vec<changelog::PullRequest>, Vec<changelog::Commit>) {
    let mut pull_requests = Vec::new();
    let mut commits = Vec::new();
    for path in iter::once(primary).chain(superseded.iter().copied()) {
        match origins.by_path.get(path) {
            Some(Origin::PullRequest(pr))
                if !pull_requests
                    .iter()
                    .any(|existing: &changelog::PullRequest| existing.number == pr.number) =>
            {
                pull_requests.push(pr.clone());
            }
            Some(Origin::Commit(commit))
                if !commits
                    .iter()
                    .any(|existing: &changelog::Commit| existing.short == commit.short) =>
            {
                commits.push(commit.clone());
            }
            Some(Origin::PullRequest(_) | Origin::Commit(_)) | None => {}
        }
    }
    (pull_requests, commits)
}

/// The heading over a `patch!` or `breaking` entry.
pub(crate) const BREAKING: &str = "Breaking";

fn partition_entries(entries: &[RenderedBullet]) -> (Vec<String>, Vec<ChangelogGroupInput>) {
    if entries
        .iter()
        .all(|entry| entry.group.is_none() && !entry.breaking)
    {
        return (
            entries.iter().map(|entry| entry.line.clone()).collect(),
            Vec::new(),
        );
    }
    let groups: Vec<ChangelogGroupInput> = Group::ALL
        .into_iter()
        .filter_map(|heading| {
            let bullets: Vec<String> = entries
                .iter()
                .filter(|entry| {
                    let effective = if entry.breaking {
                        Group::Breaking
                    } else {
                        entry.group.unwrap_or(Group::Changed)
                    };
                    effective == heading
                })
                .map(|entry| entry.line.clone())
                .collect();
            (!bullets.is_empty()).then(|| ChangelogGroupInput {
                heading: heading.heading().to_owned(),
                entries: bullets,
            })
        })
        .collect();
    (Vec::new(), groups)
}

/// [`write_changelogs_with`] with no references.
///
/// # Errors
///
/// Returns an error under the conditions of [`write_changelogs_with`].
pub fn write_changelogs(
    config: &Config,
    root: &Path,
    plan: &[PlanEntry],
    fragments: &[Fragment],
) -> Result<Vec<PathBuf>> {
    write_changelogs_with(config, root, plan, fragments, &FragmentOrigin::default())
}

/// Prepend each plan entry's section to its package CHANGELOG.md.
///
/// # Errors
///
/// Returns an error when a package is missing from config, its section cannot
/// be built, or its changelog cannot be read or written.
pub fn write_changelogs_with(
    config: &Config,
    root: &Path,
    plan: &[PlanEntry],
    fragments: &[Fragment],
    origins: &FragmentOrigin,
) -> Result<Vec<PathBuf>> {
    write_changelogs_with_dependencies(config, root, plan, fragments, origins, &BTreeMap::new())
}

/// Like [`write_changelogs_with`], also rendering `Updated dependencies:`
/// entries from `dependencies`.
///
/// # Errors
///
/// Returns an error under the conditions of [`write_changelogs_with`].
pub fn write_changelogs_with_dependencies(
    config: &Config,
    root: &Path,
    plan: &[PlanEntry],
    fragments: &[Fragment],
    origins: &FragmentOrigin,
    dependencies: &BTreeMap<String, Vec<Dependency>>,
) -> Result<Vec<PathBuf>> {
    let empty_urls = BTreeMap::new();
    let options = SectionOptions {
        date: None,
        compare_urls: &empty_urls,
        summary: None,
        template: None,
    };
    write_changelogs_with_options()
        .config(config)
        .root(root)
        .plan(plan)
        .fragments(fragments)
        .origins(origins)
        .dependencies(dependencies)
        .options(&options)
        .call()
}

/// Like [`write_changelogs_with_dependencies`], rendering each package's
/// section with [`SectionOptions`] (dates, compare URLs, editorial summary,
/// and custom template override).
///
/// # Errors
///
/// Returns an error under the conditions of [`write_changelogs_with`].
#[bok::builder]
pub fn write_changelogs_with_options(
    config: &Config,
    root: &Path,
    plan: &[PlanEntry],
    fragments: &[Fragment],
    origins: &FragmentOrigin,
    dependencies: &BTreeMap<String, Vec<Dependency>>,
    options: &SectionOptions<'_>,
) -> Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    for entry in plan {
        let spec = config.find(&entry.name)?;
        let path = spec.changelog_path(root);
        let section = render_release_notes(
            slice::from_ref(entry),
            fragments,
            origins,
            dependencies,
            options,
        )?
        .changelog;
        if section.is_empty() {
            continue;
        }
        prepend_changelog(&path, &section)?;
        written.push(path);
    }
    Ok(written)
}

/// The version of each `## name version` or `## version` heading (bare,
/// compare-linked, or dated) in a changelog body, newest first.
#[must_use]
pub fn changelog_versions<'a>(body: &'a str, name: &str) -> Vec<&'a str> {
    body.lines()
        .filter_map(|line| parse_heading_meta(line, name))
        .map(|meta| meta.version)
        .collect()
}

/// First `## name version` or `## version` section (bare, compare-linked, or
/// dated) from a changelog body.
#[must_use]
pub fn changelog_section_for(body: &str, name: &str, version: &str) -> Option<String> {
    let mut lines = body.lines();
    while let Some(line) = lines.next() {
        let Some(meta) = parse_heading_meta(line, name) else {
            continue;
        };
        if meta.version != version {
            continue;
        }
        let mut section = String::from(line);
        section.push('\n');
        for next in lines {
            if next.starts_with("## ") {
                break;
            }
            section.push_str(next);
            section.push('\n');
        }
        return Some(section);
    }
    None
}

/// Plain concatenated `CHANGELOG.md` sections for each `(name, version)` pair.
#[must_use]
pub fn notes_for<'a>(
    config: &Config,
    root: &Path,
    packages: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> String {
    let mut sections = Vec::new();
    for (name, version) in packages {
        let Ok(spec) = config.find(name) else {
            continue;
        };
        let Ok(body) = fs::read_to_string(spec.changelog_path(root)) else {
            continue;
        };
        if let Some(section) = changelog_section_for(&body, name, version) {
            sections.push(section);
        }
    }
    sections.join("\n")
}

/// Fail unless every package version has a changelog heading.
///
/// # Errors
///
/// Returns an error when a package is missing from the config or its changelog
/// lacks a heading for the planned version.
pub fn require_changelog_versions<'a>(
    config: &Config,
    root: &Path,
    packages: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Result<()> {
    let mut missing = Vec::new();
    for (name, version) in packages {
        let spec = config.find(name)?;
        let path = spec.changelog_path(root);
        let covered = fs::read_to_string(&path)
            .is_ok_and(|body| changelog_section_for(&body, name, version).is_some());
        if !covered {
            missing.push(format!("{name}@{version} ({path})", path = path.display()));
        }
    }
    ensure!(
        missing.is_empty(),
        "release needs a changelog section for each version (the Version PR writes these): {}",
        missing.join(", ")
    );
    Ok(())
}

/// Add a changelog section above the existing entries, keeping the title.
///
/// # Errors
///
/// Returns an error, naming `path`, when the file exists but cannot be read,
/// or when it cannot be written.
pub fn prepend_changelog(path: &Path, section: &str) -> Result<()> {
    match fs::read_to_string(path) {
        Ok(existing) => {
            let next = existing.strip_prefix("# Changelog\n").map_or_else(
                || formatdoc!("{section}{existing}"),
                |rest| {
                    let rest = rest.trim_start();
                    formatdoc! {"
                        # Changelog

                        {section}{rest}"
                    }
                },
            );
            fs::write(path, next).with_context(|| path.display().to_string())
        }
        Err(error) if error.kind() == ErrorKind::NotFound => fs::write(
            path,
            formatdoc! {"
                # Changelog

                {}
            ", section.trim_end()},
        )
        .with_context(|| path.display().to_string()),
        Err(error) => Err(error).with_context(|| path.display().to_string()),
    }
}

#[cfg(test)]
mod tests;
