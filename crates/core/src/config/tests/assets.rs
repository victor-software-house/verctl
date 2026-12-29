use std::path::PathBuf;

use indoc::{formatdoc, indoc};
use rstest::rstest;

use super::{PACKAGE, load};
use crate::{
    asset_rules,
    config::{AssetFormat, StepTimeout},
};

/// The package config followed by `section`, an `assets` mapping.
fn assets(section: &str) -> String {
    format!("{PACKAGE}{section}")
}

#[test]
fn asset_files_are_packed_from_their_dir() {
    let config = load(&assets(indoc! {"
        assets:
          dir: target/{triple}/release
          files: [demo, demod, LICENSE]
          linux-x64: {}
    "}))
    .unwrap();
    let recipe = config.assets.unwrap();
    assert_eq!(recipe.dir, Some(PathBuf::from("target/{triple}/release")));
    assert_eq!(
        recipe.files,
        [
            PathBuf::from("demo"),
            PathBuf::from("demod"),
            PathBuf::from("LICENSE")
        ]
    );
    assert_eq!(recipe.targets.keys().collect::<Vec<_>>(), ["linux-x64"]);
}

#[test]
fn a_target_lists_its_own_files() {
    let config = load(&assets(indoc! {"
        assets:
          dir: out/{triple}
          darwin-arm64:
            files: [proof]
          linux-x64:
            files: [bench, proof]
    "}))
    .unwrap();
    let recipe = config.assets.unwrap();
    assert_eq!(recipe.files, Vec::<PathBuf>::new());
    assert_eq!(
        recipe.targets["darwin-arm64"].files,
        Some(vec![PathBuf::from("proof")])
    );
    assert_eq!(
        recipe.targets["linux-x64"].files,
        Some(vec![PathBuf::from("bench"), PathBuf::from("proof")])
    );
}

#[rstest]
#[case::dir_without_files(
    indoc! {"
        assets:
          dir: out
          linux-x64: {}
    "},
    "must come with files",
)]
#[case::dir_with_no_files(
    indoc! {"
        assets:
          dir: out
          files: []
          linux-x64: {}
    "},
    "must come with files",
)]
#[case::files_without_dir(
    indoc! {"
        assets:
          files: [demo]
          linux-x64: {}
    "},
    "must come with dir",
)]
#[case::binary_beside_files(
    indoc! {"
        assets:
          binary: out/{bin}
          dir: out
          files: [demo]
          linux-x64: {}
    "},
    "list the binary in files",
)]
#[case::dir_outside_repo(
    indoc! {"
        assets:
          dir: /tmp
          files: [demo]
          linux-x64: {}
    "},
    "must stay inside the repository",
)]
#[case::file_outside_repo(
    indoc! {"
        assets:
          dir: out
          files: [../secret]
          linux-x64: {}
    "},
    "must stay inside the repository",
)]
fn asset_files_reject_what_they_cannot_pack(#[case] section: &str, #[case] expected: &str) {
    let error = load(&assets(section)).expect_err(expected);
    assert!(format!("{error:#}").contains(expected), "{error:#}");
}

#[rstest]
#[case::target_files_without_dir(
    indoc! {"
        assets:
          linux-x64:
            files: [demo]
    "},
    "assets.linux-x64.files: must come with assets.dir",
)]
#[case::empty_target_list(
    indoc! {"
        assets:
          dir: out
          files: [demo]
          linux-x64:
            files: []
    "},
    "assets.linux-x64.files: must declare at least one file",
)]
#[case::binary_beside_target_files(
    indoc! {"
        assets:
          binary: out/{bin}
          darwin-arm64: {}
          linux-x64:
            files: [demo]
    "},
    "assets.binary: must be omitted when assets.linux-x64.files lists what the tarball contains",
)]
#[case::target_file_outside_repo(
    indoc! {"
        assets:
          dir: out
          linux-x64:
            files: [../secret]
    "},
    "assets.linux-x64.files[0]: must stay inside the repository",
)]
#[case::dir_with_target_listing_no_files(
    indoc! {"
        assets:
          dir: out
          darwin-arm64: {}
          linux-x64:
            files: [demo]
    "},
    "must come with files",
)]
fn asset_target_files_reject_what_they_cannot_pack(#[case] section: &str, #[case] expected: &str) {
    let error = load(&assets(section)).expect_err(expected);
    assert!(format!("{error:#}").contains(expected), "{error:#}");
}

