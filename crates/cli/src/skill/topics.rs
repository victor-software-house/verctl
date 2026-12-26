//! Topic documents served by `ver skill <topic>`.

use ctl_core::prelude::*;

/// `VERCTL_*` env bindings, short/long flags, `ver init` onboarding, output
/// formats, and `--input`.
pub(super) fn invocation() -> SkillTopic {
    topic! {
        slug: "invocation",
        summary: "VERCTL_* env bindings, short/long flags, ver init onboarding, output formats, and --input YAML/JSON documents",
        aliases: ["io", "init"],
        keywords: ["input", "json", "env"],

        section("Flags, environment, and installation") {
            ul {
                li {
                    "Every long option reads " code("VERCTL_<LONG>") " (" code("-")
                    " becomes " code("_") ": "
                    code([
                        "VERCTL_CONFIG",
                        "VERCTL_DRY_RUN",
                        "VERCTL_FORMAT",
                        "VERCTL_PR",
                        "VERCTL_PROMOTE",
                        "VERCTL_YES",
                    ])
                    "); CLI flags beat env vars and empty variables count as unset."
                }
                li {
                    "Hand-typed flags carry short forms ("
                    code(["-c", "-d", "-n", "-f", "-q", "-y", "-a"]) ", "
                    code(["-p", "-P"], "/") ", "
                    code(["-v", "-s", "-N", "-r", "-W", "-B", "-T"])
                    "), while CI-only options stay long-only. Workflows set "
                    code("VERCTL_*") " in " code("env:") " and invoke bare "
                    code("ver <verb>") " directly."
                }
                li {
                    "Adopt into an existing repository via "
                    code("mise x packslip:victor-software-house/verctl@latest -- ver init")
                    " (or " code("ver init")
                    "). On a TTY it inspects root manifests, offers recommended defaults or customization, updates "
                    code("mise.toml") ", and writes "
                    code([
                        ".config/ver.{toml,yaml,jsonc}",
                        ".github/workflows/release.yml",
                    ])
                    ", optional " code(".config/packslip.toml") ", and "
                    code(".changeset/README.md")
                    ". Pass " code("--yes") " (" code("-y")
                    "), explicit flags, or " code("--input FILE")
                    " for non-interactive runs; existing differing files are skipped unless "
                    code("--force") " is set."
                }
                li {
                    "Packslip releases bundle shell completions, usage specs, and "
                    code("share/skills/verctl/SKILL.md") " (" code("ver skill")
                    " prints the skill directly). Manual completions use "
                    code("ver completion <zsh|bash|fish|powershell|pwsh|elvish>") "."
                }
                li {
                    "GitHub API commands pin " code("X-GitHub-Api-Version: 2026-03-10")
                    " and resolve credentials from " code("GITHUB_TOKEN") ", else "
                    code("GH_TOKEN") ", else " code("VERCTL_GITHUB_TOKEN_CMD")
                    " (executed only when both env vars are unset; command output is cached for 5 minutes by default, overridable via "
                    code("VERCTL_GITHUB_TOKEN_CMD_TTL") ")."
                }
                li {
                    "Tool-invoking commands ("
                    code(["release", "release asset", "release packslip", "bump", "semver"])
                    ") emit one notice outside " code("mise") " unless "
                    code("--no-mise-notice") " is set. "
                    code("--min-version <VERSION>")
                    " fails fast when the binary is older in semver order."
                }
            }
        }
        (output_and_input_section())
    }
}

fn output_and_input_section() -> Document {
    doc! {
        section("Output and input documents") {
            ul {
                li {
                    "Every command returns one typed report rendered to pretty tables, "
                    code("tsv") " (default when piped), " code(["csv", "markdown"])
                    ", or " code("--format json") " ("
                    code("--json") ", never containing ANSI escapes). Pass "
                    code("--stream") " for incremental records."
                }
                li {
                    "Failures write to stderr and leave stdout empty (one JSON object with "
                    code("message") " and " code("causes") " under "
                    code("--format json") "); " code("--quiet")
                    " hides successful human output only. Under " code("GITHUB_ACTIONS=true")
                    ", human failures also emit a " code("::error") " annotation."
                }
                li {
                    "Every command accepts " code("--input FILE") " (" code("-")
                    " for stdin) and " code("--input-format NAME") " ("
                    code(["VERCTL_INPUT", "VERCTL_INPUT_FORMAT"])
                    "). Precedence is CLI over env over input document over default; unknown keys exit 2."
                }
            }
            code_block("yaml") {
                "
                    # doc.yaml
                    dir: other/.changeset
                "
            }
            p {
                code("ver status --input doc.yaml") " runs identically to "
                code("ver status --dir other/.changeset") "."
            }
        }
    }
}

