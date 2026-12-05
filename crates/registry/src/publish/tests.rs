use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use flate2::Compression;
use flate2::write::GzEncoder;
use indoc::indoc;
use serde_json::json;
use tokio::task::spawn_blocking;
use verctl_test_support::Suite;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{PublishOutcome, PublishWarnings, crates_io_publish, read_new_crate};

fn make_crate_tarball(dir: &Path, name: &str, version: &str, files: &[(&str, &str)]) -> PathBuf {
    let out = dir.join(format!("{name}-{version}.crate"));
    let file = File::create(&out).unwrap();
    let gz = GzEncoder::new(file, Compression::default());
    let mut builder = tar::Builder::new(gz);
    for (rel, body) in files {
        let mut header = tar::Header::new_gnu();
        let bytes = body.as_bytes();
        header.set_size(u64::try_from(bytes.len()).unwrap());
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, format!("{name}-{version}/{rel}"), bytes)
            .unwrap();
    }
    let gz = builder.into_inner().unwrap();
    gz.finish().unwrap();
    out
}

#[test]
fn read_new_crate_parses_metadata_readme_and_dependencies() {
    let suite = Suite::new("registry-publish");
    let dir = suite.scenario("read-new-crate");
    let manifest = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/publish/full-crate.toml"
    ));
    let tarball = make_crate_tarball(
        dir.path(),
        "demo",
        "0.2.0",
        &[("Cargo.toml", manifest), ("README.md", "# Demo\n")],
    );

    let metadata = read_new_crate(&tarball, "demo", "0.2.0").unwrap();
    let value = metadata.to_json().unwrap();
    assert_eq!(value["name"], "demo");
    assert_eq!(value["vers"], "0.2.0");
    assert_eq!(value["readme"], "# Demo\n");
    assert_eq!(value["readme_file"], "README.md");
    assert_eq!(value["rust_version"], "1.100.0");
    assert_eq!(
        value["badges"],
        json!({ "maintenance": { "status": "actively-developed" } })
    );
    let deps = value["deps"].as_array().unwrap();
    assert_eq!(deps.len(), 4);
    assert!(
        deps.iter()
            .any(|d| d["name"] == "anyhow" && d["version_req"] == "^1.0")
    );
    assert!(deps.iter().any(|d| {
        d["name"] == "real-dep"
            && d["explicit_name_in_toml"] == "alias"
            && d["version_req"] == "=0.9.0"
    }));
    assert!(deps.iter().any(|d| {
        d["name"] == "serde"
            && d["optional"] == true
            && d["default_features"] == false
            && d["features"] == json!(["derive"])
    }));
    assert!(
        deps.iter().any(|d| {
            d["name"] == "libc" && d["target"] == "cfg(unix)" && d["kind"] == "normal"
        })
    );
}

#[tokio::test]
async fn crates_io_publish_handles_200_warnings_and_429_retry_after_header() {
    let suite = Suite::new("registry-publish");
    let dir = suite.scenario("warnings-and-retry-after");
    let manifest = indoc! {r#"
        [package]
        name = "demo"
        version = "0.1.0"
        edition = "2024"
    "#};
    let tarball = make_crate_tarball(dir.path(), "demo", "0.1.0", &[("Cargo.toml", manifest)]);
    let metadata = read_new_crate(&tarball, "demo", "0.1.0").unwrap();

    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/crates/new"))
        .and(header("authorization", "t0ken"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "warnings": {
                "invalid_categories": ["bogus"],
                "invalid_badges": [],
                "other": ["notice"]
            }
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;

    let base = server.uri();
    let tb = tarball.clone();
    let ok = spawn_blocking(move || crates_io_publish(&base, "t0ken", &metadata, &tb))
        .await
        .expect("join blocking publish")
        .expect("crates_io_publish result");
    assert_eq!(
        ok,
        PublishOutcome::Published {
            warnings: PublishWarnings {
                invalid_categories: vec!["bogus".to_owned()],
                invalid_badges: Vec::new(),
                other: vec!["notice".to_owned()],
            }
        }
    );

    let metadata = read_new_crate(&tarball, "demo", "0.1.0").unwrap();
    Mock::given(method("PUT"))
        .and(path("/crates/new"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("Retry-After", "Wed, 02 Dec 2026 15:49:31 GMT")
                .set_body_json(json!({
                    "errors": [{ "detail": "Too many new crates." }]
                })),
        )
        .mount(&server)
        .await;

    let base = server.uri();
    let limited = spawn_blocking(move || crates_io_publish(&base, "t0ken", &metadata, &tarball))
        .await
        .expect("join blocking rate-limited publish")
        .expect("crates_io_publish rate-limited result");
    let PublishOutcome::RateLimited {
        retry_after,
        retry_at,
        detail,
    } = limited
    else {
        panic!("expected RateLimited, got {limited:?}");
    };
    assert_eq!(
        retry_after.as_deref(),
        Some("Wed, 02 Dec 2026 15:49:31 GMT")
    );
    assert_eq!(
        retry_at
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs()),
        Some(1_796_226_571)
    );
    assert_eq!(detail.as_deref(), Some("Too many new crates."));
}
