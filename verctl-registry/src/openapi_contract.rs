//! Automated contract verifier for the crates.io OpenAPI 3.1 schema
//! (`https://crates.io/api/openapi.json`).
//!
//! Validates every REST path, query parameter, request body field, and
//! response property that `verctl-registry` relies on (`owners`, `versions`,
//! `trusted_publishing/github_configs` list and create, and
//! `ApiErrorResponse`). Offline unit tests prove the verifier in PR CI; a
//! scheduled and manually dispatched workflow runs [`fetch_and_verify`]
//! against the live crates.io schema.

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{block, client};

/// Official live crates.io OpenAPI 3.1 endpoint.
pub const CRATES_IO_OPENAPI_URL: &str = "https://crates.io/api/openapi.json";

/// Fetch `url` with `verctl`'s `User-Agent` and verify every REST expectation
/// `verctl-registry` depends on.
///
/// # Errors
///
/// Returns an error when the HTTP request fails, returns a non-success status,
/// contains invalid JSON, or violates any contract expectation.
pub fn fetch_and_verify(url: &str) -> Result<()> {
    let text = block(async move {
        let response = client()?
            .get(url)
            .send()
            .await
            .with_context(|| format!("GET {url}"))?;
        let status = response.status();
        if !status.is_success() {
            bail!("GET {url}: {status}");
        }
        response
            .text()
            .await
            .with_context(|| format!("read body from {url}"))
    })?;
    let spec: Value =
        serde_json::from_str(&text).with_context(|| format!("parse OpenAPI JSON from {url}"))?;
    verify(&spec)
}

/// Verify that `spec` (a crates.io OpenAPI 3.1 document) exposes every path,
/// query parameter, request field, and response field `verctl-registry` uses.
///
/// # Errors
///
/// Returns an error listing every missing path, parameter, or property.
pub fn verify(spec: &Value) -> Result<()> {
    let mut problems = Vec::new();
    check_owners(spec, &mut problems);
    check_versions(spec, &mut problems);
    check_trusted_publishing_list(spec, &mut problems);
    check_trusted_publishing_create(spec, &mut problems);
    check_api_error_response(spec, &mut problems);
    if !problems.is_empty() {
        bail!(
            "crates.io OpenAPI contract drift detected:\n- {}",
            problems.join("\n- ")
        );
    }
    Ok(())
}

fn resolve<'a>(spec: &'a Value, node: &'a Value) -> Option<&'a Value> {
    if let Some(reference) = node.get("$ref").and_then(Value::as_str) {
        let name = reference.strip_prefix("#/components/schemas/")?;
        let target = spec.get("components")?.get("schemas")?.get(name)?;
        return resolve(spec, target);
    }
    Some(node)
}

fn response_schema<'a>(
    spec: &'a Value,
    path: &str,
    method: &str,
    status: &str,
) -> Option<&'a Value> {
    let node = spec
        .get("paths")?
        .get(path)?
        .get(method)?
        .get("responses")?
        .get(status)?
        .get("content")?
        .get("application/json")?
        .get("schema")?;
    resolve(spec, node)
}

fn request_schema<'a>(spec: &'a Value, path: &str, method: &str) -> Option<&'a Value> {
    let node = spec
        .get("paths")?
        .get(path)?
        .get(method)?
        .get("requestBody")?
        .get("content")?
        .get("application/json")?
        .get("schema")?;
    resolve(spec, node)
}

fn property<'a>(spec: &'a Value, schema: &'a Value, name: &str) -> Option<&'a Value> {
    let resolved = resolve(spec, schema)?;
    let prop = resolved.get("properties")?.get(name)?;
    resolve(spec, prop)
}

fn array_items<'a>(spec: &'a Value, schema: &'a Value) -> Option<&'a Value> {
    let items = resolve(spec, schema)?.get("items")?;
    resolve(spec, items)
}

fn check_owners(spec: &Value, problems: &mut Vec<String>) {
    let path = "/api/v1/crates/{name}/owners";
    let Some(schema) = response_schema(spec, path, "get", "200") else {
        problems.push(format!("missing GET {path} 200 JSON schema"));
        return;
    };
    let Some(items) = property(spec, schema, "users").and_then(|u| array_items(spec, u)) else {
        problems.push(format!("GET {path} 200 missing `users[]` schema"));
        return;
    };
    let has_user_variant = items
        .get("oneOf")
        .and_then(Value::as_array)
        .is_some_and(|variants| {
            variants.iter().any(|variant| {
                property(spec, variant, "login").is_some()
                    && property(spec, variant, "kind")
                        .and_then(|kind| kind.get("enum"))
                        .and_then(Value::as_array)
                        .is_some_and(|values| values.iter().any(|v| v.as_str() == Some("user")))
            })
        })
        || (property(spec, items, "login").is_some() && property(spec, items, "kind").is_some());
    if !has_user_variant {
        problems.push(format!(
            "GET {path} 200 `users[]` missing user owner fields `login` and `kind`"
        ));
    }
}

fn check_versions(spec: &Value, problems: &mut Vec<String>) {
    let path = "/api/v1/crates/{name}/versions";
    let Some(schema) = response_schema(spec, path, "get", "200") else {
        problems.push(format!("missing GET {path} 200 JSON schema"));
        return;
    };
    let Some(items) = property(spec, schema, "versions").and_then(|v| array_items(spec, v)) else {
        problems.push(format!("GET {path} 200 missing `versions[]` schema"));
        return;
    };
    for field in ["num", "trustpub_data"] {
        if property(spec, items, field).is_none() {
            problems.push(format!("GET {path} 200 `versions[]` missing `{field}`"));
        }
    }
}

