//! The library behind the `verctl` command: stack-agnostic version pull
//! requests from Changesets-format fragments.
//!
//! A repository declares its packages in `.config/ver.toml` and writes one
//! Markdown fragment per change under `.changeset/`. verctl turns the pending
//! fragments into version bumps and changelog sections. It opens one Version
//! PR for them and publishes the versions once that pull request merges. The
//! command line in [`cli`] is the supported interface. The modules below are
//! re-exported from the workspace crates (`verctl-core`, `verctl-git`,
//! `verctl-github`, `verctl-registry`, and `verctl-release`). Every fallible
//! function returns [`anyhow::Result`] with context that names what failed.
//!
//! ## Quick start
//!
//! Parse a fragment and move a package's version by its bump:
//!
//! ```
//! use verctl::{bump, fragment};
//!
//! let raw = indoc::indoc! {"
//!     ---
//!     demo: minor
//!     ---
//!
//!     Read every flag from the environment.
//! "};
//! let fragment = fragment::parse_str(raw, ".changeset/env-flags.md")?;
//! let next = bump::apply("1.4.2", fragment.max_bump(), bump::FirstRelease::Patch)?;
//! assert_eq!(next, "1.5.0");
//! assert_eq!(fragment.summary, "Read every flag from the environment.");
//! # Ok::<(), anyhow::Error>(())
//! ```
//!
//! ## Release flow
//!
//! 1. [`config::Config`] is the parsed and validated `.config/ver.toml`.
//! 2. [`fragment::load_dir`] reads the pending fragments, and [`prepare::plan`]
//!    turns them into one [`prepare::PlanEntry`] per package, with the next
//!    version from [`bump::apply_with`].
//! 3. [`prepare::apply_plan`] writes each version through its [`driver`],
//!    [`release::write_changelogs`] renders the changelog sections,
//!    [`prepare::run_steps`] runs each lockfile's owner and `prepare.after`,
//!    and [`release::open_or_update_pr`] opens or updates the Version PR.
//! 4. After the merge, [`assets`] builds the declared release tarballs, and
//!    [`publish`] uploads them to a draft GitHub Release, runs each package's
//!    [`publisher`], then publishes the draft, which tags the commit.
//! 5. [`versions`] guards the other way: a manifest version that differs from
//!    the default branch without a fragment fails the check. On the Version PR,
//!    [`content::check`] replays the version step on the merge-base and fails
//!    any change the replay does not make. On any other pull request,
//!    [`pull_request::problems`] lists each change only the Version PR may
//!    make.
//!
//! ## Cargo features
//!
//! verctl has no Cargo features. Every module is always built.

/// The command line.
pub mod cli;
/// Progressive Agent Skill declaration and command metadata for `ver`.
pub mod skill;

use cli::Cli;
use ctl_core::{App, shell};
pub use verctl_core::{
    bump, changelog, ci, config, detect, driver, env, fragment, graph, lockfile, lookup, members,
    pins, process, registry_token, runners, stop,
};
pub use verctl_git as git;
pub use verctl_registry as registry;
pub use verctl_release::{
    Writes, assets, bootstrap, content, first_publish, forge, gate, init, packslip, pending,
    prepare, publish, publisher, pull_request, registry_check, release, semver_check, steps,
    templates, trust, trust_check, versions,
};

/// GitHub outputs, repositories, and pull requests.
pub mod github {
    pub use verctl_github::*;
    pub use verctl_release::forge::{base_branch, repo};
}

/// Builds the configured [`App`] for `ver`.
#[must_use]
pub fn app() -> App<Cli> {
    App::<Cli>::new("ver")
        .completion()
        .mounted_as("ver")
        .command_metas(skill::command_meta())
        .skill(skill::doc())
        .view(|cli| {
            if matches!(cli.command, cli::Command::Completion(_)) {
                shell::view(cli.format.format)
            } else {
                cli.format.view(cli.color.color())
            }
        })
}
