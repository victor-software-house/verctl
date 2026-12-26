use std::cmp::Ordering;

use anyhow::{Context, Result, bail, ensure};
use ctl_core::text::StrExt;
use semver::Version;

use crate::http::{block, fetch};

/// The index file for `name`, under the layout Cargo documents: one, two, and
/// three character names live in `1/`, `2/`, and `3/<first char>/`, and
/// longer ones in `<first two>/<next two>/`, all lowercased.
pub(crate) fn index_path(name: &str) -> String {
    let name = name.to_ascii_lowercase();
    match name.len() {
        1 => format!("1/{name}"),
        2 => format!("2/{name}"),
        3 => {
            let first = name.get(..1).unwrap_or_default();
            format!("3/{first}/{name}")
        }
        _ => {
            let first = name.get(..2).unwrap_or_default();
            let second = name.get(2..4).unwrap_or_default();
            format!("{first}/{second}/{name}")
        }
    }
}

/// The file of `name` in the crates.io index under `base`, or `None` when the
/// index has none.
///
/// # Errors
///
/// Returns an error when `name` is not ASCII, the request fails, or the index
/// answers with a status other than 200 or 404.
fn index_file(base: &str, name: &str) -> Result<Option<String>> {
    ensure!(
        !name.is_empty() && name.is_ascii(),
        "{name:?} is not a crates.io crate name"
    );
    let url = format!("{}/{}", base.trim_end_matches('/'), index_path(name));
    block(fetch(&url, None))
}

/// What the crates.io index shows of one version of a crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexStatus {
    /// The index has no file for the crate, so no version of it was published.
    NoCrate,
    /// The index has the crate and not this version.
    Unlisted,
    /// The index lists the version.
    Listed,
}

/// What the crates.io index under `base` shows of `version` of `name`, from
/// one read of the crate's file.
///
/// A version matches when it has the same semver precedence, so build
/// metadata never makes a published version look absent.
///
/// # Errors
///
/// Returns an error when:
///
/// - `name` is not ASCII;
/// - `version` is not semver;
/// - the request fails;
/// - the index answers with a status other than 200 or 404;
/// - a line in the crate's file is not a JSON version record.
pub fn crates_io_listing(base: &str, name: &str, version: &str) -> Result<IndexStatus> {
    let wanted = Version::parse(version).with_context(|| format!("semver {version:?}"))?;
    let Some(body) = index_file(base, name)? else {
        return Ok(IndexStatus::NoCrate);
    };
    for line in body.lines().filter(|line| !line.is_blank()) {
        let record: IndexRecord = serde_json::from_str(line)
            .with_context(|| format!("crates.io index line for {name}"))?;
        if Version::parse(&record.vers)
            .is_ok_and(|vers| vers.cmp_precedence(&wanted) == Ordering::Equal)
        {
            return Ok(IndexStatus::Listed);
        }
    }
    Ok(IndexStatus::Unlisted)
}

/// Whether the crates.io index under `base` lists `version` of `name`, as
/// [`crates_io_listing`] reads it.
///
/// # Errors
///
/// Returns an error under the conditions of [`crates_io_listing`].
pub fn crates_io_lists(base: &str, name: &str, version: &str) -> Result<bool> {
    Ok(crates_io_listing(base, name, version)? == IndexStatus::Listed)
}

/// The release cargo-semver-checks compares `current` of `name` against.
/// It is the highest version that the crates.io index under `base` lists, is
/// at most `current`, and is neither a pre-release nor yanked. Otherwise it is
/// the highest version at most `current`. `None` when the index has no such
/// version.
///
/// This is cargo-semver-checks 0.51.0's own choice (`choose_baseline_version`
/// in `src/rustdoc_gen.rs`), so a decision made from it applies to the
/// baseline the check reads.
///
/// # Errors
///
/// Returns an error under the conditions of [`crates_io_lists`].
pub fn crates_io_baseline(base: &str, name: &str, current: &Version) -> Result<Option<Version>> {
    let Some(body) = index_file(base, name)? else {
        return Ok(None);
    };
    let mut released = Vec::new();
    for line in body.lines().filter(|line| !line.is_blank()) {
        let record: IndexRecord = serde_json::from_str(line)
            .with_context(|| format!("crates.io index line for {name}"))?;
        if let Ok(vers) = Version::parse(&record.vers)
            && vers <= *current
        {
            released.push((vers, record.yanked));
        }
    }
    released.sort();
    let stable = released
        .iter()
        .rev()
        .find(|(vers, yanked)| vers.pre.is_empty() && !yanked);
    Ok(stable
        .or_else(|| released.last())
        .map(|(vers, _)| vers.clone()))
}

