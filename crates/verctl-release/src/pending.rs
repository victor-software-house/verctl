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

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;

use anyhow::{Context, Result};
use ctl_core::input::Input;
use glob::{MatchOptions, Pattern};
use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use toml_edit::{Array, DocumentMut, Item};
use verctl_core::config::{self, Config, PackageSpec};
use verctl_core::driver::Driver;
use verctl_core::registry_token::{NewCrates, RegistryToken};
use verctl_core::{bump, stop};
use verctl_git::{self as git, VersionCommit};
use verctl_github::{self as github, ReleaseList, ReleaseState};
use verctl_registry::{self as registry, Check};

use crate::assets::MatrixTarget;
use crate::publisher::Upload;
use crate::{forge, publish, publisher};

mod head;
use head::HeadAssets;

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
#[derive(Debug, Clone, PartialEq, Eq)]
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

/// One asset job: a target whose tarball the Release lacks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct AssetJob {
    /// The commit the job checks out.
    pub commit: String,
    /// The target id, such as `darwin-arm64`.
    pub id: String,
    /// The machine labels the job runs on.
    pub labels: Vec<String>,
    /// The release tag the tarball is uploaded to.
    pub tag: String,
    /// The tarball's file name, which `release asset` writes beside the
    /// config's root, so a job can hand the file on without parsing output.
    pub asset: String,
}

/// One package's state, before grouping.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PackageState {
    package: Package,
    commit: VersionCommit,
    complete: bool,
    missing_assets: Vec<MatrixTarget>,
    /// The tag the missing assets upload to.
    assets_tag: String,
    /// Set when the Release is published, immutable, and lacks declared
    /// assets: it is complete, and an asset job could not upload them.
    shortfall: Option<Shortfall>,
    /// The file names of every asset the Release is checked for.
    declared: Vec<String>,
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
/// A standalone crates.io package at `0.0.0` joins the plan in two cases, and
/// is then planned as any other incomplete version, so its draft Release
/// publishes last and creates its tag:
///
/// - crates.io lists that version, as a first publish left it, and the tag does
///   not exist yet;
/// - `new_crates` allows the crate and crates.io lacks it, so the run creates
///   it (`release --new`).
///
/// A workspace member releases with its group and is unaffected.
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
/// `status` has none. A crates.io crate is read from the sparse index at
/// `crates_io_index`.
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
#[expect(
    clippy::too_many_arguments,
    reason = "each argument is one input of the plan; a struct would be built once per call"
)]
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
        bundle,
        tag: assets_tag,
    } = head::resolve(config, root, assets, declared_assets)?;
    let env = registry_token.map(RegistryToken::env);
    let env = env.as_slice();
    let mut states = Vec::new();
    let mut releases: BTreeMap<String, ReleaseState> = BTreeMap::new();
    let mut counts: BTreeMap<String, Count> = BTreeMap::new();
    let mut post_tag_members: BTreeSet<String> = BTreeSet::new();
    for (index, (spec, entry)) in config.packages.iter().zip(&planned.packages).enumerate() {
        let zero = bump::unreleased(&entry.version);
        if zero && !zero_planned(config, root, spec, entry, crates_io_index, new_crates)? {
            continue;
        }
        let driver = spec.resolve(config, root)?;
        let (tag, title) = if zero {
            zero_tag(config, entry)?
        } else {
            tag_of(&planned, entry)?
        };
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
        };
        let tagged_at =
            (!release_commit.eq_ignore_ascii_case(&head)).then_some(release_commit.as_str());
        let listed = registry_lists(
            config,
            root,
            spec,
            entry,
            release,
            tagged_at,
            asked,
            count,
            &mut post_tag_members,
        )?;
        let head_targets: &[MatrixTarget] = if index == 0 { &targets } else { &[] };
        let declared = checked_targets(head_targets, &release.assets, || {
            declared_at(root, config_path, &release_commit)
        })?;
        let carried = if index == 0 { bundle } else { None };
        let owed = checked_bundle(carried, &release.assets, || {
            packslip_declared_at(root, config_path, &release_commit)
        })?;
        let presence = if listed {
            Registry::Listed
        } else {
            Registry::Missing
        };
        states.push(state_of(
            entry,
            commit,
            presence,
            release,
            &declared,
            &assets_tag,
            owed,
        ));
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
        ..group_with(states, &external)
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
        let live = match check.lists(asked.index, version, asked.env) {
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

/// The asset targets a release is checked for. HEAD declares `targets`, and
/// the release is checked only for those its release commit declared too. A
/// target added after the release never reopens it.
///
/// A release that already contains every target's asset is checked for them
/// all. `declared` is then never called, so its old config never has to parse.
/// Otherwise `declared` gives the target ids the release commit's config
/// declared, and `None` for a commit with no config, which is checked for no
/// asset.
fn checked_targets(
    targets: &[MatrixTarget],
    assets: &[String],
    declared: impl FnOnce() -> Result<Option<Vec<String>>>,
) -> Result<Vec<MatrixTarget>> {
    if targets.iter().all(|target| assets.contains(&target.asset)) {
        return Ok(targets.to_vec());
    }
    let ids = declared()?.unwrap_or_default();
    Ok(targets
        .iter()
        .filter(|target| ids.contains(&target.id))
        .cloned()
        .collect())
}

/// The bundle a release is checked for: HEAD declares `bundle`, and the
/// release is checked for it when it already contains it, or when its version
/// commit set `packslip` too, which `declared` reads. A release that shipped
/// before `packslip` stays complete.
fn checked_bundle<'a>(
    bundle: Option<&'a str>,
    assets: &[String],
    declared: impl FnOnce() -> Result<bool>,
) -> Result<Option<&'a str>> {
    let Some(name) = bundle else {
        return Ok(None);
    };
    if assets.iter().any(|existing| existing == name) || declared()? {
        return Ok(Some(name));
    }
    Ok(None)
}

