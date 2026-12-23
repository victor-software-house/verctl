use std::cell::OnceCell;

use anyhow::{Context, Result, bail, ensure};
use ctl_core::forge::github::generated::client::{
    GitGetTagParams, ReposGetReleaseByTagParams, ReposListReleasesParams,
};
use ctl_core::forge::github::generated::types::read::{
    GitRef as ApiGitRef, Release as ApiRelease, ReleaseAsset as ApiReleaseAsset, ReleaseAssetState,
};
use ctl_core::forge::github::{GitHubClient, GitHubError};
use verctl_core::repo::Repo;
use verctl_core::stop;

use crate::{
    block, client, drafts, encode_ref_path, is_not_found, lookup_failed, map_rest_error,
    percent_encode_segment, read_http_bytes,
};

pub(crate) async fn require_tag_at(
    gh: &GitHubClient,
    repo: &Repo,
    tag: &str,
    sha: &str,
) -> Result<()> {
    let named = read_tag(gh, repo, tag)
        .await?
        .with_context(|| format!("tag {tag} does not exist"))?;
    ensure!(
        named.eq_ignore_ascii_case(sha),
        "tag {tag} names {named}, not the published commit {sha}"
    );
    Ok(())
}

/// The commit `tag` names, peeled through an annotated tag, or `None` when
/// GitHub answers 404 for it.
pub(crate) async fn read_tag(gh: &GitHubClient, repo: &Repo, tag: &str) -> Result<Option<String>> {
    let url = format!(
        "{}/repos/{}/{}/git/ref/{}",
        gh.api_base_url(),
        percent_encode_segment(&repo.owner),
        percent_encode_segment(&repo.name),
        encode_ref_path(&format!("tags/{tag}")),
    );
    let response = match gh.http_client().get(&url).send().await {
        Ok(response) => response,
        Err(source) => {
            let err = GitHubError::Transport {
                operation: "git_get_ref",
                source: source.without_url(),
            };
            return Err(lookup_failed(err, format!("read tag {tag}")));
        }
    };
    let bytes = match read_http_bytes(gh, "git_get_ref", response).await {
        Ok(bytes) => bytes,
        Err(err) if is_not_found(&err) => return Ok(None),
        Err(err) => return Err(lookup_failed(err, format!("read tag {tag}"))),
    };
    let git_ref: ApiGitRef = serde_json::from_slice(&bytes).map_err(|error| {
        lookup_failed(
            GitHubError::Decode {
                operation: "git_get_ref",
                message: gh.token().redact(&error.to_string()),
            },
            format!("read tag {tag}"),
        )
    })?;
    let object = git_ref
        .object
        .with_context(|| format!("tag {tag} response missing object"))?;
    let sha = object
        .sha
        .with_context(|| format!("tag {tag} response missing object sha"))?;
    match object.type_.as_deref() {
        Some("commit") => Ok(Some(sha)),
        Some("tag") => peel_tag(gh, repo, tag, &sha).await.map(Some),
        other => bail!(
            "tag {tag} names {}, not a commit",
            other.unwrap_or("unknown")
        ),
    }
}

async fn peel_tag(gh: &GitHubClient, repo: &Repo, tag: &str, tag_sha: &str) -> Result<String> {
    let params = GitGetTagParams {
        owner: repo.owner.clone(),
        repo: repo.name.clone(),
        tag_sha: tag_sha.to_owned(),
    };
    let peeled = match gh.rest().git_get_tag(params).send().await {
        Ok(resp) => resp.into_value(),
        Err(error) => {
            let err = map_rest_error(gh, "git_get_tag", error).await;
            return Err(lookup_failed(err, format!("peel tag {tag}")));
        }
    };
    peeled
        .object
        .and_then(|object| object.sha)
        .with_context(|| format!("peel tag {tag}: missing target commit sha"))
}

/// What GitHub has for one release tag.
///
/// Not `#[non_exhaustive]`: `verctl-release` constructs fixtures directly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleaseState {
    /// The commit the tag names, peeled through an annotated tag. `None` when
    /// the tag does not exist.
    pub tag: Option<String>,
    /// Whether a Release exists for the tag, draft or published.
    pub release: bool,
    /// Whether that Release is a draft, which `release` publishes after its
    /// uploads.
    pub draft: bool,
    /// Whether GitHub keeps that Release immutable: once published, its
    /// assets and tag cannot change ([immutable releases]).
    ///
    /// [immutable releases]: https://docs.github.com/en/code-security/supply-chain-security/understanding-your-software-supply-chain/immutable-releases
    pub immutable: bool,
    /// The file names of the Release's assets whose upload completed.
    pub assets: Vec<String>,
    /// The stop record of a draft's body, which the last `release` run that
    /// failed an upload wrote. Display only; a published Release has none.
    pub stop: stop::Record,
}

