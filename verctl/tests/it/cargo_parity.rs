//! Offline contract test proving `verctl::registry::publish::read_new_crate`
//! produces the exact `NewCrate` JSON payload that the workspace's pinned
//! `cargo publish` transmits to `PUT /api/v1/crates/new`.
//!
//! Whenever `mise.toml` bumps Rust/Cargo, this test runs offline in
//! `verify:test` and fails immediately if Cargo changes any field.

use std::collections::BTreeMap;
use std::env;
use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use indoc::{formatdoc, indoc};
use serde_json::{Value, json};
use tempfile::TempDir;
use verctl::members::{self, WorkspaceMetadata};
use verctl::registry::publish::read_new_crate;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use crate::common;

/// Captures the raw binary-framed `PUT /api/v1/crates/new` payload sent by real
/// `cargo publish`.
struct CapturePublish {
    captured: Arc<Mutex<Option<Vec<u8>>>>,
}

impl Respond for CapturePublish {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        *self.captured.lock().unwrap() = Some(request.body.clone());
        ResponseTemplate::new(200).set_body_json(json!({
            "warnings": {
                "invalid_categories": [],
                "invalid_badges": [],
                "other": []
            }
        }))
    }
}

/// Decode `<u32 le json_len><utf-8 NewCrate JSON><u32 le tarball_len><.crate>`
/// from Cargo's publish frame so `read_new_crate` inspects the exact archive
/// `cargo publish` uploaded.
fn decode_publish_frame(frame: &[u8]) -> (Value, &[u8]) {
    let len_bytes: [u8; 4] = frame[..4].try_into().unwrap();
    let json_len = usize::try_from(u32::from_le_bytes(len_bytes)).unwrap();
    let json: Value = serde_json::from_slice(&frame[4..4 + json_len]).unwrap();
    let tb_offset = 4 + json_len;
    let tb_len_bytes: [u8; 4] = frame[tb_offset..tb_offset + 4].try_into().unwrap();
    let tb_len = usize::try_from(u32::from_le_bytes(tb_len_bytes)).unwrap();
    let tarball = &frame[tb_offset + 4..tb_offset + 4 + tb_len];
    (json, tarball)
}

/// Sort the `deps` array canonically so map iteration order cannot cause false
/// diffs while every individual dependency field is compared verbatim.
fn normalize_deps(value: &mut Value) {
    if let Some(deps) = value.get_mut("deps").and_then(Value::as_array_mut) {
        deps.sort_by(|a, b| {
            let key = |d: &Value| {
                (
                    d["kind"].as_str().unwrap_or_default().to_owned(),
                    d["target"].as_str().unwrap_or_default().to_owned(),
                    d["name"].as_str().unwrap_or_default().to_owned(),
                    d["explicit_name_in_toml"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                    d["version_req"].as_str().unwrap_or_default().to_owned(),
                )
            };
            key(a).cmp(&key(b))
        });
    }
}

/// Remove `registry` on dependencies targeting the publish registry itself,
/// matching Cargo's Web API rule that `registry: None` means same-registry.
fn strip_same_registry(value: &mut Value, registry_name: &str) {
    if let Some(deps) = value.get_mut("deps").and_then(Value::as_array_mut) {
        for dep in deps {
            if let Some(obj) = dep.as_object_mut()
                && obj.get("registry").and_then(Value::as_str) == Some(registry_name)
            {
                obj.remove("registry");
            }
        }
    }
}

/// Serves the `parity-demo` sparse-index entry once `PUT /api/v1/crates/new`
/// has fired so `cargo publish` exits immediately instead of waiting 60s for
/// index visibility.
struct ParityIndex {
    captured: Arc<Mutex<Option<Vec<u8>>>>,
}

impl Respond for ParityIndex {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        if self.captured.lock().unwrap().is_none() {
            return ResponseTemplate::new(404);
        }
        ResponseTemplate::new(200).set_body_string(format!(
            "{}\n",
            json!({
                "name": "parity-demo",
                "vers": "0.3.0",
                "deps": [],
                "cksum": "0000000000000000000000000000000000000000000000000000000000000000",
                "features": {},
                "yanked": false,
            })
        ))
    }
}

