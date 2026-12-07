use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use cargo_config2::ResolveOptions;
use indoc::indoc;
use verctl_core::config::Config;
use verctl_core::members::parse_workspace_metadata;
use verctl_git::FetchDefault;
use verctl_test_support::{Root, Suite, TestRepo};

use super::super::{
    CrateBuildSpec, Decision, LockfileMode, Row, SemverRunner, Target, cargo_doc_argv, diff_argv,
    has_library, locate_baseline_manifest, resolve_rustdoc_build, rustdoc_json_path, sanitize_tag,
    workspace_from_cargo,
};

/// Declarative temporary repository fixture backed by [`TestRepo`].
struct RepoFixture<'suite> {
    repo: TestRepo<'suite>,
}

impl<'suite> RepoFixture<'suite> {
    fn new(suite: &'suite Suite, name: &str, files: &[(&str, &str)]) -> Self {
        let repo = TestRepo::init(suite.scenario(name));
        let fixture = Self { repo };
        fixture.write_all(files);
        fixture
    }

    fn path(&self) -> &Path {
        self.repo.path()
    }

    fn write_all(&self, files: &[(&str, &str)]) {
        for (rel, content) in files {
            self.repo.file(rel, content);
        }
    }

    fn commit_tag(&self, tag: &str) {
        self.repo.commit(tag);
        self.repo.git(&["tag", tag]);
    }
}

#[test]
fn parse_workspace_metadata_reads_lib_targets_features_and_lockfile() {
    let suite = Suite::new("semver-check-workspace");
    let dir = suite.scenario("metadata");
    dir.file("Cargo.lock", "version = 4\n");
    let ws = dir.path().display().to_string();
    let raw = verctl_test_support::fixture!("semver_check/workspace-metadata.json")
        .text()
        .replace("__WS__", &ws);
    let parsed = workspace_from_cargo(parse_workspace_metadata(&raw).unwrap());
    assert_eq!(parsed.lockfile, LockfileMode::Locked);
    assert_eq!(parsed.packages.len(), 1);
    let core = parsed.packages.get("pkg-core").unwrap();
    assert_eq!(core.lib_json_stem, "pkg_core");
    assert_eq!(core.features, ["a"]);
}

