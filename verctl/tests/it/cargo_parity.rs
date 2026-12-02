//! Offline contract test proving `verctl::registry::publish::read_new_crate`
//! produces the exact `NewCrate` JSON payload that the workspace's pinned
//! `cargo publish` transmits to `PUT /api/v1/crates/new`.
//!
//! Whenever `mise.toml` bumps Rust/Cargo, this test runs offline in
//! `verify:test` and fails immediately if Cargo changes any field.

use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::{env, fs};

use indoc::{formatdoc, indoc};
use serde_json::{Value, json};
use tempfile::TempDir;
use verctl::registry::publish::read_new_crate;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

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

/// Decode `<u32 le json_len><utf-8 NewCrate JSON>` from Cargo's publish frame.
fn decode_new_crate_json(frame: &[u8]) -> Value {
    let len_bytes: [u8; 4] = frame[..4].try_into().unwrap();
    let json_len = usize::try_from(u32::from_le_bytes(len_bytes)).unwrap();
    serde_json::from_slice(&frame[4..4 + json_len]).unwrap()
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
        "cargo publish failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let raw_frame = captured
        .lock()
        .unwrap()
        .take()
        .expect("wiremock captured PUT /api/v1/crates/new");
    let mut cargo_json = decode_new_crate_json(&raw_frame);

    let packaged = Command::new(&cargo)
        .current_dir(dir.path())
        .args([
            "package",
            "--package",
            "parity-demo",
            "--no-verify",
            "--allow-dirty",
        ])
        .env("CARGO_HOME", cargo_home.path())
        .env("CARGO_TARGET_DIR", dir.path().join("target"))
        .env(
            "CARGO_REGISTRIES_MOCK_INDEX",
            formatdoc!("sparse+{uri}/index/"),
        )
        .env("CARGO_NET_OFFLINE", "false")
        .output()
        .unwrap();
    assert!(
        packaged.status.success(),
        "cargo package failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&packaged.stdout),
        String::from_utf8_lossy(&packaged.stderr)
    );

    let tarball = dir.path().join("target/package/parity-demo-0.3.0.crate");
    let metadata = read_new_crate(&tarball, "parity-demo", "0.3.0").unwrap();
    let mut verctl_json = metadata.to_json().unwrap();

    strip_same_registry(&mut verctl_json, "mock");
    normalize_deps(&mut cargo_json);
    normalize_deps(&mut verctl_json);
    assert_eq!(verctl_json, cargo_json);
}
