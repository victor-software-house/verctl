## MODIFIED Requirements

### Requirement: A crate new in the pull request waits for its bootstrap

The `registry` check SHALL apply the existence proof only to crates already published under `.ctl/ver.yaml` at the default branch's tip (config file present, package path declared with publisher not `none`, and manifest publishable).
Any other crate SHALL classify as `Origin::PullRequest` and pass with a bootstrap notice when crates.io lacks it, while still checking owners when crates.io has the name.
Removed or renamed crates SHALL not be proven.

#### Scenario: A new crate on a pull request

- **WHEN** a pull request adds workspace member `demo-extra` at `0.0.0`, the default branch has no `demo-extra`, crates.io has none, and `verctl check registry` runs in CI
- **THEN** it exits zero, with a notice that `demo-extra` needs `verctl release bootstrap` once it lands

#### Scenario: A pull request introduces `.ctl/ver.yaml` for an existing workspace

- **WHEN** the default branch already contains Cargo workspace members `demo-core` and `demo-cli` at `0.0.0` with no `.ctl/ver.yaml`, a pull request adds `.ctl/ver.yaml`, crates.io lacks both crates, and `verctl check registry` runs
- **THEN** both crates classify as `Origin::PullRequest` and `verctl check registry` exits zero with bootstrap notices for `demo-core` and `demo-cli`

#### Scenario: A pull request removes `publish = false` from an existing crate

- **WHEN** the default branch contains `.ctl/ver.yaml` and workspace member `demo-extra` with `publish = false`, a pull request removes `publish = false`, crates.io lacks `demo-extra`, and `verctl check registry` runs
- **THEN** `demo-extra` classifies as `Origin::PullRequest` and `verctl check registry` exits zero with a bootstrap notice

#### Scenario: A pull request switches a package off `publisher: none`

- **WHEN** the default branch contains `.ctl/ver.yaml` with `publisher: none` on package `demo`, a pull request removes `publisher: none`, crates.io lacks `demo`, and `verctl check registry` runs
- **THEN** `demo` classifies as `Origin::PullRequest` and `verctl check registry` exits zero with a bootstrap notice

#### Scenario: A new crate whose name crates.io has

- **WHEN** `.ctl/ver.yaml` sets `owners: [any-victor]`, a pull request adds `demo-extra`, the default branch has no `demo-extra`, and crates.io lists `demo-extra` owned by `alice`
- **THEN** `verctl check registry` exits non-zero, names `demo-extra`, the missing login `any-victor`, and the owners it found

#### Scenario: A new crate with owners set

- **WHEN** `.ctl/ver.yaml` sets `owners: [any-victor]`, a pull request adds `demo-extra`, which neither the default branch nor crates.io holds, and `verctl check registry` runs
- **THEN** it exits zero, runs no owner proof for `demo-extra`, and gives the bootstrap notice

#### Scenario: A crate the default branch has and the registry lacks

- **WHEN** the default branch has `.ctl/ver.yaml` and publishable `demo-extra`, crates.io has none, and `verctl check registry` runs on any pull request
- **THEN** it exits non-zero, names `demo-extra` as missing from crates.io, and names `verctl release bootstrap demo-extra` as the fix
