//! Which releases HEAD still has to make.
//!
//! A release is complete when the registry lists each package's version, and
//! its tag and its published Release exist, with every declared asset.
//! `release` creates a draft with no tag first and publishes it after every
//! upload, which creates the tag.
//! A draft is incomplete, and `release` run again publishes it.
//! A published Release that lacks an asset is incomplete too, unless GitHub
//! keeps it immutable.
//! An immutable Release takes no asset, so it counts complete with a
//! [`Shortfall`] to warn about.
//!
//! HEAD is the release reference.
//! The plan has the versions HEAD's manifests contain, whichever commit set
//! them, and no other version.
//! `status` lists them, and `release` releases them from HEAD.

use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    fmt,
    path::Path,
};

use anyhow::{Context, Result};
use bok::Builder;
use serde::Serialize;
use verctl_core::{
    bump,
    config::{Config, MacosSigning, PackageSpec},
    driver::Driver,
    registry_token::{NewCrates, RegistryToken},
    stop,
};
use verctl_git::{self as git, VersionCommit};
use verctl_github::{self as github, ReleaseList, ReleaseState};
use verctl_registry::{self as registry, Check, IndexStatus};

use crate::{
    assets::MatrixTarget,
    forge, publish,
    publisher::{self, Upload},
};

mod cargo;
mod head;
mod state;
mod targets;

use cargo::cargo_packages_at;
pub(crate) use cargo::publishable_package_name;
use head::HeadAssets;
pub use state::write_github_output;
#[cfg(test)]
use state::{PackageState, group, state_of};
use state::{Registry, group_with, state_of_with};
#[cfg(test)]
use targets::DeclaredTargets;
#[cfg(test)]
use targets::checked_targets;
use targets::{
    checked_bundle, checked_targets_with, declared_at, package_published_at, packslip_declared_at,
};

/// The incomplete releases of the versions HEAD has, and the assets missing
/// from them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Plan {
    /// The commits with incomplete releases: HEAD, or none.
    pub commits: Vec<Commit>,
    /// Asset jobs to run: one per missing target.
    pub assets: Vec<AssetJob>,
    /// Published Releases that are immutable and lack declared assets. They
    /// count complete, and no asset job is planned for them.
    pub shortfalls: Vec<Shortfall>,
    /// Releases whose registries list some, but not all, of their uploads.
    pub partials: Vec<Partial>,
    /// Workspace member crate names that did not exist at their package's
    /// already-tagged release commit and were skipped when checking that tag.
    pub(crate) post_tag_members: BTreeSet<String>,
}

/// A release whose registries list some, but not all, of the uploads that
/// have a registry check, such as a run that crates.io stopped with a 429
/// partway through.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Builder)]
#[bok(no_to_builder)]
#[non_exhaustive]
pub struct Partial {
    /// The release tag.
    pub tag: String,
    /// The uploads with a registry check that their registry lists. `None`
    /// when a lookup after the first unlisted upload failed, so the count is
    /// not known; the plan still lists the release as incomplete.
    pub live: Option<usize>,
    /// Every upload with a registry check under the tag's packages. A
    /// workspace package counts each member.
    pub total: usize,
    /// What they are, plural: the publisher's noun when every package under
    /// the tag shares it, such as `crates`, and `packages` otherwise.
    pub noun: String,
    /// The stop record of the tag's draft, as the last run that failed an
    /// upload wrote it. Display only.
    pub stop: stop::Record,
}

/// A published, immutable Release that lacks declared assets.
///
/// GitHub refuses a new asset on it and never lets it be unpublished, so only
/// a later version can ship what it lacks ([immutable releases]).
///
/// [immutable releases]: https://docs.github.com/en/code-security/supply-chain-security/understanding-your-software-supply-chain/immutable-releases
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Shortfall {
    /// The release tag.
    pub tag: String,
    /// The file names of the declared assets it lacks.
    pub assets: Vec<String>,
}

impl fmt::Display for Shortfall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "release {tag} is published and immutable without {assets}; a later version must ship them",
            tag = self.tag,
            assets = self.assets.join(", ")
        )
    }
}

