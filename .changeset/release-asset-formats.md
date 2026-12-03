---
verctl: patch
verctl:group: added
---

Add `format` (`tar.gz`, `zip`, `raw`), `name`, `file`, and `external` fields to `assets.<id>` targets, with pure-Rust `.zip` packing and symlink-checked raw staging in `verctl release asset`.
Release asset uploads infer HTTP `Content-Type` from the filename suffix, and the reusable `.github/workflows/release.yml` workflow exposes `released`, `tag`, and `version` outputs.
