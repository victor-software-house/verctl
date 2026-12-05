use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::{fs, iter, slice};

use anyhow::{Context, Result, ensure};
use ctl_core::{formatdoc, writedoc};
use verctl_core::changelog::{self, Dependency, ReleaseInput};
use verctl_core::config::Config;
pub use verctl_core::env::{
    VERSION_BRANCH_PREFIX, env_token, is_version_branch, resolve_token, version_branch,
};
use verctl_core::fragment::{Bump, Fragment, Group};

use crate::prepare::PlanEntry;

mod body;
mod pr;

pub use body::{PR_BODY_LIMIT, graduated_packages_in_body, pr_body, pr_body_with_graduated};
use pr::Origin;
pub use pr::{
    FragmentOrigin, PrAction, RecoveredFragment, VersionPr, close_stale_pr, close_stale_pr_for,
    credits, open_or_update_pr, open_or_update_pr_with_graduated, origins, origins_from,
    origins_with, recovered_fragments, recovered_fragments_from,
};

/// Every package's version in the released tree.
/// Each version is the one in the manifests now, with this release's bumps
/// applied over it.
///
/// A pin moves only what the release names, because everything else in that
/// file is already right.
/// Yet a template renders a whole file, so it needs every version the file
/// mentions.
/// Without this map, a served file that mentions a package no fragment bumped
/// would have nothing to render.
///
/// The map leaves out a manifest that cannot be read or resolved, instead of
/// failing the release.
/// That manifest matters to the release only when something serves it.
/// A template that mentions a missing version fails at render time, and the
/// error shows the template and the package.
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
/// A fragment's first paragraph is the bullet, so the link and the period
/// follow its last line.
/// Every later line is indented under the bullet.
/// A second paragraph, a nested list, or a code fence therefore stays inside
/// the entry ([CommonMark list items]).
/// The GitHub Release body is the same section.
///
/// [CommonMark list items]: https://spec.commonmark.org/0.31.2/#list-items
///
/// # Errors
///
/// Returns an error when a fragment's entry cannot be rendered.
/// It also returns one when no fragment names the package of a plan entry,
/// which leaves that section without a body.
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
    let mut sections = String::new();
    for entry in plan {
        let mut entries: Vec<Entry> = Vec::new();
        for fragment in fragments {
            let Some(named) = fragment
                .packages
                .iter()
                .find(|package| package.name == entry.name)
            else {
                continue;
            };
            if fragment.summary.trim().is_empty() {
                continue;
            }
            let origin = origins.by_path.get(&fragment.path);
            let lines: Vec<&str> = fragment.summary.lines().collect();
            let paragraph_end = lines
                .iter()
                .position(|line| line.trim().is_empty())
                .unwrap_or(lines.len());
            let (paragraph, rest) = lines.split_at(paragraph_end);
            let mut line = changelog::render_release(&ReleaseInput {
                summary: paragraph.join("\n"),
                continuations: rest.iter().map(|line| (*line).to_owned()).collect(),
                pull_request: match origin {
                    Some(Origin::PullRequest(pull_request)) => Some(pull_request.clone()),
                    Some(Origin::Commit(_)) | None => None,
                },
                commit: match origin {
                    Some(Origin::Commit(commit)) => Some(commit.clone()),
                    Some(Origin::PullRequest(_)) | None => None,
                },
            })?;
            if !line.ends_with('\n') {
                line.push('\n');
            }
            entries.push(Entry {
                group: fragment.group,
                breaking: named.breaking,
                line,
            });
        }
        if let Some(deps) = dependencies.get(&entry.name)
            && !deps.is_empty()
        {
            let mut line = changelog::render_dependencies(deps)?;
            if !line.ends_with('\n') {
                line.push('\n');
            }
            entries.push(Entry {
                group: None,
                breaking: false,
                line,
            });
        }
        let bullets = group_entries(&entries);
        ensure!(
            !bullets.is_empty(),
            "no changelog body for package {}",
            entry.name
        );
        let name = entry.name.as_str();
        let version = entry.to.as_str();
        writedoc!(
            sections,
            "
            ## {name} {version}

            {bullets}
            "
        )?;
    }
    Ok(sections)
}