impl Plan {
    /// Whether nothing is left to release.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.commits.is_empty()
    }

    /// The pending commit at `sha`, if any.
    #[must_use]
    pub fn at(&self, sha: &str) -> Option<&Commit> {
        self.commits
            .iter()
            .find(|commit| commit.sha.eq_ignore_ascii_case(sha))
    }
}

/// A commit and the packages it still has to release.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Commit {
    /// Full hex SHA of the commit.
    pub sha: String,
    /// The incomplete packages released at this commit.
    pub packages: Vec<Package>,
    /// The file names of the assets this commit's Release is expected to
    /// contain, drafts and missing ones alike. The workflow hands them to each
    /// leg, which declares exactly these.
    pub declared: Vec<String>,
}

/// A package whose release is incomplete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Package {
    /// Package name.
    pub name: String,
    /// The version HEAD's manifest has.
    pub version: String,
    /// Whether the registry already lists the version or, for an upload with
    /// no registry check, its tag or its published Release exists. Only the
    /// Release or its assets are then left, such as a draft waiting to be
    /// published, and `release` runs no upload for it.
    #[serde(skip)]
    pub listed: bool,
}

/// One asset job: a target whose assets the Release lacks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Builder)]
#[bok(no_to_builder)]
#[non_exhaustive]
pub struct AssetJob {
    /// The commit the job checks out.
    pub commit: String,
    /// The target id, such as `darwin-arm64`.
    pub id: String,
    /// The machine labels the job runs on.
    pub labels: Vec<String>,
    /// The release tag the assets upload to.
    pub tag: String,
    /// The primary asset file name, which `release asset` writes beside the
    /// config's root, so a job can hand a single file on without parsing
    /// output.
    pub asset: String,
    /// Every asset file name staged by this target (one entry for archive and
    /// single-file raw targets, multiple for multi-file `raw` `outputs`).
    pub assets: Vec<String>,
    /// Newline-separated root-anchored paths matching every staged file of
    /// this target, ready for `actions/upload-artifact` and
    /// `actions/attest-build-provenance`.
    pub asset_paths: String,
    /// macOS Developer ID signing mode for this target (`none`, `app`, or
    /// `installer`).
    pub macos_signing: MacosSigning,
    /// Rust target triple for this job (for example,
    /// `x86_64-unknown-linux-musl`), or empty for a custom target.
    pub triple: String,
    /// How long the job may run, in minutes: four of the target's
    /// `timeout_minutes` plus 30.
    pub job_timeout_minutes: u64,
}

/// Whether declared release assets count toward completeness.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Assets {
    /// Declared assets must be present on the Release.
    #[default]
    Include,
    /// Leave declared assets out of the completeness check and draft.
    Skip,
}

