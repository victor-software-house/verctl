---
verctl: patch
---

Enable opt-out GitHub auto-merge for prerelease-only Version PRs (`ver bump --pr --auto-merge-prerelease`, `VERCTL_AUTO_MERGE_PRERELEASE`, and `release.yml`'s `auto-merge-prerelease` input).
Stable, promotion, and mixed Version PRs stay human-merged, and updating an armed prerelease PR to a non-prerelease plan disarms auto-merge.
