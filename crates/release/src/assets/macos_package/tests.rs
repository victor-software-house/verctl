use std::{collections::BTreeMap, path::Path};

use indoc::indoc;
use rstest::rstest;
use verctl_core::config::{Config, IcloudEnvironment, MacosAppSource};
use verctl_test_support::{SnapshotScope, Suite, fixtures};

use super::{
    bundle::{actool_argv, check_arm64_archs, codesign_argv, lipo_archs_argv},
    mobileconfig::{cms_sign_argv, plutil_lint_argv},
    pkg::{pkgbuild_analyze_argv, pkgbuild_argv, productbuild_argv, stapler_staple_argv},
    verify::{
        EntitlementEntry, parse_entitlements_xml, verify_assetutil_icon_json,
        verify_distribution_xml, verify_entitlements, verify_info_plist_icon_json,
        verify_payload_owners,
    },
    xcode::{archive_argv, export_archive_argv, resolve_generate_cmd},
    xml::{
        extract_team_identifier_from_codesign, plist_buddy_key_path, render_distribution_xml,
        render_export_options_plist, render_servicemanagement_mobileconfig, validate_team_id,
        xml_escape,
    },
};

fn fixture(name: &str) -> String {
    fixtures!("macos_package").read(name)
}

#[test]
fn export_options_plist_matches_fixture() {
    let extra = BTreeMap::from([(
        "com.example.demo.ext".to_owned(),
        "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".to_owned(),
    )]);
    let rendered = render_export_options_plist(
        "TEAM123456",
        "com.example.demo",
        "11111111-2222-3333-4444-555555555555",
        &extra,
        Some(IcloudEnvironment::Production),
    )
    .unwrap();
    assert_eq!(rendered, fixture("export-options-expected.plist"));
    assert_eq!(validate_team_id("TEAM123456").unwrap(), "TEAM123456");
}

#[derive(Clone, Copy)]
enum TeamIdCheck {
    Validate,
    RenderExportOptions,
}

#[rstest]
#[case::lowercase(
    TeamIdCheck::Validate,
    "team123456",
    r#"invalid Apple Team ID "team123456": expected exactly 10 uppercase ASCII letters or digits"#
)]
#[case::too_short(
    TeamIdCheck::Validate,
    "SHORT",
    r#"invalid Apple Team ID "SHORT": expected exactly 10 uppercase ASCII letters or digits"#
)]
#[case::export_options_bad_team(
    TeamIdCheck::RenderExportOptions,
    "bad",
    r#"invalid Apple Team ID "bad": expected exactly 10 uppercase ASCII letters or digits"#
)]
fn invalid_apple_team_id_is_rejected(
    #[case] check: TeamIdCheck,
    #[case] team_id: &str,
    #[case] expected: &str,
) {
    let err = match check {
        TeamIdCheck::Validate => validate_team_id(team_id).unwrap_err(),
        TeamIdCheck::RenderExportOptions => {
            render_export_options_plist(team_id, "com.example.demo", "uuid", &BTreeMap::new(), None)
                .unwrap_err()
        }
    };
    assert_eq!(format!("{err:#}"), expected);
}

