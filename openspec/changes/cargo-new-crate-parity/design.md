# Design: Offline Cargo `NewCrate` parity test

## Local sparse mock registry

`wiremock` serves an isolated local sparse registry on loopback (`127.0.0.1`):

- `GET /index/config.json`: returns `{"dl": "<uri>/dl", "api": "<uri>"}`.
- `GET /index/<prefix>/<dep>`: returns minimal 1-line sparse-index entries for two dummy dependencies (`alpha` and `beta`) so `cargo publish --no-verify` resolves completely offline.
- `PUT /api/v1/crates/new`: captures the raw binary body (`<u32 le json_len><json><u32 le tarball_len><tarball>`) and answers `200 OK` with `{"warnings": {"invalid_categories": [], "invalid_badges": [], "other": []}}`.

## Fixture coverage

The fixture workspace exercises every `NewCrate` and `NewCrateDependency` field Cargo serializes:

- `[package]`: `authors`, `description`, `documentation`, `homepage`, `readme`, `keywords`, `categories`, `license`, `repository`, `links`, `rust-version`, plus workspace-inherited fields.
- `[badges]`: maintenance badge table.
- `[features]`: default feature, optional-dependency feature (`dep:...`), and multi-feature union.
- Dependencies: normal dep, renamed dep (`package = "alpha"`), optional dep with `default-features = false` and `features`, `dev-dependencies`, `build-dependencies`, and `[target.'cfg(unix)'.dependencies]`.

## Equality assertion

Both JSON documents are parsed as `serde_json::Value`.
`deps` arrays are sorted by `(kind, target, name, explicit_name_in_toml)` so map iteration order cannot cause false diffs.
The test then asserts exact JSON equality (`assert_eq!`), failing CI immediately if a future Cargo upgrade changes any field name, nullability, default, or `version_req` normalization.