#[test]
fn locate_baseline_manifest_finds_moved_crate_in_workspace_or_subdir() {
    let suite = Suite::new("semver-check-baseline");
    let current = RepoFixture::new(
        &suite,
        "current",
        &[(
            "crates/demo-core/Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo-core"
            "#},
        )],
    );
    let workspace_baseline = RepoFixture::new(
        &suite,
        "workspace-baseline",
        &[(
            "Cargo.toml",
            indoc! {r#"
                [workspace]
                members = ["demo-core"]
            "#},
        )],
    );
    let moved = current.path().join("crates/demo-core/Cargo.toml");
    assert_eq!(
        locate_baseline_manifest(
            current.path(),
            &moved,
            workspace_baseline.path(),
            "demo-core"
        )
        .unwrap(),
        workspace_baseline.path().join("Cargo.toml")
    );

    let subdir_baseline = RepoFixture::new(
        &suite,
        "subdir-baseline",
        &[
            (
                "Cargo.toml",
                indoc! {r#"
                    [workspace]
                    members = ["other"]
                    exclude = ["legacy/demo-core"]
                "#},
            ),
            (
                "legacy/demo-core/Cargo.toml",
                indoc! {r#"
                    [package]
                    name = "demo-core"
                "#},
            ),
        ],
    );
    assert_eq!(
        locate_baseline_manifest(current.path(), &moved, subdir_baseline.path(), "demo-core")
            .unwrap(),
        subdir_baseline.path().join("legacy/demo-core/Cargo.toml")
    );
}

#[test]
fn cargo_doc_and_diff_argv_build_expected_commands() {
    let info = CrateBuildSpec {
        name: "demo-core".to_owned(),
        manifest_path: PathBuf::from("/w/demo-core/Cargo.toml"),
        lib_json_stem: "demo_core".to_owned(),
        features: vec!["color".to_owned(), "input".to_owned()],
    };
    let doc = cargo_doc_argv(&info, LockfileMode::Locked, Path::new("/w/target/current"));
    assert_eq!(
        doc,
        [
            "cargo",
            "doc",
            "--manifest-path",
            "/w/demo-core/Cargo.toml",
            "--package",
            "demo-core",
            "--lib",
            "--no-deps",
            "--target-dir",
            "/w/target/current",
            "--locked",
            "--features",
            "color,input",
        ]
    );
    let diff = diff_argv(
        Path::new("/w/target/current/doc/demo_core.json"),
        Path::new("/w/target/base/doc/demo_core.json"),
        "demo-core",
    );
    assert_eq!(
        diff,
        [
            "cargo",
            "semver-checks",
            "--current-rustdoc",
            "/w/target/current/doc/demo_core.json",
            "--baseline-rustdoc",
            "/w/target/base/doc/demo_core.json",
            "--package",
            "demo-core",
            "--release-type",
            "minor",
        ]
    );
}

#[test]
fn resolve_rustdoc_build_reads_cargo_config_and_env_precedence() {
    let suite = Suite::new("semver-check-rustdoc");
    let repo = RepoFixture::new(
        &suite,
        "config",
        &[(
            ".cargo/config.toml",
            indoc! {r#"
                [build]
                target = ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"]
                rustflags = ["-C", "debuginfo=1"]

                [target.aarch64-apple-darwin]
                rustdocflags = ["--cfg", "docsrs"]
            "#},
        )],
    );
    let from_file = resolve_rustdoc_build(
        repo.path(),
        ResolveOptions::default()
            .env(Vec::<(&str, &str)>::new())
            .cargo_home(None::<PathBuf>)
            .host_triple("x86_64-unknown-linux-gnu"),
    )
    .unwrap();
    assert_eq!(
        from_file.build_target.as_deref(),
        Some("aarch64-apple-darwin")
    );
    assert_eq!(
        from_file.encoded_rustflags,
        "-C\x1fdebuginfo=1\x1f--cap-lints=warn\x1f-Awarnings"
    );
    assert!(
        from_file
            .encoded_rustdocflags
            .starts_with("--cfg\x1fdocsrs\x1f-Z\x1funstable-options"),
        "{}",
        from_file.encoded_rustdocflags
    );

    let empty_encoded = resolve_rustdoc_build(
        repo.path(),
        ResolveOptions::default()
            .env([("CARGO_ENCODED_RUSTDOCFLAGS", "")])
            .cargo_home(None::<PathBuf>)
            .host_triple("x86_64-unknown-linux-gnu"),
    )
    .unwrap();
    assert!(
        empty_encoded
            .encoded_rustdocflags
            .starts_with("-Z\x1funstable-options"),
        "{}",
        empty_encoded.encoded_rustdocflags
    );
}

#[test]
fn rustdoc_json_path_and_sanitize_tag_handle_targets_and_slashes() {
    assert_eq!(
        rustdoc_json_path(Path::new("/t"), None, "verctl_core"),
        PathBuf::from("/t/doc/verctl_core.json")
    );
    assert_eq!(
        rustdoc_json_path(
            Path::new("/t"),
            Some("x86_64-unknown-linux-gnu"),
            "verctl_core"
        ),
        PathBuf::from("/t/x86_64-unknown-linux-gnu/doc/verctl_core.json")
    );
    assert_eq!(sanitize_tag("release/v0.9.0"), "release-v0.9.0");
}

fn manifest(dir: &Root<'_>, body: &str) -> PathBuf {
    dir.file("Cargo.toml", body)
}

const PLAIN: &str = indoc! {r#"
    [package]
    name = "demo"
    version = "0.4.6"
"#};

#[test]
fn a_library_found_by_auto_discovery() {
    let suite = Suite::new("semver-check-lib");
    let dir = suite.scenario("auto");
    dir.file("src/lib.rs", "");
    assert!(has_library(&manifest(&dir, PLAIN)).unwrap());
}

#[test]
fn a_binary_only_crate() {
    let suite = Suite::new("semver-check-bin");
    let dir = suite.scenario("bin");
    dir.file("src/main.rs", "fn main() {}");
    assert!(!has_library(&manifest(&dir, PLAIN)).unwrap());
}

#[test]
fn an_explicit_lib_table_or_autolib_off() {
    let suite = Suite::new("semver-check-autolib");
    let dir = suite.scenario("explicit");
    let explicit = manifest(
        &dir,
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.4.6"

            [lib]
            path = "lib/demo.rs"
        "#},
    );
    assert!(has_library(&explicit).unwrap());
    let off = suite.scenario("autolib-off");
    off.file("src/lib.rs", "");
    let path = manifest(
        &off,
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.4.6"
            autolib = false
        "#},
    );
    assert!(!has_library(&path).unwrap());
}

#[test]
fn locked_rustdoc_runner_passes_additive_and_catches_break_against_tag() {
    let suite = Suite::new("semver-check-runner");
    let repo = RepoFixture::new(
        &suite,
        "locked",
        &[
            (
                "Cargo.toml",
                indoc! {r#"
                    [package]
                    name = "demo-semver"
                    version = "0.1.0"
                    edition = "2024"
                "#},
            ),
            (
                "Cargo.lock",
                indoc! {r#"
                    version = 4

                    [[package]]
                    name = "demo-semver"
                    version = "0.1.0"
                "#},
            ),
            (
                "src/lib.rs",
                indoc! {"
                    /// Stable API kept at 0.1.0.
                    pub fn keep() -> u32 {
                        1
                    }
                "},
            ),
        ],
    );
    repo.commit_tag("v0.1.0");

    let config = Config::parse(indoc! {"
        packages:
          - name: demo-semver
            path: Cargo.toml
    "})
    .unwrap();
    let target = Target {
        line: Row {
            name: "demo-semver".to_owned(),
            package: "demo-semver".to_owned(),
            version: "0.1.0".to_owned(),
            baseline: Some("0.1.0".to_owned()),
            decision: Decision::Passed,
        },
        manifest: repo.path().join("Cargo.toml"),
        check: true,
    };
    let mut runner = SemverRunner {
        config: &config,
        root: repo.path(),
        fetch: FetchDefault::Origin,
        current_workspaces: Vec::new(),
        baselines: BTreeMap::new(),
    };

    repo.write_all(&[(
        "src/lib.rs",
        indoc! {"
            /// Stable API kept at 0.1.0.
            pub fn keep() -> u32 {
                1
            }

            /// Additive API allowed in a patch.
            pub fn extra() -> u32 {
                2
            }
        "},
    )]);
    runner
        .check_target(&target)
        .expect("additive change should pass locked semver check");

    repo.write_all(&[(
        "src/lib.rs",
        indoc! {"
            /// Breaking change: `keep` was removed.
            pub fn extra() -> u32 {
                2
            }
        "},
    )]);
    let err = runner
        .check_target(&target)
        .expect_err("removed pub fn should fail locked semver check");
    assert_ne!(err, "");
}