/// The asset target ids the config at `path` declared at commit `sha`, or
/// `None` when that commit has no file there. `path` is the config this run
/// loaded, so a nested or renamed config is read where it lives.
fn declared_at(root: &Path, path: &Path, sha: &str) -> Result<Option<Vec<String>>> {
    Ok(declared_config_at(root, path, sha)?
        .map(|declared| declared.assets.map_or_default(|assets| assets.0)))
}

/// Whether the config at `path` set `packslip` at commit `sha`, and `false`
/// when that commit has no file there. A Release is checked for the bundle
/// only if its version commit declared it, so adding `packslip` later never
/// reopens a Release that shipped without one.
fn packslip_declared_at(root: &Path, path: &Path, sha: &str) -> Result<bool> {
    Ok(declared_config_at(root, path, sha)?.is_some_and(|declared| declared.packslip.is_some()))
}

fn declared_config_at(root: &Path, path: &Path, sha: &str) -> Result<Option<DeclaredTargets>> {
    let path = path
        .canonicalize()
        .with_context(|| format!("resolve {}", path.display()))?;
    let Some(raw) = git::file_at(root, sha, &path)? else {
        return Ok(None);
    };
    let declared: DeclaredTargets = Input::new(format!("{} at {sha}", path.display()), &raw)
        .parse()
        .with_context(|| format!("the asset targets of {} at commit {sha}", path.display()))?;
    Ok(Some(declared))
}

/// The asset target ids an old revision of the config contains, and nothing
/// else. It is read without the current schema: a key that a later verctl
/// renamed or removed must not stop an old release from being judged. Unknown
/// keys are ignored here and only here.
#[derive(Deserialize)]
struct DeclaredTargets {
    /// `assets`, when the revision declares any.
    #[serde(default)]
    assets: Option<TargetIds>,
    /// `packslip`, when the revision sets it. Its value is not read.
    #[serde(default)]
    packslip: Option<IgnoredAny>,
}

/// The `assets` mapping of an old config, reduced to its target ids, in file
/// order. A target sits directly under `assets`, beside the settings
/// ([`config::Assets::SETTINGS`]), so every key that is not a setting is a
/// target. The fields of a target are not read.
struct TargetIds(Vec<String>);

impl<'de> Deserialize<'de> for TargetIds {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let keys = mapping_keys(deserializer)?;
        Ok(Self(
            keys.into_iter()
                .filter(|key| !config::Assets::SETTINGS.contains(&key.as_str()))
                .collect(),
        ))
    }
}