/// The targets map is flattened under `assets`, so the file has no
/// `targets` key. The problem names the path the file contains and sits on
/// the line of `files`, the sixth after the three package lines.
#[test]
fn an_asset_target_problem_sits_on_its_own_line() {
    let error = load(&assets(indoc! {"
        assets:
          linux-x64:
            files: [demo]
    "}))
    .expect_err("target files without dir");
    assert!(
        format!("{error:#}")
            .contains(".config/ver.yaml:6:12: assets.linux-x64.files: must come with assets.dir"),
        "{error:#}"
    );
}
#[test]
fn asset_formats_and_names_load_and_validate() {
    let config = load(&formatdoc! {"
        {PACKAGE}assets:
          linux-x64: {{}}
          darwin-arm64:
            format: zip
          windows-x64: {{}}
          macos-pkg:
            format: raw
            file: build/App.pkg
          external-pkg:
            format: raw
            external: true
            name: Other.pkg
    "})
    .unwrap();
    let targets = &config.assets.as_ref().unwrap().targets;
    assert_eq!(targets["linux-x64"].format, AssetFormat::TarGz);
    assert_eq!(targets["darwin-arm64"].format, AssetFormat::Zip);
    assert_eq!(targets["windows-x64"].format, AssetFormat::Zip);
    assert_eq!(targets["macos-pkg"].format, AssetFormat::Raw);
    let win_tarball = load(&formatdoc! {"
        {PACKAGE}assets:
          windows-x64:
            tarball: demo_{{version}}_{{os}}_{{arch}}.tar.gz
    "})
    .unwrap();
    assert_eq!(
        win_tarball.assets.as_ref().unwrap().targets["windows-x64"].format,
        AssetFormat::TarGz
    );
    let win_gen_err = load(&formatdoc! {"
        {PACKAGE}assets:
          generated:
            - path: share/spec.txt
              run: ['{{binary}}', '--spec']
          windows-x64-gnu: {{}}
    "})
    .unwrap_err();
    assert!(
        format!("{win_gen_err:#}").contains("Linux cross-compile runner"),
        "unexpected error: {win_gen_err:#}"
    );
    let win_native_gen = load(&formatdoc! {"
        {PACKAGE}assets:
          generated:
            - path: share/spec.txt
              run: ['{{binary}}', '--spec']
          windows-x64: {{}}
          windows-arm64: {{}}
    "});
    assert!(
        win_native_gen.is_ok(),
        "native Windows targets may execute {{binary}}"
    );
    assert!(!targets["macos-pkg"].external);
    assert!(targets["external-pkg"].external);
    assert_eq!(
        asset_rules::asset_name(
            "darwin-arm64",
            &targets["darwin-arm64"],
            "demo",
            "1.2.3",
            Some("darwin"),
            Some("arm64"),
            Some("aarch64-apple-darwin"),
        ),
        Some("demo_1.2.3_macos_arm64.zip".to_owned())
    );
    assert_eq!(
        asset_rules::asset_name(
            "macos-pkg",
            &targets["macos-pkg"],
            "demo",
            "1.2.3",
            None,
            None,
            None,
        ),
        Some("App.pkg".to_owned())
    );
    assert_eq!(
        asset_rules::asset_name(
            "external-pkg",
            &targets["external-pkg"],
            "demo",
            "1.2.3",
            None,
            None,
            None,
        ),
        Some("Other.pkg".to_owned())
    );
}

#[test]
fn a_target_sets_its_step_limit_and_command_environment() {
    let config = load(&assets(indoc! {"
        assets:
          darwin-arm64:
            timeout_minutes: 30
            env:
              DEVELOPER_DIR: /Applications/Xcode_27.2.app/Contents/Developer
              _TOOL_HOME2: /opt/tool
          linux-x64: {}
    "}))
    .unwrap();
    let targets = config.assets.unwrap().targets;
    let set = &targets["darwin-arm64"];
    assert_eq!(set.timeout_minutes.minutes(), 30);
    assert_eq!(set.timeout_minutes.job_minutes(), 150);
    assert_eq!(
        set.env
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect::<Vec<_>>(),
        [
            (
                "DEVELOPER_DIR",
                "/Applications/Xcode_27.2.app/Contents/Developer"
            ),
            ("_TOOL_HOME2", "/opt/tool"),
        ]
    );
    let unset = &targets["linux-x64"];
    assert_eq!(unset.timeout_minutes, StepTimeout::DEFAULT);
    assert_eq!(unset.timeout_minutes.minutes(), 15);
    assert_eq!(unset.timeout_minutes.job_minutes(), 90);
    assert!(unset.env.is_empty());
}

#[rstest]
#[case::no_minutes("timeout_minutes: 0", "timeout_minutes must be from 1 to 80, not 0")]
#[case::past_the_job_limit("timeout_minutes: 81", "timeout_minutes must be from 1 to 80, not 81")]
#[case::name_starting_with_a_digit("env: { 1A: x }", r#""1A" must be letters, digits and _"#)]
#[case::name_with_a_dash("env: { A-B: x }", r#""A-B" must be letters, digits and _"#)]
#[case::github_token("env: { GITHUB_TOKEN: x }", r#""GITHUB_TOKEN" is a credential"#)]
#[case::owner_token(
    "env: { VERCTL_OWNER_TOKEN: x }",
    r#""VERCTL_OWNER_TOKEN" is a credential"#
)]
fn a_target_refuses_an_unusable_step_limit_or_variable(
    #[case] setting: &str,
    #[case] expected: &str,
) {
    let section = formatdoc! {"
        assets:
          linux-x64:
            {setting}
    "};
    let error = format!("{:#}", load(&assets(&section)).expect_err(expected));
    assert!(error.contains(expected), "{section} | error: {error}");
}

#[rstest]
#[case::unsupported_format(
    indoc! {"
        assets:
          linux-x64:
            format: 7z
    "},
    "expected one of `tar.gz`, `zip`, `raw`",
)]
#[case::name_and_tarball(
    indoc! {"
        assets:
          linux-x64:
            name: demo.tar.gz
            tarball: demo.tar.gz
    "},
    "assets.linux-x64.tarball",
)]
#[case::raw_with_tarball(
    indoc! {"
        assets:
          macos-pkg:
            format: raw
            tarball: App.tar.gz
            file: build/App.pkg
    "},
    "assets.macos-pkg.tarball",
)]
#[case::raw_without_file(
    indoc! {"
        assets:
          macos-pkg:
            format: raw
    "},
    "assets.macos-pkg.file",
)]
#[case::external_raw_without_name(
    indoc! {"
        assets:
          macos-pkg:
            format: raw
            external: true
    "},
    "assets.macos-pkg.name",
)]
fn invalid_asset_format_and_name_combinations_fail_load(
    #[case] snippet: &str,
    #[case] expected: &str,
) {
    let error = format!("{:#}", load(&assets(snippet)).expect_err(expected));
    assert!(error.contains(expected), "{snippet} | error: {error}");
}

#[rstest]
#[case::tar_gz_with_file(
    indoc! {"
        assets:
          linux-x64:
            format: tar.gz
            file: build/demo
    "},
    "assets.linux-x64.file",
)]
#[case::raw_with_files(
    indoc! {"
        assets:
          dir: dist
          files: [demo]
          macos-pkg:
            format: raw
            file: build/App.pkg
            files: [App.pkg]
    "},
    "assets.macos-pkg.files",
)]
#[case::raw_file_outside_repo(
    indoc! {"
        assets:
          macos-pkg:
            format: raw
            file: ../App.pkg
    "},
    "must stay inside the repository",
)]
#[case::generated_with_raw(
    indoc! {r#"
        assets:
          generated:
            - path: share/usage/{bin}.kdl
              run: ["{binary}", --usage-spec]
          macos-pkg:
            format: raw
            file: build/App.pkg
    "#},
    "assets.generated",
)]
#[case::duplicate_raw_name(
    indoc! {"
        assets:
          first-pkg:
            format: raw
            file: build/App.pkg
          second-pkg:
            format: raw
            external: true
            name: App.pkg
    "},
    "App.pkg",
)]
fn invalid_raw_file_and_generated_combinations_fail_load(
    #[case] snippet: &str,
    #[case] expected: &str,
) {
    let error = format!("{:#}", load(&assets(snippet)).expect_err(expected));
    assert!(error.contains(expected), "{snippet} | error: {error}");
}
