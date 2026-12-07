use indoc::{formatdoc, indoc};
use rstest::rstest;

use super::{indented, with};

/// Each refusal names the entry's path and what is wrong with it.
#[rstest]
#[case::parent_dir_prefix(
    "../share/x.kdl",
    r#".config/ver.yaml:14:5: assets.generated: assets.generated[0].path "../share/x.kdl" (target linux-x64) has a .. component, which leaves the tarball's directory"#,
)]
#[case::parent_dir_nested(
    "share/../../x",
    r#".config/ver.yaml:14:5: assets.generated: assets.generated[0].path "share/../../x" (target linux-x64) has a .. component, which leaves the tarball's directory"#,
)]
#[case::absolute_path(
    "/etc/x",
    r#".config/ver.yaml:14:5: assets.generated: assets.generated[0].path "/etc/x" (target linux-x64) is absolute: write it relative to the tarball's directory"#,
)]
#[case::leading_dash_dir(
    "-x/y.kdl",
    r#".config/ver.yaml:14:5: assets.generated: assets.generated[0].path "-x/y.kdl" (target linux-x64) has the component "-x", which starts with '-': tar would read it as an option"#,
)]
#[case::leading_dash_file(
    "share/--help",
    r#".config/ver.yaml:14:5: assets.generated: assets.generated[0].path "share/--help" (target linux-x64) has the component "--help", which starts with '-': tar would read it as an option"#,
)]
#[case::trailing_slash(
    "share/",
    r#".config/ver.yaml:14:5: assets.generated: assets.generated[0].path "share/" (target linux-x64) ends in /: it names a directory, not a file"#,
)]
#[case::empty(
    "",
    r#".config/ver.yaml:14:5: assets.generated: assets.generated[0].path "" (target linux-x64) is empty"#,
)]
#[case::current_dir(
    ".",
    r#".config/ver.yaml:14:5: assets.generated: assets.generated[0].path "." (target linux-x64) names the tarball's directory, not a file"#,
)]
#[case::backslash(
    r"share\x.kdl",
    r#".config/ver.yaml:14:5: assets.generated: assets.generated[0].path "share\\x.kdl" (target linux-x64) has the component "share\\x.kdl": use only ASCII letters, digits, '.', '_', and '-', so no spelling names one file two ways"#,
)]
#[case::non_ascii(
    "share/caf\u{e9}.kdl",
    r#".config/ver.yaml:14:5: assets.generated: assets.generated[0].path "share/café.kdl" (target linux-x64) has the component "café.kdl": use only ASCII letters, digits, '.', '_', and '-', so no spelling names one file two ways"#,
)]
#[case::unknown_placeholder(
    "share/{version}.kdl",
    r#".config/ver.yaml:14:5: assets.generated: assets.generated[0].path "share/{version}.kdl" has a '{' or '}' that is not {bin}, {id}, {os}, {arch}, {triple}"#,
)]
fn a_generated_path_that_leaves_the_tarball_fails_the_load(
    #[case] path: &str,
    #[case] expected: &str,
) {
    let error = with(&formatdoc! {r"
        assets:
          generated:
            - path: '{path}'
              run: [spec]
          linux-x64: {{}}
    "})
    .expect_err(path);
    assert_eq!(format!("{error:#}"), expected);
}

/// A path that equals, contains, or sits under another one, or replaces
/// the binary, however it is spelled, fails the load.
#[rstest]
#[case::duplicate_normalized(
    &["share/a.kdl", "./share//a.kdl"],
    r#".config/ver.yaml:15:5: assets.generated: assets.generated[1].path "./share//a.kdl" (target linux-x64) equals, contains, or sits under assets.generated[0].path: each names its own file"#,
)]
#[case::duplicate_case_folded(
    &["share/a.kdl", "Share/A.kdl"],
    r#".config/ver.yaml:15:5: assets.generated: assets.generated[1].path "Share/A.kdl" (target linux-x64) equals, contains, or sits under assets.generated[0].path: each names its own file"#,
)]
#[case::parent_then_child(
    &["share", "share/a.kdl"],
    r#".config/ver.yaml:15:5: assets.generated: assets.generated[1].path "share/a.kdl" (target linux-x64) equals, contains, or sits under assets.generated[0].path: each names its own file"#,
)]
#[case::child_then_parent(
    &["share/a.kdl", "share"],
    r#".config/ver.yaml:15:5: assets.generated: assets.generated[1].path "share" (target linux-x64) equals, contains, or sits under assets.generated[0].path: each names its own file"#,
)]
#[case::replaces_binary_dot_slash(
    &["./demo"],
    r#".config/ver.yaml:15:5: assets.generated: assets.generated[0].path "./demo" (target linux-x64) would replace "demo", which the tarball already packs"#,
)]
#[case::replaces_binary_case_folded(
    &["Demo"],
    r#".config/ver.yaml:15:5: assets.generated: assets.generated[0].path "Demo" (target linux-x64) would replace "demo", which the tarball already packs"#,
)]
#[case::nests_under_binary(
    &["demo/x"],
    r#".config/ver.yaml:15:5: assets.generated: assets.generated[0].path "demo/x" (target linux-x64) would replace "demo", which the tarball already packs"#,
)]
fn generated_paths_name_distinct_files(#[case] paths: &[&str], #[case] expected: &str) {
    let listed: String = paths
        .iter()
        .map(|path| {
            indented(
                &formatdoc! {"
                    - path: {path}
                      run: [spec]
                "},
                4,
            )
        })
        .collect();
    let error = with(&formatdoc! {"
        assets:
          bin: demo
          generated:
        {listed}  linux-x64: {{}}
    "})
    .expect_err(&listed);
    assert_eq!(format!("{error:#}"), expected);
}

/// A path with `{id}` names a file per target, so two targets that share
/// a directory never meet, and a packed file elsewhere is no conflict.
#[test]
fn a_generated_path_is_checked_for_each_target() {
    let config = with(indoc! {"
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
    let error = with(indoc! {"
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
