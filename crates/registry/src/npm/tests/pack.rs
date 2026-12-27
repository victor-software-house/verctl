use std::path::Path;

use indoc::indoc;
use rstest::rstest;
use serde_json::{Map, Value, json};
use verctl_core::publisher_spec::NpmPacker;
use verctl_test_support::{SnapshotScope, Suite};

use super::make_npm_tarball;
use crate::npm::pack::{find_packed_tarball, pack_argv};
use crate::npm::sha1::sha1_hex;
use crate::npm::{
    clean_npm_version, escaped_package_name, escaped_package_path, inspect_packed_tarball,
    is_valid_npm_package_name, npm_oidc_audience, pack_publish_document, rewrite_registry_done_url,
    validate_packed_manifest,
};

#[rstest]
#[case::empty(b"", "da39a3ee5e6b4b0d3255bfef95601890afd80709")]
#[case::short(b"abc", "a9993e364706816aba3e25717850c26c9cd0d89d")]
#[case::two_block(
    b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
    "84983e441c3bd26ebaae4aa1f95129e5e54670f1"
)]
fn sha1_matches_standard_vectors(#[case] input: &[u8], #[case] expected: &str) {
    assert_eq!(sha1_hex(input), expected, "sha1 digest");
}

#[rstest]
#[case::unscoped("demo", true)]
#[case::scoped("@acme/widget-wasm", true)]
#[case::url_injection("https://evil.test/pkg", false)]
#[case::backslash_traversal("@scope/a\\b", false)]
#[case::dot_prefix(".hidden", false)]
#[case::uppercase("@Scope/Pkg", false)]
#[case::double_slash("@scope/a/b", false)]
fn npm_package_name_validation_blocks_ssrf_and_invalid_names(
    #[case] name: &str,
    #[case] valid: bool,
) {
    assert_eq!(is_valid_npm_package_name(name), valid, "name {name:?}");
}

#[rstest]
#[case::plain("1.2.3", "1.2.3")]
#[case::v_prefix("v1.2.3", "1.2.3")]
#[case::build_meta("1.2.3-rc.1+build.9", "1.2.3-rc.1")]
fn clean_version_strips_prefix_and_build_metadata(#[case] raw: &str, #[case] expected: &str) {
    assert_eq!(clean_npm_version(raw).unwrap(), expected, "cleaned version");
}

#[test]
fn escaping_and_audience_handle_scoped_packages_and_registries() {
    assert_eq!(escaped_package_name("demo"), "demo", "unscoped");
    assert_eq!(
        escaped_package_path("@acme/widget-wasm"),
        "/@acme%2fwidget-wasm",
        "scoped path"
    );
    assert_eq!(
        npm_oidc_audience("https://registry.npmjs.org").unwrap(),
        "npm:registry.npmjs.org",
        "public npm audience"
    );
    assert_eq!(
        rewrite_registry_done_url(
            "https://registry.npmjs.org/-/v1/done?sessionId=abc",
            "http://127.0.0.1:4321"
        ),
        "http://127.0.0.1:4321/-/v1/done?sessionId=abc",
        "doneUrl origin rewrite"
    );
}

