---
verctl: patch!
---

Rename library types to domain nouns without module-prefix repetition, split `trust_check` out of `registry_check`, and remove `hold`/`held`/`holds` vocabulary.

- Split `trust_check::{Report, Row, State, check, prove}` out of `registry_check`, and rename `registry_check::{RegistryReport, RegistryRow, RegistryState}` to `{Report, Row, State}`.
- Strip module-prefix repetition across `publish::{Plan, Entry, Summary, Row, Run}`, `pending::{Plan, Commit, Package, AssetJob}`, `versions::{Row, Report}`, `semver_check::Row`, and `registry::Check`.
- Rename participle and invented-noun types across `publish`, `github`, `pending`, `registry`, `release`, `publisher`, `semver_check`, `assets`, `cli`, `content`, and `opt_out`.
