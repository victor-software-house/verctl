mod coverage;

use std::fs;
use std::path::Path;

use indoc::indoc;
use rstest::rstest;
use verctl_core::config::{Config, Prerelease};
use verctl_test_support::{Suite, git};

use super::{
    BuiltinTarget, ConfigFormat, ConflictPolicy, FileAction, PackageEcosystem, PackslipMode, apply,
    inspect, plan, render_mise_toml,
};
use crate::Writes;

fn init_git_repo(dir: &Path) {
    git(dir, &["init", "-b", "main"]);
    git(
        dir,
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/example-org/sample-tool.git",
        ],
    );
}

#[test]
fn inspect_resolves_git_root_from_nested_crate() {
    let suite = Suite::new("init-git-root");
    let root = suite.scenario("workspace");
    init_git_repo(root.path());
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            resolver = "3"
            members = ["crates/app"]

            [workspace.package]
            version = "0.2.0"
            edition = "2024"
        "#},
    );
    root.file(
        "crates/app/Cargo.toml",
        indoc! {r#"
            [package]
            name = "sample-cli"
            version.workspace = true
            edition.workspace = true

            [[bin]]
            name = "sample"
            path = "src/main.rs"
        "#},
    );
    root.file("crates/app/src/main.rs", "fn main() {}\n");
    root.file("Cargo.lock", "version = 4\n");

    let inspection = inspect(&root.path().join("crates/app")).expect("inspect from nested crate");
    assert_eq!(
        inspection.root,
        root.path().canonicalize().expect("canonical root")
    );
    assert!(inspection.is_git_repo);
    assert_eq!(
        inspection
            .remote
            .as_ref()
            .map(|repo| format!("{}/{}", repo.owner, repo.name)),
        Some("example-org/sample-tool".to_owned())
    );
    assert_eq!(inspection.packages.len(), 1);
    let pkg = &inspection.packages[0];
    assert_eq!(pkg.name, "sample-cli");
    assert_eq!(pkg.path, "Cargo.toml");
    assert_eq!(pkg.ecosystem, PackageEcosystem::Cargo);
    assert_eq!(pkg.binaries, vec!["sample".to_owned()]);
    assert_eq!(pkg.lockfile_path.as_deref(), Some("Cargo.lock"));
}

#[rstest]
#[case::toml(ConfigFormat::Toml, ".config/ver.toml")]
#[case::yaml(ConfigFormat::Yaml, ".config/ver.yaml")]
#[case::jsonc(ConfigFormat::Jsonc, ".config/ver.jsonc")]
fn plan_and_apply_generates_valid_config_across_formats(
    #[case] format: ConfigFormat,
    #[case] expected_path: &str,
) {
    let suite = Suite::new(&format!("init-format-{}", format.as_str()));
    let root = suite.scenario("cargo-bin");
    init_git_repo(root.path());
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "sample-tool"
            version = "0.1.0"
            edition = "2024"
        "#},
    );
    root.file("src/main.rs", "fn main() {}\n");
    root.file("Cargo.lock", "version = 4\n");

    let inspection = inspect(root.path()).expect("inspect");
    let mut options = inspection.recommended_options(
        "0.10.0-rc.8",
        Some("0123456789abcdef0123456789abcdef01234567"),
    );
    options.config_format = format;
    options.owners = vec!["maintainer".to_owned()];
    options.prerelease = Some(Prerelease::new("rc").expect("valid prerelease"));

    let init_plan = plan(&inspection, &options).expect("plan");
    let applied = apply(&init_plan, Writes::Apply).expect("apply");
    assert!(!applied.dry_run);
    assert!(applied.written.iter().any(|path| path == expected_path));

    let loaded = Config::load(&root.path().join(expected_path)).expect("load generated config");
    assert_eq!(loaded.packages.len(), 1);
    assert_eq!(loaded.packages[0].name, "sample-tool");
    assert!(loaded.assets.is_some());
    assert!(loaded.packslip.is_some());

    let workflow = fs::read_to_string(root.path().join(".github/workflows/release.yml"))
        .expect("read workflow");
    assert!(workflow.contains("0123456789abcdef0123456789abcdef01234567 # v0.10.0-rc.8"));
}

