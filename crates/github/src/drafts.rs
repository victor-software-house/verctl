//! Draft Release lookup, creation, stop-record updates, and publishing.

use anyhow::{Context, Result, ensure};
use ctl_core::forge::github::GitHubClient;
use ctl_core::forge::github::generated::client::{
    ReposCreateReleaseParams, ReposDeleteReleaseParams, ReposGetReleaseParams,
    ReposUpdateReleaseParams,
};
use ctl_core::forge::github::generated::types::{
    ReposCreateReleaseBody, ReposCreateReleaseBodyMakeLatest as MakeLatest, ReposUpdateReleaseBody,
};

use crate::{DraftState, NewRelease, ReleaseRecord, Repo, Stage, map_rest_error, release_error};

/// Selects the best matching Release in `listed` for `tag`.
///
/// Exact `tag_name` matches win over untagged drafts.
/// Within each group, a draft at `head` wins over stale duplicates.
///
/// When no entry carries `tag`, an untagged draft (`untagged-*`) with a
/// matching `title` is selected.
/// Reruns then reuse or replace drafts whose tag GitHub cleared.
pub(crate) fn select_release(
    listed: &[ReleaseRecord],
    tag: &str,
    title: Option<&str>,
    head: Option<&str>,
) -> Option<ReleaseRecord> {
    if let Some(found) = pick_by_head(listed.iter().filter(|r| r.tag_name == tag), head) {
        return Some(found);
    }
    let title = title?;
    pick_by_head(
        listed.iter().filter(|r| {
            r.draft && r.tag_name.starts_with("untagged-") && r.name.as_deref() == Some(title)
        }),
        head,
    )
}

fn pick_by_head<'a>(
    candidates: impl Iterator<Item = &'a ReleaseRecord>,
    head: Option<&str>,
) -> Option<ReleaseRecord> {
    let mut fallback: Option<&ReleaseRecord> = None;
    for release in candidates {
        if let Some(head) = head
            && release.target_commitish.eq_ignore_ascii_case(head)
        {
            return Some(release.clone());
        }
        if fallback.is_none() {
            fallback = Some(release);
        }
    }
    fallback.cloned()
}

pub(crate) async fn open_draft_with(
    gh: &GitHubClient,
    repo: &Repo,
    release: &NewRelease<'_>,
    found: &DraftState,
) -> Result<u64> {
    let NewRelease {
        tag,
        name,
        body,
        sha,
        stage,
        assets: _,
    } = *release;
    match found {
        DraftState::AtHead(draft) => return Ok(draft.id()),
        DraftState::Stale(draft) => {
            let release_id = i64::try_from(draft.id()).context("release id out of range")?;
            let params = ReposDeleteReleaseParams {
                owner: repo.owner.clone(),
                repo: repo.name.clone(),
                release_id,
            };
            if let Err(error) = gh.rest().repos_delete_release(params).send().await {
                return Err(map_rest_error(gh, "repos_delete_release", error).await).with_context(
                    || {
                        format!(
                            "delete the draft release {tag} at {target}",
                            target = draft.target_commitish
                        )
                    },
                );
            }
        }
        DraftState::Missing => {}
    }

    let (prerelease, make_latest) = match stage {
        Stage::Stable => (None, None),
        Stage::Candidate => (Some(true), Some(MakeLatest::False)),
    };
    let params = ReposCreateReleaseParams {
        owner: repo.owner.clone(),
        repo: repo.name.clone(),
        body: ReposCreateReleaseBody {
            tag_name: tag.to_owned(),
            target_commitish: Some(sha.to_owned()),
            name: Some(name.to_owned()),
            body: Some(body.to_owned()),
            draft: Some(true),
            prerelease,
            discussion_category_name: None,
            generate_release_notes: None,
            make_latest,
        },
    };
    let created = match gh
        .rest()
        .repos_create_release(params)
        .keep_raw_body()
        .send()
        .await
    {
        Ok(resp) => resp.into_value().body,
        Err(error) => {
            let err = map_rest_error(gh, "repos_create_release", error).await;
            return Err(release_error(err, tag, sha));
        }
    };
    created
        .id
        .and_then(|id| u64::try_from(id).ok())
        .context("created draft release has no id")
}