fn check_trusted_publishing_list(spec: &Value, problems: &mut Vec<String>) {
    let path = "/api/v1/trusted_publishing/github_configs";
    let has_crate_param = spec
        .get("paths")
        .and_then(|p| p.get(path))
        .and_then(|p| p.get("get"))
        .and_then(|g| g.get("parameters"))
        .and_then(Value::as_array)
        .is_some_and(|params| {
            params.iter().any(|param| {
                param.get("name").and_then(Value::as_str) == Some("crate")
                    && param.get("in").and_then(Value::as_str) == Some("query")
            })
        });
    if !has_crate_param {
        problems.push(format!("GET {path} missing query parameter `crate`"));
    }
    let Some(schema) = response_schema(spec, path, "get", "200") else {
        problems.push(format!("missing GET {path} 200 JSON schema"));
        return;
    };
    let Some(items) = property(spec, schema, "github_configs").and_then(|c| array_items(spec, c))
    else {
        problems.push(format!("GET {path} 200 missing `github_configs[]` schema"));
        return;
    };
    for field in [
        "id",
        "repository_owner",
        "repository_name",
        "workflow_filename",
        "environment",
    ] {
        if property(spec, items, field).is_none() {
            problems.push(format!(
                "GET {path} 200 `github_configs[]` missing `{field}`"
            ));
        }
    }
}

fn check_trusted_publishing_create(spec: &Value, problems: &mut Vec<String>) {
    let path = "/api/v1/trusted_publishing/github_configs";
    let Some(schema) = request_schema(spec, path, "post") else {
        problems.push(format!("missing POST {path} JSON request body schema"));
        return;
    };
    let Some(config) = property(spec, schema, "github_config") else {
        problems.push(format!("POST {path} request body missing `github_config`"));
        return;
    };
    for field in [
        "crate",
        "repository_owner",
        "repository_name",
        "workflow_filename",
        "environment",
    ] {
        if property(spec, config, field).is_none() {
            problems.push(format!(
                "POST {path} request body `github_config` missing `{field}`"
            ));
        }
    }
}

fn check_api_error_response(spec: &Value, problems: &mut Vec<String>) {
    let Some(schema) = spec
        .get("components")
        .and_then(|c| c.get("schemas"))
        .and_then(|s| s.get("ApiErrorResponse"))
    else {
        problems.push("missing `components.schemas.ApiErrorResponse`".to_owned());
        return;
    };
    let has_detail = property(spec, schema, "errors")
        .and_then(|errors| array_items(spec, errors))
        .and_then(|item| property(spec, item, "detail"))
        .is_some();
    if !has_detail {
        problems.push("`ApiErrorResponse` missing `errors[].detail`".to_owned());
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "unit tests unwrap fixture JSON values")]
mod tests {
    use serde_json::{Value, json};

    use super::{CRATES_IO_OPENAPI_URL, fetch_and_verify, verify};

    fn sample_spec() -> Value {
        json!({
            "paths": {
                "/api/v1/crates/{name}/owners": {
                    "get": {
                        "responses": {
                            "200": {
                                "content": {
                                    "application/json": {
                                        "schema": {
                                            "properties": {
                                                "users": {
                                                    "type": "array",
                                                    "items": { "$ref": "#/components/schemas/Owner" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
                "/api/v1/crates/{name}/versions": {
                    "get": {
                        "responses": {
                            "200": {
                                "content": {
                                    "application/json": {
                                        "schema": {
                                            "properties": {
                                                "versions": {
                                                    "type": "array",
                                                    "items": { "$ref": "#/components/schemas/Version" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                },
                "/api/v1/trusted_publishing/github_configs": {
                    "get": {
                        "parameters": [
                            { "name": "crate", "in": "query" }
                        ],
                        "responses": {
                            "200": {
                                "content": {
                                    "application/json": {
                                        "schema": {
                                            "properties": {
                                                "github_configs": {
                                                    "type": "array",
                                                    "items": { "$ref": "#/components/schemas/GitHubConfig" }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    },
                    "post": {
                        "requestBody": {
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "properties": {
                                            "github_config": {
                                                "properties": {
                                                    "crate": { "type": "string" },
                                                    "repository_owner": { "type": "string" },
                                                    "repository_name": { "type": "string" },
                                                    "workflow_filename": { "type": "string" },
                                                    "environment": { "type": ["string", "null"] }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            },
            "components": {
                "schemas": {
                    "Owner": {
                        "oneOf": [
                            {
                                "properties": {
                                    "login": { "type": "string" },
                                    "kind": { "type": "string", "enum": ["user"] }
                                }
                            }
                        ]
                    },
                    "Version": {
                        "properties": {
                            "num": { "type": "string" },
                            "trustpub_data": { "type": ["object", "null"] }
                        }
                    },
                    "GitHubConfig": {
                        "properties": {
                            "id": { "type": "integer" },
                            "repository_owner": { "type": "string" },
                            "repository_name": { "type": "string" },
                            "workflow_filename": { "type": "string" },
                            "environment": { "type": ["string", "null"] }
                        }
                    },
                    "ApiErrorResponse": {
                        "properties": {
                            "errors": {
                                "type": "array",
                                "items": {
                                    "properties": {
                                        "detail": { "type": "string" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        })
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
        assert!(
            message.contains("/api/v1/crates/{name}/versions") && message.contains("trustpub_data"),
            "{message}"
        );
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
        assert!(message.contains("query parameter `crate`"), "{message}");
        assert!(message.contains("workflow_filename"), "{message}");
    }

    #[test]
    #[ignore = "contacts live https://crates.io/api/openapi.json; run in scheduled workflow"]
    fn live_crates_io_openapi_matches_contract() {
        fetch_and_verify(CRATES_IO_OPENAPI_URL).unwrap();
    }
}
