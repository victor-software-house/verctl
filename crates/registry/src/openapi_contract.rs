//! Automated contract verifier for the crates.io `OpenAPI` 3.1 schema
//! (`https://crates.io/api/openapi.json`).
//!
//! Validates every REST path, query parameter, request body field, and
//! response property that `verctl-registry` relies on (`crates/{name}` GET and
//! PATCH, `owners`, `versions`, `crates/new` PUT,
//! `trusted_publishing/github_configs` list, create, and delete, and
//! `ApiErrorResponse`). Offline unit tests prove the verifier in PR CI; a
//! scheduled and manually dispatched workflow runs [`fetch_and_verify`]
//! against the live crates.io schema.

use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::Value;

use crate::openapi::{
    ParamLocation, PropertyCheck, array_element_schema, endpoint, finish_contract,
    missing_parameters, missing_properties, op_request_schema, op_response_schema, operation,
    property, request_schema, response_schema,
};
use crate::{fetch_text, fetch_text_resilient};

/// Official live crates.io `OpenAPI` 3.1 endpoint.
pub const CRATES_IO_OPENAPI_URL: &str = "https://crates.io/api/openapi.json";

/// Fetch `url` with `verctl`'s `User-Agent` and verify every REST expectation
/// `verctl-registry` depends on.
///
/// # Errors
///
/// Returns an error when the HTTP request fails, returns a non-success status,
/// contains invalid JSON, or violates any contract expectation.
pub fn fetch_and_verify(url: &str) -> Result<()> {
    let text = fetch_text(url)?;
    let spec: Value =
        serde_json::from_str(&text).with_context(|| format!("parse OpenAPI JSON from {url}"))?;
    verify(&spec)
}

/// Outage-resilient [`fetch_and_verify`] with bounded retries on transport
/// errors and HTTP `408`/`429`/`5xx`, used by scheduled CI contract checks.
///
/// # Errors
///
/// Returns [`verctl_core::lookup::Unavailable`] on persistent upstream outages
/// and a plain error when upstream schemas drift.
pub fn fetch_and_verify_resilient(
    url: &str,
    max_attempts: usize,
    base_delay: Duration,
) -> Result<()> {
    let text = fetch_text_resilient(url, max_attempts, base_delay)?;
    let spec: Value =
        serde_json::from_str(&text).with_context(|| format!("parse OpenAPI JSON from {url}"))?;
    verify(&spec)
}

/// Verify that `spec` (a crates.io `OpenAPI` 3.1 document) exposes every path,
/// query parameter, request field, and response field `verctl-registry` uses.
///
/// # Errors
///
/// Returns an error listing every missing path, parameter, or property.
pub fn verify(spec: &Value) -> Result<()> {
    let mut problems = Vec::new();
    check_owners(spec, &mut problems);
    check_versions(spec, &mut problems);
    check_crate_get(spec, &mut problems);
    check_crate_patch(spec, &mut problems);
    check_crate_publish(spec, &mut problems);
    check_trusted_publishing_list(spec, &mut problems);
    check_trusted_publishing_create(spec, &mut problems);
    check_trusted_publishing_delete(spec, &mut problems);
    check_api_error_response(spec, &mut problems);
    finish_contract("crates.io", &problems)
}

