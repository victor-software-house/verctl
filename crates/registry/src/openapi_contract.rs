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

use crate::openapi::{OpenApiSpec, ParamLocation, finish_contract};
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
    let api = OpenApiSpec::builder().root(spec).build();
    let mut problems = Vec::new();
    check_owners(api, &mut problems);
    check_versions(api, &mut problems);
    check_crate_get(api, &mut problems);
    check_crate_patch(api, &mut problems);
    check_crate_publish(api, &mut problems);
    check_trusted_publishing_list(api, &mut problems);
    check_trusted_publishing_create(api, &mut problems);
    check_trusted_publishing_delete(api, &mut problems);
    check_api_error_response(api, &mut problems);
    finish_contract("crates.io", &problems)
}

fn check_owners(api: OpenApiSpec<'_>, problems: &mut Vec<String>) {
    let path = "/api/v1/crates/{name}/owners";
    let Some(schema) = api.endpoint_op(path, "get").response_schema("200") else {
        problems.push(format!("missing GET {path} 200 JSON schema"));
        return;
    };
    let Some(users) = api
        .property(schema, "users")
        .and_then(|u| api.array_element_schema(u))
    else {
        problems.push(format!("GET {path} 200 missing `users[]` schema"));
        return;
    };
    let has_user_variant = users
        .get("oneOf")
        .and_then(Value::as_array)
        .is_some_and(|variants| {
            variants.iter().any(|variant| {
                api.property(variant, "login").is_some()
                    && api
                        .property(variant, "kind")
                        .and_then(|kind| kind.get("enum"))
                        .and_then(Value::as_array)
                        .is_some_and(|values| values.iter().any(|v| v.as_str() == Some("user")))
            })
        })
        || (api.property(users, "login").is_some() && api.property(users, "kind").is_some());
    if !has_user_variant {
        problems.push(format!(
            "GET {path} 200 `users[]` missing user owner fields `login` and `kind`"
        ));
    }
}

fn check_pagination_meta(
    api: OpenApiSpec<'_>,
    schema: &Value,
    path: &str,
    problems: &mut Vec<String>,
) {
    let Some(meta) = api.property(schema, "meta") else {
        problems.push(format!("GET {path} 200 missing `meta` schema"));
        return;
    };
    problems.extend(
        api.missing_properties(meta, &["next_page", "total"])
            .map(|field| format!("GET {path} 200 `meta` missing `{field}`")),
    );
}

fn check_versions(api: OpenApiSpec<'_>, problems: &mut Vec<String>) {
    let path = "/api/v1/crates/{name}/versions";
    let target = api.endpoint_op(path, "get");
    problems.extend(
        target
            .missing_parameters(ParamLocation::Query, &["per_page", "sort"])
            .map(|param| format!("GET {path} missing query parameter `{param}`")),
    );
    let Some(schema) = target.response_schema("200") else {
        problems.push(format!("missing GET {path} 200 JSON schema"));
        return;
    };
    if let Some(versions) = api
        .property(schema, "versions")
        .and_then(|v| api.array_element_schema(v))
    {
        problems.extend(
            api.missing_properties(versions, &["num", "trustpub_data"])
                .map(|field| format!("GET {path} 200 `versions[]` missing `{field}`")),
        );
    } else {
        problems.push(format!("GET {path} 200 missing `versions[]` schema"));
    }
    check_pagination_meta(api, schema, path, problems);
}

fn check_trusted_publishing_list(api: OpenApiSpec<'_>, problems: &mut Vec<String>) {
    let path = "/api/v1/trusted_publishing/github_configs";
    let target = api.endpoint_op(path, "get");
    problems.extend(
        target
            .missing_parameters(ParamLocation::Query, &["crate"])
            .map(|param| format!("GET {path} missing query parameter `{param}`")),
    );
    let Some(schema) = target.response_schema("200") else {
        problems.push(format!("missing GET {path} 200 JSON schema"));
        return;
    };
    if let Some(configs) = api
        .property(schema, "github_configs")
        .and_then(|c| api.array_element_schema(c))
    {
        problems.extend(
            api.missing_properties(
                configs,
                &[
                    "id",
                    "repository_owner",
                    "repository_name",
                    "workflow_filename",
                    "environment",
                ],
            )
            .map(|field| format!("GET {path} 200 `github_configs[]` missing `{field}`")),
        );
    } else {
        problems.push(format!("GET {path} 200 missing `github_configs[]` schema"));
    }
    check_pagination_meta(api, schema, path, problems);
}