/// The keys of a mapping, each value skipped unread.
fn mapping_keys<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    struct Keys;
    impl<'de> Visitor<'de> for Keys {
        type Value = Vec<String>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a mapping of asset targets")
        }

        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut keys = Vec::new();
            while let Some(key) = map.next_key::<String>()? {
                map.next_value::<IgnoredAny>()?;
                keys.push(key);
            }
            Ok(keys)
        }
    }
    deserializer.deserialize_map(Keys)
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

/// Whether a package at `0.0.0` joins the plan: it is a standalone crates.io
/// crate, and either the index at `index` lists that version or `new_crates`
/// allows the crate and the index has no file for it.
pub(crate) fn zero_planned(
    config: &Config,
    root: &Path,
    spec: &PackageSpec,
    entry: &publish::Entry,
    index: &str,
    new_crates: &NewCrates,
) -> Result<bool> {
    if entry.argv.is_empty() || publisher::workspace_members(config, spec, root)?.is_some() {
        return Ok(false);
    }
    let uploads = publisher::uploads(config, spec, root, entry)?;
    let [
        Upload {
            check: Check::CratesIo { name },
            name: _,
            version: _,
            manifest: _,
            argv: _,
            workspace_deps: _,
        },
    ] = uploads.as_slice()
    else {
        return Ok(false);
    };
    Ok(
        match registry::crates_io_listing(index, name, &entry.version)? {
            registry::IndexStatus::Listed => true,
            registry::IndexStatus::NoCrate => new_crates.allows(name),
            registry::IndexStatus::Unlisted => false,
        },
    )
}

/// The tag and title `release` creates for `entry`, a package at `0.0.0` that
/// the plan has ([`publish::zero_tags`]).
fn zero_tag(config: &Config, entry: &publish::Entry) -> Result<(String, String)> {
    publish::zero_tags(config, &[entry])?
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
#[expect(
    clippy::too_many_arguments,
    reason = "internal helper passing the release lookup context and post-tag accumulator"
)]
fn registry_lists(
    config: &Config,
    root: &Path,
    spec: &PackageSpec,
    entry: &publish::Entry,
    release: &ReleaseState,
    tagged_at: Option<&str>,
    asked: QueryContext<'_>,
    count: Option<&mut Count>,
    post_tag_members: &mut BTreeSet<String>,
) -> Result<bool> {
    if entry.argv.is_empty() {
        return Ok(true);
    }
    let uploads = publisher::uploads(config, spec, root, entry)?;
    let spec_manifest = root.join(&spec.path);
    let existed_crates = match tagged_at {
        Some(sha)
            if uploads
                .iter()
                .any(|upload| matches!(upload.check, Check::CratesIo { name: _ })) =>
        {
            Some(cargo_packages_at(root, sha, &spec_manifest)?)
        }
        Some(_) | None => None,
    };
    uploads_listed_with(&uploads, &entry.noun, release, asked, count, |upload| {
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
    })
}

/// Every publishable Cargo `[package].name` that belonged to `spec_manifest`
/// at commit `sha`: the root `[package].name` when present, plus every member
/// matching `[workspace].members` minus `[workspace].exclude` (skipping
/// `publish = false` / `publish = []`).
///
/// Matching by crate name rather than current path handles single-crate to
/// workspace refactors and crates moved to another directory since `sha`. A
/// crate whose `[package].name` changed after `sha` is treated as a separate
/// package on crates.io and therefore counts as absent at `sha`.
pub(crate) fn cargo_packages_at(
    root: &Path,
    sha: &str,
    spec_manifest: &Path,
) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    let root_canon = root
        .canonicalize()
        .with_context(|| format!("resolve {}", root.display()))?;
    let canonical = spec_manifest
        .canonicalize()
        .with_context(|| format!("resolve {}", spec_manifest.display()))?;
    let Some(root_raw) = git::file_at(&root_canon, sha, &canonical)? else {
        return Ok(names);
    };
    let root_doc = root_raw
        .parse::<DocumentMut>()
        .with_context(|| format!("{} at commit {sha}", canonical.display()))?;
    if let Some(name) = publishable_package_name(&root_doc) {
        names.insert(name);
    }
    let Some(workspace) = root_doc.get("workspace").and_then(Item::as_table_like) else {
        return Ok(names);
    };
    let members = workspace_globs(workspace.get("members"))?;
    if members.is_empty() {
        return Ok(names);
    }
    let exclude = workspace_globs(workspace.get("exclude"))?;
    let spec_dir = canonical.parent().unwrap_or(&root_canon);
    let opts = MatchOptions {
        require_literal_separator: true,
        ..MatchOptions::new()
    };
    for (rel, raw) in git::files_named_at(&root_canon, sha, spec_dir, "Cargo.toml")? {
        let Some(member_dir) = Path::new(&rel).parent() else {
            continue;
        };
        if member_dir.as_os_str().is_empty() {
            continue;
        }
        let member_str = member_dir.to_string_lossy();
        if !members
            .iter()
            .any(|pat| pat.matches_with(&member_str, opts))
            || exclude.iter().any(|pat| {
                pat.matches_with(&member_str, opts) || member_dir.starts_with(pat.as_str())
            })
        {
            continue;
        }
        let Ok(document) = raw.parse::<DocumentMut>() else {
            continue;
        };
        if let Some(name) = publishable_package_name(&document) {
            names.insert(name);
        }
    }
    Ok(names)
}