fn check_owners(spec: &Value, problems: &mut Vec<String>) {
    let path = "/api/v1/crates/{name}/owners";
    let Some(schema) = response_schema(spec, path, "get", "200") else {
        problems.push(format!("missing GET {path} 200 JSON schema"));
        return;
    };
    let Some(items) = property(spec, schema, "users").and_then(|u| array_element_schema(spec, u))
    else {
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

fn check_pagination_meta(spec: &Value, schema: &Value, path: &str, problems: &mut Vec<String>) {
    let Some(meta) = property(spec, schema, "meta") else {
        problems.push(format!("GET {path} 200 missing `meta` schema"));
        return;
    };
    problems.extend(
        missing_properties(
            spec,
            meta,
            &["next_page", "total"],
            PropertyCheck::ResolveRefs,
        )
        .map(|field| format!("GET {path} 200 `meta` missing `{field}`")),
    );
}

fn check_versions(spec: &Value, problems: &mut Vec<String>) {
    let path = "/api/v1/crates/{name}/versions";
    let path_node = endpoint(spec, path);
    let op = path_node.and_then(|node| node.get("get"));
    problems.extend(
        missing_parameters(
            spec,
            path_node,
            op,
            ParamLocation::Query,
            &["per_page", "sort"],
        )
        .map(|param| format!("GET {path} missing query parameter `{param}`")),
    );
    let Some(schema) = op.and_then(|op| op_response_schema(spec, op, "200")) else {
        problems.push(format!("missing GET {path} 200 JSON schema"));
        return;
    };
    if let Some(items) =
        property(spec, schema, "versions").and_then(|v| array_element_schema(spec, v))
    {
        problems.extend(
            missing_properties(
                spec,
                items,
                &["num", "trustpub_data"],
                PropertyCheck::ResolveRefs,
            )
            .map(|field| format!("GET {path} 200 `versions[]` missing `{field}`")),
        );
    } else {
        problems.push(format!("GET {path} 200 missing `versions[]` schema"));
    }
    check_pagination_meta(spec, schema, path, problems);
}

fn check_trusted_publishing_list(spec: &Value, problems: &mut Vec<String>) {
    let path = "/api/v1/trusted_publishing/github_configs";
    let path_node = endpoint(spec, path);
    let op = path_node.and_then(|node| node.get("get"));
    problems.extend(
        missing_parameters(spec, path_node, op, ParamLocation::Query, &["crate"])
            .map(|param| format!("GET {path} missing query parameter `{param}`")),
    );
    let Some(schema) = op.and_then(|op| op_response_schema(spec, op, "200")) else {
        problems.push(format!("missing GET {path} 200 JSON schema"));
        return;
    };
    if let Some(items) =
        property(spec, schema, "github_configs").and_then(|c| array_element_schema(spec, c))
    {
        problems.extend(
            missing_properties(
                spec,
                items,
                &[
                    "id",
                    "repository_owner",
                    "repository_name",
                    "workflow_filename",
                    "environment",
                ],
                PropertyCheck::ResolveRefs,
            )
            .map(|field| format!("GET {path} 200 `github_configs[]` missing `{field}`")),
        );
    } else {
        problems.push(format!("GET {path} 200 missing `github_configs[]` schema"));
    }
    check_pagination_meta(spec, schema, path, problems);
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
    problems.extend(
        missing_properties(
            spec,
            config,
            &[
                "crate",
                "repository_owner",
                "repository_name",
                "workflow_filename",
                "environment",
            ],
            PropertyCheck::ResolveRefs,
        )
        .map(|field| format!("POST {path} request body `github_config` missing `{field}`")),
    );
}

fn check_crate_get(spec: &Value, problems: &mut Vec<String>) {
    let path = "/api/v1/crates/{name}";
    let path_node = endpoint(spec, path);
    let op = path_node.and_then(|node| node.get("get"));
    problems.extend(
        missing_parameters(spec, path_node, op, ParamLocation::Query, &["include"])
            .map(|param| format!("GET {path} missing query parameter `{param}`")),
    );
    let Some(schema) = op.and_then(|op| op_response_schema(spec, op, "200")) else {
        problems.push(format!("missing GET {path} 200 JSON response schema"));
        return;
    };
    let has_trustpub = property(spec, schema, "crate")
        .and_then(|krate| property(spec, krate, "trustpub_only"))
        .is_some();
    if !has_trustpub {
        problems.push(format!("GET {path} 200 missing `crate.trustpub_only`"));
    }
}

fn check_crate_publish(spec: &Value, problems: &mut Vec<String>) {
    let path = "/api/v1/crates/new";
    let Some(schema) = response_schema(spec, path, "put", "200") else {
        problems.push(format!("missing PUT {path} 200 JSON response schema"));
        return;
    };
    if property(spec, schema, "crate").is_none() {
        problems.push(format!("PUT {path} 200 missing `crate`"));
    }
    let Some(warnings) = property(spec, schema, "warnings") else {
        problems.push(format!("PUT {path} 200 missing `warnings`"));
        return;
    };
    problems.extend(
        missing_properties(
            spec,
            warnings,
            &["invalid_categories", "invalid_badges", "other"],
            PropertyCheck::ResolveRefs,
        )
        .map(|field| format!("PUT {path} 200 `warnings` missing `{field}`")),
    );
}

fn check_crate_patch(spec: &Value, problems: &mut Vec<String>) {
    let path = "/api/v1/crates/{name}";
    let op = operation(spec, path, "patch");
    let has_req = op
        .and_then(|op| op_request_schema(spec, op))
        .and_then(|schema| property(spec, schema, "crate"))
        .and_then(|krate| property(spec, krate, "trustpub_only"))
        .is_some();
    if !has_req {
        problems.push(format!(
            "PATCH {path} request body missing `crate.trustpub_only`"
        ));
    }
    let has_resp = op
        .and_then(|op| op_response_schema(spec, op, "200"))
        .and_then(|schema| property(spec, schema, "crate"))
        .and_then(|krate| property(spec, krate, "trustpub_only"))
        .is_some();
    if !has_resp {
        problems.push(format!("PATCH {path} 200 missing `crate.trustpub_only`"));
    }
}

fn check_trusted_publishing_delete(spec: &Value, problems: &mut Vec<String>) {
    let path = "/api/v1/trusted_publishing/github_configs/{id}";
    let has_204 = operation(spec, path, "delete")
        .and_then(|op| op.get("responses"))
        .and_then(|r| r.get("204"))
        .is_some();
    if !has_204 {
        problems.push(format!("missing DELETE {path} 204 response"));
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
        .and_then(|errors| array_element_schema(spec, errors))
        .and_then(|item| property(spec, item, "detail"))
        .is_some();
    if !has_detail {
        problems.push("`ApiErrorResponse` missing `errors[].detail`".to_owned());
    }
}

#[cfg(test)]
mod tests;
