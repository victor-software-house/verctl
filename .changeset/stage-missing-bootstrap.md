---
verctl: patch!
---

Add `verctl release --stage-missing` (`VERCTL_STAGE_MISSING`) and `--github-output`, write GitHub Actions job summaries to `$GITHUB_STEP_SUMMARY`, and stage the mutable draft Release with all built assets in `release.yml` when crates await first-publish bootstrap.
