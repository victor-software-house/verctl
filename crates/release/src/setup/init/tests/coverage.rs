use std::path::Path;
use std::str::FromStr;

use indoc::indoc;
use rstest::rstest;
use serde_json::Value;
use verctl_core::config::Config;
use verctl_test_support::Suite;

use super::super::{
    BuiltinTarget, ConfigFormat, FileAction, MiseState, PackageEcosystem, PackslipMode,
    WorkflowState, inspect, plan, render_mise_toml, render_release_workflow, render_ver_config,
};
use super::init_git_repo;

#[rstest]
#[case::cargo(PackageEcosystem::Cargo, "cargo")]
#[case::npm(PackageEcosystem::Npm, "npm")]
#[case::python(PackageEcosystem::Python, "python")]
#[case::go(PackageEcosystem::Go, "go")]
#[case::version(PackageEcosystem::Version, "version")]
fn ecosystem_display_matches_expected(#[case] eco: PackageEcosystem, #[case] expected: &str) {
    assert_eq!(eco.to_string(), expected);
}

#[rstest]
#[case::create(FileAction::Create, "create")]
#[case::update(FileAction::Update, "update")]
#[case::overwrite(FileAction::Overwrite, "overwrite")]
#[case::unchanged(FileAction::Unchanged, "unchanged")]
#[case::skip(FileAction::Skip, "skip")]
fn file_action_display_matches_expected(#[case] action: FileAction, #[case] expected: &str) {
    assert_eq!(action.to_string(), expected);
}

#[rstest]
#[case::darwin_arm64(BuiltinTarget::DarwinArm64, "darwin-arm64")]
#[case::linux_x64(BuiltinTarget::LinuxX64, "linux-x64")]
#[case::linux_arm64(BuiltinTarget::LinuxArm64, "linux-arm64")]
#[case::linux_x64_musl(BuiltinTarget::LinuxX64Musl, "linux-x64-musl")]
#[case::linux_arm64_musl(BuiltinTarget::LinuxArm64Musl, "linux-arm64-musl")]
fn builtin_target_round_trips_and_has_hint(#[case] target: BuiltinTarget, #[case] expected: &str) {
    assert_eq!(target.to_string(), expected);
    assert_ne!(target.hint(), "");
    assert_eq!(BuiltinTarget::from_str(expected), Ok(target));
}

#[test]
fn enum_parsing_mise_state_and_inspection_serialization_work() {
    assert_eq!(
        ConfigFormat::from_path(Path::new(".config/ver.toml")),
        Some(ConfigFormat::Toml)
    );
    assert_eq!(
        ConfigFormat::from_path(Path::new(".config/ver.yml")),
        Some(ConfigFormat::Yaml)
    );
    assert_eq!(
        ConfigFormat::from_path(Path::new(".config/ver.json")),
        Some(ConfigFormat::Jsonc)
    );
    assert_eq!(ConfigFormat::from_path(Path::new("README.md")), None);
    assert_eq!(ConfigFormat::Toml.to_string(), "toml");
    assert_eq!(ConfigFormat::Yaml.to_string(), "yaml");
    assert_eq!(ConfigFormat::Jsonc.to_string(), "jsonc");
    assert_eq!(ConfigFormat::from_str("toml"), Ok(ConfigFormat::Toml));
    assert_eq!(ConfigFormat::from_str("yml"), Ok(ConfigFormat::Yaml));
    assert_eq!(ConfigFormat::from_str("json"), Ok(ConfigFormat::Jsonc));

    let bad_fmt = ConfigFormat::from_str("ini").expect_err("invalid config format");
    assert_eq!(
        bad_fmt,
        r#"config format must be toml, yaml, or jsonc, not "ini""#
    );

    let bad_target = BuiltinTarget::from_str("windows-x64").expect_err("invalid target");
    assert_eq!(
        bad_target,
        r#"target must be one of darwin-arm64, linux-x64, linux-arm64, linux-x64-musl, linux-arm64-musl, not "windows-x64""#
    );

    assert!(!MiseState::Missing.is_present());
    assert!(
        MiseState::Present {
            has_verctl: true,
            has_packslip: false,
        }
        .is_present()
    );

    let suite = Suite::new("init-serialize-remote");
    let root = suite.scenario("git-repo");
    init_git_repo(root.path());
    root.file("VERSION", "0.1.0\n");
    let inspection = inspect(root.path()).expect("inspect");
    let serialized: Value = serde_json::to_value(&inspection).expect("serialize inspection");
    assert_eq!(serialized["remote"], "example-org/sample-tool");
}