#[test]
fn surgical_mise_merge_preserves_comments_tasks_and_is_idempotent() {
    let existing = indoc! {r#"
        # Repository tools
        min_version = "2026.12.4"

        [tools]
        rust = "1.100.0"

        [env]
        RUST_LOG = "info"

        [tasks.verify]
        run = "cargo test"
    "#};

    let updated =
        render_mise_toml(Some(existing), "0.10.0-rc.8", PackslipMode::Enabled).expect("merge mise");
    let expected = indoc! {r#"
        # Repository tools
        min_version = "2026.12.4"

        [tools]
        rust = "1.100.0"
        "packslip:victor-software-house/verctl" = { version = "0.10.0-rc.8", lazy = true, lazy_bins = ["ver"] }
        packslip = { version = "1.11.5", lazy = true, lazy_bins = ["packslip"] }

        [env]
        RUST_LOG = "info"

        [tasks.verify]
        run = "cargo test"
    "#};
    assert_eq!(updated, expected);

    let rerun = render_mise_toml(Some(&updated), "0.10.0-rc.8", PackslipMode::Enabled)
        .expect("idempotent rerun");
    assert_eq!(rerun, updated);
}

#[test]
fn conflict_policy_skips_custom_workflow_until_forced() {
    let suite = Suite::new("init-conflicts");
    let root = suite.scenario("existing-workflow");
    init_git_repo(root.path());
    root.file(
        "package.json",
        indoc! {r#"
            {
              "name": "@example/web",
              "version": "0.1.0",
              "packageManager": "bun@1.3.0"
            }
        "#},
    );
    root.file("bun.lock", "");
    root.file(
        ".github/workflows/release.yml",
        indoc! {"
            name: Custom Release
            on: workflow_dispatch
        "},
    );
    root.file("release-plz.toml", "[workspace]\n");

    let inspection = inspect(root.path()).expect("inspect");
    assert_eq!(inspection.packages[0].inferred_publisher, "bun");
    assert!(
        inspection
            .existing
            .competing_tools
            .iter()
            .any(|tool| tool.contains("release-plz"))
    );

    let keep_options = inspection.recommended_options("0.10.0-rc.8", None);
    let keep_plan = plan(&inspection, &keep_options).expect("plan keep");
    let workflow_entry = keep_plan
        .files
        .iter()
        .find(|file| file.path == ".github/workflows/release.yml")
        .expect("workflow entry");
    assert_eq!(workflow_entry.action, FileAction::Skip);

    let mut force_options = keep_options;
    force_options.conflict_policy = ConflictPolicy::Overwrite;
    let force_plan = plan(&inspection, &force_options).expect("plan force");
    let forced_entry = force_plan
        .files
        .iter()
        .find(|file| file.path == ".github/workflows/release.yml")
        .expect("forced workflow entry");
    assert_eq!(forced_entry.action, FileAction::Overwrite);
}

#[rstest]
#[case::toml(ConfigFormat::Toml, ".config/ver.toml")]
#[case::yaml(ConfigFormat::Yaml, ".config/ver.yaml")]
#[case::jsonc(ConfigFormat::Jsonc, ".config/ver.jsonc")]
fn detects_cargo_workspace_internal_pins_and_validates_config(
    #[case] format: ConfigFormat,
    #[case] expected_path: &str,
) {
    let suite = Suite::new(&format!("init-ws-pins-{}", format.as_str()));
    let root = suite.scenario("workspace-pins");
    init_git_repo(root.path());
    root.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            resolver = "3"
            members = ["crates/core", "crates/cli"]

            [workspace.package]
            version = "0.1.0"
            edition = "2024"

            [workspace.dependencies]
            sample-core = { path = "crates/core", version = "=0.1.0" }
        "#},
    );
    root.file(
        "crates/core/Cargo.toml",
        indoc! {r#"
            [package]
            name = "sample-core"
            version.workspace = true
            edition.workspace = true
        "#},
    );
    root.file("crates/core/src/lib.rs", "");
    root.file(
        "crates/cli/Cargo.toml",
        indoc! {r#"
            [package]
            name = "sample-cli"
            version.workspace = true
            edition.workspace = true

            [dependencies]
            sample-core.workspace = true
        "#},
    );
    root.file("crates/cli/src/main.rs", "fn main() {}\n");

    let inspection = inspect(root.path()).expect("inspect");
    assert_eq!(inspection.packages[0].internal_pins.len(), 1);
    assert_eq!(
        inspection.packages[0].internal_pins[0].crate_name,
        "sample-core"
    );

    let mut options = inspection.recommended_options("0.10.0-rc.8", None);
    options.config_format = format;
    options.targets = vec![BuiltinTarget::DarwinArm64, BuiltinTarget::LinuxX64Musl];
    let init_plan = plan(&inspection, &options).expect("plan with internal pins");
    let config_file = init_plan
        .files
        .iter()
        .find(|file| file.path == expected_path)
        .expect("config file");
    let parsed =
        Config::parse_as(Path::new(expected_path), &config_file.contents).expect("valid config");
    assert!(parsed.patterns.contains_key("sample-core-requirement"));
    assert_eq!(parsed.pins.len(), 1);
    let assets = parsed.assets.expect("assets configured");
    assert!(assets.targets.contains_key("linux-x64-musl"));
}

#[rstest]
#[case::python(
    "pyproject.toml",
    indoc! {r#"
        [project]
        name = "sample-py"
        version = "0.3.0"
    "#},
    PackageEcosystem::Python,
    "sample-py"
)]
#[case::go(
    "go.mod",
    "module github.com/example-org/sample-go // v0.4.0\n",
    PackageEcosystem::Go,
    "sample-go"
)]
#[case::version("VERSION", "0.5.0\n", PackageEcosystem::Version, "case-root")]
fn inspects_and_plans_non_cargo_ecosystems(
    #[case] manifest_name: &str,
    #[case] body: &str,
    #[case] expected_ecosystem: PackageEcosystem,
    #[case] expected_name: &str,
) {
    let suite = Suite::new(&format!("init-eco-{}", expected_ecosystem.as_str()));
    let root = suite.scenario("sandbox");
    root.file(format!("case-root/{manifest_name}"), body);
    let project_dir = root.path().join("case-root");

    let inspection = inspect(&project_dir).expect("inspect");
    assert_eq!(inspection.packages.len(), 1);
    assert_eq!(inspection.packages[0].ecosystem, expected_ecosystem);
    assert_eq!(inspection.packages[0].name, expected_name);

    let options = inspection.recommended_options("0.10.0-rc.8", None);
    let init_plan = plan(&inspection, &options).expect("plan");
    let applied = apply(&init_plan, Writes::Apply).expect("apply");
    assert!(
        applied
            .written
            .iter()
            .any(|path| path == ".config/ver.toml")
    );
    let loaded = Config::load(&project_dir.join(".config/ver.toml")).expect("valid config");
    assert_eq!(loaded.packages[0].name, expected_name);
}