#[test]
fn distribution_xml_matches_fixture_and_escapes_special_chars() {
    let rendered =
        render_distribution_xml("Demo", "com.example.demo.pkg", "Demo-component.pkg", "27.0");
    assert_eq!(rendered, fixture("distribution-expected.xml"));

    let escaped = xml_escape(r#"A & B <C> "D" 'E'"#);
    assert_eq!(escaped, "A &amp; B &lt;C&gt; &quot;D&quot; &apos;E&apos;");
}

#[test]
fn servicemanagement_mobileconfig_renders_valid_team_and_key_paths() {
    let rendered = render_servicemanagement_mobileconfig(
        "Demo",
        "com.example.demo",
        "TEAM123456",
        Some("Demo Background Item"),
        "11111111-1111-1111-1111-111111111111",
        "22222222-2222-2222-2222-222222222222",
    )
    .unwrap();
    let _guard = SnapshotScope::new()
        .description("ServiceManagement managed login-item mobileconfig XML")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!("servicemanagement_mobileconfig", rendered);

    assert_eq!(
        plist_buddy_key_path("PayloadContent.0.Rules.0.TeamIdentifier").unwrap(),
        ":PayloadContent:0:Rules:0:TeamIdentifier"
    );
    let empty_err = plist_buddy_key_path("").unwrap_err();
    insta::assert_snapshot!(format!("{empty_err:#}"), @"team_key_path cannot be empty");
    let double_dot_err = plist_buddy_key_path("PayloadContent..0").unwrap_err();
    insta::assert_snapshot!(
        format!("{double_dot_err:#}"),
        @r#"team_key_path "PayloadContent..0" contains an empty segment"#
    );
}

#[test]
fn extracts_verified_team_identifier_from_codesign_output() {
    let stderr = indoc! {"
        Executable=/tmp/Demo.app/Contents/MacOS/Demo
        Identifier=com.example.demo
        Authority=Developer ID Application: Example Corp (TEAM123456)
        TeamIdentifier=TEAM123456
    "};
    assert_eq!(
        extract_team_identifier_from_codesign("", stderr).unwrap(),
        "TEAM123456"
    );
    let not_set =
        extract_team_identifier_from_codesign("", "TeamIdentifier=not set\n").unwrap_err();
    insta::assert_snapshot!(
        format!("{not_set:#}"),
        @"signed app has TeamIdentifier=not set; Developer ID signing is required"
    );
    let missing =
        extract_team_identifier_from_codesign("", "Identifier=com.example.demo\n").unwrap_err();
    insta::assert_snapshot!(
        format!("{missing:#}"),
        @"codesign output does not contain TeamIdentifier"
    );
}

#[test]
fn tier2_bundle_checks_arm64_and_builds_expected_argvs() {
    let bin = Path::new("/tmp/demo");
    check_arm64_archs("arm64\n", bin).unwrap();
    check_arm64_archs("x86_64 arm64\n", bin).unwrap();
    let err = check_arm64_archs("x86_64\n", bin).unwrap_err();
    assert!(format!("{err:#}").contains("x86_64"), "{err:#}");

    assert_eq!(
        lipo_archs_argv(bin).unwrap(),
        ["lipo", "-archs", "/tmp/demo"]
    );

    let config = Config::parse(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
        assets:
          darwin-arm64:
            format: raw
            macos_signing: app
            macos:
              bundle:
                app_name: Demo
                bundle_id: com.example.demo
                binary: target/release/demo
                info_plist: Info.plist
                icon_catalog: Assets.xcassets
                entitlements: demo.entitlements
    "})
    .unwrap();
    let assets = config.assets.unwrap();
    let Some(MacosAppSource::Bundle(bundle)) = assets.targets["darwin-arm64"]
        .macos
        .as_ref()
        .unwrap()
        .source()
    else {
        panic!("expected bundle");
    };
    let actool = actool_argv(
        bundle,
        Path::new("/tmp/Assets.xcassets"),
        Path::new("/tmp/Resources"),
        Path::new("/tmp/partial.plist"),
    )
    .unwrap();
    assert_eq!(
        actool,
        [
            "xcrun",
            "actool",
            "--compile",
            "/tmp/Resources",
            "--app-icon",
            "AppIcon",
            "--platform",
            "macosx",
            "--minimum-deployment-target",
            "27.0",
            "--output-partial-info-plist",
            "/tmp/partial.plist",
            "/tmp/Assets.xcassets",
        ]
    );
    let sign = codesign_argv(
        Path::new("/tmp/Demo.app"),
        &bundle.app_identity,
        Some(Path::new("/tmp/demo.entitlements")),
    )
    .unwrap();
    assert_eq!(
        sign,
        [
            "codesign",
            "--force",
            "--options",
            "runtime",
            "--timestamp",
            "--sign",
            "Developer ID Application",
            "--entitlements",
            "/tmp/demo.entitlements",
            "/tmp/Demo.app",
        ]
    );
}

#[test]
fn tier3_xcode_argvs_match_contract() {
    let suite = Suite::new("macos-xcode-argvs");
    let dir = suite.scenario("xcode");
    dir.file("project.yml", "name: Demo\n");

    let config = Config::parse(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
        assets:
          darwin-arm64:
            format: raw
            macos_signing: installer
            macos:
              xcode:
                project: Demo.xcodeproj
                scheme: Demo
                bundle_id: com.example.demo
                archive_args: ['MARKETING_VERSION={version}']
              pkg:
                identifier: com.example.demo.pkg
    "})
    .unwrap();
    let macos = config.assets.unwrap().targets["darwin-arm64"]
        .macos
        .clone()
        .unwrap();
    let Some(MacosAppSource::Xcode(xcode)) = macos.source() else {
        panic!("expected xcode");
    };
    let ctx = BTreeMap::from([("version", "1.2.3".to_owned())]);

    assert_eq!(
        resolve_generate_cmd(xcode, dir.path(), &ctx),
        Some(vec!["xcodegen".to_owned(), "generate".to_owned()])
    );
    assert_eq!(
        archive_argv(
            xcode,
            Path::new("/tmp/Demo.xcodeproj"),
            Path::new("/tmp/Demo.xcarchive"),
            Some("TEAM123456"),
            Some("1111-2222"),
            &ctx,
        )
        .unwrap(),
        [
            "xcodebuild",
            "archive",
            "-project",
            "/tmp/Demo.xcodeproj",
            "-scheme",
            "Demo",
            "-configuration",
            "Release",
            "-archivePath",
            "/tmp/Demo.xcarchive",
            "ARCHS=arm64",
            "ENABLE_HARDENED_RUNTIME=YES",
            "DEVELOPMENT_TEAM=TEAM123456",
            "PROVISIONING_PROFILE_SPECIFIER=1111-2222",
            "MARKETING_VERSION=1.2.3",
        ]
    );
    assert_eq!(
        export_archive_argv(
            Path::new("/tmp/Demo.xcarchive"),
            Path::new("/tmp/ExportOptions.plist"),
            Path::new("/tmp/export"),
        )
        .unwrap(),
        [
            "xcodebuild",
            "-exportArchive",
            "-archivePath",
            "/tmp/Demo.xcarchive",
            "-exportOptionsPlist",
            "/tmp/ExportOptions.plist",
            "-exportPath",
            "/tmp/export",
        ]
    );
}

#[test]
fn pkg_and_mobileconfig_argvs_match_contract() {
    let config = Config::parse(&fixture("verify-config.yaml")).unwrap();
    let macos = config.assets.unwrap().targets["darwin-arm64"]
        .macos
        .clone()
        .unwrap();
    let pkg = macos.pkg.as_ref().unwrap();

    assert_eq!(
        pkgbuild_analyze_argv(Path::new("/tmp/payload"), Path::new("/tmp/c.plist")).unwrap(),
        [
            "pkgbuild",
            "--analyze",
            "--root",
            "/tmp/payload",
            "/tmp/c.plist"
        ]
    );
    assert_eq!(
        pkgbuild_argv(
            pkg,
            Path::new("/tmp/payload"),
            Path::new("/tmp/c.plist"),
            "1.2.3",
            Some(Path::new("/tmp/scripts")),
            Path::new("/tmp/Demo-component.pkg"),
        )
        .unwrap(),
        [
            "pkgbuild",
            "--root",
            "/tmp/payload",
            "--component-plist",
            "/tmp/c.plist",
            "--identifier",
            "com.example.demo.pkg",
            "--version",
            "1.2.3",
            "--ownership",
            "recommended",
            "--scripts",
            "/tmp/scripts",
            "/tmp/Demo-component.pkg",
        ]
    );
    assert_eq!(
        productbuild_argv(
            pkg,
            Path::new("/tmp/Distribution.xml"),
            Path::new("/tmp/work"),
            None,
            Path::new("/tmp/Demo.pkg"),
        )
        .unwrap(),
        [
            "productbuild",
            "--distribution",
            "/tmp/Distribution.xml",
            "--package-path",
            "/tmp/work",
            "--sign",
            "Developer ID Installer",
            "--timestamp",
            "/tmp/Demo.pkg",
        ]
    );
    assert_eq!(
        stapler_staple_argv(Path::new("/tmp/Demo.pkg")).unwrap(),
        ["xcrun", "stapler", "staple", "/tmp/Demo.pkg"]
    );
    assert_eq!(
        plutil_lint_argv(Path::new("/tmp/unsigned.mobileconfig")).unwrap(),
        ["plutil", "-lint", "/tmp/unsigned.mobileconfig"]
    );
    assert_eq!(
        cms_sign_argv(
            "Developer ID Application",
            Path::new("/tmp/unsigned.mobileconfig"),
            Path::new("/tmp/demo.mobileconfig"),
        )
        .unwrap(),
        [
            "security",
            "cms",
            "-S",
            "-N",
            "Developer ID Application",
            "-i",
            "/tmp/unsigned.mobileconfig",
            "-o",
            "/tmp/demo.mobileconfig",
        ]
    );
}

#[test]
fn verify_icon_entitlements_distribution_and_payload_owners_pass() {
    verify_info_plist_icon_json(r#"{"CFBundleIconName": "AppIcon"}"#, "AppIcon").unwrap();
    verify_assetutil_icon_json(r#"[{"Name": "AppIcon"}]"#, "AppIcon").unwrap();

    let ents = parse_entitlements_xml(&fixture("entitlements-sample.xml")).unwrap();
    assert_eq!(
        ents.get("com.apple.security.app-sandbox"),
        Some(&EntitlementEntry::Bool(true))
    );

    let config = Config::parse(&fixture("verify-config.yaml")).unwrap();
    let verify = config.assets.unwrap().targets["darwin-arm64"]
        .macos
        .as_ref()
        .unwrap()
        .verify
        .as_ref()
        .unwrap()
        .clone();

    verify_entitlements(&ents, &verify.entitlements).unwrap();
    let dist_xml = fixture("distribution-expected.xml");
    verify_distribution_xml(&dist_xml, verify.distribution.as_ref().unwrap()).unwrap();

    let payload_files = indoc! {"
        ./Applications/Demo.app
        ./Library/LaunchDaemons/com.example.demo.plist
    "};
    let ok_bom = "./Library/LaunchDaemons/com.example.demo.plist\t100644\t0/0\t512\t1234\n";
    verify_payload_owners(payload_files, ok_bom, &verify.payload_owners).unwrap();

    let bad_owner_bom =
        "./Library/LaunchDaemons/com.example.demo.plist\t100644\t501/20\t512\t1234\n";
    let err =
        verify_payload_owners(payload_files, bad_owner_bom, &verify.payload_owners).unwrap_err();
    assert!(
        format!("{err:#}").contains("./Library/LaunchDaemons/com.example.demo.plist"),
        "{err:#}"
    );
}

#[derive(Clone, Copy)]
enum MacosVerifyFailureCase {
    WrongInfoPlistIcon,
    MissingAssetutilIcon,
    MissingEntitlement,
    WrongDistributionArch,
}

#[rstest]
#[case::wrong_info_plist_icon(
    MacosVerifyFailureCase::WrongInfoPlistIcon,
    r#"Info.plist CFBundleIconName is "Wrong", expected "AppIcon""#
)]
#[case::missing_assetutil_icon(
    MacosVerifyFailureCase::MissingAssetutilIcon,
    r#"Assets.car does not contain icon asset "AppIcon""#
)]
#[case::missing_entitlement(
    MacosVerifyFailureCase::MissingEntitlement,
    r#"missing required entitlement "com.apple.security.app-sandbox""#
)]
#[case::wrong_distribution_arch(
    MacosVerifyFailureCase::WrongDistributionArch,
    r#"Distribution XML is missing hostArchitectures="arm64""#
)]
fn macos_package_verification_reports_each_failure(
    #[case] case: MacosVerifyFailureCase,
    #[case] expected: &str,
) {
    let err = match case {
        MacosVerifyFailureCase::WrongInfoPlistIcon => {
            verify_info_plist_icon_json(r#"{"CFBundleIconName": "Wrong"}"#, "AppIcon").unwrap_err()
        }
        MacosVerifyFailureCase::MissingAssetutilIcon => {
            verify_assetutil_icon_json(r#"[{"Name": "Other"}]"#, "AppIcon").unwrap_err()
        }
        MacosVerifyFailureCase::MissingEntitlement => {
            let mut ents = parse_entitlements_xml(&fixture("entitlements-sample.xml")).unwrap();
            let config = Config::parse(&fixture("verify-config.yaml")).unwrap();
            let verify = config.assets.unwrap().targets["darwin-arm64"]
                .macos
                .as_ref()
                .unwrap()
                .verify
                .as_ref()
                .unwrap()
                .clone();
            ents.remove("com.apple.security.app-sandbox");
            verify_entitlements(&ents, &verify.entitlements).unwrap_err()
        }
        MacosVerifyFailureCase::WrongDistributionArch => {
            let config = Config::parse(&fixture("verify-config.yaml")).unwrap();
            let verify = config.assets.unwrap().targets["darwin-arm64"]
                .macos
                .as_ref()
                .unwrap()
                .verify
                .as_ref()
                .unwrap()
                .clone();
            let dist_xml = fixture("distribution-expected.xml");
            verify_distribution_xml(
                &dist_xml.replace("arm64", "x86_64"),
                verify.distribution.as_ref().unwrap(),
            )
            .unwrap_err()
        }
    };
    assert_eq!(format!("{err:#}"), expected);
}