/// Find every incomplete release of a version HEAD's manifests contain.
///
/// The plan commit is HEAD for every package. A release tag only has to sit at
/// HEAD or at a first-parent commit at the same version, so a finished
/// release whose tag names an older commit stays complete.
///
/// A package at `0.0.0` is left out before any lookup: it has never been
/// released, and its first release is the `0.0.1` a Version PR prepares (see
/// [`bump::unreleased`]).
/// A crates.io package at `0.0.0` (standalone or Cargo workspace) joins the
/// plan in two cases, and is then planned as any other incomplete version with
/// no binary assets owed, so its draft Release publishes last and creates its
/// tag:
///
/// - crates.io already lists `0.0.0` for at least one crate, as a first publish
///   left it, and no crate exists on crates.io without `0.0.0`;
/// - `new_crates` allows at least one missing crate and no crate exists on
///   crates.io without `0.0.0`, so the run creates them (`release --new`).
///
/// Every package is planned at HEAD, whichever commit set its version.
/// A version HEAD's manifests do not contain is never looked up.
///
/// With `assets` set to [`Assets::Skip`], declared assets do not count
/// toward completeness, so a repository that turns assets off still reaches
/// nothing to release.
/// A non-empty `declared_assets` keeps only the targets whose tarball it names,
/// as `release --declared-assets` does.
///
/// A config with no packages, such as one that only vendors, has nothing to
/// release, so `status` works there without a lookup.
///
/// A registry `query` runs with `registry_token` when one is given, as in
/// `release`, because a private registry needs the same credential to answer.
/// `status` has none. An npm check against GitHub Packages
/// (`https://npm.pkg.github.com`) falls back to `token` when `registry_token`
/// is absent, and never forwards `token` to any other registry. A crates.io
/// crate is read from the sparse index at `crates_io_index`.
///
/// # Errors
///
/// Returns an error when:
///
/// - a package's version, driver, or publisher cannot be resolved;
/// - HEAD cannot be read (see [`git::head_sha`]);
/// - the repository has no GitHub `origin`;
/// - a registry or GitHub lookup fails.
///
/// A lookup that cannot run is a [`verctl_core::lookup::Unavailable`]. It
/// covers a missing GitHub repository, no answer from GitHub or a registry, and
/// a walk that reaches a shallow clone's boundary.
///
/// It also returns an error when a package's tag names the wrong commit. The
/// right commit is HEAD, or another commit HEAD contains at the same version
/// (see [`git::tagged_commit`]). Counting a release tagged in the wrong place
/// as complete would hide it.
///
/// `list` has the Releases list for every tag the plan looks up, so a
/// run that goes on to release reads it once.
#[bok::builder]
pub fn pending(
    config: &Config,
    config_path: &Path,
    root: &Path,
    token: &str,
    assets: Assets,
    declared_assets: &[String],
    registry_token: Option<&RegistryToken>,
    crates_io_index: &str,
    new_crates: &NewCrates,
    list: &ReleaseList,
) -> Result<Plan> {
    if config.packages.is_empty() {
        return Ok(Plan::default());
    }
    let planned = publish::plan(config, root)?;
    let repo = forge::repo(root)?;
    let head = git::head_sha(root)?;
    let HeadAssets {
        targets,
        external,
        macos_signing,
        job_timeout_minutes,
        outputs,
        root_prefix,
        bundle,
        tag: assets_tag,
    } = head::resolve(config, root, assets, declared_assets)?;
    let env = registry_token.map(RegistryToken::env);
    let env = env.as_slice();
    let mut states = Vec::new();
    let mut releases: BTreeMap<String, ReleaseState> = BTreeMap::new();
    let mut counts: BTreeMap<String, Count> = BTreeMap::new();
    let mut post_tag_members: BTreeSet<String> = BTreeSet::new();
    let primary = config.packages.first().map(|spec| spec.name.as_str());
    for entry in &planned.packages {
        let spec = config.find(&entry.name)?;
        let zero = bump::unreleased(&entry.version);
        if zero && !zero_planned(config, root, spec, entry, crates_io_index, new_crates)? {
            continue;
        }
        let driver = spec.resolve(config, root)?;
        let (tag, title) =
            if zero { zero_tag(config, root, entry)? } else { tag_of(&planned, entry)? };
        let release = match releases.entry(tag.clone()) {
            Entry::Occupied(found) => found.into_mut(),
            Entry::Vacant(slot) => {
                let state =
                    github::release_state_for(token, &repo, slot.key(), &title, &head, list)?;
                slot.insert(state)
            }
        };
        let release_commit =
            resolve_release_commit(root, spec, entry, &driver, &tag, &head, release)?;
        let commit = VersionCommit::new(head.clone(), 0);
        let count = release
            .draft
            .then(|| counts.entry(tag.clone()).or_default());
        let asked = QueryContext {
            index: crates_io_index,
            env,
            token: registry_token.map(|tok| tok.env().1),
            github_token: (!token.is_empty()).then_some(token),
        };
        let tagged_at =
            (!release_commit.eq_ignore_ascii_case(&head)).then_some(release_commit.as_str());
        let lookup = RegistryLookup {
            config,
            config_path,
            root,
            tagged_at,
            asked,
        };
        let listed = registry_lists(&lookup, spec, entry, release, count, &mut post_tag_members)?;
        let is_primary = Some(entry.name.as_str()) == primary;
        let head_targets: &[MatrixTarget] = if is_primary { &targets } else { &[] };
        let declared = checked_targets_with(head_targets, &outputs, &release.assets, || {
            declared_at(root, config_path, &release_commit)
        })?;
        let carried = if is_primary { bundle } else { None };
        let owed = checked_bundle(carried, &release.assets, || {
            packslip_declared_at(root, config_path, &release_commit)
        })?;
        let presence = if listed { Registry::Listed } else { Registry::Missing };
        states.push(
            state_of_with()
                .entry(entry)
                .commit(commit)
                .presence(presence)
                .release(release)
                .declared(&declared)
                .outputs(&outputs)
                .assets_tag(&assets_tag)
                .maybe_bundle(owed)
                .call(),
        );
    }
    let partials = counts
        .into_iter()
        .filter_map(|(tag, count)| {
            let stop = releases.get(&tag).map(|release| release.stop.clone())?;
            count.partial(tag, stop)
        })
        .collect();
    Ok(Plan {
        partials,
        post_tag_members,
        ..group_with(
            states,
            &external,
            &macos_signing,
            &job_timeout_minutes,
            &outputs,
            root_prefix.as_deref(),
        )
    })
}