fn check_trusted_publishing_create(api: OpenApiSpec<'_>, problems: &mut Vec<String>) {
    let path = "/api/v1/trusted_publishing/github_configs";
    let Some(schema) = api.endpoint_op(path, "post").request_schema() else {
        problems.push(format!("missing POST {path} JSON request body schema"));
        return;
    };
    let Some(config) = api.property(schema, "github_config") else {
        problems.push(format!("POST {path} request body missing `github_config`"));
        return;
    };
    problems.extend(
        api.missing_properties(
            config,
            &[
                "crate",
                "repository_owner",
                "repository_name",
                "workflow_filename",
                "environment",
            ],
        )
        .map(|field| format!("POST {path} request body `github_config` missing `{field}`")),
    );
}

fn check_crate_get(api: OpenApiSpec<'_>, problems: &mut Vec<String>) {
    let path = "/api/v1/crates/{name}";
    let target = api.endpoint_op(path, "get");
    problems.extend(
        target
            .missing_parameters(ParamLocation::Query, &["include"])
            .map(|param| format!("GET {path} missing query parameter `{param}`")),
    );
    let Some(schema) = target.response_schema("200") else {
        problems.push(format!("missing GET {path} 200 JSON response schema"));
        return;
    };
    let has_trustpub = api
        .property(schema, "crate")
        .and_then(|krate| api.property(krate, "trustpub_only"))
        .is_some();
    if !has_trustpub {
        problems.push(format!("GET {path} 200 missing `crate.trustpub_only`"));
    }
}

fn check_crate_publish(api: OpenApiSpec<'_>, problems: &mut Vec<String>) {
    let path = "/api/v1/crates/new";
    let Some(schema) = api.endpoint_op(path, "put").response_schema("200") else {
        problems.push(format!("missing PUT {path} 200 JSON response schema"));
        return;
    };
    if api.property(schema, "crate").is_none() {
        problems.push(format!("PUT {path} 200 missing `crate`"));
    }
    let Some(warnings) = api.property(schema, "warnings") else {
        problems.push(format!("PUT {path} 200 missing `warnings`"));
        return;
    };
    problems.extend(
        api.missing_properties(warnings, &["invalid_categories", "invalid_badges", "other"])
            .map(|field| format!("PUT {path} 200 `warnings` missing `{field}`")),
    );
}

fn check_crate_patch(api: OpenApiSpec<'_>, problems: &mut Vec<String>) {
    let path = "/api/v1/crates/{name}";
    let target = api.endpoint_op(path, "patch");
    let has_req = target
        .request_schema()
        .and_then(|schema| api.property(schema, "crate"))
        .and_then(|krate| api.property(krate, "trustpub_only"))
        .is_some();
    if !has_req {
        problems.push(format!(
            "PATCH {path} request body missing `crate.trustpub_only`"
        ));
    }
    let has_resp = target
        .response_schema("200")
        .and_then(|schema| api.property(schema, "crate"))
        .and_then(|krate| api.property(krate, "trustpub_only"))
        .is_some();
    if !has_resp {
        problems.push(format!("PATCH {path} 200 missing `crate.trustpub_only`"));
    }
}

fn check_trusted_publishing_delete(api: OpenApiSpec<'_>, problems: &mut Vec<String>) {
    let path = "/api/v1/trusted_publishing/github_configs/{id}";
    if !api.endpoint_op(path, "delete").has_response("204") {
        problems.push(format!("missing DELETE {path} 204 response"));
    }
}

fn check_api_error_response(api: OpenApiSpec<'_>, problems: &mut Vec<String>) {
    let Some(schema) = api.component_schema("ApiErrorResponse") else {
        problems.push("missing `components.schemas.ApiErrorResponse`".to_owned());
        return;
    };
    let has_detail = api
        .property(schema, "errors")
        .and_then(|errors| api.array_element_schema(errors))
        .and_then(|entry| api.property(entry, "detail"))
        .is_some();
    if !has_detail {
        problems.push("`ApiErrorResponse` missing `errors[].detail`".to_owned());
    }
}

#[cfg(test)]
mod tests;