pub(crate) async fn publish_draft_with(
    gh: &GitHubClient,
    repo: &Repo,
    release: &NewRelease<'_>,
    id: u64,
) -> Result<String> {
    let release_id = i64::try_from(id).context("release id out of range")?;
    let params = ReposGetReleaseParams {
        owner: repo.owner.clone(),
        repo: repo.name.clone(),
        release_id,
    };
    let draft = match gh.rest().repos_get_release(params).send().await {
        Ok(resp) => ReleaseRecord::from_api(resp.into_value()),
        Err(error) => {
            return Err(map_rest_error(gh, "repos_get_release", error).await)
                .with_context(|| format!("read the draft release {}", release.tag));
        }
    };
    finalize(gh, repo, release, &draft).await
}

/// Sends `PATCH /repos/{owner}/{name}/releases/{id}` with both `tag_name` and
/// `body`, leaving `draft` unset.
///
/// GitHub resets a draft Release's `tag_name` to `untagged-<hex>` when `PATCH`
/// omits `tag_name`, which would hide the draft from subsequent `tag_name`
/// lookups and cause reruns to create duplicate drafts.
pub(crate) async fn write_draft_body_with(
    gh: &GitHubClient,
    repo: &Repo,
    tag: &str,
    id: u64,
    body: &str,
) -> Result<()> {
    let release_id = i64::try_from(id).context("release id out of range")?;
    let params = ReposUpdateReleaseParams {
        owner: repo.owner.clone(),
        repo: repo.name.clone(),
        release_id,
        body: Some(ReposUpdateReleaseBody {
            tag_name: Some(tag.to_owned()),
            body: Some(body.to_owned()),
            discussion_category_name: None,
            draft: None,
            make_latest: None,
            name: None,
            prerelease: None,
            target_commitish: None,
        }),
    };
    if let Err(error) = gh.rest().repos_update_release(params).send().await {
        return Err(map_rest_error(gh, "repos_update_release", error).await)
            .with_context(|| format!("write the stop record into the draft release {tag}"));
    }
    Ok(())
}

/// Publish `draft` once every asset `release` declares is `uploaded` on it,
/// and return its URL.
///
/// The update sends `tag_name`, title, notes, `target_commitish`, and stage
/// flags so an edited or untagged draft publishes under `release.tag`.
///
/// A candidate stays a prerelease and never becomes the latest.
/// A stable release sends `make_latest: legacy` so GitHub orders it by date
/// and version ([update a release]).
///
/// [update a release]: https://docs.github.com/en/rest/releases/releases#update-a-release
pub(crate) async fn finalize(
    gh: &GitHubClient,
    repo: &Repo,
    release: &NewRelease<'_>,
    draft: &ReleaseRecord,
) -> Result<String> {
    let uploaded = draft.uploaded();
    let missing: Vec<&str> = release
        .assets
        .iter()
        .map(String::as_str)
        .filter(|name| !uploaded.contains(name))
        .collect();
    ensure!(
        missing.is_empty(),
        "the draft release {tag} lacks {missing}, so it stays a draft; rerun release with them in --assets-dir, or with --skip-assets to publish it without them",
        tag = draft.tag_name,
        missing = missing.join(", ")
    );
    let release_id = i64::try_from(draft.id()).context("release id out of range")?;
    let (prerelease, make_latest) = match release.stage {
        Stage::Stable => (None, Some(MakeLatest::Legacy)),
        Stage::Candidate => (Some(true), Some(MakeLatest::False)),
    };
    let params = ReposUpdateReleaseParams {
        owner: repo.owner.clone(),
        repo: repo.name.clone(),
        release_id,
        body: Some(ReposUpdateReleaseBody {
            tag_name: Some(release.tag.to_owned()),
            name: Some(release.name.to_owned()),
            body: Some(release.body.to_owned()),
            target_commitish: Some(release.sha.to_owned()),
            draft: Some(false),
            prerelease,
            make_latest,
            discussion_category_name: None,
        }),
    };
    let published = match gh.rest().repos_update_release(params).send().await {
        Ok(resp) => resp.into_value(),
        Err(error) => {
            return Err(map_rest_error(gh, "repos_update_release", error).await)
                .with_context(|| format!("publish the draft release {}", draft.tag_name));
        }
    };
    published
        .html_url
        .with_context(|| format!("published release {} has no html_url", draft.tag_name))
}

#[cfg(test)]
mod tests;