/// The uploads with a registry check under one tag whose Release is a
/// draft, so a run has started, and how many are live.
#[derive(Default)]
struct Count {
    live: usize,
    total: usize,
    nouns: Vec<String>,
    /// An upload under the tag is unlisted.
    unlisted: bool,
    /// A lookup after the first unlisted upload failed, so `live` is not
    /// known.
    uncounted: bool,
}

impl Count {
    /// Ask `check` whether it lists `version`, for an upload whose publisher
    /// calls it `noun`, and count the answer.
    ///
    /// Until an upload is unlisted, a failed lookup fails the plan, as the
    /// lookup of a release that has not started does. After it, the release
    /// is known to be incomplete, so a failed lookup only leaves the count
    /// unknown and that upload unlisted. The tag's later uploads are still
    /// asked, so a package that shares the tag and is live reads as listed.
    fn ask(
        &mut self,
        check: &Check,
        version: &str,
        asked: QueryContext<'_>,
        noun: &str,
    ) -> Result<bool> {
        self.total += 1;
        if !self.nouns.iter().any(|known| known == noun) {
            self.nouns.push(noun.to_owned());
        }
        let live =
            match check.lists_with_token(asked.index, version, asked.env, asked.token_for(check)) {
                Ok(live) => live,
                Err(_) if self.unlisted => {
                    self.uncounted = true;
                    return Ok(false);
                }
                Err(error) => return Err(error),
            };
        if live {
            self.live += 1;
        } else {
            self.unlisted = true;
        }
        Ok(live)
    }

    /// The partial release of `tag`: at least one upload live, and either
    /// some not live or a count left unknown. With no upload known to be
    /// live, nothing shows the release is partial.
    fn partial(self, tag: String, stop: stop::Record) -> Option<Partial> {
        let noun = match self.nouns.as_slice() {
            [one] => format!("{one}s"),
            _ => "packages".to_owned(),
        };
        let live = (!self.uncounted).then_some(self.live);
        (self.live > 0 && (self.uncounted || self.live < self.total)).then_some(Partial {
            tag,
            live,
            total: self.total,
            noun,
            stop,
        })
    }
}

/// The commit that owns `release`'s tag, or `head` when untagged or at `head`.
fn resolve_release_commit(
    root: &Path,
    spec: &PackageSpec,
    entry: &publish::Entry,
    driver: &Driver,
    tag: &str,
    head: &str,
    release: &ReleaseState,
) -> Result<String> {
    let Some(named) = &release.tag else {
        return Ok(head.to_owned());
    };
    if named.eq_ignore_ascii_case(head) {
        return Ok(head.to_owned());
    }
    Ok(
        git::tagged_commit(root, &root.join(&spec.path), named, &|raw: &str| {
            version_in(driver, raw)
        })?
        .with_context(|| {
            format!(
                "tag {tag} names {named}: not HEAD {head} and not a first-parent commit \
                 at {}@{}",
                entry.name, entry.version
            )
        })?
        .sha,
    )
}