/// One fragment's rendered entry in one package's section.
struct Entry {
    /// The fragment's `verctl:group`.
    group: Option<Group>,
    /// Whether the fragment bumps this section's package by `patch!`.
    breaking: bool,
    /// The rendered bullet.
    line: String,
}

/// The heading over a `patch!` entry. It comes first and is not a [`Group`],
/// so only the mark puts an entry under it.
pub(crate) const BREAKING: &str = "Breaking";

/// Join one section's entries. A section where no fragment names a group and
/// none is `patch!` stays the flat list it always was, so existing changelogs
/// render unchanged. Otherwise a `patch!` entry goes under [`BREAKING`], first,
/// and every other entry under a [`Group`] heading, an ungrouped one under
/// [`Group::Changed`].
fn group_entries(entries: &[Entry]) -> String {
    if entries
        .iter()
        .all(|entry| entry.group.is_none() && !entry.breaking)
    {
        return entries.iter().map(|entry| entry.line.as_str()).collect();
    }
    let breaking = (
        BREAKING,
        entries
            .iter()
            .filter(|entry| entry.breaking)
            .collect::<Vec<_>>(),
    );
    let grouped = Group::ALL.into_iter().map(|heading| {
        (
            heading.heading(),
            entries
                .iter()
                .filter(|entry| !entry.breaking && entry.group.unwrap_or(Group::Changed) == heading)
                .collect::<Vec<_>>(),
        )
    });
    iter::once(breaking)
        .chain(grouped)
        .filter(|(_, members)| !members.is_empty())
        .map(|(heading, members)| {
            let lines: String = members.iter().map(|entry| entry.line.as_str()).collect();
            formatdoc! {"
                ### {heading}

                {lines}"}
        })
        .collect::<Vec<_>>()
        .join("\n")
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
/// Returns the changelog paths written.
///
/// # Errors
///
/// Returns an error when:
///
/// - A plan entry names a package missing from the config.
/// - Its section cannot be built (see [`changelog_sections_with`]).
/// - Its changelog cannot be read or written.
///
/// Changelogs before the failing one are already written.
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
    let mut written = Vec::new();
    for entry in plan {
        let spec = config.find(&entry.name)?;
        let path = spec.changelog_path(root);
        let section = changelog_sections_with_dependencies(
            slice::from_ref(entry),
            fragments,
            origins,
            dependencies,
        )?;
        if section.is_empty() {
            continue;
        }
        prepend_changelog(&path, &section)?;
        written.push(path);
    }
    Ok(written)
}

/// The version of each `## name version` or `## version` heading in a
/// changelog body, as written, newest first when the changelog is.
#[must_use]
pub fn changelog_versions<'a>(body: &'a str, name: &str) -> Vec<&'a str> {
    let named = format!("{name} ");
    body.lines()
        .filter_map(|line| line.trim().strip_prefix("## "))
        .map(|heading| heading.strip_prefix(&named).unwrap_or(heading))
        .collect()
}

/// First `## name version` or `## version` section from a changelog body.
#[must_use]
pub fn changelog_section_for(body: &str, name: &str, version: &str) -> Option<String> {
    let named = format!("## {name} {version}");
    let bare = format!("## {version}");
    let mut lines = body.lines();
    while let Some(line) = lines.next() {
        let heading = line.trim();
        if heading != named && heading != bare {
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

/// GitHub Release body: the matching changelog section for each package the
/// caller passes. Pass one package for a per-package Release; pass several
/// only when one Release covers them all.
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
/// Returns an error when a package is missing from the config.
/// It also returns one when a package's changelog is unreadable or has no
/// `## name version` or `## version` heading for it.
/// The latter error lists every such package.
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
/// A missing file is created with a `# Changelog` title.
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