/// `.config/ver.toml` layout, `.changeset` fragments, bump kinds, metadata, and
/// prerelease trains.
pub(super) fn config() -> SkillTopic {
    topic! {
        slug: "config",
        summary: ".config/ver.toml layout, .changeset fragments, bump kinds, metadata, prerelease trains, and promotion",
        aliases: ["fragments", "prerelease"],
        keywords: ["changeset", "promote"],

        (config_keys_section())
        (fragments_section())
    }
}

fn config_keys_section() -> Document {
    doc! {
        section("Configuration") {
            p {
                "Declare release config in " code(".config/ver.toml") " (or "
                code(".config/ver.{yaml,yml,jsonc,json}")
                ", discovered automatically when " code("-c")
                " is omitted; two formats fail the load). Every " code("path")
                " resolves relative to the directory containing " code(".config/") ", and "
                code("verctl.toml") " is not read."
            }
            table {
                head { code("Key"), "Purpose" }
                row {
                    "packages, drivers",
                    {
                        "Declared packages, manifest drivers, "
                        code(["first_minor", "prerelease"]) ", and "
                        code("publish") " options."
                    }
                }
                row {
                    "changelog, release_notes",
                    "Changelog dates, internal author exclusions, and optional MiniJinja overrides."
                }
                row {
                    "prepare, proposal",
                    {
                        "Legacy " code(["prepare.after", "stage"], "/")
                        " hooks and Version PR title/commit message."
                    }
                }
                row {
                    "steps, at, ecosystems",
                    {
                        "Declarative lifecycle steps ("
                        code(["version", "verify", "released"]) ") and custom ecosystems."
                    }
                }
                row {
                    "publishers, publish",
                    {
                        "Custom publisher recipes and top-level "
                        code(["publish.before", "publish.after"], "/") " hooks."
                    }
                }
                row {
                    "tags",
                    { "Release tag template (" code("v{version}") " by default)." }
                }
                row {
                    "assets, packslip, vendored",
                    "Release tarballs, macOS signing, generated files, Sigstore packslips, and vendored builds."
                }
                row {
                    "patterns, pins, templates",
                    {
                        "Version rewrite patterns, pinned files, and served "
                        code(".config/templates/") "."
                    }
                }
                row {
                    "runners, ci",
                    "Reusable runner label definitions and CI matrix jobs."
                }
                row {
                    "owners, release_workflow, trusted_publishing_only, release_checks",
                    "Registry ownership, OIDC trust enforcement, and pre-release checks."
                }
            }
        }
    }
}

