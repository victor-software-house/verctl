//! Progressive `SKILL.md` declaration and command metadata for `ver`.

mod topics;

use ctl_core::catalog::{CommandHints, CommandMeta};
use ctl_core::prelude::*;

use crate::cli::Cli;

/// Builds the three-tier progressive skill document served by `ver skill`.
#[must_use]
pub fn doc() -> SkillDoc {
    SkillDoc::new()
        .name(const { SkillName::from_static("verctl") })
        .description(const {
            SkillDescription::from_static(
                "Operate verctl version PRs and releases from Changesets-format fragments. Use when the user mentions verctl, ver bump, Version Packages, .changeset fragments, or stack-agnostic changelogs. Not @changesets/cli and not a forkctl verb.",
            )
        })
        .license("MIT")
        .compatibility(
            "Requires `ver` on PATH (installed via mise packslip or `cargo install verctl`).",
        )
        .allowed_tool("Bash(ver:*)")
        .section("Overview", overview())
        .commands_slot()
        .example("Adopt verctl into an existing repository", "ver init")
        .example(
            "Inspect pending fragments, asset plan, and unreleased HEAD versions",
            "ver status",
        )
        .example("Run offline fragment and served-template checks", "ver check")
        .example(
            "Preview version bumps and changelog output without writing",
            "ver bump --dry-run",
        )
        .example("Open or update the Version PR on GitHub", "ver bump --pr")
        .topic(topics::invocation())
        .topic(topics::config())
        .topic(topics::changelogs())
        .topic(topics::release())
        .topic(topics::assets())
        .topic(topics::manifests())
}

fn overview() -> Document {
    doc! {
        p {
            code { "verctl" } " ships the " code { "ver" } " executable (" code { "verctl" }
            " crate, " code { "VERCTL_*" } " environment prefix) and is not "
            code { "@changesets/cli" } " or a " code { "forkctl" } " verb. Install "
            code { "ver" } " onto " code { "PATH" } " via "
            code { "packslip:victor-software-house/verctl" } " ("
            code { r#"lazy = true, lazy_bins = ["ver"]"# } ") in " code { "mise.toml" }
            "; workflows and actions invoke bare " code { "ver" } " directly without "
            code { "mise exec --" } ". Pass " code { "--no-mise-notice" } " ("
            code { "VERCTL_NO_MISE_NOTICE=true" }
            ") to silence the notice when tool-invoking commands run outside " code { "mise" } "."
        }
        ul {
            li {
                "Every long option reads " code { "VERCTL_<LONG>" } " ("
                code { "VERCTL_CONFIG" } ", " code { "VERCTL_DRY_RUN" } ", "
                code { "VERCTL_FORMAT" } ", " code { "VERCTL_PR" } ", "
                code { "VERCTL_PROMOTE" } ", " code { "VERCTL_YES" }
                "); CLI flags win over environment variables and empty variables count as unset."
            }
            li {
                "Every command accepts " code { "--input FILE" } " (" code { "-" }
                " for stdin) and " code { "--input-format NAME" } " (" code { "VERCTL_INPUT" }
                ", " code { "VERCTL_INPUT_FORMAT" }
                ") for YAML or JSON option documents; unknown keys exit 2."
            }
            li {
                "Every command returns one typed report rendered to pretty tables, "
                code { "tsv" } " (default when piped), " code { "csv" } ", " code { "markdown" }
                ", or " code { "--format json" } " (" code { "--json" }
                ", never containing ANSI escapes); errors write to stderr and leave stdout empty."
            }
        }
        ol {
            li {
                "Add one " code { ".changeset/<slug>.md" }
                " fragment on each PR that ships user-visible behaviour."
            }
            li {
                "Each push to the default branch runs " code { ".github/workflows/release.yml" }
                ", releasing incomplete versions at " code { "HEAD" }
                " and opening or updating " code { "verctl/release/<base>" } " via "
                code { "ver bump --pr" } "."
            }
            li {
                "With an App token and " code { "required_status_checks" }
                ", prerelease-only Version PRs enable GitHub auto-merge by default; stable, promotion, and mixed Version PRs stay human-merged."
            }
            li {
                "Merging the Version PR triggers " code { ".github/workflows/release.yml" }
                " again to build assets, publish packages, and publish the draft GitHub Release."
            }
        }
    }
}

/// Registers machine-readable safety hints on `ver` commands for `ver
/// describe`.
#[must_use]
pub fn configure_meta(app: App<Cli>) -> App<Cli> {
    let read_only = CommandHints::new().read_only().idempotent();
    let local_write = CommandHints::new().idempotent();
    app.command_meta(CommandMeta::new(["status"]).hints(read_only))
        .command_meta(CommandMeta::new(["check"]).hints(read_only))
        .command_meta(CommandMeta::new(["ci"]).hints(read_only))
        .command_meta(CommandMeta::new(["semver"]).hints(read_only))
        .command_meta(CommandMeta::new(["render"]).hints(local_write))
        .command_meta(CommandMeta::new(["init"]).hints(CommandHints::new()))
        .command_meta(CommandMeta::new(["bump"]).hints(CommandHints::new()))
        .command_meta(CommandMeta::new(["release"]).hints(CommandHints::new().open_world()))
}
