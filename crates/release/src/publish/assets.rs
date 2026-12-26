use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail, ensure};
use ctl_core::text::StrExt;
use verctl_core::bump;
use verctl_core::config::Config;
use verctl_github::{self as github, ExistingRelease, Stage};

use super::{Scope, TagPlan};
use crate::release::{self, ReleaseArtifacts};
use crate::{assets, publisher};

/// Upload each declared asset file into the carrier draft Release.
pub(super) fn upload_declared_assets(
    token: &str,
    repo: &github::Repo,
    tags: &[TagRelease],
    drafts: &[ReleaseHandle],
    declared: &DeclaredAssets,
    files: &[PathBuf],
) -> Result<()> {
    let Some((carrier, _)) = declared else {
        return Ok(());
    };
    for (tag, opened) in tags.iter().zip(drafts) {
        if tag.plan.tag == *carrier {
            for file in files {
                github::upload_to_release(token, repo, opened.id(), carrier, file)?;
            }
        }
    }
    Ok(())
}

/// What a run's last step did to each Release.
pub(super) struct Completion {
    /// The URL of each Release published, or already published.
    pub(super) releases: Vec<String>,
    /// One warning per Release that lacks a declared asset.
    pub(super) warnings: Vec<String>,
}

/// Publish each draft whose declared assets are all uploaded, which creates
/// its tag, and read each tag until it names `head`.
///
/// A draft that still lacks a declared asset, `owed` at its position, stays a
/// draft with no tag, and its warning names it. A published Release that lacks
/// one is warned about the same way, since it can still take the asset.
pub(super) fn finish_releases(
    token: &str,
    repo: &github::Repo,
    head: &str,
    tags: &[TagRelease],
    declared: &DeclaredAssets,
    drafts: Vec<ReleaseHandle>,
    owed: &[Vec<String>],
) -> Result<Completion> {
    let mut releases = Vec::with_capacity(tags.len());
    let mut warnings = Vec::new();
    let mut drafts_left = Vec::new();
    for ((tag, opened), owed) in tags.iter().zip(drafts).zip(owed) {
        if owed.is_empty() {
            releases.push(tag.publish(token, repo, head, declared, opened)?);
            continue;
        }
        match opened {
            ReleaseHandle::Published { url, id: _ } => {
                warnings.push(format!("release {url} lacks {}", owed.join(", ")));
                releases.push(url);
            }
            ReleaseHandle::Draft(id) => {
                let url = github::release_url(token, repo, id)?;
                warnings.push(format!("draft {url} lacks {}", owed.join(", ")));
                drafts_left.push(tag.plan.tag.as_str());
            }
        }
    }
    for tag in tags
        .iter()
        .filter(|tag| !drafts_left.contains(&tag.plan.tag.as_str()))
    {
        github::prove_tag(token, repo, &tag.plan.tag, head, &github::TAG_PROOF_DELAYS)?;
    }
    Ok(Completion { releases, warnings })
}

/// The tag that carries the declared assets, and their file names.
/// `None` when no asset target is declared or `--skip-assets` leaves them out.
pub(super) type DeclaredAssets = Option<(String, Vec<String>)>;

/// The declared assets, which belong to the first package's tag, as
/// [`assets::plan`] resolves it.
/// The names are `scope.declared_assets` when the plan gave any, so a run
/// declares what the plan scheduled, and otherwise every target this
/// commit's config names.
pub(super) fn declared_assets(
    config: &Config,
    root: &Path,
    scope: &Scope,
) -> Result<DeclaredAssets> {
    if scope.skip_assets || config.assets.is_none() || config.packages.is_empty() {
        return Ok(None);
    }
    let planned = assets::plan(config, root)?;
    if bump::unreleased(&planned.version) {
        return Ok(None);
    }
    let names: Vec<String> = if scope.declared_assets.is_empty() {
        planned
            .matrix
            .include
            .iter()
            .flat_map(|target| planned.outputs_of(&target.id).iter().cloned())
            .chain(
                planned
                    .packslip
                    .is_some()
                    .then(|| assets::BUNDLE.to_owned()),
            )
            .collect()
    } else {
        scope.declared_assets.clone()
    };
    plain_names(&names)?;
    Ok((!names.is_empty()).then_some((planned.tag, names)))
}