/// The version `driver` reads from one revision of a manifest, or `None` when
/// that revision contains none.
pub(crate) fn version_in(driver: &Driver, raw: &str) -> Option<String> {
    driver
        .read(raw)
        .ok()
        .map(|version| version.trim().to_owned())
}

/// Whether a package at `0.0.0` joins the plan.
///
/// Every upload must target crates.io (standalone or Cargo workspace), no
/// crate may already exist on crates.io without `0.0.0`, and every crate
/// missing from crates.io must be allowed by `new_crates`.
pub(crate) fn zero_planned(
    config: &Config,
    root: &Path,
    spec: &PackageSpec,
    entry: &publish::Entry,
    index: &str,
    new_crates: &NewCrates,
) -> Result<bool> {
    if entry.argv.is_empty() {
        return Ok(false);
    }
    let uploads = publisher::uploads(config, spec, root, entry)?;
    if uploads.is_empty() {
        return Ok(false);
    }
    for upload in &uploads {
        let Check::CratesIo { name } = &upload.check else {
            return Ok(false);
        };
        match registry::crates_io_listing(index, name, &upload.version)? {
            IndexStatus::Listed => {}
            IndexStatus::NoCrate if new_crates.allows(name) => {}
            IndexStatus::NoCrate | IndexStatus::Unlisted => return Ok(false),
        }
    }
    Ok(true)
}

/// The tag and title `release` creates for `entry`, a package at `0.0.0` that
/// the plan has ([`publish::zero_tags`]).
fn zero_tag(config: &Config, root: &Path, entry: &publish::Entry) -> Result<(String, String)> {
    let workdir = git::workdir_covering(root);
    let roots = workdir.as_deref().map(|repo| (root, repo));
    publish::zero_tags(config, &[entry], roots)?
        .into_iter()
        .next()
        .map(|plan| (plan.tag, plan.title))
        .with_context(|| format!("no release tag for {}", entry.name))
}

/// The tag and title `release` would create for `entry`.
fn tag_of(planned: &publish::Plan, entry: &publish::Entry) -> Result<(String, String)> {
    planned
        .tags
        .iter()
        .find(|tag| tag.packages.iter().any(|named| named.name == entry.name))
        .map(|tag| (tag.tag.clone(), tag.title.clone()))
        .with_context(|| format!("no release tag for {}", entry.name))
}

/// Publishable Cargo `[package].name` values that `package_name` uploaded to
/// crates.io at tagged commit `sha`.
///
/// Returns an empty set when the config at `sha` kept `package_name`
/// release-only (`publisher = "none"`, `marker = true`, or absent).
/// Switching a tagged release-only package to crates.io then treats its crates
/// as new, leaving the old tag closed and unblocking the next Version PR.
pub(crate) fn published_cargo_packages_at(
    root: &Path,
    config_path: &Path,
    sha: &str,
    package_name: &str,
    spec_manifest: &Path,
) -> Result<BTreeSet<String>> {
    if !package_published_at(root, config_path, sha, package_name)? {
        return Ok(BTreeSet::new());
    }
    cargo_packages_at(root, sha, spec_manifest)
}

/// Repository and registry lookup inputs shared across a package's uploads.
struct RegistryLookup<'a> {
    config: &'a Config,
    config_path: &'a Path,
    root: &'a Path,
    tagged_at: Option<&'a str>,
    asked: QueryContext<'a>,
}

