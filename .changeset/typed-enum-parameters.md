---
verctl: patch!
---

Replace public boolean parameters across the workspace libraries with typed domain types (`FirstRelease`, `IgnoredFiles`, `PackageUpload`, `Assets`, `Writes`), split `RegistryToken::creation_env` beside `env`, and pass `&[Machine]` to `runners::check_name`.