fn publishable_package_name(document: &DocumentMut) -> Option<String> {
    let package = document.get("package")?.as_table_like()?;
    if let Some(publish) = package.get("publish") {
        if publish.as_bool() == Some(false) {
            return None;
        }
        if publish.as_array().is_some_and(Array::is_empty) {
            return None;
        }
    }
    package
        .get("name")
        .and_then(Item::as_str)
        .map(str::to_owned)
}

fn workspace_globs(item: Option<&Item>) -> Result<Vec<Pattern>> {
    let Some(array) = item.and_then(Item::as_array) else {
        return Ok(Vec::new());
    };
    let mut patterns = Vec::with_capacity(array.len());
    for value in array {
        if let Some(raw) = value.as_str() {
            let trimmed = raw.trim_start_matches("./").trim_end_matches('/');
            patterns
                .push(Pattern::new(trimmed).with_context(|| format!("workspace glob `{raw}`"))?);
        }
    }
    Ok(patterns)
}

/// Where a registry check reads: the crates.io sparse index for a crate, and
/// the variables a `query` runs with.
#[derive(Clone, Copy)]
struct QueryContext<'a> {
    index: &'a str,
    env: &'a [(&'a str, &'a str)],
}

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
            (check @ (Check::CratesIo { name: _ } | Check::Query { argv: _, dir: _ }), None) => {
                check.lists(asked.index, &upload.version, asked.env)?
            }
            (
                check @ (Check::CratesIo { name: _ } | Check::Query { argv: _, dir: _ }),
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

#[derive(Clone, Copy)]
enum Registry {
    Listed,
    Missing,
}

/// One package's state at its release commit.
///
/// A draft Release is incomplete even when it contains every declared asset:
/// the next `release` run publishes it. A published Release with every declared
/// asset is complete.
///
/// A published Release that lacks declared assets depends on whether GitHub
/// keeps it immutable:
///
/// - Immutable, it can take no asset, so it is complete and no asset job is
///   planned. The state carries a [`Shortfall`] for `status` and `release` to
///   warn about.
/// - Mutable, it is incomplete, and only the missing targets are planned.
///
/// `bundle` is the packslip bundle the Release is checked for, when its
/// version commit declared one. It counts as a declared asset, but no asset
/// job builds it: the publish job signs it from the tarballs.
fn state_of(
    entry: &publish::Entry,
    commit: VersionCommit,
    presence: Registry,
    release: &ReleaseState,
    declared: &[MatrixTarget],
    assets_tag: &str,
    bundle: Option<&str>,
) -> PackageState {
    let listed = matches!(presence, Registry::Listed);
    let missing: Vec<MatrixTarget> = declared
        .iter()
        .filter(|target| !release.assets.contains(&target.asset))
        .cloned()
        .collect();
    let missing_bundle =
        bundle.filter(|name| !release.assets.iter().any(|existing| existing == name));
    let published = release.release && !release.draft;
    let lacks = !missing.is_empty() || missing_bundle.is_some();
    let (missing_assets, missing_bundle, shortfall) = if published && release.immutable && lacks {
        let shortfall = Shortfall {
            tag: assets_tag.to_owned(),
            assets: missing
                .into_iter()
                .map(|target| target.asset)
                .chain(missing_bundle.map(str::to_owned))
                .collect(),
        };
        (Vec::new(), None, Some(shortfall))
    } else {
        (missing, missing_bundle, None)
    };
    PackageState {
        package: Package {
            name: entry.name.clone(),
            version: entry.version.clone(),
            listed,
        },
        commit,
        complete: listed
            && release.tag.is_some()
            && published
            && missing_assets.is_empty()
            && missing_bundle.is_none(),
        missing_assets,
        assets_tag: assets_tag.to_owned(),
        shortfall,
        declared: declared
            .iter()
            .map(|target| target.asset.clone())
            .chain(bundle.map(str::to_owned))
            .collect(),
    }
}

/// The incomplete packages at one commit, while grouping.
struct CommitBucket {
    packages: Vec<Package>,
    missing: Vec<(MatrixTarget, String)>,
    declared: Vec<String>,
}

/// Group incomplete packages by the commit that releases them. Assets belong
/// to the first package, so each asset job uploads to the tag of that
/// package's version. External targets stay in `declared` and release
/// completeness checks while being omitted from `pending.assets`.
#[cfg(test)]
fn group(states: Vec<PackageState>) -> Plan {
    group_with(states, &BTreeSet::new())
}

fn group_with(states: Vec<PackageState>, external: &BTreeSet<String>) -> Plan {
    let mut by_commit: BTreeMap<String, CommitBucket> = BTreeMap::new();
    let mut shortfalls = Vec::new();
    for mut state in states {
        shortfalls.extend(state.shortfall.take());
        if state.complete {
            continue;
        }
        let slot = by_commit
            .entry(state.commit.sha)
            .or_insert_with(|| CommitBucket {
                packages: Vec::new(),
                missing: Vec::new(),
                declared: Vec::new(),
            });
        slot.packages.push(state.package);
        slot.declared.extend(state.declared);
        let tag = state.assets_tag;
        slot.missing.extend(
            state
                .missing_assets
                .into_iter()
                .map(|target| (target, tag.clone())),
        );
    }
    let mut pending = Plan {
        shortfalls,
        ..Plan::default()
    };
    for (sha, at) in by_commit {
        pending.assets.extend(
            at.missing
                .into_iter()
                .filter(|(target, _)| !external.contains(&target.id))
                .map(|(target, tag)| AssetJob {
                    commit: sha.clone(),
                    id: target.id,
                    labels: target.labels,
                    tag,
                    asset: target.asset,
                }),
        );
        pending.commits.push(Commit {
            sha,
            packages: at.packages,
            declared: at.declared,
        });
    }
    pending
}

#[derive(Serialize)]
struct AssetMatrix<'a> {
    include: &'a [AssetJob],
}

