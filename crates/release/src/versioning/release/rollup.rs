//! Prerelease promotion rollup resolution (`prerelease_only`, `supersedes`,
//! and `stable_summary`) plus cycle detection for `_.supersedes`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Result, bail};
use verctl_core::changelog::{SupersededEntry, VersionPrRollup};
use verctl_core::fragment::Fragment;

/// One surviving fragment after promotion rollup resolution.
pub(super) struct ResolvedEntry<'a> {
    pub(super) fragment: &'a Fragment,
    pub(super) summary: &'a str,
    pub(super) superseded_paths: Vec<&'a Path>,
}

/// Output of [`resolve_promotion`]: surviving entries in chronological order
/// plus audit counts for the Version PR body.
pub(super) struct RollupOutput<'a> {
    pub(super) entries: Vec<ResolvedEntry<'a>>,
    pub(super) stats: VersionPrRollup,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VisitState {
    Visiting,
    Done,
}

/// Validate that `_.supersedes` references across `fragments` form no cycle.
///
/// # Errors
///
/// Returns an error naming the cycle (`a -> b -> a`) when a cycle exists.
pub fn validate_supersedes_graph(fragments: &[Fragment]) -> Result<()> {
    let mut edges: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for fragment in fragments {
        let Some(stem) = fragment.stem() else {
            continue;
        };
        let entry = edges.entry(stem).or_default();
        for target in &fragment.meta.supersedes {
            entry.push(target.as_str());
        }
    }
    let mut marks: BTreeMap<&str, VisitState> = BTreeMap::new();
    let mut stack: Vec<&str> = Vec::new();
    for &node in edges.keys() {
        if let Err(cycle) = dfs_supersedes(node, &edges, &mut marks, &mut stack) {
            bail!(
                "fragment `_.supersedes` forms a cycle: {}",
                cycle.join(" -> ")
            );
        }
    }
    Ok(())
}

fn dfs_supersedes<'a>(
    node: &'a str,
    edges: &BTreeMap<&'a str, Vec<&'a str>>,
    marks: &mut BTreeMap<&'a str, VisitState>,
    stack: &mut Vec<&'a str>,
) -> Result<(), Vec<&'a str>> {
    match marks.get(node).copied() {
        Some(VisitState::Done) => return Ok(()),
        Some(VisitState::Visiting) => {
            let start = stack
                .iter()
                .position(|&seen| seen == node)
                .unwrap_or_default();
            let mut cycle = stack.get(start..).unwrap_or_default().to_vec();
            cycle.push(node);
            return Err(cycle);
        }
        None => {}
    }
    marks.insert(node, VisitState::Visiting);
    stack.push(node);
    if let Some(targets) = edges.get(node) {
        for &target in targets {
            dfs_supersedes(target, edges, marks, stack)?;
        }
    }
    stack.pop();
    marks.insert(node, VisitState::Done);
    Ok(())
}

/// Resolve recovered candidate and pending fragments for one package moving
/// from a prerelease to a stable release.
///
/// Drops `prerelease_only` fragments, omits fragments superseded by an active
/// fragment while collecting their paths onto the superseding entry (so pull
/// request links merge), and substitutes `stable_summary` when present.
///
/// # Errors
///
/// Returns an error when `_.supersedes` contains a cycle.
pub(super) fn resolve_promotion<'a>(fragments: &[&'a Fragment]) -> Result<RollupOutput<'a>> {
    let owned_check: Vec<Fragment> = fragments
        .iter()
        .map(|fragment| (*fragment).clone())
        .collect();
    validate_supersedes_graph(&owned_check)?;
    let mut prerelease_only = 0usize;
    let mut omitted_stems = Vec::new();
    let mut active: Vec<&'a Fragment> = Vec::new();
    for &fragment in fragments {
        if fragment.meta.prerelease_only {
            prerelease_only += 1;
            if let Some(stem) = fragment.stem() {
                omitted_stems.push(stem.to_owned());
            }
            continue;
        }
        active.push(fragment);
    }
    let mut superseded_by: BTreeMap<&str, usize> = BTreeMap::new();
    for (idx, fragment) in active.iter().enumerate() {
        for target in &fragment.meta.supersedes {
            superseded_by.insert(target.as_str(), idx);
        }
    }
    let mut superseded_indices = BTreeSet::new();
    let mut superseded_fragments = Vec::new();
    let mut merged_paths: BTreeMap<usize, Vec<&'a Path>> = BTreeMap::new();
    for (idx, fragment) in active.iter().enumerate() {
        if let Some(stem) = fragment.stem()
            && let Some(&winner_idx) = superseded_by.get(stem)
            && winner_idx != idx
        {
            superseded_indices.insert(idx);
            let by_stem = active
                .get(winner_idx)
                .copied()
                .and_then(Fragment::stem)
                .unwrap_or("?")
                .to_owned();
            superseded_fragments.push(SupersededEntry {
                stem: stem.to_owned(),
                by_stem,
            });
            merged_paths
                .entry(winner_idx)
                .or_default()
                .push(fragment.path.as_path());
        }
    }
    let superseded = superseded_indices.len();
    let mut entries = Vec::new();
    for (idx, &fragment) in active.iter().enumerate() {
        if superseded_indices.contains(&idx) {
            continue;
        }
        let summary = fragment
            .meta
            .stable_summary
            .as_deref()
            .unwrap_or(fragment.summary.as_str());
        let superseded_paths = merged_paths.remove(&idx).unwrap_or_default();
        entries.push(ResolvedEntry {
            fragment,
            summary,
            superseded_paths,
        });
    }
    let kept = entries.len();
    Ok(RollupOutput {
        entries,
        stats: VersionPrRollup {
            kept,
            superseded,
            prerelease_only,
            superseded_fragments,
            omitted_stems,
        },
    })
}
