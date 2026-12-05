use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use cargo_config2::ResolveOptions;
use indoc::{formatdoc, indoc};
use semver::Version;
use verctl_core::config::Config;
use verctl_core::fragment::{Bump, Fragment, FragmentMeta, PackageBump};
use verctl_core::members::parse_workspace_metadata;
use verctl_git::FetchDefault;
use verctl_test_support::{Root, Suite, TestRepo};

use super::{
    BreakingMark, CrateBuildSpec, Decision, LockfileMode, Row, SemverRunner, Target,
    cargo_doc_argv, checkable, diff_argv, has_library, heuristic_features,
    locate_baseline_manifest, marked_breaking, pending_bump, released_mark, resolve_rustdoc_build,
    rustdoc_json_path, sanitize_tag, skip_reason, workspace_from_cargo,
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

fn version(raw: &str) -> Version {
    Version::parse(raw).unwrap()
}

fn skip(bump: Bump, current: &str, baseline: Option<&str>) -> Option<Decision> {
    skip_marked(bump, BreakingMark::None, current, baseline)
}

fn skip_marked(
    bump: Bump,
    breaking: BreakingMark,
    current: &str,
    baseline: Option<&str>,
) -> Option<Decision> {
    skip_reason(
        "demo",
        bump,
        breaking,
        &version(current),
        baseline.map(version).as_ref(),
    )
    .unwrap()
}

#[test]
fn a_patch_release_is_checked_at_0_0_z_and_0_y_z() {
    assert_eq!(skip(Bump::Patch, "0.0.2", Some("0.0.2")), None);
    assert_eq!(skip(Bump::None, "0.4.10", Some("0.4.10")), None);
    assert_eq!(skip(Bump::Patch, "0.4.11", Some("0.4.10")), None);
}

#[test]
fn a_pending_minor_fragment_skips_the_check() {
    assert_eq!(
        skip(Bump::Minor, "0.0.2", Some("0.0.2")),
        Some(Decision::MinorPending)
    );
}

/// The mark lasts as long as its fragment: once the Version PR consumed
/// it, the next patch is checked again.
#[test]
fn a_patch_bang_fragment_skips_the_check_for_its_release_only() {
    assert_eq!(
        skip_marked(Bump::Patch, BreakingMark::Marked, "0.8.0", Some("0.8.0")),
        Some(Decision::BreakingPatch)
    );
    assert_eq!(
        skip_marked(Bump::Patch, BreakingMark::None, "0.8.1", Some("0.8.1")),
        None
    );
}

/// On the Version PR the fragment is gone, the manifest is one patch above
/// crates.io, and the new section carries the Breaking heading. Once
/// crates.io has that version, the same section does not count.
#[test]
fn the_version_pr_finds_the_mark_in_its_changelog_section() {
    let changelog = indoc! {"
        # Changelog

        ## verctl 0.8.1

        ### Breaking

        - Replace a public field.

        ## verctl 0.8.0

        - Earlier.
    "};
    let v081 = version("0.8.1");
    assert!(released_mark(
        changelog,
        "verctl",
        &v081,
        Some(&version("0.8.0"))
    ));
    assert!(!released_mark(changelog, "verctl", &v081, Some(&v081)));
    assert!(!released_mark(changelog, "verctl", &v081, None));
    let minor = indoc! {"
        ## verctl 0.9.0

        ### Breaking

        - Replace a public field.
    "};
    assert!(!released_mark(
        minor,
        "verctl",
        &version("0.9.0"),
        Some(&version("0.8.0"))
    ));
    assert!(!released_mark(
        changelog,
        "verctl",
        &version("0.8.0"),
        Some(&version("0.7.4"))
    ));
}

/// The baseline is the last stable release, so the Breaking sections of
/// the pre-release train above it are in the compared delta: the mark
/// applies to the train's last release, and ends at the baseline.
#[test]
fn the_mark_of_an_earlier_release_in_the_train_counts() {
    let changelog = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/semver_check/prerelease-train.md"
    ));
    let rc5 = version("0.8.6-rc.5");
    assert!(released_mark(
        changelog,
        "verctl",
        &rc5,
        Some(&version("0.8.5"))
    ));
    assert!(!released_mark(
        changelog,
        "verctl",
        &version("0.8.6-rc.1"),
        Some(&version("0.8.5"))
    ));
    let below = indoc! {"
        ## verctl 0.8.6-rc.5

        - Fixed.

        ## verctl 0.8.5

        ### Breaking

        - Released with the baseline.

        ## verctl 0.8.4

        ### Breaking

        - Earlier still.
    "};
    assert!(!released_mark(
        below,
        "verctl",
        &rc5,
        Some(&version("0.8.5"))
    ));
    assert!(!released_mark(
        changelog,
        "verctl",
        &rc5,
        Some(&version("0.7.9"))
    ));
}

#[test]
fn a_minor_beside_the_mark_keeps_its_own_decision() {
    assert_eq!(
        skip_marked(Bump::Minor, BreakingMark::Marked, "0.8.0", Some("0.8.0")),
        Some(Decision::MinorPending)
    );
}

#[test]
fn the_mark_counts_only_for_the_package_it_names() {
    let fragment = Fragment {
        path: "f.md".into(),
        packages: vec![
            PackageBump {
                name: "demo-core".into(),
                bump: Bump::Patch,
                breaking: true,
                prerelease: None,
            },
            PackageBump {
                name: "demo-cli".into(),
                bump: Bump::Patch,
                breaking: false,
                prerelease: None,
            },
        ],
        summary: String::new(),
        group: None,
        meta: FragmentMeta::default(),
    };
    let fragments = [fragment];
    assert!(marked_breaking(&fragments, "demo-core"));
    assert!(!marked_breaking(&fragments, "demo-cli"));
    assert!(!marked_breaking(&fragments, "other"));
}

#[test]
fn a_version_pr_that_moved_the_minor_skips_the_check() {
    assert_eq!(
        skip(Bump::None, "0.1.0", Some("0.0.2")),
        Some(Decision::VersionMoved)
    );
    assert_eq!(
        skip(Bump::None, "0.5.0", Some("0.4.10")),
        Some(Decision::VersionMoved)
    );
}

#[test]
fn a_crate_with_no_release_is_not_checked() {
    assert_eq!(
        skip(Bump::Patch, "0.0.1", None),
        Some(Decision::Unpublished)
    );
}

#[test]
fn only_a_library_that_is_not_a_proc_macro_is_checkable() {
    let suite = Suite::new("semver-check-checkable");
    let crate_with = |name: &str, manifest: &str, source: &str| {
        let dir = suite.scenario(name);
        dir.file(source, "");
        dir.file("Cargo.toml", manifest);
        dir
    };
    let package = indoc! {r#"
        [package]
        name = "demo"
        version = "0.0.2"
    "#};
    let cases = [
        ("a library", package.to_owned(), "src/lib.rs", true),
        ("a binary", package.to_owned(), "src/main.rs", false),
        (
            "a proc-macro",
            formatdoc! {"
                {package}
                [lib]
                proc-macro = true
            "},
            "src/lib.rs",
            false,
        ),
        (
            "the old proc_macro spelling",
            formatdoc! {"
                {package}
                [lib]
                proc_macro = true
            "},
            "src/lib.rs",
            false,
        ),
    ];
    for (index, (label, manifest, source, expected)) in cases.into_iter().enumerate() {
        let dir = crate_with(&format!("case-{index}"), &manifest, source);
        assert_eq!(
            checkable(&dir.path().join("Cargo.toml")).unwrap(),
            expected,
            "{label}"
        );
    }
}

#[test]
fn a_crate_at_1_0_fails() {
    let error = skip_reason(
        "demo",
        Bump::Patch,
        BreakingMark::None,
        &version("1.0.0"),
        None,
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("1.0"), "{error:#}");
}

#[test]
fn the_largest_bump_for_the_package_wins() {
    let fragment = |name: &str, bump: Bump| Fragment {
        path: "f.md".into(),
        packages: vec![PackageBump {
            name: name.into(),
            bump,
            breaking: false,
            prerelease: None,
        }],
        summary: String::new(),
        group: None,
        meta: FragmentMeta::default(),
    };
    let fragments = [
        fragment("demo", Bump::Patch),
        fragment("demo", Bump::Minor),
        fragment("other", Bump::Major),
    ];
    assert_eq!(pending_bump(&fragments, "demo"), Bump::Minor);
    assert_eq!(pending_bump(&fragments, "none"), Bump::None);
}

#[test]
fn heuristic_features_matches_cargo_semver_checks_defaults() {
    let selected = heuristic_features([
        "default",
        "input",
        "surface",
        "unstable",
        "unstable-extra",
        "unstable_api",
        "_internal",
        "nightly",
        "bench",
        "no_std",
        "color",
    ]);
    assert_eq!(selected, ["color", "input", "surface"]);
}

#[test]
fn parse_workspace_metadata_reads_lib_targets_features_and_lockfile() {
    let suite = Suite::new("semver-check-workspace");
    let dir = suite.scenario("metadata");
    dir.file("Cargo.lock", "version = 4\n");
    let ws = dir.path().display().to_string();
    let raw = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/semver_check/workspace-metadata.json"
    ))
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
