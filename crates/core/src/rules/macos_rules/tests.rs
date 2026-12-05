use std::fs;
use std::path::Path;

use indoc::indoc;

use crate::asset_rules::asset_names;
use crate::config::{
    Config, EntitlementMatcher, IcloudEnvironment, MacosAppSource, MobileconfigMode,
};

fn parse(body: &str) -> anyhow::Result<Config> {
    Config::parse(body)
}

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/macos")
        .join(name);
    fs::read_to_string(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
}

#[test]
fn tier3_xcode_pkg_mobileconfig_and_verify_loads_and_derives_outputs() {
    let config = parse(&fixture("tier3-full.yaml")).unwrap();

    let target = &config.assets.as_ref().unwrap().targets["macos-bundle"];
    let macos = target.macos.as_ref().unwrap();
    let Some(MacosAppSource::Xcode(xcode)) = macos.source() else {
        panic!("expected xcode source");
    };
    assert_eq!(xcode.resolved_app_name(), "Demo");
    assert_eq!(
        xcode.icloud_environment,
        Some(IcloudEnvironment::Production)
    );
    assert_eq!(xcode.team_setting, "DEVELOPMENT_TEAM");
    assert_eq!(xcode.profile_uuid_setting, "PROVISIONING_PROFILE_SPECIFIER");

    let mc = macos.mobileconfig.as_ref().unwrap();
    assert!(matches!(
        mc.mode(),
        Some(MobileconfigMode::Template {
            template: _,
            team_key_path: "PayloadContent.0.Rules.0.TeamIdentifier",
        })
    ));

    let verify = macos.verify.as_ref().unwrap();
    assert_eq!(
        verify.entitlements[0].matcher(),
        Some(EntitlementMatcher::Equals("true"))
    );
    assert_eq!(
        verify.entitlements[1].matcher(),
        Some(EntitlementMatcher::SuffixMatch(".com.example.demo"))
    );
    assert_eq!(verify.payload_owners[0].owner, "root:wheel");
    assert_eq!(verify.payload_owners[0].mode, "100644");

    let resolved = asset_names(
        "macos-bundle",
        target,
        "demo",
        "1.0.0",
        Some("darwin"),
        Some("arm64"),
        None,
    )
    .unwrap();
    assert_eq!(
        resolved,
        vec!["Demo.pkg", "Demo.app.zip", "demo.mobileconfig"]
    );
}

#[test]
fn tier2_bundle_app_only_derives_app_zip_and_servicemanagement_mobileconfig() {
    let config = parse(&fixture("tier2-app-only.yaml")).unwrap();

    let target = &config.assets.as_ref().unwrap().targets["macos-daemon"];
    let macos = target.macos.as_ref().unwrap();
    assert!(matches!(macos.source(), Some(MacosAppSource::Bundle(_))));
    assert_eq!(
        macos.mobileconfig.as_ref().unwrap().mode(),
        Some(MobileconfigMode::ServiceManagement {
            display_name: Some("Daemon Background Item")
        })
    );
    assert_eq!(
        macos.derived_output_names(),
        vec!["Daemon.app.zip", "daemon.mobileconfig"]
    );
}

#[test]
fn pkg_with_app_zip_false_derives_only_pkg() {
    let config = parse(&fixture("pkg-no-app-zip.yaml")).unwrap();

    let target = &config.assets.as_ref().unwrap().targets["macos-pkg"];
    assert_eq!(
        target.macos.as_ref().unwrap().derived_output_names(),
        vec!["demo-installer.pkg"]
    );
}

#[test]
fn rejects_both_bundle_and_xcode() {
    let err =
        parse(&fixture("both-bundle-and-xcode.yaml")).expect_err("both bundle and xcode must fail");
    assert!(
        format!("{err:#}").contains("cannot declare both `bundle` and `xcode`"),
        "{err:#}"
    );
}

#[test]
fn rejects_macos_on_linux_or_without_signing_or_pkg_without_installer() {
    for (case, body, expected) in [
        (
            "non-macos",
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                assets:
                  linux-x64:
                    format: raw
                    macos_signing: app
                    macos:
                      xcode:
                        project: Demo.xcodeproj
                        scheme: Demo
                        bundle_id: com.example.demo
            "},
            "valid only for macOS targets",
        ),
        (
            "signing none",
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                assets:
                  darwin-arm64:
                    format: raw
                    macos:
                      xcode:
                        project: Demo.xcodeproj
                        scheme: Demo
                        bundle_id: com.example.demo
            "},
            "requires macos_signing to be app or installer",
        ),
        (
            "pkg with app signing",
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                assets:
                  darwin-arm64:
                    format: raw
                    macos_signing: app
                    macos:
                      xcode:
                        project: Demo.xcodeproj
                        scheme: Demo
                        bundle_id: com.example.demo
                      pkg:
                        identifier: com.example.demo.pkg
            "},
            "requires macos_signing: installer",
        ),
    ] {
        let err = parse(body).expect_err(case);
        assert!(format!("{err:#}").contains(expected), "{case}: {err:#}");
    }
}

#[test]
fn rejects_invalid_verify_rules_without_pkg_or_multiple_matchers() {
    for (case, body, expected) in [
        (
            "verify distribution without pkg",
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                assets:
                  darwin-arm64:
                    format: raw
                    macos_signing: app
                    macos:
                      xcode:
                        project: Demo.xcodeproj
                        scheme: Demo
                        bundle_id: com.example.demo
                      verify:
                        distribution:
                          title: Demo
            "},
            "requires `macos.pkg` to be configured",
        ),
        (
            "entitlement with multiple matchers",
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                assets:
                  darwin-arm64:
                    format: raw
                    macos_signing: app
                    macos:
                      xcode:
                        project: Demo.xcodeproj
                        scheme: Demo
                        bundle_id: com.example.demo
                      verify:
                        entitlements:
                          - key: com.apple.security.app-sandbox
                            present: true
                            equals: 'true'
            "},
            "must set exactly one of",
        ),
    ] {
        let err = parse(body).expect_err(case);
        assert!(format!("{err:#}").contains(expected), "{case}: {err:#}");
    }
}

#[test]
fn detects_output_name_clash_across_derived_macos_targets() {
    let err = parse(&fixture("clash-derived.yaml")).expect_err("duplicate Demo.app.zip must fail");
    assert!(format!("{err:#}").contains("Demo.app.zip"), "{err:#}");
}