/// Whether the registry has `entry`'s version: for a workspace package, every
/// member's.
///
/// With no `count`, the answer stops at the first unlisted upload. A `count`
/// is given when the tag's Release is a draft: a run has started, so every
/// upload is asked and counted, for `status` to report the release as
/// partial (see [`Count::ask`]).
///
/// A package with no registry counts as listed. An upload with no check
/// counts as listed once its tag or its published Release exists: `release`
/// publishes the draft, which creates the tag, only after every upload, so
/// either is the record. GitHub can serve the tag a moment after the Release,
/// so a published Release whose tag is not served yet counts too.
///
/// Each check reads where `asked` points, as [`Check::lists`]
/// describes.
///
/// When `tagged_at` names an earlier commit whose tag already exists, a Cargo
/// workspace member added after that commit did not exist at the tagged
/// release and is not owed by it. That matches [`checked_targets`] and
/// [`checked_bundle`] so adding a workspace crate never reopens an already
/// tagged release or blocks the next Version PR.
fn registry_lists(
    lookup: &RegistryLookup<'_>,
    spec: &PackageSpec,
    entry: &publish::Entry,
    release: &ReleaseState,
    count: Option<&mut Count>,
    post_tag_members: &mut BTreeSet<String>,
) -> Result<bool> {
    if entry.argv.is_empty() {
        return Ok(true);
    }
    let uploads = publisher::uploads(lookup.config, spec, lookup.root, entry)?;
    let spec_manifest = lookup.root.join(&spec.path);
    let existed_crates = match lookup.tagged_at {
        Some(sha)
            if uploads
                .iter()
                .any(|upload| matches!(upload.check, Check::CratesIo { name: _ })) =>
        {
            Some(published_cargo_packages_at(
                lookup.root,
                lookup.config_path,
                sha,
                &spec.name,
                &spec_manifest,
            )?)
        }
        Some(_) | None => None,
    };
    uploads_listed_with(
        &uploads,
        &entry.noun,
        release,
        lookup.asked,
        count,
        |upload| {
            let Some(known) = &existed_crates else {
                return Ok(true);
            };
            let Check::CratesIo { name } = &upload.check else {
                return Ok(true);
            };
            if known.contains(name) {
                Ok(true)
            } else {
                post_tag_members.insert(name.clone());
                Ok(false)
            }
        },
    )
}

/// Where a registry check reads: the crates.io sparse index for a crate, the
/// variables a `query` runs with, an optional explicit registry token, and the
/// resolved GitHub token for exact-origin GitHub Packages npm checks.
#[derive(Clone, Copy)]
struct QueryContext<'a> {
    index: &'a str,
    env: &'a [(&'a str, &'a str)],
    token: Option<&'a str>,
    github_token: Option<&'a str>,
}

impl<'a> QueryContext<'a> {
    fn token_for(self, check: &Check) -> Option<&'a str> {
        check.bearer_token(self.token, self.github_token)
    }
}

#[cfg(test)]
const PUBLIC: QueryContext<'static> = QueryContext {
    index: registry::CRATES_IO_INDEX,
    env: &[],
    token: None,
    github_token: None,
};

/// Whether every one of `uploads` is listed, as [`registry_lists`] answers
/// it.
#[cfg(test)]
fn uploads_listed(
    uploads: &[Upload],
    noun: &str,
    release: &ReleaseState,
    asked: QueryContext<'_>,
    count: Option<&mut Count>,
) -> Result<bool> {
    uploads_listed_with(uploads, noun, release, asked, count, |_| Ok(true))
}

/// [`uploads_listed`], skipping uploads that `existed` reports were added
/// after an already-tagged release commit before checking registries or
/// updating `count`.
fn uploads_listed_with(
    uploads: &[Upload],
    noun: &str,
    release: &ReleaseState,
    asked: QueryContext<'_>,
    mut count: Option<&mut Count>,
    mut existed: impl FnMut(&Upload) -> Result<bool>,
) -> Result<bool> {
    let mut listed = true;
    for upload in uploads {
        if !existed(upload)? {
            continue;
        }
        let live = match (&upload.check, count.as_deref_mut()) {
            (Check::Unchecked, _) => release.tag.is_some() || (release.release && !release.draft),
            (
                check @ (Check::CratesIo { name: _ }
                | Check::Npm {
                    registry: _,
                    name: _,
                }
                | Check::Query { argv: _, dir: _ }),
                None,
            ) => check.lists_with_token(
                asked.index,
                &upload.version,
                asked.env,
                asked.token_for(check),
            )?,
            (
                check @ (Check::CratesIo { name: _ }
                | Check::Npm {
                    registry: _,
                    name: _,
                }
                | Check::Query { argv: _, dir: _ }),
                Some(count),
            ) => count.ask(check, &upload.version, asked, noun)?,
        };
        listed &= live;
        if !listed && count.is_none() {
            return Ok(false);
        }
    }
    Ok(listed)
}

#[cfg(test)]
mod tests;
