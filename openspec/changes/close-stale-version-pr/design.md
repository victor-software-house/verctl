# Design: Close stale Version PR when nothing is pending

## Decisions

1. **Comment first, then close (`verctl_github::close_pr`).**
   - Posts to `POST /repos/{owner}/{name}/issues/{number}/comments` with the commit SHA, then `PATCH /repos/{owner}/{name}/pulls/{number}` with `{"state": "closed"}`.
   - Alternative: close without commenting, or push an empty commit to trigger auto-close. Rejected because GitHub does not explain why a PR was closed without a comment, and force-pushing an identical tree triggers needless CI runs before GitHub closes the PR.
2. **Gate cleanup on an existing token (`release::env_token()`).**
   - In `release.yml`, `propose` always provides `GITHUB_TOKEN` and runs on every default-branch push.
   - Locally with no pending fragments and no token, `verctl version --pr` stays `no-op` instead of failing on missing auth, preserving existing CLI contracts.
3. **Report via optional `closed_pr` field on `VersionReport`.**
   - Omitted from JSON when `None` (`skip_serializing_if = "Option::is_none"`), so existing `no-op` and open/update JSON shapes stay unchanged.
   - Pretty output prints a `closed` row with the PR URL instead of `no-op`.
4. **Comment names the base branch and `HEAD` SHA.**
   - Format: ``Closing this Version PR: no pending fragments remain on `<base>` at <sha>.``
   - Uses `verctl_git::head_sha(root)` so the comment always cites the exact commit that left zero pending fragments.
