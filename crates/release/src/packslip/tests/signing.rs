use std::fs;
use std::path::{Path, PathBuf};

use indoc::indoc;
use serde_json::json;
use verctl_core::config::ArtifactTable;
use verctl_test_support::{Root, SnapshotScope, Suite};
use wiremock::matchers::path;

use super::super::{Declared, Source, ensure_recorded, find_program, release_toml_text, run};
use super::{
    IDENTITY, KEY_TEXT, PUBKEY, SHA_A, SHA_B, context, declared, request, table, two_artifacts,
};

fn macos_requiring_os_min() -> Declared {
    Declared {
        id: "darwin-arm64".to_owned(),
        name: "app_1.2.0_macos_arm64.tar.gz".to_owned(),
        table: table(json!({ "requires": { "os_min": "11.0" } })),
    }
}

#[test]
fn a_statement_that_records_each_requires_key_passes() {
    let report = json!({
        "artifacts": [
            { "name": "app_1.2.0_linux_x64.tar.gz" },
            {
                "name": "app_1.2.0_macos_arm64.tar.gz",
                "requires": { "os_min": "11.0", "libs": [] }
            },
        ]
    })
    .to_string();
    ensure_recorded(
        &[
            declared("app_1.2.0_linux_x64.tar.gz"),
            macos_requiring_os_min(),
        ],
        &report,
    )
    .expect("recorded");
}

#[test]
fn a_dropped_requires_key_fails_naming_the_target_and_the_key() {
    let report = json!({
        "artifacts": [{ "name": "app_1.2.0_macos_arm64.tar.gz", "requires": { "libs": [] } }]
    })
    .to_string();
    let error = ensure_recorded(&[macos_requiring_os_min()], &report).expect_err("dropped");
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"target darwin-arm64: the signed statement records no requires.os_min for app_1.2.0_macos_arm64.tar.gz, so packslip dropped the key it sets in assets.darwin-arm64.packslip: check its spelling"
    );
}

#[test]
fn a_target_the_statement_lacks_fails_by_name() {
    let report = json!({ "artifacts": [] }).to_string();
    let error = ensure_recorded(&[macos_requiring_os_min()], &report).expect_err("absent");
    insta::assert_snapshot!(format!("{error:#}"), @"the signed statement lists no app_1.2.0_macos_arm64.tar.gz, of target darwin-arm64");
}

#[cfg(unix)]
#[test]
fn a_run_fails_after_signing_when_the_statement_drops_a_requires_key() {
    let suite = Suite::new("packslip-dropped-requires");
    let (root, assets, temp, packslip) = stubbed(&suite);
    let mut tarball = declared("a.tar.gz");
    tarball.table = table(json!({ "requires": { "os_min": "11.0" } }));
    let tarballs = [tarball, declared("b.tar.gz")];

    let error = run(
        &request(&assets, &tarballs),
        &context(&packslip, &temp, None),
    )
    .expect_err("dropped key");

    insta::assert_snapshot!(format!("{error:#}"), @"target a: the signed statement records no requires.os_min for a.tar.gz, so packslip dropped the key it sets in assets.a.packslip: check its spelling");
    assert!(assets.join("packslip.sigstore.json").is_file());

    root.file("bin/report.json", report(&json!({ "os_min": "11.0" })));
    run(
        &request(&assets, &tarballs),
        &context(&packslip, &temp, None),
    )
    .expect("recorded");
}

