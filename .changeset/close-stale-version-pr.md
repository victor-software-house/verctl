---
verctl: patch
---

Close any open stale Version PR (`verctl/release/<base>`) with a comment naming the base branch and `HEAD` commit when `verctl version --pr` runs with no pending fragments and a GitHub token.