#[test]
fn inspect_packed_tarball_builds_pnpm_compatible_publish_document() {
    let suite = Suite::new("registry-npm-pack");
    let dir = suite.scenario("valid-tarball");
    let manifest = indoc! {r#"
        {
          "name": "@acme/web",
          "version": "1.2.3+meta",
          "description": "Demo package",
          "patchedDependencies": { "foo@1.0.0": "patches/foo.patch" },
          "dependencies": {
            "effect": "4.2.0"
          }
        }
    "#};
    let tarball = make_npm_tarball(
        dir.path(),
        "acme-web-1.2.3.tgz",
        &[
            ("package.json", manifest),
            ("index.js", "export {};\n"),
            ("README.md", "# acme web\n"),
        ],
    );

    let mut packed = inspect_packed_tarball(
        &tarball,
        "@acme/web",
        "1.2.3+meta",
        "public",
        "https://registry.npmjs.org",
        "latest",
    )
    .unwrap();

    assert_eq!(packed.version, "1.2.3", "build metadata dropped");
    assert_eq!(
        packed.document["readme"], "# acme web\n",
        "root readme extracted from tarball"
    );
    assert_eq!(
        packed.document["versions"]["1.2.3"]["readmeFilename"], "README.md",
        "version readmeFilename matches npm, pnpm, yarn, and bun"
    );
    assert_eq!(
        packed.document["versions"]["1.2.3"]["dist"]["tarball"],
        "http://registry.npmjs.org/@acme/web/-/@acme/web-1.2.3.tgz",
        "tarball URL uses http scheme per pnpm 12 / CouchDB contract"
    );
    assert!(
        packed.document["versions"]["1.2.3"]
            .get("patchedDependencies")
            .is_none(),
        "patchedDependencies stripped"
    );
    assert!(
        packed.integrity.starts_with("sha512-"),
        "sha512 SRI integrity prefix"
    );
    assert_eq!(packed.shasum.len(), 40, "sha1 hex digest length");

    packed.attach_provenance(
        "application/vnd.dev.sigstore.bundle.v0.3+json",
        r#"{"mediaType":"application/vnd.dev.sigstore.bundle.v0.3+json"}"#,
    );
    assert_eq!(
        packed.document["_attachments"]["@acme/web-1.2.3.sigstore"]["content_type"],
        "application/vnd.dev.sigstore.bundle.v0.3+json",
        "provenance bundle attachment"
    );
}

#[rstest]
#[case::workspace_range(
    indoc! {r#"
        {
          "name": "@acme/web",
          "version": "1.2.3",
          "dependencies": { "@acme/core": "workspace:*" }
        }
    "#},
    "@acme/web",
    "public",
    r#"packed @acme/web@1.2.3 leaked unresolved dependencies.@acme/core = "workspace:*"; refresh bun.lock before publishing"#
)]
#[case::catalog_range(
    indoc! {r#"
        {
          "name": "@acme/web",
          "version": "1.2.3",
          "peerDependencies": { "effect": "catalog:" }
        }
    "#},
    "@acme/web",
    "public",
    r#"packed @acme/web@1.2.3 leaked unresolved peerDependencies.effect = "catalog:"; refresh bun.lock before publishing"#
)]
#[case::private_flag(
    indoc! {r#"
        {
          "name": "@acme/web",
          "version": "1.2.3",
          "private": true
        }
    "#},
    "@acme/web",
    "public",
    r#"package "@acme/web" is marked private: true and cannot be published"#
)]
#[case::package_extensions(
    indoc! {r#"
        {
          "name": "@acme/web",
          "version": "1.2.3",
          "packageExtensions": {}
        }
    "#},
    "@acme/web",
    "public",
    r#"package "@acme/web" contains root-only packageExtensions, which must not be published"#
)]
#[case::unscoped_restricted(
    indoc! {r#"
        {
          "name": "plain-pkg",
          "version": "1.2.3"
        }
    "#},
    "plain-pkg",
    "restricted",
    r#"cannot set restricted access on unscoped package "plain-pkg""#
)]
fn inspect_packed_tarball_rejects_invalid_manifests(
    #[case] manifest: &str,
    #[case] name: &str,
    #[case] access: &str,
    #[case] expected: &str,
) {
    let suite = Suite::new("registry-npm-invalid");
    let dir = suite.scenario("case");
    let tarball = make_npm_tarball(dir.path(), "bad.tgz", &[("package.json", manifest)]);
    let err = inspect_packed_tarball(
        &tarball,
        name,
        "1.2.3",
        access,
        "https://registry.npmjs.org",
        "latest",
    )
    .unwrap_err();
    assert_eq!(format!("{err:#}"), expected, "rejection message");
}

#[test]
fn inspect_tarball_without_manifest_fails_clearly() {
    let suite = Suite::new("registry-npm-empty");
    let dir = suite.scenario("no-manifest");
    let tarball = make_npm_tarball(dir.path(), "empty.tgz", &[("README.md", "# hi\n")]);
    let err = inspect_packed_tarball(
        &tarball,
        "@acme/web",
        "1.0.0",
        "public",
        "https://registry.npmjs.org",
        "latest",
    )
    .expect_err("missing package.json");
    let _guard = SnapshotScope::new()
        .path(&tarball, "<tarball>")
        .omit_expression()
        .bind_to_scope();
    insta::assert_snapshot!(
        format!("{err:#}"),
        @"packed tarball <tarball> contains no package/package.json"
    );
}

#[test]
fn npm_pack_argv_covers_all_four_package_managers_and_yarn_versions() {
    let suite = Suite::new("registry-npm-pack-argv");
    let berry = suite.scenario("yarn-berry");
    berry.file(".yarnrc.yml", "nodeLinker: node-modules\n");
    let classic = suite.scenario("yarn-classic");
    classic.file("yarn.lock", "# yarn lockfile v1\n");

    let staging = Path::new("/tmp/stage");
    let tar = Path::new("/tmp/stage/pkg-1.0.0.tgz");
    assert_eq!(
        pack_argv(NpmPacker::Bun, berry.path(), staging, tar).unwrap()[..3],
        ["bun", "pm", "pack"]
    );
    assert_eq!(
        pack_argv(NpmPacker::Pnpm, berry.path(), staging, tar).unwrap(),
        [
            "pnpm",
            "pack",
            "--pack-destination",
            "/tmp/stage",
            "--config.ignore-scripts=true",
        ]
    );
    assert_eq!(
        pack_argv(NpmPacker::Npm, berry.path(), staging, tar).unwrap()[..4],
        ["npm", "pack", "--pack-destination", "/tmp/stage"]
    );
    assert_eq!(
        pack_argv(NpmPacker::Yarn, berry.path(), staging, tar).unwrap(),
        ["yarn", "pack", "--out", "/tmp/stage/pkg-1.0.0.tgz"]
    );
    assert_eq!(
        pack_argv(NpmPacker::Yarn, classic.path(), staging, tar).unwrap(),
        [
            "yarn",
            "pack",
            "--filename",
            "/tmp/stage/pkg-1.0.0.tgz",
            "--ignore-scripts",
        ]
    );
}

