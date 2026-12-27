use std::time::Duration;

use rstest::rstest;
use serde_json::{Value, json};
use tokio::task::spawn_blocking;
use verctl_test_support::fixture;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{CRATES_IO_OPENAPI_URL, fetch_and_verify_resilient, verify};
use crate::openapi::{ContractReport, ContractStatus};

#[rstest::fixture]
fn sample_spec() -> Value {
    serde_json::from_str(&fixture!("crates_io_openapi_sample.json").text()).unwrap()
}

#[rstest]
fn valid_crates_io_openapi_passes(sample_spec: Value) {
    verify(&sample_spec).unwrap();
}

#[rstest]
fn missing_trustpub_data_fails_naming_path_and_field(mut sample_spec: Value) {
    sample_spec["components"]["schemas"]["Version"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("trustpub_data");
    let message = format!("{:#}", verify(&sample_spec).unwrap_err());
    insta::assert_snapshot!(message, @"
    crates.io OpenAPI contract drift detected:
    - GET /api/v1/crates/{name}/versions 200 `versions[]` missing `trustpub_data`
    ");
}

#[rstest]
fn missing_query_param_and_request_field_are_reported(mut sample_spec: Value) {
    sample_spec["paths"]["/api/v1/trusted_publishing/github_configs"]["get"]["parameters"] =
        json!([]);
    sample_spec["paths"]["/api/v1/trusted_publishing/github_configs"]["post"]["requestBody"]
        ["content"]["application/json"]["schema"]["properties"]["github_config"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("workflow_filename");
    let message = format!("{:#}", verify(&sample_spec).unwrap_err());
    insta::assert_snapshot!(message, @"
    crates.io OpenAPI contract drift detected:
    - GET /api/v1/trusted_publishing/github_configs missing query parameter `crate`
    - POST /api/v1/trusted_publishing/github_configs request body `github_config` missing `workflow_filename`
    ");
}

#[rstest]
fn missing_pagination_include_and_publish_fields_are_reported(mut sample_spec: Value) {
    sample_spec["paths"]["/api/v1/crates/{name}"]["get"]["parameters"] = json!([]);
    sample_spec["paths"]["/api/v1/crates/{name}/versions"]["get"]["parameters"] = json!([]);
    sample_spec["components"]["schemas"]["PaginationMeta"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("next_page");
    sample_spec["components"]["schemas"]["PublishWarnings"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("invalid_categories");
    let message = format!("{:#}", verify(&sample_spec).unwrap_err());
    insta::assert_snapshot!(message, @"
    crates.io OpenAPI contract drift detected:
    - GET /api/v1/crates/{name}/versions missing query parameter `per_page`
    - GET /api/v1/crates/{name}/versions missing query parameter `sort`
    - GET /api/v1/crates/{name}/versions 200 `meta` missing `next_page`
    - GET /api/v1/crates/{name} missing query parameter `include`
    - PUT /api/v1/crates/new 200 `warnings` missing `invalid_categories`
    - GET /api/v1/trusted_publishing/github_configs 200 `meta` missing `next_page`
    ");
}

#[rstest]
fn resolves_path_level_ref_parameters_and_guards_cyclic_refs(mut sample_spec: Value) {
    sample_spec["components"]["parameters"] = json!({
        "CrateParam": { "name": "crate", "in": "query" }
    });
    sample_spec["paths"]["/api/v1/trusted_publishing/github_configs"]["parameters"] = json!([
        { "$ref": "#/components/parameters/CrateParam" }
    ]);
    sample_spec["paths"]["/api/v1/trusted_publishing/github_configs"]["get"]["parameters"] =
        json!([]);
    verify(&sample_spec).unwrap();

    sample_spec["components"]["schemas"]["Version"] =
        json!({ "$ref": "#/components/schemas/Version" });
    let message = format!("{:#}", verify(&sample_spec).unwrap_err());
    insta::assert_snapshot!(message, @"
    crates.io OpenAPI contract drift detected:
    - GET /api/v1/crates/{name}/versions 200 missing `versions[]` schema
    ");
}

#[rstest]
#[tokio::test]
async fn fetch_and_verify_resilient_reads_mock_crates_io_spec(sample_spec: Value) {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/openapi.json"))
        .respond_with(ResponseTemplate::new(503))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/openapi.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(sample_spec))
        .mount(&server)
        .await;

    let url = format!("{}/api/openapi.json", server.uri());
    spawn_blocking(move || fetch_and_verify_resilient(&url, 2, Duration::ZERO))
        .await
        .expect("join")
        .expect("second attempt verifies crates.io OpenAPI spec");
}

#[test]
#[ignore = "contacts live https://crates.io/api/openapi.json; run in scheduled workflow"]
fn live_crates_io_openapi_matches_contract() {
    let result = fetch_and_verify_resilient(CRATES_IO_OPENAPI_URL, 3, Duration::from_secs(2));
    let report = ContractReport::from_result("crates-io", result);
    report
        .write_if_env_configured()
        .expect("write contract report");
    if let ContractStatus::Drift { detail } = report.status {
        panic!("crates.io OpenAPI contract drift: {detail}");
    }
}
