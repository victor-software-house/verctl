use std::time::Duration;

use anyhow::anyhow;
use serde_json::{Value, json};
use tokio::task::spawn_blocking;
use verctl_core::lookup;
use verctl_test_support::{SnapshotScope, Suite};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{ContractReport, ContractStatus, OpenApiSpec, PropertyCheck};
use crate::fetch_text_resilient;

#[test]
fn contract_report_separates_clean_drift_and_outage() {
    let clean = ContractReport::from_result("npm", Ok(()));
    assert_eq!(clean.ecosystem, "npm");
    assert_eq!(clean.status, ContractStatus::Clean);

    let outage = ContractReport::from_result(
        "crates-io",
        Err(lookup::unavailable(anyhow!("GET https://crates.io: 503"))),
    );
    assert_eq!(
        outage.status,
        ContractStatus::Outage {
            detail: "GET https://crates.io: 503".to_owned(),
        }
    );

    let drift = ContractReport::from_result("npm", Err(anyhow!("missing POST /oidc")));
    assert_eq!(
        drift.status,
        ContractStatus::Drift {
            detail: "missing POST /oidc".to_owned(),
        }
    );

    let suite = Suite::new("openapi-contract-report");
    let dir = suite.scenario("write");
    let out = dir.path().join("nested/report.json");
    drift.write_json(&out).expect("write json report");
    let raw = dir.read("nested/report.json");
    let parsed: Value = serde_json::from_str(&raw).expect("valid json");
    assert_eq!(parsed["ecosystem"], "npm");
    assert_eq!(parsed["status"], "drift");
}

#[tokio::test]
async fn fetch_text_resilient_retries_transient_503_and_429_and_classifies_persistent_outage() {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("GET"))
        .and(path("/flaky"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/flaky"))
        .respond_with(ResponseTemplate::new(429))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/flaky"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok-spec"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/down"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/gone"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let req_uri = uri.clone();
    let (ok_body, outage_err, hard_err) = spawn_blocking(move || {
        let ok_body =
            fetch_text_resilient(&format!("{req_uri}/flaky"), 3, Duration::from_millis(1))
                .expect("third attempt succeeds");
        let outage_err = fetch_text_resilient(&format!("{req_uri}/down"), 2, Duration::ZERO)
            .expect_err("persistent 503 fails");
        let hard_err = fetch_text_resilient(&format!("{req_uri}/gone"), 3, Duration::ZERO)
            .expect_err("404 does not retry as outage");
        (ok_body, outage_err, hard_err)
    })
    .await
    .expect("join");

    assert_eq!(ok_body, "ok-spec");
    assert!(outage_err.is::<lookup::Unavailable>(), "{outage_err:#}");
    assert!(!hard_err.is::<lookup::Unavailable>(), "{hard_err:#}");

    SnapshotScope::new()
        .literal(&uri, "<server>")
        .omit_expression()
        .bind(|| {
            insta::assert_snapshot!(
                format!("{outage_err:#}"),
                @"GET <server>/down: 503 Service Unavailable"
            );
            insta::assert_snapshot!(
                format!("{hard_err:#}"),
                @"GET <server>/gone: 404 Not Found"
            );
        });
}

#[test]
fn missing_properties_respects_ref_resolution_policy() {
    let spec = json!({
        "components": {
            "schemas": {
                "OkField": { "type": "string" }
            }
        }
    });
    let schema = json!({
        "properties": {
            "local_ok": { "$ref": "#/components/schemas/OkField" },
            "local_broken": { "$ref": "#/components/schemas/Removed" },
            "external_ref": { "$ref": "./other.yaml#/Foo" }
        }
    });
    let expected = &["local_ok", "local_broken", "external_ref", "absent"];

    let strict_api = OpenApiSpec::builder().root(&spec).build();
    let strict: Vec<&str> = strict_api.missing_properties(&schema, expected).collect();
    assert_eq!(strict, vec!["local_broken", "external_ref", "absent"]);

    let key_only_api = OpenApiSpec::builder()
        .root(&spec)
        .property_check(PropertyCheck::KeyPresent)
        .build();
    let key_only: Vec<&str> = key_only_api.missing_properties(&schema, expected).collect();
    assert_eq!(key_only, vec!["absent"]);
}
