use std::time::Duration;

use serde_json::{Value, json};
use verctl_test_support::SnapshotScope;

use super::{
    NPM_OPENAPI_BASE_URL, NpmOpenApiBundle, fetch_and_verify, fetch_and_verify_resilient, verify,
};

fn sample_oidc() -> Value {
    json!({
        "paths": {
            "/-/npm/v1/oidc/token/exchange/package/{package_name}": {
                "post": {
                    "responses": {
                        "201": {
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "type": "object",
                                        "properties": {
                                            "token_type": { "type": "string" },
                                            "token": { "type": "string" },
                                            "created": { "type": "string" },
                                            "expires": { "type": "string" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    })
}

fn sample_publish() -> Value {
    json!({
        "paths": {
            "/{escapedPackageName}": {
                "put": {
                    "requestBody": {
                        "content": {
                            "application/json": {
                                "schema": {
                                    "type": "object",
                                    "properties": {
                                        "_id": { "type": "string" },
                                        "name": { "type": "string" },
                                        "dist-tags": { "type": "object" },
                                        "versions": { "type": "object" },
                                        "access": { "type": "string" },
                                        "_attachments": { "type": "object" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    })
}

fn sample_trust() -> Value {
    json!({
        "components": {
            "schemas": {
                "OidcConfigs": { "type": "array" }
            }
        },
        "paths": {
            "/-/package/{package}/trust": {
                "get": {
                    "parameters": [{ "name": "npm-otp", "in": "header" }],
                    "responses": {
                        "200": {
                            "content": {
                                "application/json": {
                                    "schema": { "$ref": "#/components/schemas/OidcConfigs" }
                                }
                            }
                        },
                        "401": { "description": "OTP challenge" }
                    }
                },
                "post": {
                    "parameters": [{ "name": "npm-otp", "in": "header" }],
                    "responses": {
                        "201": { "description": "Created" },
                        "401": { "description": "OTP challenge" }
                    }
                }
            }
        }
    })
}

fn sample_version_status() -> Value {
    json!({
        "components": {
            "schemas": {
                "PackageVersionStatus": {
                    "type": "object",
                    "properties": {
                        "packageName": { "type": "string" },
                        "version": { "type": "string" },
                        "status": {
                            "type": "string",
                            "enum": ["published", "validating", "staged", "blocked", "deleted"]
                        }
                    }
                }
            }
        },
        "paths": {
            "/-/package/{package-name}/version/{version}/status": {
                "get": {
                    "responses": {
                        "200": {
                            "content": {
                                "application/json": {
                                    "schema": { "$ref": "#/components/schemas/PackageVersionStatus" }
                                }
                            }
                        }
                    }
                }
            }
        }
    })
}

fn sample_bundle() -> NpmOpenApiBundle {
    NpmOpenApiBundle {
        oidc: sample_oidc(),
        publish: sample_publish(),
        trust: sample_trust(),
        version_status: sample_version_status(),
    }
}

#[test]
fn valid_npm_openapi_bundle_passes() {
    verify(&sample_bundle()).unwrap();
}

#[test]
fn missing_oidc_token_and_trust_header_report_drift() {
    let mut bundle = sample_bundle();
    bundle.oidc["paths"]["/-/npm/v1/oidc/token/exchange/package/{package_name}"]["post"]
        ["responses"]["201"]["content"]["application/json"]["schema"]["properties"]
        .as_object_mut()
        .unwrap()
        .remove("token");
    bundle.trust["paths"]["/-/package/{package}/trust"]["post"]["parameters"] = json!([]);
    let message = format!("{:#}", verify(&bundle).unwrap_err());
    insta::assert_snapshot!(message, @"
    npm OpenAPI contract drift detected:
    - POST /-/npm/v1/oidc/token/exchange/package/{package_name} 201 schema missing `token`
    - POST /-/package/{package}/trust missing header parameter `npm-otp`
    ");
}

#[test]
fn empty_bundle_reports_every_missing_endpoint() {
    let empty = NpmOpenApiBundle {
        oidc: json!({}),
        publish: json!({}),
        trust: json!({}),
        version_status: json!({}),
    };
    let message = format!("{:#}", verify(&empty).unwrap_err());
    insta::assert_snapshot!(message, @"
    npm OpenAPI contract drift detected:
    - missing POST /-/npm/v1/oidc/token/exchange/package/{package_name}
    - missing PUT /{escapedPackageName}
    - missing GET /-/package/{package}/trust
    - missing POST /-/package/{package}/trust
    - missing GET /-/package/{package-name}/version/{version}/status
    ");
}

#[tokio::test]
async fn fetch_and_verify_reads_all_four_yaml_specs_over_http() {
    use tokio::task::spawn_blocking;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    let server = MockServer::start().await;
    let bundle = sample_bundle();
    for (file, doc) in [
        ("/oidc.yaml", bundle.oidc),
        ("/publish.yaml", bundle.publish),
        ("/trust.yaml", bundle.trust),
        ("/package-version-status.yaml", bundle.version_status),
    ] {
        Mock::given(method("GET"))
            .and(path(file))
            .respond_with(ResponseTemplate::new(200).set_body_json(doc))
            .mount(&server)
            .await;
    }
    let uri = server.uri();
    let uri_resilient = uri.clone();
    spawn_blocking(move || {
        fetch_and_verify(&uri)?;
        fetch_and_verify_resilient(&uri_resilient, 2, Duration::ZERO)
    })
    .await
    .expect("join")
    .expect("fetch_and_verify passes against mock specs");

    let fail_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/oidc.yaml"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&fail_server)
        .await;
    let bad_uri = fail_server.uri();
    let err = spawn_blocking(move || fetch_and_verify(&bad_uri))
        .await
        .expect("join")
        .expect_err("503 fails fetch_and_verify");
    SnapshotScope::new()
        .literal(&fail_server.uri(), "<server>")
        .omit_expression()
        .bind(|| {
            insta::assert_snapshot!(
                format!("{err:#}"),
                @"GET <server>/oidc.yaml: 503 Service Unavailable"
            );
        });

    let mut drifted = sample_bundle();
    drifted.trust["components"]["schemas"]["OidcConfigs"]["type"] = json!("object");
    drifted.version_status["components"]["schemas"]["PackageVersionStatus"]["properties"]["status"]
        ["enum"] = json!(["published"]);
    let drift_msg = format!("{:#}", verify(&drifted).unwrap_err());
    insta::assert_snapshot!(drift_msg, @"
    npm OpenAPI contract drift detected:
    - GET /-/package/{package}/trust 200 schema is not an array
    - GET /-/package/{package-name}/version/{version}/status 200 `status` enum missing `validating`
    - GET /-/package/{package-name}/version/{version}/status 200 `status` enum missing `staged`
    - GET /-/package/{package-name}/version/{version}/status 200 `status` enum missing `blocked`
    - GET /-/package/{package-name}/version/{version}/status 200 `status` enum missing `deleted`
    ");
}

#[test]
#[ignore = "hits live github.com npm/api-documentation OpenAPI 3.1 specs"]
fn live_npm_openapi_matches_contract() {
    use std::time::Duration;

    use super::fetch_and_verify_resilient;
    use crate::openapi::{ContractReport, ContractStatus};

    let result = fetch_and_verify_resilient(NPM_OPENAPI_BASE_URL, 3, Duration::from_secs(2));
    let report = ContractReport::from_result("npm", result);
    report
        .write_if_env_configured()
        .expect("write contract report");
    if let ContractStatus::Drift { detail } = report.status {
        panic!("npm OpenAPI contract drift: {detail}");
    }
}
