use indoc::indoc;
use verctl_test_support::SnapshotScope;

use super::{indented, with};

/// Each refusal names the entry's path and what is wrong with it.
#[test]
fn a_generated_path_that_leaves_the_tarball_fails_the_load() {
    let mut lines = Vec::new();
    for path in [
        "../share/x.kdl",
        "share/../../x",
        "/etc/x",
        "-x/y.kdl",
        "share/--help",
        "share/",
        "",
        ".",
        "share\\x.kdl",
        "share/caf\u{e9}.kdl",
        "share/{version}.kdl",
    ] {
        let error = with(&indoc::formatdoc! {r"
            assets:
              generated:
                - path: '{path}'
                  run: [spec]
              linux-x64: {{}}
        "})
        .expect_err(path);
        lines.push(format!("{path:?}: {error:#}"));
    }
    let _guard = SnapshotScope::new()
        .description("rejected `assets.generated[*].path` values")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("invalid_generated_paths", lines.join("\n"));
}

/// A path that equals, contains, or sits under another one, or replaces
/// the binary, however it is spelled, fails the load.
#[test]
fn generated_paths_name_distinct_files() {
    let mut lines = Vec::new();
    for paths in [
        &["share/a.kdl", "./share//a.kdl"][..],
        &["share/a.kdl", "Share/A.kdl"][..],
        &["share", "share/a.kdl"][..],
        &["share/a.kdl", "share"][..],
        &["./demo"][..],
        &["Demo"][..],
        &["demo/x"][..],
    ] {
        let listed: String = paths
            .iter()
            .map(|path| {
                indented(
                    &indoc::formatdoc! {"
                        - path: {path}
                          run: [spec]
                    "},
                    4,
                )
            })
            .collect();
        let error = with(&indoc::formatdoc! {"
            assets:
              bin: demo
              generated:
            {listed}  linux-x64: {{}}
        "})
        .expect_err(&listed);
        lines.push(format!("{paths:?}: {error:#}"));
    }
    insta::assert_snapshot!(lines.join("\n"), @r#"
    ["share/a.kdl", "./share//a.kdl"]: .config/ver.yaml:15:5: assets.generated: assets.generated[1].path "./share//a.kdl" (target linux-x64) equals, contains, or sits under assets.generated[0].path: each names its own file
    ["share/a.kdl", "Share/A.kdl"]: .config/ver.yaml:15:5: assets.generated: assets.generated[1].path "Share/A.kdl" (target linux-x64) equals, contains, or sits under assets.generated[0].path: each names its own file
    ["share", "share/a.kdl"]: .config/ver.yaml:15:5: assets.generated: assets.generated[1].path "share/a.kdl" (target linux-x64) equals, contains, or sits under assets.generated[0].path: each names its own file
    ["share/a.kdl", "share"]: .config/ver.yaml:15:5: assets.generated: assets.generated[1].path "share" (target linux-x64) equals, contains, or sits under assets.generated[0].path: each names its own file
    ["./demo"]: .config/ver.yaml:15:5: assets.generated: assets.generated[0].path "./demo" (target linux-x64) would replace "demo", which the tarball already packs
    ["Demo"]: .config/ver.yaml:15:5: assets.generated: assets.generated[0].path "Demo" (target linux-x64) would replace "demo", which the tarball already packs
    ["demo/x"]: .config/ver.yaml:15:5: assets.generated: assets.generated[0].path "demo/x" (target linux-x64) would replace "demo", which the tarball already packs
    "#);
}

/// A path with `{id}` names a file per target, so two targets that share
/// a directory never meet, and a packed file elsewhere is no conflict.
#[test]
fn a_generated_path_is_checked_for_each_target() {
    let config = with(indoc::indoc! {"
        assets:
          bin: demo
          generated:
            - path: share/usage/{bin}.kdl
              run: ['{binary}', --usage-spec]
            - path: share/{id}.txt
              run: [spec]
          darwin-arm64: {}
          linux-x64: {}
    "})
    .unwrap();
    assert_eq!(config.assets.expect("assets").generated.len(), 2);
}

/// The files a target packs under `dir` count as packed, after the
/// placeholders of that target expand.
#[test]
fn a_generated_path_may_not_replace_a_listed_file() {
    let error = with(indoc::indoc! {"
        assets:
          dir: out/{triple}
          files: [demo, LICENSE]
          generated:
            - path: license
              run: [spec]
          linux-x64: {}
    "})
    .expect_err("license is LICENSE");
    insta::assert_snapshot!(format!("{error:#}"), @r#".config/ver.yaml:16:5: assets.generated: assets.generated[0].path "license" (target linux-x64) would replace "LICENSE", which the tarball already packs"#);
}
