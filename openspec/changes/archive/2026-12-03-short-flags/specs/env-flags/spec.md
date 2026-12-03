## ADDED Requirements

### Requirement: Hand-typed options carry collision-free short forms

Every verctl option an operator types by hand SHALL have a single-character short form.
No two options on the same command, including inherited global options, SHALL share a short form.
Options meant only for CI workflows through `VERCTL_*` variables SHALL stay long-only.

#### Scenario: Hand-typed options parse in short form

- **WHEN** an operator runs `verctl version -p`, `verctl status -v libfoo -s -N`, `verctl release -s -r -a dist -N -W -B`, `verctl release asset linux-x64 -v libfoo`, `verctl release bootstrap -T`, or `verctl release trust -T`
- **THEN** clap parses each short form identically to its long option with no short-flag collisions

#### Scenario: CI-only options stay long-only

- **WHEN** clap builds `Cli::command()`
- **THEN** `--min-version`, `--github-output`, `--declared-assets`, `--stage-missing`, `--registry-token-env`, `--crates-io-api`, `--crates-io-index`, `--release-wait`, `--prebuilt-self`, and all `release packslip` options carry no short form