/// The logins of the user owners of `name`, from the crates.io API under
/// `base`, which needs no token. A team owner has a login too, and is left
/// out. `None` when crates.io does not know the crate.
///
/// # Errors
///
/// Returns an error when:
///
/// - `name` is not ASCII;
/// - the request fails;
/// - the API answers with a status other than 200 or 404;
/// - the body is not the owners JSON.
///
/// Only an API that gave no answer is a [`verctl_core::lookup::Unavailable`],
/// under the conditions of [`crate::Check::lists`].
pub fn crates_io_user_owners(base: &str, name: &str) -> Result<Option<Vec<String>>> {
    ensure!(
        !name.is_empty() && name.is_ascii(),
        "{name:?} is not a crates.io crate name"
    );
    let url = format!("{}/crates/{name}/owners", base.trim_end_matches('/'));
    let Some(body) = block(fetch(&url, None))? else {
        return Ok(None);
    };
    let owners: Owners =
        serde_json::from_str(&body).with_context(|| format!("crates.io owners of {name}"))?;
    Ok(Some(
        owners
            .users
            .into_iter()
            .filter(|owner| owner.owner_class == "user")
            .map(|owner| owner.login)
            .collect(),
    ))
}

/// How a crate's newest version reached crates.io, as its `trustpub_data`
/// records it.
///
/// Not `#[non_exhaustive]`: `verctl-release` matches every variant
/// exhaustively.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustedUpload {
    /// Trusted publishing from a GitHub Actions run.
    GitHub {
        /// The `owner/name` of the repository whose workflow published it.
        repository: String,
    },
    /// Trusted publishing from a GitLab CI pipeline.
    GitLab {
        /// The `group/project` path of the project that published it.
        project_path: String,
    },
    /// Not through trusted publishing: a token upload, or no version at all.
    Untrusted,
}

/// How the newest version of `name` reached crates.io, from the crates.io
/// API under `base`, which needs no token. The newest is the first version
/// `sort=date` lists. A crate crates.io does not know, or one with no
/// version, is [`TrustedUpload::Untrusted`].
///
/// # Errors
///
/// Returns an error under the conditions of [`crates_io_user_owners`], or
/// when `trustpub_data` names a provider other than `github` or `gitlab`.
pub fn crates_io_newest_trust(base: &str, name: &str) -> Result<TrustedUpload> {
    ensure!(
        !name.is_empty() && name.is_ascii(),
        "{name:?} is not a crates.io crate name"
    );
    let url = format!(
        "{}/crates/{name}/versions?per_page=1&sort=date",
        base.trim_end_matches('/')
    );
    let Some(body) = block(fetch(&url, None))? else {
        return Ok(TrustedUpload::Untrusted);
    };
    let listed: Versions =
        serde_json::from_str(&body).with_context(|| format!("crates.io versions of {name}"))?;
    match listed
        .versions
        .into_iter()
        .next()
        .and_then(|version| version.trustpub)
    {
        Some(data) => match data.provider.as_str() {
            "github" => Ok(TrustedUpload::GitHub {
                repository: data.repository.with_context(|| {
                    format!("crates.io versions of {name}: github trustpub_data missing repository")
                })?,
            }),
            "gitlab" => Ok(TrustedUpload::GitLab {
                project_path: data.project_path.with_context(|| {
                    format!(
                        "crates.io versions of {name}: gitlab trustpub_data missing project_path"
                    )
                })?,
            }),
            other => {
                bail!("crates.io versions of {name}: unknown trustpub_data provider {other:?}")
            }
        },
        None => Ok(TrustedUpload::Untrusted),
    }
}

/// The crates.io owners response.
#[derive(serde::Deserialize)]
struct Owners {
    users: Vec<Owner>,
}

/// One owner in the owners response.
#[derive(serde::Deserialize)]
struct Owner {
    login: String,
    /// `user` or `team`.
    #[serde(rename = "kind")]
    owner_class: String,
}

/// The crates.io versions response, newest first under `sort=date`.
#[derive(serde::Deserialize)]
struct Versions {
    versions: Vec<VersionRecord>,
}

/// One version in the versions response.
#[derive(serde::Deserialize)]
struct VersionRecord {
    /// `null` for a version not published through trusted publishing.
    #[serde(default, rename = "trustpub_data")]
    trustpub: Option<TrustpubRecord>,
}

/// A version's `trustpub_data`, deserialized directly without serde tag
/// buffering.
#[derive(serde::Deserialize)]
struct TrustpubRecord {
    provider: String,
    #[serde(default)]
    repository: Option<String>,
    #[serde(default)]
    project_path: Option<String>,
}

/// One line of a crate's index file.
#[derive(serde::Deserialize)]
struct IndexRecord {
    vers: String,
    #[serde(default)]
    yanked: bool,
}
