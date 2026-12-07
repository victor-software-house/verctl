use indoc::{formatdoc, indoc};

use crate::common;
use crate::common::{SnapshotScope, Suite, TestRepo, demo_root};

/// Every long option reads `VERCTL_<LONG>`: the environment alone selects
/// JSON, and a flag on the command line wins over its variable.
#[test]
fn verctl_format_selects_json_and_the_flag_wins() {
    let suite = Suite::new("status-verctl-format-env");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .args(["status"])
        .env("VERCTL_FORMAT", "json")
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice::<serde_json::Value>(&output.stdout)
        .unwrap_or_else(|error| panic!("stdout is not JSON: {error}"));
    let output = common::verctl()
        .current_dir(root.path())
        .args(["status", "--format", "pretty"])
        .env("VERCTL_FORMAT", "json")
        .output()
        .expect("spawn");
    assert!(output.status.success());
    let parse_err = serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap_err();
    assert!(
        parse_err.is_syntax(),
        "pretty stdout must not parse as JSON: {parse_err}"
    );
}

/// A composite action sets `VERCTL_CONFIG` to `""` for an input it was not
/// given; verctl reads that as unset and discovers `.config/ver.<ext>`.
#[test]
fn an_empty_verctl_config_means_the_default() {
    let suite = Suite::new("status-empty-verctl-config");
    let root = demo_root(&suite);
    let output = common::verctl()
        .current_dir(root.path())
        .args(["bump", "--dry-run", "--format", "json"])
        .env("VERCTL_CONFIG", "")
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

#[test]
fn cli_discovers_all_supported_config_formats_without_config_flag() {
    let suite = Suite::new("status-config-formats");
    let fixtures = [
        (
            "toml",
            indoc! {r#"
                [[packages]]
                name = "demo"
                path = "Cargo.toml"
            "#},
        ),
        (
            "yaml",
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
            "},
        ),
        (
            "yml",
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
            "},
        ),
        (
            "jsonc",
            indoc! {r#"
                {
                  // JSONC comment
                  "packages": [{ "name": "demo", "path": "Cargo.toml" }],
                }
            "#},
        ),
        (
            "json",
            indoc! {r#"
                {
                  "packages": [{ "name": "demo", "path": "Cargo.toml" }]
                }
            "#},
        ),
    ];
    for (ext, body) in fixtures {
        let root = suite.scenario(ext);
        root.file(format!(".config/ver.{ext}"), body);
        root.file(
            "Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo"
                version = "1.0.0"
            "#},
        );
        let output = common::verctl()
            .current_dir(root.path())
            .args(["status", "--format", "json"])
            .output()
            .expect("spawn");
        assert!(
            output.status.success(),
            "{ext}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let dup = suite.scenario("dup");
    dup.file(".config/ver.toml", "");
    dup.file(".config/ver.yaml", "");
    let output = common::verctl()
        .current_dir(dup.path())
        .args(["status"])
        .output()
        .expect("spawn");
    assert!(!output.status.success(), "duplicate stems must fail");
    let _guard = SnapshotScope::new()
        .path(dup.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
    ver: .config/ver: multiple config files found: .config/ver.toml,
    .config/ver.yaml; keep only one
    ");
}

/// A config that only vendors declares no packages, which is valid. `status`
/// plans no package assets for it, and with a token and `--github-output`
/// writes only the release outputs, which list nothing.
#[test]
fn a_config_with_no_packages_has_no_package_assets_to_plan() {
    let suite = Suite::new("status-vendored-no-packages");
    let repo = TestRepo::init(suite.scenario("vendor"));
    let _ = common::write_config(
        repo.root(),
        indoc! {"
            runners:
              linux:
                labels: [ubuntu-26.04]
            vendored:
              libexample:
                version: 1.4.0
                dir: out/{id}
                files: [LICENSE]
                targets:
                  linux-x64:
                    runner: linux
        "},
    );
    let _ = repo.commit("chore: vendor");
    let output = common::verctl()
        .current_dir(repo.path())
        .args(["status", "--format", "json"])
        .output()
        .expect("spawn");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    assert!(value["assets"].is_null(), "{value}");

    let out = repo.path().join("github-output");
    let planned = common::verctl()
        .current_dir(repo.path())
        .env("GITHUB_TOKEN", "test")
        .env("GITHUB_REPOSITORY", "acme/demo")
        .env("GITHUB_API_URL", "http://127.0.0.1:9")
        .args(["status", "--github-output", out.to_str().expect("utf-8")])
        .output()
        .expect("spawn");
    assert!(planned.status.success(), "{planned:?}");
    assert_eq!(
        repo.root().read("github-output"),
        formatdoc! {r#"
            commits=[]
            pending=false
            assets={{"include":[]}}
            declared=
            commit=
            verctl-version={version}
            crates-io=false
        "#, version = env!("CARGO_PKG_VERSION")}
    );
}
/// `--input` fills `status` from a document as the flags the document names
/// do: the same bytes, whose shape the recorded file pins. `App` adds the flag
/// to every command, so verctl declares none of its own.
#[test]
fn an_input_document_fills_status_as_its_flags_do() {
    let suite = Suite::new("status-input-document");
    let root = suite.scenario("input");
    common::write_demo_package(&root);
    root.file(
        "other/.changeset/change.md",
        common::fragment("demo", "patch", "Patch."),
    );
    root.file("doc.json", r#"{"dir": "other/.changeset"}"#);
    let status = |args: &[&str]| {
        let output = common::verctl()
            .current_dir(root.path())
            .arg("status")
            .args(args)
            .output()
            .expect("spawn");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    let from_flags = status(&["--dir", "other/.changeset", "--format", "json"]);
    let from_document = status(&["--input", "doc.json", "--format", "json"]);
    assert_eq!(from_document, from_flags);
    assert_eq!(
        String::from_utf8(from_document).expect("utf-8"),
        verctl_test_support::fixture!("input/status.json").text()
    );
}

/// A key the command does not declare refuses the document, naming its file,
/// line, and key, and exits 2 before `status` reads anything.
#[test]
fn an_unknown_key_in_an_input_document_names_its_file_and_line() {
    let suite = Suite::new("status-unknown-input-key");
    let root = suite.scenario("unknown");
    common::write_demo_package(&root);
    root.file("doc.yaml", "dirr: other\n");
    let output = common::verctl()
        .current_dir(root.path())
        .args(["status", "--input", "doc.yaml"])
        .output()
        .expect("spawn");
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(output.stdout, Vec::<u8>::new());
    insta::assert_snapshot!(String::from_utf8_lossy(&output.stderr), @"
    ver: doc.yaml:1:1: dirr: unknown key `dirr`; `status` takes no argument of that
    name
    ");
}