#[rstest]
#[case::toml(ConfigFormat::Toml)]
#[case::yaml(ConfigFormat::Yaml)]
#[case::jsonc(ConfigFormat::Jsonc)]
fn inspects_pnpm_workspace_with_github_packages_registry(#[case] format: ConfigFormat) {
    let suite = Suite::new(&format!("init-pnpm-ws-{}", format.as_str()));
    let pnpm = suite.scenario("pnpm");
    pnpm.file(
        "pnpm-workspace.yaml",
        indoc! {"
            # workspace packages
            packages:
              - 'packages/*'
              - '!packages/ignored'
        "},
    );
    pnpm.file(
        "packages/sdk/package.json",
        indoc! {r#"
            {
              "name": "@example/sdk",
              "version": "0.2.0",
              "publishConfig": {
                "registry": "https://npm.pkg.github.com"
              }
            }
        "#},
    );
    pnpm.file(
        "packages/internal/package.json",
        indoc! {r#"
            {
              "name": "@example/internal",
              "version": "0.2.0",
              "private": true
            }
        "#},
    );
    pnpm.file(
        "packages/ignored/package.json",
        indoc! {r#"
            {
              "name": "@example/ignored",
              "version": "0.2.0"
            }
        "#},
    );
    let pnpm_insp = inspect(pnpm.path()).expect("inspect pnpm workspace");
    let names: Vec<&str> = pnpm_insp
        .packages
        .iter()
        .map(|pkg| pkg.name.as_str())
        .collect();
    assert_eq!(names, vec!["@example/internal", "@example/sdk"]);
    let sdk = pnpm_insp
        .packages
        .iter()
        .find(|pkg| pkg.name == "@example/sdk")
        .expect("sdk");
    assert_eq!(sdk.inferred_registry.as_deref(), Some("github"));
    let internal = pnpm_insp
        .packages
        .iter()
        .find(|pkg| pkg.name == "@example/internal")
        .expect("internal");
    assert_eq!(internal.inferred_publisher, "none");

    let mut opts = pnpm_insp.recommended_options("0.10.0-rc.8", None);
    opts.config_format = format;
    let rendered = render_ver_config(&pnpm_insp, &opts).expect("render js workspace");
    let parsed = Config::parse_as(Path::new(format.path()), &rendered).expect("valid js workspace");
    assert_eq!(parsed.packages.len(), 2);
    assert_eq!(parsed.packages[1].registry.as_deref(), Some("github"));
}

#[test]
fn inspects_package_json_array_and_object_workspaces() {
    let suite = Suite::new("init-pkg-json-workspaces");

    let array_ws = suite.scenario("array-ws");
    array_ws.file(
        "package.json",
        indoc! {r#"
            {
              "name": "root",
              "private": true,
              "workspaces": ["libs/*"]
            }
        "#},
    );
    array_ws.file(
        "libs/core/package.json",
        indoc! {r#"
            {
              "name": "@example/core",
              "version": "0.1.0"
            }
        "#},
    );
    let array_insp = inspect(array_ws.path()).expect("inspect array workspaces");
    assert_eq!(array_insp.packages.len(), 1);
    assert_eq!(array_insp.packages[0].name, "@example/core");

    let obj_ws = suite.scenario("obj-ws");
    obj_ws.file(
        "package.json",
        indoc! {r#"
            {
              "name": "root",
              "private": true,
              "workspaces": {
                "packages": ["apps/*"]
              }
            }
        "#},
    );
    obj_ws.file(
        "apps/web/package.json",
        indoc! {r#"
            {
              "name": "@example/web",
              "version": "0.1.0"
            }
        "#},
    );
    let obj_insp = inspect(obj_ws.path()).expect("inspect object workspaces");
    assert_eq!(obj_insp.packages.len(), 1);
    assert_eq!(obj_insp.packages[0].name, "@example/web");
}

#[test]
fn inspects_cargo_workspace_naming_existing_files_and_error_cases() {
    let suite = Suite::new("init-edge-cases");

    let root_pkg_ws = suite.scenario("root-pkg-ws");
    root_pkg_ws.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "root-named"
            version = "0.1.0"
            edition = "2024"

            [workspace]
            resolver = "3"
            members = ["crates/sub"]

            [workspace.package]
            version = "0.1.0"
            edition = "2024"
        "#},
    );
    root_pkg_ws.file("src/lib.rs", "");
    root_pkg_ws.file(
        "crates/sub/Cargo.toml",
        indoc! {r#"
            [package]
            name = "sub-crate"
            version.workspace = true
            edition.workspace = true
        "#},
    );
    root_pkg_ws.file("crates/sub/src/lib.rs", "");
    root_pkg_ws.file(
        "mise.toml",
        indoc! {r#"
            [tools]
            "packslip:victor-software-house/verctl" = "0.10.0-rc.8"
            packslip = "1.11.5"
        "#},
    );
    root_pkg_ws.file(
        ".github/workflows/release.yml",
        indoc! {"
            name: Release
            jobs:
              release:
                uses: victor-software-house/verctl/.github/workflows/release.yml@v0.10.0
        "},
    );
    root_pkg_ws.file(
        ".config/ver.yaml",
        indoc! {"
            packages:
              - name: root-named
                path: Cargo.toml
        "},
    );
    let root_insp = inspect(root_pkg_ws.path()).expect("inspect root-pkg workspace");
    assert_eq!(root_insp.packages[0].name, "root-named");
    assert_eq!(
        root_insp.existing.mise,
        MiseState::Present {
            has_verctl: true,
            has_packslip: true,
        }
    );
    assert_eq!(root_insp.existing.workflow, WorkflowState::Verctl);

    let mut mismatch_opts = root_insp.recommended_options("0.10.0-rc.8", Some("v0.10.0"));
    mismatch_opts.config_format = ConfigFormat::Toml;
    let mismatch_plan = plan(&root_insp, &mismatch_opts).expect("plan mismatch format");
    assert_eq!(
        mismatch_plan.notices.last().map(String::as_str),
        Some(
            "repository already has .config/ver.yaml; having two .config/ver.* files fails `ver` config discovery"
        )
    );
    let wf = render_release_workflow(&root_insp, &mismatch_opts);
    assert!(wf.contains("release.yml@v0.10.0\n"));

    mismatch_opts.selected_packages = vec!["nonexistent".to_owned()];
    let empty_err =
        render_ver_config(&root_insp, &mismatch_opts).expect_err("unknown selected package");
    assert_eq!(
        empty_err.to_string(),
        "no packages selected or detected; add a package manifest (Cargo.toml, package.json, pyproject.toml, go.mod, or VERSION) first"
    );
}

#[test]
fn inspects_cargo_library_workspace_and_rejects_non_table_mise_tools() {
    let suite = Suite::new("init-lib-ws-and-bad-mise");
    let lib_ws = suite.scenario("lib-ws");
    lib_ws.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            resolver = "3"
            members = ["crates/alpha"]

            [workspace.package]
            version = "0.1.0"
            edition = "2024"
        "#},
    );
    lib_ws.file(
        "crates/alpha/Cargo.toml",
        indoc! {r#"
            [package]
            name = "alpha-lib"
            version.workspace = true
            edition.workspace = true
        "#},
    );
    lib_ws.file("crates/alpha/src/lib.rs", "");
    let lib_insp = inspect(lib_ws.path()).expect("inspect lib workspace");
    assert_eq!(lib_insp.packages[0].name, "alpha-lib");

    let mise_err = render_mise_toml(
        Some("tools = \"bad\"\n"),
        "0.10.0-rc.8",
        PackslipMode::Disabled,
    )
    .expect_err("non-table tools must fail");
    assert_eq!(
        mise_err.to_string(),
        "existing mise.toml has a non-table [tools] entry"
    );
}

#[rstest]
#[case::bad_cargo("Cargo.toml", "not = [toml\n", "could not parse Cargo.toml")]
#[case::bad_pyproject("pyproject.toml", "not = [toml\n", "could not parse pyproject.toml")]
#[case::dynamic_pyproject(
    "pyproject.toml",
    indoc! {r#"
        [project]
        name = "dyn-py"
    "#},
    "static [project].version"
)]
#[case::unversioned_pkg_json(
    "package.json",
    indoc! {r#"
        {
          "name": "unversioned"
        }
    "#},
    "without name and version"
)]
#[case::unversioned_go_mod("go.mod", "module github.com/example-org/noversion\n", "// vX.Y.Z")]
fn inspect_records_helpful_notices_for_incomplete_or_malformed_manifests(
    #[case] file: &str,
    #[case] contents: &str,
    #[case] expected_notice: &str,
) {
    let suite = Suite::new("init-manifest-notices");
    let root = suite.scenario("case");
    root.file(file, contents);
    let inspection = inspect(root.path()).expect("inspect malformed/incomplete manifest");
    assert!(
        inspection
            .notices
            .iter()
            .any(|notice| notice.contains(expected_notice)),
        "expected notice containing {expected_notice:?}, got {:?}",
        inspection.notices
    );
}