/// Mount an offline sparse index (`alpha` and `beta`) plus `PUT
/// /api/v1/crates/new`.
async fn mount_mock_registry(server: &MockServer, captured: Arc<Mutex<Option<Vec<u8>>>>) {
    let uri = server.uri();
    Mock::given(method("GET"))
        .and(path("/index/config.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "dl": format!("{uri}/dl"),
            "api": uri,
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/index/pa/ri/parity-demo"))
        .respond_with(ParityIndex {
            captured: Arc::clone(&captured),
        })
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/index/al/ph/alpha"))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            "{}\n",
            json!({
                "name": "alpha",
                "vers": "1.2.3",
                "deps": [],
                "cksum": "0000000000000000000000000000000000000000000000000000000000000000",
                "features": { "extra": [] },
                "yanked": false,
            })
        )))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/index/be/ta/beta"))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!(
            "{}\n",
            json!({
                "name": "beta",
                "vers": "0.9.0",
                "deps": [],
                "cksum": "0000000000000000000000000000000000000000000000000000000000000000",
                "features": {},
                "yanked": false,
            })
        )))
        .mount(server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/api/v1/crates/new"))
        .respond_with(CapturePublish { captured })
        .expect(1)
        .mount(server)
        .await;
}

/// Build a workspace fixture covering workspace inheritance, badges, features,
/// README, `links`, `rust-version`, renamed deps, optional deps, dev/build
/// deps, and target-specific deps.
fn write_parity_workspace(root: &Path) {
    fs::write(
        root.join("Cargo.toml"),
        indoc! {r#"
            [workspace]
            resolver = "3"
            members = ["crates/parity-demo"]

            [workspace.package]
            version = "0.3.0"
            edition = "2024"
            authors = ["Alice <alice@example.com>"]
            license = "MIT"
            repository = "https://github.com/acme/parity"
            rust-version = "1.100.0"
        "#},
    )
    .unwrap();

    let member = root.join("crates/parity-demo");
    fs::create_dir_all(member.join("src")).unwrap();
    fs::write(member.join("src/lib.rs"), "pub fn ping() -> u8 { 1 }\n").unwrap();
    fs::write(member.join("build.rs"), "fn main() {}\n").unwrap();
    fs::write(
        member.join("README.md"),
        // ast-grep-ignore: no-escaped-newline (TODO(`VER-171`))
        "# parity-demo\n\nFixture README.\n",
    )
    .unwrap();
    fs::write(
        member.join("Cargo.toml"),
        indoc! {r#"
            [package]
            name = "parity-demo"
            version.workspace = true
            edition.workspace = true
            authors.workspace = true
            license.workspace = true
            repository.workspace = true
            rust-version.workspace = true
            description = "Parity fixture crate"
            documentation = "https://docs.rs/parity-demo"
            homepage = "https://example.com/parity-demo"
            readme = "README.md"
            keywords = ["cli", "release"]
            categories = ["development-tools"]
            links = "parity-native"

            [badges.maintenance]
            status = "actively-developed"

            [features]
            default = ["extra"]
            extra = ["dep:alpha", "alpha?/extra"]

            [dependencies]
            alpha = { version = "1.2", optional = true, default-features = false, features = ["extra"], registry = "mock" }
            renamed = { package = "beta", version = "=0.9.0", registry = "mock" }

            [dev-dependencies]
            beta = { version = "0.9", registry = "mock" }

            [build-dependencies]
            alpha = { version = "1.2", registry = "mock" }

            [target.'cfg(unix)'.dependencies]
            beta = { version = "0.9", registry = "mock" }
        "#},
    )
    .unwrap();
}

/// Real pinned `cargo publish --no-verify` and
/// `verctl::registry::publish::read_new_crate` must produce identical
/// `NewCrate` JSON field-for-field on the same packaged `.crate` archive.
#[tokio::test]
async fn verctl_new_crate_matches_pinned_cargo_publish_field_for_field() {
    let dir = TempDir::new().unwrap();
    write_parity_workspace(dir.path());

    let server = MockServer::start().await;
    let uri = server.uri();
    let captured = Arc::new(Mutex::new(None));
    mount_mock_registry(&server, Arc::clone(&captured)).await;

    let cargo_home = TempDir::new().unwrap();
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let output = Command::new(&cargo)
        .current_dir(dir.path())
        .args([
            "publish",
            "--package",
            "parity-demo",
            "--registry",
            "mock",
            "--no-verify",
            "--allow-dirty",
        ])
        .env("CARGO_HOME", cargo_home.path())
        .env("CARGO_TARGET_DIR", dir.path().join("target"))
        .env(
            "CARGO_REGISTRIES_MOCK_INDEX",
            formatdoc!("sparse+{uri}/index/"),
        )
        .env("CARGO_REGISTRIES_MOCK_TOKEN", "parity-token")
        .env("CARGO_NET_OFFLINE", "false")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        // ast-grep-ignore: no-escaped-newline (TODO(`VER-171`))
        "cargo publish failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let raw_frame = captured
        .lock()
        .unwrap()
        .take()
        .expect("wiremock captured PUT /api/v1/crates/new");
    let (mut cargo_json, uploaded_tarball) = decode_publish_frame(&raw_frame);

    let tarball = dir.path().join("uploaded-parity-demo-0.3.0.crate");
    fs::write(&tarball, uploaded_tarball).unwrap();
    let metadata = read_new_crate(&tarball, "parity-demo", "0.3.0").unwrap();
    let mut verctl_json = metadata.to_json().unwrap();

    strip_same_registry(&mut verctl_json, "mock");
    normalize_deps(&mut cargo_json);
    normalize_deps(&mut verctl_json);
    assert_eq!(verctl_json, cargo_json);
}

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for (rel, content) in files {
        let full = root.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(full, content).unwrap();
    }
}

fn cargo_metadata_via_cli(manifest: &Path) -> WorkspaceMetadata {
    let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let output = Command::new(&cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
            "--manifest-path",
            &manifest.display().to_string(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    members::parse_workspace_metadata(&stdout).unwrap()
}

#[derive(Debug, PartialEq, Eq)]
struct NormalizedWorkspace {
    workspace_root: PathBuf,
    target_directory: PathBuf,
    packages: BTreeMap<String, NormalizedPackage>,
}

#[derive(Debug, PartialEq, Eq)]
struct NormalizedPackage {
    version: String,
    manifest_path: PathBuf,
    features: BTreeMap<String, Vec<String>>,
    targets: Vec<(String, Vec<String>)>,
}

fn normalize_workspace_metadata(meta: WorkspaceMetadata) -> NormalizedWorkspace {
    let packages = meta
        .packages
        .into_iter()
        .map(|pkg| {
            let mut targets: Vec<(String, Vec<String>)> = pkg
                .targets
                .into_iter()
                .filter(|target| {
                    target.kind.iter().any(|kind| {
                        matches!(
                            kind.as_str(),
                            "lib"
                                | "rlib"
                                | "dylib"
                                | "cdylib"
                                | "staticlib"
                                | "proc-macro"
                                | "bin"
                        )
                    })
                })
                .map(|target| (target.name, target.kind))
                .collect();
            targets.sort();
            (
                pkg.name,
                NormalizedPackage {
                    version: pkg.version,
                    manifest_path: pkg.manifest_path,
                    features: pkg.features,
                    targets,
                },
            )
        })
        .collect();
    NormalizedWorkspace {
        workspace_root: meta.workspace_root,
        target_directory: meta.target_directory,
        packages,
    }
}

#[test]
fn verctl_members_matches_pinned_cargo_metadata_on_fixture_and_self() {
    let self_manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("Cargo.toml");
    assert_eq!(
        normalize_workspace_metadata(members::workspace_metadata(&self_manifest).unwrap()),
        normalize_workspace_metadata(cargo_metadata_via_cli(&self_manifest))
    );

    let dir = TempDir::new().unwrap();
    write_files(
        dir.path(),
        &[
            (
                "Cargo.toml",
                indoc! {r#"
                    [workspace]
                    resolver = "3"
                    members = ["crates/*"]
                    exclude = ["crates/excluded"]

                    [workspace.package]
                    version = "0.2.3"
                    edition = "2024"

                    [workspace.dependencies]
                    core_alias = { package = "demo-core", path = "crates/core", version = "=0.2.3" }
                "#},
            ),
            (
                "crates/core/Cargo.toml",
                indoc! {r#"
                    [package]
                    name = "demo-core"
                    version.workspace = true
                    edition.workspace = true

                    [lib]
                    name = "demo_core_lib"

                    [features]
                    default = ["alpha"]
                    alpha = []
                    gated = ["dep:opt-hidden"]

                    [dependencies]
                    opt-visible = { version = "1", optional = true }
                    opt-hidden = { version = "1", optional = true }

                    [dev-dependencies]
                    demo-app = { path = "../app" }
                "#},
            ),
            ("crates/core/src/lib.rs", "pub fn core() {}\n"),
            (
                "crates/app/Cargo.toml",
                indoc! {r#"
                    [package]
                    name = "demo-app"
                    version.workspace = true
                    edition.workspace = true
                    publish = ["crates-io"]

                    [dependencies]
                    core_alias.workspace = true
                "#},
            ),
            ("crates/app/src/lib.rs", "pub fn app() {}\n"),
            ("crates/app/src/main.rs", "fn main() {}\n"),
            (
                "crates/macro/Cargo.toml",
                indoc! {r#"
                    [package]
                    name = "demo-macro"
                    version.workspace = true
                    edition.workspace = true

                    [lib]
                    proc-macro = true
                "#},
            ),
            ("crates/macro/src/lib.rs", ""),
            (
                "crates/tool/Cargo.toml",
                indoc! {r#"
                    [package]
                    name = "demo-tool"
                    version = "0.1.0"
                    edition.workspace = true
                    publish = false
                    autolib = false
                "#},
            ),
            ("crates/tool/src/lib.rs", ""),
            ("crates/tool/src/main.rs", "fn main() {}\n"),
            (
                "crates/newborn/Cargo.toml",
                indoc! {r#"
                    [package]
                    name = "demo-newborn"
                    version = "0.0.0"
                    edition.workspace = true
                "#},
            ),
            ("crates/newborn/src/lib.rs", ""),
            (
                "crates/excluded/Cargo.toml",
                indoc! {r#"
                    [package]
                    name = "demo-excluded"
                    version = "0.9.9"
                    edition = "2024"
                "#},
            ),
            ("crates/excluded/src/lib.rs", ""),
        ],
    );

    let root_manifest = dir.path().join("Cargo.toml");
    assert_eq!(
        normalize_workspace_metadata(members::workspace_metadata(&root_manifest).unwrap()),
        normalize_workspace_metadata(cargo_metadata_via_cli(&root_manifest))
    );
    assert_eq!(
        normalize_workspace_metadata(
            members::workspace_metadata(&dir.path().join("crates/app/Cargo.toml")).unwrap()
        ),
        normalize_workspace_metadata(cargo_metadata_via_cli(
            &dir.path().join("crates/app/Cargo.toml")
        ))
    );

    let ordered = members::members(&root_manifest).unwrap();
    let names: Vec<&str> = ordered.iter().map(|member| member.name.as_str()).collect();
    let core_pos = names.iter().position(|&name| name == "demo-core").unwrap();
    let app_pos = names.iter().position(|&name| name == "demo-app").unwrap();
    assert!(
        core_pos < app_pos,
        "core must publish before app: {names:?}"
    );
    assert!(
        names.contains(&"demo-newborn"),
        "explicit 0.0.0 member stays publishable: {names:?}"
    );
    assert!(!names.contains(&"demo-tool"));
    assert!(!names.contains(&"demo-excluded"));
    let app = ordered
        .iter()
        .find(|member| member.name == "demo-app")
        .unwrap();
    assert_eq!(app.workspace_deps, ["demo-core"]);
    assert_eq!(
        app.publish.as_deref(),
        Some(["crates-io".to_owned()].as_slice())
    );
}

#[test]
fn verctl_status_on_virtual_workspace_needs_no_cargo_on_path() {
    let dir = TempDir::new().unwrap();
    write_files(
        dir.path(),
        &[
            (
                ".ctl/ver.yaml",
                indoc! {"
                    packages:
                      - name: demo
                        path: Cargo.toml
                    assets:
                      linux-x64: {}
                "},
            ),
            (
                "Cargo.toml",
                indoc! {r#"
                    [workspace]
                    resolver = "3"
                    members = ["crates/*"]

                    [workspace.package]
                    version = "0.1.0"
                    edition = "2024"
                "#},
            ),
            (
                "crates/core/Cargo.toml",
                indoc! {r#"
                    [package]
                    name = "demo-core"
                    version.workspace = true
                    edition.workspace = true
                "#},
            ),
            ("crates/core/src/lib.rs", "pub fn f() {}\n"),
            (
                "crates/cli/Cargo.toml",
                indoc! {r#"
                    [package]
                    name = "demo"
                    version.workspace = true
                    edition.workspace = true

                    [dependencies]
                    demo-core = { path = "../core", version = "=0.1.0" }
                "#},
            ),
            ("crates/cli/src/main.rs", "fn main() {}\n"),
        ],
    );

    let poisoned_bin = TempDir::new().unwrap();
    let fake_cargo = poisoned_bin.path().join("cargo");
    fs::write(
        &fake_cargo,
        indoc! {"
            #!/bin/sh
            echo 'verctl status must not spawn cargo' >&2
            exit 99
        "},
    )
    .unwrap();
    fs::set_permissions(&fake_cargo, Permissions::from_mode(0o755)).unwrap();

    let output = common::verctl()
        .current_dir(dir.path())
        .env("PATH", poisoned_bin.path())
        .args(["status", "--format", "json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        // ast-grep-ignore: no-escaped-newline (TODO(`VER-171`))
        "verctl status failed without cargo:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["assets"]["matrix"]["include"][0]["id"], "linux-x64");
}
