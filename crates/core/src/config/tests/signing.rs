use std::path::Path;

use indoc::{formatdoc, indoc};

use super::super::{Assets, Attest, MacosSigning};
use super::{PACKAGE, load};

#[test]
fn macos_signing_fields_parse_cleanly() {
    let config = load(&formatdoc! {r#"
        {PACKAGE}
        runners:
          mac:
            labels: [xcode-27]
        assets:
          darwin-arm64:
            macos_signing: app
            info_plist: packaging/Info.plist
            sign: [mise, run, macos:sign-binary, "{{binary}}"]
          macos-pkg:
            runner: mac
            os: darwin
            arch: arm64
            format: raw
            file: build/App.pkg
            macos_signing: installer
    "#})
    .unwrap();
    let assets = config.assets.as_ref().unwrap();
    let cli = &assets.targets["darwin-arm64"];
    assert_eq!(cli.macos_signing, MacosSigning::App);
    assert_eq!(
        cli.info_plist.as_deref(),
        Some(Path::new("packaging/Info.plist"))
    );
    assert_eq!(
        cli.sign.as_deref(),
        Some(
            &[
                "mise".to_owned(),
                "run".to_owned(),
                "macos:sign-binary".to_owned(),
                "{binary}".to_owned(),
            ][..]
        )
    );
    let pkg = &assets.targets["macos-pkg"];
    assert_eq!(pkg.macos_signing, MacosSigning::Installer);
}

#[test]
fn macos_signing_rejects_invalid_combinations() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  linux-x64:
                    macos_signing: app
            "},
            "assets.linux-x64.macos_signing",
        ),
        (
            indoc! {"
                assets:
                  darwin-arm64:
                    info_plist: packaging/Info.plist
            "},
            "assets.darwin-arm64.info_plist",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-pkg:
                    runner: mac
                    os: darwin
                    arch: arm64
                    format: raw
                    file: build/App.pkg
                    macos_signing: installer
                    info_plist: packaging/Info.plist
            "},
            "assets.macos-pkg.info_plist",
        ),
        (
            indoc! {"
                assets:
                  darwin-arm64:
                    sign: [codesign]
            "},
            "assets.darwin-arm64.sign",
        ),
        (
            indoc! {"
                assets:
                  darwin-arm64:
                    macos_signing: app
                    sign: []
            "},
            "assets.darwin-arm64.sign",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bin:
                    runner: mac
                    os: darwin
                    arch: arm64
                    format: raw
                    file: build/tool.dmg
                    macos_signing: app
            "},
            "assets.macos-bin.file",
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
fn multi_file_raw_outputs_and_attest_parse_cleanly() {
    let config = load(&formatdoc! {"
        {PACKAGE}
        runners:
          mac:
            labels: [xcode-27]
        assets:
          attest: true
          macos-bundle:
            runner: mac
            os: darwin
            arch: arm64
            format: raw
            macos_signing: installer
            outputs:
              - file: build/app.pkg
              - file: build/App.app.zip
                name: App-{{version}}.app.zip
              - file: build/app.mobileconfig
    "})
    .unwrap();
    let assets = config.assets.as_ref().unwrap();
    assert_eq!(assets.attest, Some(Attest::True));
    assert!(Assets::is_setting("attest"));
    assert_eq!(
        assets.targets["macos-bundle"]
            .outputs
            .as_ref()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn multi_file_raw_outputs_and_attest_reject_invalid_configs() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  linux-x64:
                    outputs:
                      - file: build/app.pkg
            "},
            "assets.linux-x64.outputs only applies when format is raw",
        ),
        (
            indoc! {"
                assets:
                  macos-bundle:
                    format: raw
                    external: true
                    outputs:
                      - file: build/app.pkg
            "},
            "assets.macos-bundle.outputs cannot be set when external is true",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    format: raw
                    outputs: []
            "},
            "assets.macos-bundle.outputs must declare at least one output",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    format: raw
                    file: build/app.pkg
                    outputs:
                      - file: build/app.pkg
            "},
            "assets.macos-bundle.outputs cannot be set beside file",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    format: raw
                    name: App.pkg
                    outputs:
                      - file: build/app.pkg
            "},
            "assets.macos-bundle.outputs cannot be set beside name",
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
fn multi_file_raw_outputs_reject_clashes_and_invalid_signing() {
    for (snippet, expected) in [
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    format: raw
                    outputs:
                      - file: build/a/app.pkg
                      - file: build/b/app.pkg
            "},
            "writes app.pkg more than once",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    os: darwin
                    arch: arm64
                    format: raw
                    macos_signing: installer
                    outputs:
                      - file: build/app.pkg
                      - file: build/tool.dmg
            "},
            "assets.macos-bundle.outputs[1].file",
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
fn standalone_assets_attest_rejects_invalid_configs() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  attest: link
                  linux-x64: {}
                packslip:
                  attest: true
            "},
            "conflicts with packslip.attest",
        ),
        (
            indoc! {"
                assets:
                  attest: true
            "},
            "needs at least one assets target",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}