/// Append `commits` (a JSON list of HEAD, or empty), `pending`, `assets` (a
/// job matrix of commit, target id, and labels), `declared`, and `commit` to
/// the step output file `path`.
/// `declared` is the comma-separated file names of the assets HEAD's Release
/// is expected to contain, the packslip bundle included, empty when there are
/// none or nothing is pending, so a leg declares the same set the plan
/// scheduled. `commit` is the commit those releases are made at, empty when
/// nothing is pending.
///
/// # Errors
///
/// Returns an error when the output cannot be encoded or written.
pub fn write_github_output(pending: &Plan, path: &Path) -> Result<()> {
    let commits: Vec<&str> = pending
        .commits
        .iter()
        .map(|commit| commit.sha.as_str())
        .collect();
    let commits = serde_json::to_string(&commits).context("encode commits")?;
    let assets = serde_json::to_string(&AssetMatrix {
        include: &pending.assets,
    })
    .context("encode asset matrix")?;
    let declared = pending
        .commits
        .iter()
        .flat_map(|commit| commit.declared.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(",");
    let commit = pending
        .commits
        .first()
        .map_or("", |commit| commit.sha.as_str());
    let body = ctl_core::formatdoc! {"
        commits={commits}
        pending={pending}
        assets={assets}
        declared={declared}
        commit={commit}
        ",
        pending = !pending.is_empty(),
    };
    github::write_output(path, &body)
}

#[cfg(test)]
mod tests;