#[test]
fn a_manifest_that_sets_an_artifact_is_refused() {
    let suite = Suite::new("packslip-manifest-artifact");
    let root = suite.scenario("manifest");
    let manifest = root.file(
        "packslip.toml",
        indoc! {r#"
            bin = ["app"]

            [[artifact]]
            path = "dist/app.tar.gz"
        "#},
    );
    let mut request = request(Path::new("/assets"), &[]);
    request.manifest = Some(&manifest);
    let error = release_toml_text(&request, &two_artifacts()).expect_err("artifact");
    let _guard = SnapshotScope::new()
        .path(&manifest, "<manifest>")
        .bind_to_scope();
    insta::assert_snapshot!(format!("{error:#}"), @"packslip.manifest: <manifest> sets `artifact`, whose paths change every version: set a target's table under `assets.<id>.packslip` instead");
}

#[test]
fn a_path_without_packslip_names_the_ver_task() {
    let suite = Suite::new("packslip-missing-program");
    let empty = suite.scenario("empty");
    let error = find_program(empty.path().as_os_str()).expect_err("no packslip");
    insta::assert_snapshot!(format!("{error:#}"), @"packslip is not on PATH: run `release packslip` through `mise run ver`, whose task installs it, or install packslip");
}

/// A stand-in for packslip. `verify` records its argv and prints the
/// `report.json` beside it. Any other verb records its argv, its environment,
/// and copies of the key file and the release.toml, then writes the bundle
/// into `--out`.
#[cfg(unix)]
const STUB: &str = indoc! {r#"
    #!/bin/sh
    record="$(dirname "$0")/record"
    mkdir -p "$record"
    if [ "$1" = verify ]; then
      printf '%s\n' "$@" > "$record/verify-args"
      cat "$(dirname "$0")/report.json"
      exit 0
    fi
    printf '%s\n' "$@" > "$record/args"
    env > "$record/env"
    prev=""
    for arg in "$@"; do
      if [ "$prev" = --key ]; then cp "$arg" "$record/key"; fi
      if [ "$prev" = --manifest ]; then cp "$arg" "$record/release.toml"; fi
      if [ "$prev" = --out ]; then out="$arg"; fi
      prev="$arg"
    done
    printf '{}' > "$out/packslip.sigstore.json"
"#};

#[cfg(unix)]
fn stub(root: &Root<'_>) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = root.file("bin/packslip", STUB);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

/// The report the stub prints for the tarballs `a` and `b`, which record
/// `requires` as given.
#[cfg(unix)]
fn report(requires: &serde_json::Value) -> String {
    json!({
        "artifacts": [
            { "name": "a.tar.gz", "requires": requires },
            { "name": "b.tar.gz" },
        ]
    })
    .to_string()
}

/// The directories a stub run needs: the built tarballs `a` and `b`, the
/// stub, and an empty temporary directory. The stub's report records nothing.
#[cfg(unix)]
fn stubbed(suite: &Suite) -> (Root<'_>, PathBuf, PathBuf, PathBuf) {
    let root = suite.scenario("stubbed");
    let assets = root.dir("assets");
    let temp = root.dir("temp");
    root.file("assets/b.tar.gz", "b");
    root.file("assets/a.tar.gz", "a");
    root.file("assets/notes.txt", "not a tarball");
    let packslip = stub(&root);
    root.file("bin/report.json", report(&json!({})));
    (root, assets, temp, packslip)
}

#[cfg(unix)]
fn redact_arg<'a>(lines: &mut [&'a str], flag: &str, placeholder: &'a str) -> String {
    let pos = lines.iter().position(|line| *line == flag).expect(flag);
    let original = lines[pos + 1].to_owned();
    lines[pos + 1] = placeholder;
    original
}

#[cfg(unix)]
#[test]
fn a_stub_packslip_signs_with_the_key_and_the_key_is_gone() {
    let suite = Suite::new("packslip-stub-key");
    let (root, assets, temp, packslip) = stubbed(&suite);
    let tarballs = [declared("a.tar.gz"), declared("b.tar.gz")];

    let signed = run(
        &request(&assets, &tarballs),
        &context(&packslip, &temp, Some(KEY_TEXT)),
    )
    .expect("sign");

    let names: Vec<&str> = signed.artifacts.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["a.tar.gz", "b.tar.gz"]);
    assert_eq!(signed.artifacts[0].sha256, SHA_A);
    assert_eq!(signed.artifacts[1].sha256, SHA_B);
    assert!(signed.artifacts.iter().all(|a| a.source == Source::Built));
    assert!(assets.join("packslip.sigstore.json").is_file());

    let record = root.path().join("bin/record");
    let args = fs::read_to_string(record.join("args")).expect("args");
    let mut lines: Vec<&str> = args.lines().collect();
    let _ = redact_arg(&mut lines, "--manifest", "<manifest>");
    let key_path = redact_arg(&mut lines, "--key", "<key>");
    let assets_text = assets.display().to_string();
    let prov_a =
        format!("a.tar.gz=https://api.github.com/repos/acme/app/attestations/sha256:{SHA_A}");
    let prov_b =
        format!("b.tar.gz=https://api.github.com/repos/acme/app/attestations/sha256:{SHA_B}");
    assert_eq!(
        lines,
        [
            "create",
            "--manifest",
            "<manifest>",
            "--key",
            "<key>",
            "--no-log",
            "--project",
            "github.com/acme/app",
            "--version",
            "1.2.0",
            "--tag",
            "v1.2.0",
            "--commit",
            "0123456789abcdef0123456789abcdef01234567",
            "--source-repo",
            "https://github.com/acme/app",
            "--url-base",
            "https://github.com/acme/app/releases/download/v1.2.0",
            "--notes-url",
            "https://github.com/acme/app/releases/tag/v1.2.0",
            "--out",
            assets_text.as_str(),
            "--provenance",
            prov_a.as_str(),
            "--provenance",
            prov_b.as_str(),
        ]
    );
    assert_eq!(
        fs::read_to_string(record.join("key")).expect("key copy"),
        "SECRET KEY TEXT\n"
    );
    let release_toml = fs::read_to_string(record.join("release.toml")).expect("release.toml");
    assert_eq!(
        release_toml.replace(&assets_text, "<assets>"),
        indoc! {r#"
            bin = ["app"]

            [[artifact]]
            path = "<assets>/a.tar.gz"

            [[artifact]]
            path = "<assets>/b.tar.gz"
        "#}
    );
    assert!(
        !Path::new(&key_path).exists(),
        "{key_path} outlived the run"
    );
    let verify = fs::read_to_string(record.join("verify-args")).expect("verify args");
    let verify: Vec<&str> = verify.lines().collect();
    let bundle = assets.join("packslip.sigstore.json").display().to_string();
    assert_eq!(
        verify,
        [
            "verify",
            "--json",
            "--pubkey",
            PUBKEY,
            "--allow-unlogged",
            bundle.as_str(),
        ]
    );
    assert_eq!(fs::read_dir(&temp).expect("temp").count(), 0);
    let env = fs::read_to_string(record.join("env")).expect("env");
    assert!(
        !env.contains(KEY_TEXT),
        "packslip saw the key text in its environment"
    );
}

#[cfg(unix)]
#[test]
fn a_stub_packslip_signs_keyless_and_leaves_no_key() {
    let suite = Suite::new("packslip-stub-keyless");
    let (root, assets, temp, packslip) = stubbed(&suite);
    let tarballs = [declared("a.tar.gz"), declared("b.tar.gz")];

    run(
        &request(&assets, &tarballs),
        &context(&packslip, &temp, None),
    )
    .expect("sign");

    let record = root.path().join("bin/record");
    let args = fs::read_to_string(record.join("args")).expect("args");
    let mut lines: Vec<&str> = args.lines().collect();
    let manifest_pos = lines
        .iter()
        .position(|line| *line == "--manifest")
        .expect("--manifest");
    lines[manifest_pos + 1] = "<manifest>";
    let assets_text = assets.display().to_string();
    let prov_a =
        format!("a.tar.gz=https://api.github.com/repos/acme/app/attestations/sha256:{SHA_A}");
    let prov_b =
        format!("b.tar.gz=https://api.github.com/repos/acme/app/attestations/sha256:{SHA_B}");
    assert_eq!(
        lines,
        [
            "create",
            "--manifest",
            "<manifest>",
            "--sign",
            "oidc",
            "--project",
            "github.com/acme/app",
            "--version",
            "1.2.0",
            "--tag",
            "v1.2.0",
            "--commit",
            "0123456789abcdef0123456789abcdef01234567",
            "--source-repo",
            "https://github.com/acme/app",
            "--url-base",
            "https://github.com/acme/app/releases/download/v1.2.0",
            "--notes-url",
            "https://github.com/acme/app/releases/tag/v1.2.0",
            "--out",
            assets_text.as_str(),
            "--provenance",
            prov_a.as_str(),
            "--provenance",
            prov_b.as_str(),
        ]
    );
    assert!(!record.join("key").exists());
    let verify = fs::read_to_string(record.join("verify-args")).expect("verify args");
    let verify: Vec<&str> = verify.lines().collect();
    let bundle = assets.join("packslip.sigstore.json").display().to_string();
    assert_eq!(
        verify,
        [
            "verify",
            "--json",
            "--issuer",
            "https://token.actions.githubusercontent.com",
            "--identity",
            IDENTITY,
            bundle.as_str(),
        ]
    );
    assert_eq!(fs::read_dir(&temp).expect("temp").count(), 0);
}

#[test]
fn a_tarball_the_directory_lacks_needs_a_token_before_any_download() {
    let suite = Suite::new("packslip-missing-token");
    let root = suite.scenario("empty");
    let tarballs = [declared("app_1.2.0_linux_x64.tar.gz")];
    let error = run(
        &request(root.path(), &tarballs),
        &context(Path::new("/bin/packslip"), root.path(), None),
    )
    .expect_err("no token");
    let _guard = SnapshotScope::new()
        .path(root.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(format!("{error:#}"), @"app_1.2.0_linux_x64.tar.gz are not in <root>, so the draft v1.2.0 may contain them, and reading it needs GITHUB_TOKEN or GH_TOKEN");
    assert_eq!(fs::read_dir(root.path()).expect("dir").count(), 0);
}

#[cfg(unix)]
#[test]
fn signs_mixed_pkg_zip_and_tar_gz_assets_cleanly() {
    let suite = Suite::new("packslip-mixed-assets");
    let root = suite.scenario("mixed");
    let assets = root.dir("assets");
    let temp = root.dir("temp");
    root.file("assets/App.pkg", "pkg");
    root.file("assets/app_1.2.0_macos_arm64.zip", "zip");
    root.file("assets/app_1.2.0_linux_x64.tar.gz", "tgz");
    let packslip = stub(&root);
    root.file(
        "bin/report.json",
        json!({
            "artifacts": [
                { "name": "App.pkg" },
                { "name": "app_1.2.0_macos_arm64.zip" },
                { "name": "app_1.2.0_linux_x64.tar.gz" },
            ]
        })
        .to_string(),
    );

    let items = [
        Declared {
            id: "macos-pkg".to_owned(),
            name: "App.pkg".to_owned(),
            table: ArtifactTable::default(),
        },
        Declared {
            id: "darwin-arm64".to_owned(),
            name: "app_1.2.0_macos_arm64.zip".to_owned(),
            table: ArtifactTable::default(),
        },
        declared("app_1.2.0_linux_x64.tar.gz"),
    ];
    let signed = run(
        &request(&assets, &items),
        &context(&packslip, &temp, Some(KEY_TEXT)),
    )
    .expect("sign mixed formats");

    let names: Vec<&str> = signed.artifacts.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "App.pkg",
            "app_1.2.0_macos_arm64.zip",
            "app_1.2.0_linux_x64.tar.gz"
        ]
    );
    assert!(assets.join("packslip.sigstore.json").is_file());
    let release_toml =
        fs::read_to_string(root.path().join("bin/record/release.toml")).expect("release.toml");
    assert_eq!(
        release_toml.replace(&assets.display().to_string(), "<assets>"),
        indoc! {r#"
            bin = ["app"]

            [[artifact]]
            path = "<assets>/App.pkg"

            [[artifact]]
            path = "<assets>/app_1.2.0_macos_arm64.zip"

            [[artifact]]
            path = "<assets>/app_1.2.0_linux_x64.tar.gz"
        "#}
    );
}