fn fragments_section() -> Document {
    doc! {
        section("Fragments, metadata, first releases, and prereleases") {
            p {
                "Fragments live at " code(".changeset/<slug>.md")
                " with YAML frontmatter mapping package names to bump levels ("
                code(["major", "minor", "patch", "patch!", "none", "promote"])
                ") followed by the Markdown summary body:"
            }
            code_block("md") {
                r#"
                    ---
                    demo: minor
                    "@scope/pkg": patch
                    _:
                      kind: added
                      scope: cli
                      highlight: true
                    ---

                    Add structured release notes across changelogs and Version PRs.
                "#
            }
            ul {
                li {
                    "Classify entries with " code("verctl:group") " or " code("_:")
                    " under eight canonical headings ("
                    code([
                        "Added",
                        "Changed",
                        "Performance",
                        "Fixed",
                        "Deprecated",
                        "Removed",
                        "Security",
                        "Breaking",
                    ])
                    "). " code("_:") " also supports "
                    code([
                        "scope",
                        "highlight",
                        "prerelease_only",
                        "supersedes",
                        "stable_summary",
                    ])
                    ", and " code("migration") ". Optional "
                    code(".changeset/RELEASE_HEADER.md")
                    " prepends an editorial summary paragraph."
                }
                li {
                    code("patch!") " marks an intentional API break on a patch release: "
                    code("ver semver")
                    " skips the package while pending and changelogs file it under "
                    code("### Breaking") "."
                }
                li {
                    "New packages start at " code("0.0.0") " (first " code("patch")
                    " releases " code("0.0.1") "); " code("minor") " or "
                    code("major") " on " code("0.0.0") " requires "
                    code("first_minor = true") ". " code("ver release") " and "
                    code("ver status") " ignore " code("0.0.0")
                    " packages until listed on crates.io or created with "
                    code("ver release --new") "."
                }
                li {
                    "Start a prerelease train by suffixing a bump with " code("-<tag>")
                    " (such as " code("minor-rc") " or " code("patch!-rc")
                    ") or passing " code("--prerelease <tag>") " ("
                    code("VERCTL_PRERELEASE") "). Promote to stable with "
                    code("ver bump --promote --pr") " (" code("VERCTL_PROMOTE=true")
                    ") or a " code("<package>: promote") " fragment; static "
                    code(r#"prerelease = "<tag>""#)
                    " in config must be removed before promoting."
                }
            }
        }
    }
}

/// Askama/MiniJinja changelog surfaces, Version PRs, `ver check` modes, and
/// release gate labels.
pub(super) fn changelogs() -> SkillTopic {
    topic! {
        slug: "changelogs",
        summary: "Askama/MiniJinja changelog surfaces, Version PR branch targeting, ver check modes, and release gate labels",
        aliases: ["checks", "gate"],
        keywords: ["versions", "registry", "trust"],

        section("Changelogs and release notes") {
            ul {
                li {
                    "Built-in Markdown templates (" code("CHANGELOG.md")
                    ", Version PR bodies, GitHub Releases, and " code("$GITHUB_STEP_SUMMARY")
                    ") compile in via Askama; optional repository overrides ("
                    code(["changelog.template", "proposal.template", "release_notes.template"])
                    ") render through MiniJinja, and "
                    code("release_notes.headline") " sets a GitHub Release headline."
                }
                li {
                    "Each section includes an ISO " code("YYYY-MM-DD") " date ("
                    code("changelog.dates = false")
                    " disables), a GitHub compare link, period-terminated entries linked to PR or commit, and fork contributor bylines outside "
                    code("changelog.internal_authors") "."
                }
            }
        }
        section("Version PRs and ver check modes") {
            p {
                code("ver bump") " writes bumps locally (" code("--dry-run")
                " previews). " code("ver bump --pr") " targets " code("GITHUB_REF_NAME")
                ", else " code("VERCTL_DEFAULT_BRANCH") ", else " code("origin/HEAD")
                " (never guessing " code("main")
                "), rewrites out-of-range workspace dependents, refreshes lockfiles, applies pins and templates, prepends changelogs, deletes consumed fragments, creates GitHub-Verified commits via GraphQL (falling back to Smart HTTP on mode/symlink edits), and closes stale Version PRs when no fragments remain."
            }
            p {
                code("ver check [CHECK]...") " runs selected checks from "
                code(["fragments", "served", "versions", "registry"])
                ", and " code("trust") " (bare runs "
                code("fragments") " and " code("served") "; " code("-a") " runs all):"
            }
            ul {
                li {
                    code("fragments") ": validates pending fragments and bump plans."
                }
                li {
                    code("served") ": fails when " code("[[pins]]") " or "
                    code(".config/templates/") " outputs drift from " code("HEAD")
                    " (fix with " code("ver render") ")."
                }
                li {
                    code("versions") ": outside " code("verctl/release/<base>")
                    ", fails hand-edited versions, changelogs, or publish-setting diffs; on the Version PR branch, replays "
                    code("ver bump") " from merge-base and fails unexplained drift."
                }
                li {
                    code("registry") ": verifies crates.io existence, " code("owners")
                    ", and " code("trustpub_only")
                    ", and on PR/merge_group enforces the release gate (waiting up to "
                    code("--release-wait") " seconds, default 1800). Label "
                    code("verctl: repair-release")
                    " passes the gate for CI/release plumbing repairs; "
                    code("verctl: bypass-gate") " bypasses only the gate."
                }
                li {
                    code("trust") ": requires " code("VERCTL_OWNER_TOKEN")
                    " and verifies GitHub trusted publisher entries ("
                    code("release_workflow") ", default " code("release.yml") ") and "
                    code("trustpub_only") "."
                }
            }
        }
    }
}

/// First publish bootstrap, crates.io and npm OIDC trusted publishing, draft
/// releases, and security.
pub(super) fn release() -> SkillTopic {
    topic! {
        slug: "release",
        summary: "First publish bootstrap, crates.io and npm OIDC trusted publishing, draft releases, and security boundaries",
        aliases: ["publish", "bootstrap"],
        keywords: ["oidc", "crates", "npm"],

        section("Releasing and security boundaries") {
            ul {
                li {
                    code("ver release") " publishes every incomplete version in "
                    code("HEAD") "'s manifests after proving " code("HEAD")
                    " sits on the default branch, " code(".github/workflows/")
                    " matches default tip (overridable via "
                    code(["--allow-off-default-branch", "--allow-workflow-change"], " / ")
                    "), and " code("release_checks")
                    " (default " code("[registry, trust]") ") pass."
                }
                li {
                    "It creates a draft GitHub Release, uploads assets, runs "
                    code("publish.before")
                    ", publishes packages in workspace dependency order (checking the registry before and after each upload), runs "
                    code("publish.after")
                    ", and publishes the draft last to create the tag. Every step is safe to rerun; "
                    code("--dry-run") " proves reads without writing."
                }
                li {
                    "In CI, crates.io uploads require OIDC (" code("VERCTL_REGISTRY_TOKEN")
                    " is refused), static non-crates.io tokens require "
                    code("--allow-static-registry-token")
                    ", only the active publisher receives the registry token, and no child process receives "
                    code("GITHUB_TOKEN") " or " code("GH_TOKEN") ". Set "
                    code(r#"publisher = "none""#) " (or " code("publish = false")
                    ") for GitHub-only releases."
                }
            }
        }
        section("Bootstrapping new crates and npm packages") {
            ul {
                li {
                    "Because crates.io OIDC cannot create brand-new crates, "
                    code(".github/workflows/release.yml") " sets "
                    code("VERCTL_STAGE_MISSING=true")
                    ": CI publishes eligible existing crates, stages built assets into the draft Release, writes "
                    code("staged=true") ", and exits zero (" code("awaiting-bootstrap") ")."
                }
                li {
                    "Run " code("ver release bootstrap [CRATE]...") " locally with "
                    code("VERCTL_REGISTRY_TOKEN") " and " code("VERCTL_OWNER_TOKEN")
                    " to create missing crates, register OIDC trusted publishers, and enable "
                    code("trustpub_only")
                    " (deferring existing OIDC crates and draft finalization back to CI)."
                }
                li {
                    "For public npm packages (" code(["bun", "pnpm", "npm", "yarn"]) "), "
                    code("ver release bootstrap") " and " code("ver release trust")
                    " run interactive npm browser login, handle 2FA, wait for packument visibility, and register GitHub Actions OIDC trusted publishers."
                }
            }
        }
        section("Reusable release workflow") {
            p {
                "Call "
                code("victor-software-house/verctl/.github/workflows/release.yml@<sha>")
                " with " code(["contents: write", "pull-requests: write", "id-token: write"])
                ", and " code("attestations: write")
                ", passing App and workflow secrets. Jobs invoke bare " code("ver")
                " directly from locked " code("mise.toml") " tools."
            }
        }
    }
}

/// Built-in release targets, archives, `assets.generated`, macOS signing,
/// packslip, and vendored sets.
pub(super) fn assets() -> SkillTopic {
    topic! {
        slug: "assets",
        summary: "Built-in release targets, archives, assets.generated, macOS signing, packslip signing, and vendored sets",
        aliases: ["packslip", "targets"],
        keywords: ["tarball", "signing"],

        ul {
            li {
                "Built-in targets ("
                code([
                    "darwin-arm64",
                    "linux-x64",
                    "linux-arm64",
                    "linux-x64-musl",
                    "linux-arm64-musl",
                    "windows-x64",
                    "windows-arm64",
                    "windows-x64-gnu",
                ])
                ") default runner, OS, arch, and triple (Windows defaults to " code("zip")
                " and " code("{bin}.exe") "); custom targets must specify all four."
            }
            li {
                "Pack a " code("binary") " or " code("dir") " + " code("files")
                " as " code(["tar.gz", "zip"]) ", or " code("raw")
                ", with optional " code("assets.attest") " ("
                code(["true", "link", "false"], "/") "), " code("assets.generated")
                " (files written from " code("{binary}")
                " such as usage specs or skills), " code("--prebuilt-self") ", and "
                code("macos_signing: app|installer") "."
            }
            li {
                "Per-target " code("timeout_minutes")
                " (1 to 80, default 15) bounds each step, and per-target " code("env")
                " passes non-credential variables (such as " code("DEVELOPER_DIR") ")."
            }
            li {
                "Configure " code("[packslip]") " (" code(["manifest", "attest", "pubkey"])
                ") to sign tarballs into " code("packslip.sigstore.json") " via "
                code("ver release packslip")
                " (keyless Sigstore by default, or private-key via " code("VERCTL_PACKSLIP_KEY")
                ", requiring " code("packslip") " in " code("mise.toml")
                "). Per-target " code("assets.<target>.packslip") " maps into "
                code("[[artifact]]") " fields."
            }
            li {
                code("vendored.<name>") " declares standalone upstream asset builds planned with "
                code("ver status --vendored <name>") " and built with "
                code("ver release asset <id> --vendored <name>") "."
            }
        }
    }
}

/// Built-in manifest drivers, pins, served templates, extension steps, hooks,
/// and CI matrix planning.
pub(super) fn manifests() -> SkillTopic {
    topic! {
        slug: "manifests",
        summary: "Built-in manifest drivers, pins, served templates, extension steps, hooks, and CI matrix planning",
        aliases: ["steps", "drivers"],
        keywords: ["pins", "hooks"],

        section("Drivers, pins, templates, and lifecycle steps") {
            ul {
                li {
                    "Built-in drivers cover "
                    code(["Cargo.toml", "package.json", "pyproject.toml"])
                    " (requires explicit publisher or none; rejects dynamic versions), "
                    code("go.mod") " (" code("// vX.Y.Z") " on module line), "
                    code("VERSION") ", and " code("marker: true") " ("
                    code("# version: X.Y.Z") ")."
                }
                li {
                    "For other files, keep the canonical version in " code("VERSION")
                    " and generate them from " code(".config/templates/")
                    " (tracked in git, top-level " code("{%- set ... -%}")
                    " exports, never overlapping " code("[[pins]]")
                    ") or rewrite with bounded " code("[[pins]]") " patterns. Run "
                    code("ver render") " to apply all pins and templates at " code("HEAD") "."
                }
                li {
                    "Declare machines under " code("runners") " for " code("ci") " or "
                    code("assets") ". " code("ver semver")
                    " runs offline " code("cargo semver-checks --release-type minor")
                    " against the baseline git tag without waiting for docs.rs."
                }
                li {
                    "Declare custom lifecycle steps under " code("steps") " ("
                    code("task") " or " code("run") ", optional " code("writes")
                    " and " code("check") ") attached at "
                    code(["version", "verify"]) ", or " code("released") " under "
                    code("at") " or " code("packages[].at") "; each step receives "
                    code("VERCTL_PLAN") " JSON with credentials stripped."
                }
            }
        }
        section("Stop conditions") {
            ul {
                li { "A " code("0.x") " package receives a " code("major") " fragment." }
                li { code("ver") " refuses a " code("0.0.0") " package bump." }
                li {
                    "A fragment names a package absent from " code("packages") "."
                }
            }
        }
    }
}
