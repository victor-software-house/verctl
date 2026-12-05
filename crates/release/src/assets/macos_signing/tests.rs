use std::fs::{Permissions, set_permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use indoc::indoc;
use verctl_core::process;
use verctl_test_support::Suite;

use super::{
    NOTARY_ISSUER_ID, NOTARY_KEY_ID, NotaryCredentials, app_verify_argvs,
    cargo_rustc_info_plist_argv, collect_executables, default_codesign_argv, extract_cert_team_id,
    is_mach_o, notary_submit_argv, parse_notary_result, pkg_verify_argvs, verify_codesign_streams,
};

#[test]
fn notary_credentials_fail_fast_naming_missing_var() {
    let err = NotaryCredentials::from_lookup(|name| match name {
        NOTARY_KEY_ID => Some("KEY123".to_owned()),
        NOTARY_ISSUER_ID => Some("00000000-0000-0000-0000-000000000000".to_owned()),
        _ => None,
    })
    .unwrap_err();
    insta::assert_snapshot!(format!("{err:#}"), @"NOTARY_KEY_PATH is unset or empty: macos_signing requires Developer ID notarization credentials with no ad-hoc fallback");
}

#[test]
fn cargo_rustc_info_plist_argv_embeds_plist_without_overriding_rustflags() {
    let argv = cargo_rustc_info_plist_argv(
        "demo-pkg",
        "aarch64-apple-darwin",
        "demo",
        Path::new("/tmp/my repo/Info.plist"),
    )
    .unwrap();
    assert_eq!(
        argv,
        [
            "cargo",
            "rustc",
            "--release",
            "--locked",
            "--target",
            "aarch64-apple-darwin",
            "-p",
            "demo-pkg",
            "--bin",
            "demo",
            "--",
            "-C",
            "link-arg=-Wl,-sectcreate,__TEXT,__info_plist,/tmp/my repo/Info.plist",
        ]
    );
}

#[test]
fn collect_executables_selects_only_mach_o_binaries() {
    let suite = Suite::new("macos-signing");
    let dir = suite.scenario("collect-executables");
    let macho = dir.file("demo", [0xcf, 0xfa, 0xed, 0xfe, 0x00, 0x00]);
    set_permissions(&macho, Permissions::from_mode(0o755)).unwrap();

    let script = dir.file(
        "install.sh",
        indoc! {"
            #!/bin/sh
            echo hi
        "},
    );
    set_permissions(&script, Permissions::from_mode(0o755)).unwrap();

    dir.file("README.md", "readme");

    assert!(is_mach_o(&macho).unwrap());
    assert!(!is_mach_o(&script).unwrap());
    let found = collect_executables(
        dir.path(),
        &[
            "demo".to_owned(),
            "install.sh".to_owned(),
            "README.md".to_owned(),
        ],
    )
    .unwrap();
    assert_eq!(found, [macho]);
}

#[test]
fn codesign_and_notary_argvs_match_contract() {
    let creds = NotaryCredentials {
        key_path: "/tmp/AuthKey.p8".to_owned(),
        key_id: "ABC1234567".to_owned(),
        issuer_id: "11111111-2222-3333-4444-555555555555".to_owned(),
    };
    assert_eq!(
        default_codesign_argv(Path::new("/tmp/demo")).unwrap(),
        [
            "codesign",
            "--force",
            "--options",
            "runtime",
            "--timestamp",
            "--sign",
            "Developer ID Application",
            "/tmp/demo",
        ]
    );
    assert_eq!(
        notary_submit_argv(Path::new("/tmp/notarize.zip"), &creds).unwrap(),
        [
            "xcrun",
            "notarytool",
            "submit",
            "/tmp/notarize.zip",
            "--key",
            "/tmp/AuthKey.p8",
            "--key-id",
            "ABC1234567",
            "--issuer",
            "11111111-2222-3333-4444-555555555555",
            "--wait",
            "--output-format",
            "json",
        ]
    );
    assert_eq!(
        pkg_verify_argvs(Path::new("/tmp/App.pkg")).unwrap(),
        [
            process::argv(&["pkgutil", "--check-signature", "/tmp/App.pkg"]),
            process::argv(&[
                "spctl",
                "--assess",
                "-vv",
                "--type",
                "install",
                "/tmp/App.pkg",
            ]),
            process::argv(&["xcrun", "stapler", "validate", "/tmp/App.pkg"]),
        ]
    );
    assert_eq!(
        app_verify_argvs(Path::new("/tmp/Demo.app")).unwrap(),
        [
            process::argv(&[
                "codesign",
                "--verify",
                "--strict",
                "--deep",
                "--verbose=2",
                "/tmp/Demo.app",
            ]),
            process::argv(&[
                "spctl",
                "--assess",
                "-vv",
                "--type",
                "execute",
                "/tmp/Demo.app",
            ]),
            process::argv(&["xcrun", "stapler", "validate", "/tmp/Demo.app"]),
        ]
    );
}

#[test]
fn codesign_output_check_rejects_adhoc_and_missing_runtime() {
    let valid = indoc! {"
        Executable=/tmp/demo
        Identifier=com.example.demo
        CodeDirectory v=20500 size=420 flags=0x10000(runtime) hashes=8+2
        Authority=Developer ID Application: Example Corp (TEAM123456)
    "};
    verify_codesign_streams("", valid, Path::new("/tmp/demo")).unwrap();

    let adhoc = indoc! {"
        Executable=/tmp/demo
        CodeDirectory v=20400 size=100 flags=0x10002(adhoc,runtime) hashes=2+0
        Signature=adhoc
    "};
    let err = verify_codesign_streams("", adhoc, Path::new("/tmp/demo")).unwrap_err();
    insta::assert_snapshot!(format!("{err:#}"), @"/tmp/demo carries an ad-hoc signature; Developer ID Application signing is required");

    let no_runtime = indoc! {"
        Executable=/tmp/demo
        CodeDirectory v=20400 size=100 flags=0x0(none) hashes=2+0
        Authority=Developer ID Application: Example Corp (TEAM123456)
    "};
    let err = verify_codesign_streams("", no_runtime, Path::new("/tmp/demo")).unwrap_err();
    insta::assert_snapshot!(format!("{err:#}"), @"/tmp/demo is missing hardened runtime flags in codesign inspection output");
}

#[test]
fn parse_notary_result_and_cert_team_id_handle_both_subject_formats() {
    let accepted = parse_notary_result(r#"{"status":"Accepted","id":"sub-123"}"#).unwrap();
    assert_eq!(accepted.status, "Accepted");
    assert_eq!(accepted.id.as_deref(), Some("sub-123"));

    assert_eq!(
        extract_cert_team_id(
            "subject=UID=TEAM123456, CN=Developer ID Application: Example (TEAM123456), OU=TEAM123456, O=Example, C=US"
        )
        .as_deref(),
        Some("TEAM123456")
    );
    assert_eq!(
        extract_cert_team_id(
            "subject= /UID=TEAM123456/CN=Developer ID Application: Example/OU=TEAM123456/O=Example/C=US"
        )
        .as_deref(),
        Some("TEAM123456")
    );
}
