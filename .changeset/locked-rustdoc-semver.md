---
verctl: patch
verctl:group: changed
---

Build locked rustdoc JSON in `verctl semver` for both the current tree and the baseline release git tag (fetching missing tags on demand) and invoke `cargo-semver-checks` offline on the two files, removing unlocked dependency resolution and publish-age cooldown retries.