/// Read the tag and the Release for `tag`, so a plan can tell which parts of a
/// release still need doing.
/// The Release is read even when the tag is missing: a draft has no tag
/// until it is published, so a tagless draft is an incomplete release.
///
/// # Errors
///
/// Returns an error when the GitHub client cannot be built or when GitHub
/// answers a tag or Release lookup with an error other than 404.
/// It also returns one when the tag points at a tree or a blob.
///
/// Only a lookup that GitHub gave no answer to, meaning a transport failure
/// or a 5xx, is a [`verctl_core::lookup::Unavailable`].
/// A 401 from a bad token, a tag on a tree, and a malformed `GITHUB_API_URL`
/// stay unmarked.
///
/// The Releases list comes from `list`, so the lookups of one plan read it
/// once however many tags are missing.
pub fn release_state(
    token: &str,
    repo: &Repo,
    tag: &str,
    list: &ReleaseList,
) -> Result<ReleaseState> {
    block(async {
        let gh = client(token)?;
        release_state_for_with(&gh, repo, tag, None, None, list).await
    })
}

/// Like [`release_state`], also matching an untagged draft Release
/// (`untagged-*`) whose title equals `name` and preferring drafts at `head`.
///
/// # Errors
///
/// Returns an error under the same conditions as [`release_state`].
pub fn release_state_for(
    token: &str,
    repo: &Repo,
    tag: &str,
    name: &str,
    head: &str,
    list: &ReleaseList,
) -> Result<ReleaseState> {
    block(async {
        let gh = client(token)?;
        release_state_for_with(&gh, repo, tag, Some(name), Some(head), list).await
    })
}

#[cfg(test)]
pub(crate) async fn release_state_with(
    gh: &GitHubClient,
    repo: &Repo,
    tag: &str,
    list: &ReleaseList,
) -> Result<ReleaseState> {
    release_state_for_with(gh, repo, tag, None, None, list).await
}

pub(crate) async fn release_state_for_with(
    gh: &GitHubClient,
    repo: &Repo,
    tag: &str,
    title: Option<&str>,
    head: Option<&str>,
    list: &ReleaseList,
) -> Result<ReleaseState> {
    let tag_sha = read_tag(gh, repo, tag).await?;
    let release = find_release_for(gh, repo, tag, title, head, list).await?;
    Ok(ReleaseState {
        tag: tag_sha,
        release: release.is_some(),
        draft: release.as_ref().is_some_and(|release| release.draft),
        immutable: release.as_ref().is_some_and(|release| release.immutable),
        assets: release
            .as_ref()
            .map_or_default(|release| release.uploaded().into_iter().map(str::to_owned).collect()),
        stop: release
            .as_ref()
            .filter(|release| release.draft)
            .map_or_default(|release| stop::read(release.body.as_deref().unwrap_or_default())),
    })
}

/// The part of a Release verctl reads, draft or published.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ReleaseRecord {
    pub(crate) id: u64,
    pub(crate) html_url: String,
    pub(crate) tag_name: String,
    #[serde(default)]
    pub(crate) name: Option<String>,
    /// The commit or branch the tag is created at when the Release is
    /// published. GitHub reports it for every Release. A server that does not
    /// report it names no commit, so a draft without it is stale.
    #[serde(default)]
    pub(crate) target_commitish: String,
    pub(crate) draft: bool,
    /// Reported by GitHub for every Release. A server that does not report
    /// it keeps the Release mutable.
    #[serde(default)]
    pub(crate) immutable: bool,
    /// The notes. GitHub reports `null` for a Release with none.
    #[serde(default)]
    pub(crate) body: Option<String>,
    #[serde(default)]
    pub(crate) upload_url: String,
    pub(crate) assets: Vec<ForgeAsset>,
}

impl ReleaseRecord {
    pub(crate) fn from_api(release: ApiRelease) -> Self {
        let id = release
            .id
            .and_then(|value| u64::try_from(value).ok())
            .unwrap_or_default();
        let assets = release
            .assets
            .unwrap_or_default()
            .into_iter()
            .map(ForgeAsset::from_api)
            .collect();
        Self {
            id,
            html_url: release.html_url.unwrap_or_default(),
            tag_name: release.tag_name.unwrap_or_default(),
            name: release.name,
            target_commitish: release.target_commitish.unwrap_or_default(),
            draft: release.draft.unwrap_or(false),
            immutable: release.immutable.unwrap_or(false),
            body: release.body,
            upload_url: release.upload_url.unwrap_or_default(),
            assets,
        }
    }

    /// The Release's id.
    #[must_use]
    pub const fn id(&self) -> u64 {
        self.id
    }

