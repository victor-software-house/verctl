//! End-to-end integration tests exercising real `bun`, `pnpm`, `npm`, and
//! `yarn` packers against a local wiremock `CouchDB` registry.

use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::task::spawn_blocking;
use verctl_core::publisher_spec::NpmPacker;
use verctl_registry::npm::{NpmPublishOutcome, npm_publish, pack_publish_document_with};
use verctl_test_support::{Root, Suite, fixtures, suite};
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn seed_package<'suite>(suite: &'suite Suite, label: &str, packer: NpmPacker) -> Root<'suite> {
    let fx = fixtures!("npm_packer_e2e");
    suite
        .seed(label, fx.dir("base"))
        .maybe_overlay(matches!(packer, NpmPacker::Yarn).then(|| fx.dir("yarn")))
}

#[test]
fn e2e_fixture_seeds_manifest_readme_and_yarn_config() {
    let suite = suite!();
    let yarn_dir = seed_package(&suite, "yarn", NpmPacker::Yarn);
    let parsed: Value = serde_json::from_str(&yarn_dir.read("package.json")).expect("json");
    let expected_readme = fixtures!("npm_packer_e2e").read("base/README.md");
    assert_eq!(parsed["name"], "@verctl-e2e/demo");
    assert_eq!(parsed["version"], "1.2.3");
    assert_eq!(yarn_dir.read("README.md"), expected_readme);
    assert!(yarn_dir.exists(".yarnrc.yml"));
}

#[tokio::test]
#[ignore = "requires MISE_ENV=e2e with pinned bun, pnpm, npm, and yarn on PATH"]
async fn real_packers_pack_and_publish_to_mock_registry() {
    let suite = suite!();
    let expected_readme = fixtures!("npm_packer_e2e").read("base/README.md");
    let server = MockServer::start().await;
    let uri = server.uri();
    let captured: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&captured);

    Mock::given(method("PUT"))
        .and(path("/@verctl-e2e%2fdemo"))
        .and(header("authorization", "Bearer e2e-token"))
        .and(header("npm-command", "publish"))
        .respond_with(move |req: &Request| {
            let body: Value = serde_json::from_slice(&req.body).expect("valid publish JSON");
            sink.lock().expect("lock").push(body);
            ResponseTemplate::new(201).set_body_json(json!({ "ok": true }))
        })
        .mount(&server)
        .await;

    for (label, packer) in [
        ("bun", NpmPacker::Bun),
        ("pnpm", NpmPacker::Pnpm),
        ("npm", NpmPacker::Npm),
        ("yarn", NpmPacker::Yarn),
    ] {
        let dir = seed_package(&suite, label, packer);
        let manifest_path = dir.join("package.json");
        let req_uri = uri.clone();
        let outcome = spawn_blocking(move || {
            let packed = pack_publish_document_with(
                packer,
                &manifest_path,
                "@verctl-e2e/demo",
                "1.2.3",
                "public",
                &req_uri,
                "latest",
            )?;
            npm_publish(&req_uri, "e2e-token", &packed, None)
        })
        .await
        .expect("join")
        .unwrap_or_else(|err| panic!("{label} real packer E2E failed: {err:#}"));
        assert_eq!(outcome, NpmPublishOutcome::Published, "{label} publish");
    }

    let docs = captured.lock().expect("lock");
    assert_eq!(docs.len(), 4, "all four packers uploaded a document");
    for doc in docs.iter() {
        assert_eq!(doc["name"], "@verctl-e2e/demo");
        assert_eq!(doc["access"], "public");
        assert_eq!(doc["readme"], expected_readme);
        assert_eq!(doc["versions"]["1.2.3"]["readmeFilename"], "README.md");
        let dist = &doc["versions"]["1.2.3"]["dist"];
        assert!(
            dist["integrity"]
                .as_str()
                .is_some_and(|val| val.starts_with("sha512-")),
            "missing sha512 integrity: {dist}"
        );
        assert_eq!(
            dist["shasum"].as_str().map(str::len),
            Some(40),
            "missing 40-char sha1 shasum: {dist}"
        );
        assert!(
            doc["_attachments"]["@verctl-e2e/demo-1.2.3.tgz"]["data"]
                .as_str()
                .is_some_and(|data| !data.is_empty()),
            "missing base64 tarball attachment"
        );
    }
}