/// Refuse every asset name that is not a plain file name: one with a
/// directory, `..`, or a root. A run joins each name to `--assets-dir`, so
/// such a name would read a file outside it.
fn plain_names(names: &[String]) -> Result<()> {
    let refused: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| Path::new(name).file_name() != Some(OsStr::new(name)))
        .collect();
    ensure!(
        refused.is_empty(),
        "an asset name must be a plain file name, with no directory, `..`, or root: {refused}; fix --declared-assets or the asset targets",
        refused = refused.join(", ")
    );
    Ok(())
}

/// The asset names the Release for `tag` must contain before it is published.
pub(super) fn assets_of<'a>(declared: &'a DeclaredAssets, tag: &str) -> &'a [String] {
    match declared {
        Some((carrier, names)) if carrier == tag => names,
        Some(_) | None => &[],
    }
}

/// The tarballs a run uploads: each declared asset that the carrier tag's
/// draft, or its mutable Release published at HEAD, lacks, as a file in
/// `dir`.
/// An immutable published Release takes none, and a stale draft is deleted,
/// so all its assets come from `dir`.
/// It is checked before the run writes anything, so a tarball that is missing
/// fails the run before the draft exists.
pub(super) fn asset_files(
    tags: &[TagRelease],
    declared: &DeclaredAssets,
    dir: Option<&Path>,
) -> Result<Vec<PathBuf>> {
    let Some((carrier, names)) = declared else {
        return Ok(Vec::new());
    };
    let Some(uploaded) = tags
        .iter()
        .find(|tag| tag.plan.tag == *carrier)
        .and_then(|tag| tag.found.uploaded())
    else {
        return Ok(Vec::new());
    };
    let tarballs: Vec<String> = names
        .iter()
        .filter(|name| *name != assets::BUNDLE)
        .cloned()
        .collect();
    let mut files = lacking(&tarballs, &uploaded, dir)?;
    let owes_bundle =
        names.iter().any(|name| name == assets::BUNDLE) && !uploaded.contains(&assets::BUNDLE);
    if let Some(bundle) = dir
        .map(|dir| dir.join(assets::BUNDLE))
        .filter(|bundle| owes_bundle && bundle.is_file())
    {
        files.push(bundle);
    }
    Ok(files)
}

/// The declared assets `tag`'s Release still lacks once `files` are uploaded.
///
/// Only the packslip bundle can be among them.
/// A tarball that is neither on the Release nor in the directory fails the run
/// before it writes anything.
/// The bundle comes from the publish job's signing step, which can have
/// failed, so the run uploads what it has, leaves the draft, and warns.
/// A published immutable Release takes nothing, so it lacks nothing here, and
/// its shortfall is reported apart.
pub(super) fn still_lacking(
    tag: &TagRelease,
    declared: &DeclaredAssets,
    files: &[PathBuf],
) -> Vec<String> {
    let Some(uploaded) = tag.found.uploaded() else {
        return Vec::new();
    };
    assets_of(declared, &tag.plan.tag)
        .iter()
        .filter(|name| !uploaded.contains(&name.as_str()))
        .filter(|name| {
            !files
                .iter()
                .any(|file| file.file_name() == Some(OsStr::new(name)))
        })
        .cloned()
        .collect()
}

/// The files in `dir` for each of `names` that `uploaded` lacks.
///
/// With none lacking, `dir` is not needed. Otherwise every lacking name must
/// be a file in `dir`, and the error lists each one that is not.
pub(super) fn lacking(
    names: &[String],
    uploaded: &[&str],
    dir: Option<&Path>,
) -> Result<Vec<PathBuf>> {
    let wanted: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| !uploaded.contains(name))
        .collect();
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let Some(dir) = dir else {
        bail!(
            "the release declares {wanted}, which its Release lacks; pass --assets-dir with the tarballs release asset built, or --skip-assets to release without them",
            wanted = wanted.join(", ")
        );
    };
    let missing: Vec<&str> = wanted
        .iter()
        .copied()
        .filter(|name| !dir.join(name).is_file())
        .collect();
    ensure!(
        missing.is_empty(),
        "--assets-dir {dir} lacks {missing}, which the release declares; build them with release asset, or pass --skip-assets to release without them",
        dir = dir.display(),
        missing = missing.join(", ")
    );
    Ok(wanted.into_iter().map(|name| dir.join(name)).collect())
}

