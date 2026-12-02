# Design: Stage draft Release when crates await first-publish bootstrap

## Context

Under GitHub Immutable Releases, a draft Release is mutable until published, and publishing the draft creates the git tag and locks the Release atomically.
`verctl release bootstrap` already reuses an existing draft Release at `HEAD` and needs no `--assets-dir` once every declared tarball and `packslip.sigstore.json` are already uploaded to that draft.

## Decisions

1. **Explicit `--stage-missing` / `VERCTL_STAGE_MISSING` flag.**
   Bare `verctl release` without `--new` or `--stage-missing` keeps failing non-zero when crates.io lacks a crate.
   `release.yml` sets `VERCTL_STAGE_MISSING: ${{ !inputs.publish-new }}`.

2. **Strict gate before staging.**
   `Proof::only_missing_crates()` returns true only when `registry` lists at least one `State::Missing` crate and neither `registry` nor `trust` has any other failure (`NotAtZero`, missing owner, untrusted, refused).
   Commit proofs (default branch containment, unchanged `.github/workflows/`) and asset file presence still run and fail hard when violated.

3. **Draft stays plain and mutable; no tag is created.**
   `Outcome::AwaitingBootstrap` opens or reuses each draft Release with its plain changelog body, uploads missing tarballs and `packslip.sigstore.json`, skips `run_uploads` and `finish_releases`, and exits 0.

4. **GitHub Actions job summary and step output.**
   When `GITHUB_STEP_SUMMARY` is set, `verctl release` writes a concise Markdown summary (table of missing crates, draft Release link, and copy-pasteable `verctl release bootstrap` command on `AwaitingBootstrap`; collapsible summary table on `Released`).
   `--github-output` writes `staged=true` or `staged=false` so `release.yml` emits a `::notice::` annotation and skips `propose` while awaiting bootstrap.