#[test]
fn find_packed_tarball_handles_zero_one_and_multiple_archives() {
    let suite = Suite::new("registry-npm-find-tgz");
    let empty = suite.scenario("empty");
    let err0 = find_packed_tarball(empty.path(), NpmPacker::Pnpm).unwrap_err();
    SnapshotScope::new()
        .path(empty.path(), "<dir>")
        .omit_expression()
        .bind(|| {
            insta::assert_snapshot!(
                format!("{err0:#}"),
                @"pnpm pack produced no .tgz archive in <dir>"
            );
        });

    let one = suite.scenario("one");
    one.file("pkg-1.0.0.tgz", "");
    let found = find_packed_tarball(one.path(), NpmPacker::Pnpm).unwrap();
    assert_eq!(found, one.path().join("pkg-1.0.0.tgz"));

    let two = suite.scenario("two");
    two.file("a.tgz", "");
    two.file("b.tgz", "");
    let err2 = find_packed_tarball(two.path(), NpmPacker::Npm).unwrap_err();
    SnapshotScope::new()
        .path(two.path(), "<dir>")
        .omit_expression()
        .bind(|| {
            insta::assert_snapshot!(
                format!("{err2:#}"),
                @"npm pack produced 2 .tgz archives in <dir>; expected 1"
            );
        });
}

#[rstest]
#[case::missing_name(
    "{}",
    "@acme/web",
    "1.0.0",
    r#"packed package/package.json is missing a non-empty "name""#
)]
#[case::invalid_name(
    r#"{"name":"../evil","version":"1.0.0"}"#,
    "../evil",
    "1.0.0",
    r#"invalid npm package name "../evil""#
)]
#[case::missing_version(
    r#"{"name":"@acme/web"}"#,
    "@acme/web",
    "1.0.0",
    r#"packed package/package.json is missing a non-empty "version""#
)]
#[case::version_mismatch(
    r#"{"name":"@acme/web","version":"2.0.0"}"#,
    "@acme/web",
    "1.0.0",
    "packed package/package.json is @acme/web@2.0.0, expected @acme/web@1.0.0"
)]
fn validate_packed_manifest_covers_name_version_and_mismatch_errors(
    #[case] manifest_json: &str,
    #[case] name: &str,
    #[case] version: &str,
    #[case] expected: &str,
) {
    let manifest: Map<String, Value> = serde_json::from_str(manifest_json).unwrap();
    let error = validate_packed_manifest(&manifest, name, version, "public").unwrap_err();
    assert_eq!(format!("{error:#}"), expected);
}

#[rstest]
#[case::publish_config_tag_fallback(
    "fallback",
    r#"{"name":"@acme/tag","version":"1.0.0","publishConfig":{"tag":"next"}}"#,
    "1.0.0",
    "latest",
    "next"
)]
#[case::prerelease_overrides_publish_config_tag(
    "prerelease",
    r#"{"name":"@acme/tag","version":"1.0.0-rc.1","publishConfig":{"tag":"latest"}}"#,
    "1.0.0-rc.1",
    "rc",
    "rc"
)]
#[case::blank_publish_config_tag_falls_back_to_latest(
    "blank",
    r#"{"name":"@acme/tag","version":"1.0.0","publishConfig":{"tag":"   "}}"#,
    "1.0.0",
    "latest",
    "latest"
)]
#[case::missing_publish_config_uses_caller_tag(
    "missing",
    r#"{"name":"@acme/tag","version":"1.0.0"}"#,
    "1.0.0",
    "latest",
    "latest"
)]
fn inspect_packed_tarball_resolves_effective_dist_tag(
    #[case] label: &str,
    #[case] manifest: &str,
    #[case] version: &str,
    #[case] dist_tag: &str,
    #[case] expected_tag: &str,
) {
    let suite = Suite::new("registry-npm-publish-config-tag");
    let dir = suite.scenario(label);
    let tar = make_npm_tarball(dir.path(), "pkg.tgz", &[("package.json", manifest)]);
    let packed = inspect_packed_tarball(
        &tar,
        "@acme/tag",
        version,
        "public",
        "https://registry.npmjs.org",
        dist_tag,
    )
    .expect("inspect tarball");
    assert_eq!(
        packed.document["dist-tags"],
        json!({ expected_tag: version })
    );
}

#[test]
fn pack_publish_document_reports_pack_failure_for_missing_manifest() {
    let suite = Suite::new("registry-npm-pack-wrapper");
    let dir = suite.scenario("missing");
    let err = pack_publish_document(
        &dir.path().join("missing/package.json"),
        "@acme/demo",
        "1.0.0",
        "public",
        "https://registry.npmjs.org",
        "latest",
    )
    .expect_err("missing manifest must fail packing");
    assert!(
        format!("{err:#}").contains("@acme/demo@1.0.0"),
        "expected coordinate in error, got: {err:#}"
    );
}
