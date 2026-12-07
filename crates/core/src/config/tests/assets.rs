use std::path::PathBuf;

use indoc::{formatdoc, indoc};

use super::super::AssetFormat;
use super::{PACKAGE, load};
use crate::asset_rules;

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

#[test]
fn asset_files_reject_what_they_cannot_pack() {
    let cases = [
        (
            "dir without files",
            indoc! {"
                assets:
                  dir: out
                  linux-x64: {}
            "},
            "must come with files",
        ),
        (
            "dir with no files",
            indoc! {"
                assets:
                  dir: out
                  files: []
                  linux-x64: {}
            "},
            "must come with files",
        ),
        (
            "files without dir",
            indoc! {"
                assets:
                  files: [demo]
                  linux-x64: {}
            "},
            "must come with dir",
        ),
        (
            "binary beside files",
            indoc! {"
                assets:
                  binary: out/{bin}
                  dir: out
                  files: [demo]
                  linux-x64: {}
            "},
            "list the binary in files",
        ),
        (
            "dir outside the repo",
            indoc! {"
                assets:
                  dir: /tmp
                  files: [demo]
                  linux-x64: {}
            "},
            "must stay inside the repository",
        ),
        (
            "a file outside the repo",
            indoc! {"
                assets:
                  dir: out
                  files: [../secret]
                  linux-x64: {}
            "},
            "must stay inside the repository",
        ),
    ];
    assert_asset_rejections(&cases);
}

fn assert_asset_rejections(cases: &[(&str, &str, &str)]) {
    for &(scenario, section, expected) in cases {
        let error = load(&assets(section)).expect_err(scenario);
        assert!(
            format!("{error:#}").contains(expected),
            "{scenario}: {error:#}"
        );
    }
}

#[test]
fn asset_target_files_reject_what_they_cannot_pack() {
    let cases = [
        (
            "target files without dir",
            indoc! {"
                assets:
                  linux-x64:
                    files: [demo]
            "},
            "assets.linux-x64.files: must come with assets.dir",
        ),
        (
            "an empty target list",
            indoc! {"
                assets:
                  dir: out
                  files: [demo]
                  linux-x64:
                    files: []
            "},
            "assets.linux-x64.files: must declare at least one file",
        ),
        (
            "binary beside target files",
            indoc! {"
                assets:
                  binary: out/{bin}
                  darwin-arm64: {}
                  linux-x64:
                    files: [demo]
            "},
            "assets.binary: must be omitted when assets.linux-x64.files lists what the tarball contains",
        ),
        (
            "a target file outside the repo",
            indoc! {"
                assets:
                  dir: out
                  linux-x64:
                    files: [../secret]
            "},
            "assets.linux-x64.files[0]: must stay inside the repository",
        ),
        (
            "dir with a target that lists no files",
            indoc! {"
                assets:
                  dir: out
                  darwin-arm64: {}
                  linux-x64:
                    files: [demo]
            "},
            "must come with files",
        ),
    ];
    assert_asset_rejections(&cases);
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
    assert_eq!(targets["macos-pkg"].format, AssetFormat::Raw);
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
fn invalid_asset_format_and_name_combinations_fail_load() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  linux-x64:
                    format: 7z
            "},
            "tar.gz, zip, or raw",
        ),
        (
            indoc! {"
                assets:
                  linux-x64:
                    name: demo.tar.gz
                    tarball: demo.tar.gz
            "},
            "assets.linux-x64.tarball",
        ),
        (
            indoc! {"
                assets:
                  macos-pkg:
                    format: raw
                    tarball: App.tar.gz
                    file: build/App.pkg
            "},
            "assets.macos-pkg.tarball",
        ),
        (
            indoc! {"
                assets:
                  macos-pkg:
                    format: raw
            "},
            "assets.macos-pkg.file",
        ),
        (
            indoc! {"
                assets:
                  macos-pkg:
                    format: raw
                    external: true
            "},
            "assets.macos-pkg.name",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}

#[test]
fn invalid_raw_file_and_generated_combinations_fail_load() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  linux-x64:
                    format: tar.gz
                    file: build/demo
            "},
            "assets.linux-x64.file",
        ),
        (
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
        ),
        (
            indoc! {"
                assets:
                  macos-pkg:
                    format: raw
                    file: ../App.pkg
            "},
            "must stay inside the repository",
        ),
        (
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
        ),
        (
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
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}