    /// The Release's HTML URL.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.html_url
    }

    /// The names of the assets whose upload completed.
    #[must_use]
    pub fn uploaded(&self) -> Vec<&str> {
        self.assets
            .iter()
            .filter(|asset| asset.state == "uploaded")
            .map(|asset| asset.name.as_str())
            .collect()
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
pub(crate) struct ForgeAsset {
    pub(crate) name: String,
    /// The asset's API URL, which serves the file to a token that can read
    /// the Release, a draft's included. GitHub reports it for every asset.
    #[serde(default)]
    pub(crate) url: String,
    /// `uploaded` once GitHub has the whole file; an upload that broke off
    /// leaves the asset in another state.
    pub(crate) state: String,
    /// `sha256:<hex>` of the stored file. GitHub reports `null` for an asset
    /// it contains no digest for.
    #[serde(default)]
    pub(crate) digest: Option<String>,
}

impl ForgeAsset {
    fn from_api(asset: ApiReleaseAsset) -> Self {
        let state = match asset.state {
            Some(ReleaseAssetState::Uploaded) => "uploaded".to_owned(),
            Some(ReleaseAssetState::Open) => "open".to_owned(),
            Some(ReleaseAssetState::Unknown(other)) => other,
            None => String::new(),
        };
        Self {
            name: asset.name.unwrap_or_default(),
            url: asset.url.unwrap_or_default(),
            state,
            digest: asset.digest,
        }
    }
}

/// Releases read per page; GitHub's maximum.
const RELEASES_PER_PAGE: usize = 100;

/// Pages of Releases a lookup reads before it stops, so a repository with
/// thousands of Releases costs ten requests instead of one per page.
/// A draft verctl creates is the newest Release, so it is on the first page.
const MAX_RELEASE_PAGES: u32 = 10;

/// The Releases of a repository as `GET /releases` lists them, drafts
/// included, read at most once.
///
/// A run looks up several tags, and a draft has no tag until it is
/// published, so each missing tag would otherwise read the list again, up to
/// ten pages each. The caller has one for the lookups
/// of a run, before it writes anything: a Release the run creates afterwards
/// is not in it.
#[derive(Debug, Default)]
pub struct ReleaseList {
    listed: OnceCell<Vec<ReleaseRecord>>,
}

impl ReleaseList {
    async fn find_for(
        &self,
        gh: &GitHubClient,
        repo: &Repo,
        tag: &str,
        title: Option<&str>,
        head: Option<&str>,
    ) -> Result<Option<ReleaseRecord>> {
        let listed = if let Some(listed) = self.listed.get() {
            listed
        } else {
            let read = list_releases(gh, repo).await?;
            self.listed.get_or_init(|| read)
        };
        Ok(drafts::select_release(listed, tag, title, head))
    }
}

/// Every Release `GET /releases` lists, newest first, which shows drafts to
/// a token with push access ([list releases]), up to [`MAX_RELEASE_PAGES`]
/// pages.
/// A draft verctl creates is the newest Release, so it is on the first page;
/// a draft older than the newest 1000 Releases is not found.
///
/// [list releases]: https://docs.github.com/en/rest/releases/releases#list-releases
async fn list_releases(gh: &GitHubClient, repo: &Repo) -> Result<Vec<ReleaseRecord>> {
    let mut listed = Vec::new();
    let per_page = i64::try_from(RELEASES_PER_PAGE).unwrap_or(100);
    for page in 1..=MAX_RELEASE_PAGES {
        let params = ReposListReleasesParams {
            owner: repo.owner.clone(),
            repo: repo.name.clone(),
            per_page: Some(per_page),
            page: Some(i64::from(page)),
        };
        let page_items = match gh.rest().repos_list_releases(params).send().await {
            Ok(resp) => resp.into_value().body,
            Err(error) => {
                let err = map_rest_error(gh, "repos_list_releases", error).await;
                return Err(lookup_failed(err, "list releases".to_owned()));
            }
        };
        let last = page_items.len() < RELEASES_PER_PAGE;
        listed.extend(page_items.into_iter().map(ReleaseRecord::from_api));
        if last {
            break;
        }
    }
    Ok(listed)
}

/// The Release for `tag`, draft or published, or `None`.
///
/// `GET /releases/tags/{tag}` answers for a published Release in one
/// request, even when GitHub serves its new tag a moment later. It returns
/// 404 for a draft ([get a release by tag name]), and only then is the tag
/// looked up in `list`, which a draft is in: a draft has no tag until it is
/// published.
///
/// [get a release by tag name]: https://docs.github.com/en/rest/releases/releases#get-a-release-by-tag-name
pub(crate) async fn find_release(
    gh: &GitHubClient,
    repo: &Repo,
    tag: &str,
    list: &ReleaseList,
) -> Result<Option<ReleaseRecord>> {
    find_release_for(gh, repo, tag, None, None, list).await
}

pub(crate) async fn find_release_for(
    gh: &GitHubClient,
    repo: &Repo,
    tag: &str,
    title: Option<&str>,
    head: Option<&str>,
    list: &ReleaseList,
) -> Result<Option<ReleaseRecord>> {
    let params = ReposGetReleaseByTagParams {
        owner: repo.owner.clone(),
        repo: repo.name.clone(),
        tag: tag.to_owned(),
    };
    match gh.rest().repos_get_release_by_tag(params).send().await {
        Ok(resp) => return Ok(Some(ReleaseRecord::from_api(resp.into_value()))),
        Err(error) => {
            let err = map_rest_error(gh, "repos_get_release_by_tag", error).await;
            if !is_not_found(&err) {
                return Err(lookup_failed(err, format!("get release {tag}")));
            }
        }
    }
    list.find_for(gh, repo, tag, title, head).await
}