/// One tag of a run: its plan, the notes and stage its Release carries, and
/// what GitHub had for it before the run wrote anything.
pub(super) struct TagRelease {
    pub(super) plan: TagPlan,
    pub(super) notes: String,
    pub(super) stage: Stage,
    pub(super) found: ExistingRelease,
}

/// A tag's Release once the run opened its draft.
pub(super) enum ReleaseHandle {
    /// Published at HEAD before the run.
    Published {
        /// Its URL.
        url: String,
        /// Its id, which a mutable one takes the tarballs it lacks on.
        id: u64,
    },
    /// The id of the draft the run uploads to and publishes.
    Draft(u64),
}

impl ReleaseHandle {
    /// The id of the Release the run uploads the tarballs to.
    pub(super) const fn id(&self) -> u64 {
        match self {
            Self::Published { id, url: _ } | Self::Draft(id) => *id,
        }
    }
}

impl TagRelease {
    /// Read GitHub for `plan`'s tag at `head`, with the CHANGELOG sections of
    /// its packages as the notes.
    /// A candidate's Release is a prerelease that never becomes the latest.
    /// The Releases list comes from `release_list`, which the plan already
    /// read.
    pub(super) fn read(
        config: &Config,
        root: &Path,
        token: &str,
        repo: &github::Repo,
        plan: &TagPlan,
        head: &str,
        release_list: &github::ReleaseList,
    ) -> Result<Self> {
        let packages: Vec<(&str, &str)> = plan
            .packages
            .iter()
            .map(|entry| (entry.name.as_str(), entry.version.as_str()))
            .collect();
        let artifacts = if config.packslip.is_some() {
            ReleaseArtifacts::Packslip
        } else if config.assets.is_some() {
            ReleaseArtifacts::Assets
        } else {
            ReleaseArtifacts::None
        };
        let notes = release::render_github_release_notes(config, root, &packages, artifacts)?;
        let mut plan = plan.clone();
        if let Some(headline) = config
            .release_notes
            .headline
            .as_deref()
            .and_then(StrExt::non_blank)
        {
            plan.title = format!("{}: {headline}", plan.title);
        }
        let stage = if plan
            .packages
            .iter()
            .any(|entry| publisher::prerelease_tag(&entry.version).is_some())
        {
            Stage::Candidate
        } else {
            Stage::Stable
        };
        let found =
            github::read_release_for(token, repo, &plan.tag, &plan.title, head, release_list)?;
        Ok(Self {
            plan,
            notes,
            stage,
            found,
        })
    }

    /// The Release this tag's draft becomes, at `head`, containing the assets
    /// `declared` gives this tag.
    pub(super) fn release<'b>(
        &'b self,
        head: &'b str,
        declared: &'b DeclaredAssets,
    ) -> github::NewRelease<'b> {
        github::NewRelease {
            tag: &self.plan.tag,
            name: &self.plan.title,
            body: &self.notes,
            sha: head,
            stage: self.stage,
            assets: assets_of(declared, &self.plan.tag),
        }
    }

    /// Open the draft, or keep a Release published at HEAD as it is.
    pub(super) fn open(
        &self,
        token: &str,
        repo: &github::Repo,
        head: &str,
        declared: &DeclaredAssets,
    ) -> Result<ReleaseHandle> {
        match &self.found {
            ExistingRelease::Published(release) => Ok(ReleaseHandle::Published {
                url: release.url().to_owned(),
                id: release.id(),
            }),
            ExistingRelease::DraftState(draft) => {
                github::open_draft(token, repo, &self.release(head, declared), draft)
                    .map(ReleaseHandle::Draft)
            }
        }
    }

    /// Publish the draft, which creates the tag, and return the Release URL.
    pub(super) fn publish(
        &self,
        token: &str,
        repo: &github::Repo,
        head: &str,
        declared: &DeclaredAssets,
        opened: ReleaseHandle,
    ) -> Result<String> {
        match opened {
            ReleaseHandle::Published { url, id: _ } => Ok(url),
            ReleaseHandle::Draft(id) => {
                github::publish_draft(token, repo, &self.release(head, declared), id)
            }
        }
    }
}
