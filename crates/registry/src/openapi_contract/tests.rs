use serde_json::{Value, json};

use super::{CRATES_IO_OPENAPI_URL, fetch_and_verify, verify};

fn sample_spec() -> Value {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/crates_io_openapi_sample.json"
    )))
    .unwrap()
}

#[test]
fn valid_crates_io_openapi_passes() {
    verify(&sample_spec()).unwrap();
}

#[test]
fn missing_trustpub_data_fails_naming_path_and_field() {
    let mut spec = sample_spec();
    spec["components"]["schemas"]["Version"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("trustpub_data");
    let message = format!("{:#}", verify(&spec).unwrap_err());
    insta::assert_snapshot!(message, @"
    crates.io OpenAPI contract drift detected:
    - GET /api/v1/crates/{name}/versions 200 `versions[]` missing `trustpub_data`
    ");
}

#[test]
fn missing_query_param_and_request_field_are_reported() {
    let mut spec = sample_spec();
    spec["paths"]["/api/v1/trusted_publishing/github_configs"]["get"]["parameters"] = json!([]);
    spec["paths"]["/api/v1/trusted_publishing/github_configs"]["post"]["requestBody"]
        ["content"]["application/json"]["schema"]["properties"]["github_config"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("workflow_filename");
    let message = format!("{:#}", verify(&spec).unwrap_err());
    insta::assert_snapshot!(message, @"
    crates.io OpenAPI contract drift detected:
    - GET /api/v1/trusted_publishing/github_configs missing query parameter `crate`
    - POST /api/v1/trusted_publishing/github_configs request body `github_config` missing `workflow_filename`
    ");
}

#[test]
fn resolves_path_level_ref_parameters_and_guards_cyclic_refs() {
    let mut spec = sample_spec();
    spec["components"]["parameters"] = json!({
        "CrateParam": { "name": "crate", "in": "query" }
    });
    spec["paths"]["/api/v1/trusted_publishing/github_configs"]["parameters"] = json!([
        { "$ref": "#/components/parameters/CrateParam" }
    ]);
    spec["paths"]["/api/v1/trusted_publishing/github_configs"]["get"]["parameters"] = json!([]);
    verify(&spec).unwrap();

    spec["components"]["schemas"]["Version"] = json!({ "$ref": "#/components/schemas/Version" });
    assert!(verify(&spec).is_err());
}

#[test]
#[ignore = "contacts live https://crates.io/api/openapi.json; run in scheduled workflow"]
fn live_crates_io_openapi_matches_contract() {
    fetch_and_verify(CRATES_IO_OPENAPI_URL).unwrap();
}
