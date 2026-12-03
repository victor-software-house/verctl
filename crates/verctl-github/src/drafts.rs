//! Draft Release lookup, creation, stop-record updates, and publishing.

use anyhow::{Context, Result, ensure};
use octocrab::Octocrab;
use octocrab::params::repos::releases::MakeLatest;

use crate::{DraftState, NewRelease, ReleaseRecord, Repo, Stage, release_error};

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
    crab: &Octocrab,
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
    let repos = crab.repos(&repo.owner, &repo.name);
    let releases = repos.releases();
    match found {
        DraftState::AtHead(draft) => return Ok(draft.id()),
        DraftState::Stale(draft) => releases.delete(draft.id()).await.with_context(|| {
            format!(
                "delete the draft release {tag} at {target}",
                target = draft.target_commitish
            )
        })?,
        DraftState::Missing => {}
    }
    let create = releases
        .create(tag)
        .name(name)
        .body(body)
        .draft(true)
        .target_commitish(sha);
    let create = match stage {
        Stage::Stable => create,
        Stage::Candidate => create.prerelease(true).make_latest(MakeLatest::False),
    };
    let created = create
        .send()
        .await
        .map_err(|error| release_error(error, tag, sha))?;
    Ok(created.id.into_inner())
}

pub(crate) async fn publish_draft_with(
    crab: &Octocrab,
    repo: &Repo,
    release: &NewRelease<'_>,
    id: u64,
) -> Result<String> {
    let draft: ReleaseRecord = crab
        .get(
            format!(
                "/repos/{owner}/{name}/releases/{id}",
                owner = repo.owner,
                name = repo.name
            ),
            None::<&()>,
        )
        .await
        .with_context(|| format!("read the draft release {}", release.tag))?;
    finalize(crab, repo, release, &draft).await
}

/// Sends `PATCH /repos/{owner}/{name}/releases/{id}` with both `tag_name` and
/// `body`, leaving `draft` unset.
///
/// GitHub resets a draft Release's `tag_name` to `untagged-<hex>` when `PATCH`
/// omits `tag_name`, which would hide the draft from subsequent `tag_name`
/// lookups and cause reruns to create duplicate drafts.
pub(crate) async fn write_draft_body_with(
    crab: &Octocrab,
    repo: &Repo,
    tag: &str,
    id: u64,
    body: &str,
) -> Result<()> {
    crab.repos(&repo.owner, &repo.name)
        .releases()
        .update(id)
        .tag_name(tag)
        .body(body)
        .send()
        .await
        .with_context(|| format!("write the stop record into the draft release {tag}"))?;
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
    crab: &Octocrab,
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
    let repos = crab.repos(&repo.owner, &repo.name);
    let releases = repos.releases();
    let update = releases
        .update(draft.id())
        .tag_name(release.tag)
        .name(release.name)
        .body(release.body)
        .target_commitish(release.sha)
        .draft(false);
    let update = match release.stage {
        Stage::Stable => update.make_latest(MakeLatest::Legacy),
        Stage::Candidate => update.prerelease(true).make_latest(MakeLatest::False),
    };
    let published = update
        .send()
        .await
        .with_context(|| format!("publish the draft release {}", draft.tag_name))?;
    Ok(published.html_url.to_string())
}

#[cfg(test)]
mod tests;
