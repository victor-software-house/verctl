//! Automated contract verifier for npm's official `OpenAPI` 3.1 specifications
//! (`https://github.com/npm/api-documentation/tree/main/api/registry.npmjs.com`).
//!
//! Validates every npm REST path, required header, status code, request field,
//! and response property that [`crate::npm`] depends on (`oidc.yaml`,
//! `publish.yaml`, `trust.yaml`, and `package-version-status.yaml`).
//! Offline unit tests verify the contract checker in PR CI; a scheduled
//! workflow (`npm-contract.yml`) runs [`fetch_and_verify`] against live
//! upstream specs to detect drift early.

use std::time::Duration;

use anyhow::{Context, Result};
use ctl_core::input::Input;
use serde_json::Value;

use crate::{
    fetch_text, fetch_text_resilient,
    openapi::{OpenApiSpec, ParamLocation, PropertyCheck, finish_contract},
};

/// Base raw GitHub URL for npm's official `OpenAPI` 3.1 registry specs.
pub const NPM_OPENAPI_BASE_URL: &str =
    "https://raw.githubusercontent.com/npm/api-documentation/main/api/registry.npmjs.com";

/// Parsed bundle of the four official npm `OpenAPI` 3.1 YAML fragments that
/// cover [`crate::npm`].
#[derive(Debug, Clone)]
pub struct NpmOpenApiBundle {
    /// Parsed `oidc.yaml`.
    pub oidc: Value,
    /// Parsed `publish.yaml`.
    pub publish: Value,
    /// Parsed `trust.yaml`.
    pub trust: Value,
    /// Parsed `package-version-status.yaml`.
    pub version_status: Value,
}

/// Fetch the live official npm `OpenAPI` 3.1 YAML fragments from `base_url` and
/// verify every contract expectation [`crate::npm`] relies on.
///
/// # Errors
///
/// Returns an error when any HTTP fetch fails, YAML parsing fails, or upstream
/// `OpenAPI` schemas drift from our client expectations.
pub fn fetch_and_verify(base_url: &str) -> Result<()> {
    fetch_and_verify_with(base_url, fetch_text)
}

/// Outage-resilient [`fetch_and_verify`] with bounded retries on transport
/// errors and HTTP `408`/`429`/`5xx`, used by scheduled CI contract checks.
///
/// # Errors
///
/// Returns [`verctl_core::lookup::Unavailable`] on persistent upstream outages
/// and a plain error when upstream schemas drift.
pub fn fetch_and_verify_resilient(
    base_url: &str,
    max_attempts: usize,
    base_delay: Duration,
) -> Result<()> {
    fetch_and_verify_with(base_url, |url| {
        fetch_text_resilient(url, max_attempts, base_delay)
    })
}

fn fetch_and_verify_with<F>(base_url: &str, fetch: F) -> Result<()>
where
    F: Fn(&str) -> Result<String>,
{
    let base = base_url.trim_end_matches('/');
    let oidc = fetch_yaml(&format!("{base}/oidc.yaml"), "oidc.yaml", &fetch)?;
    let publish = fetch_yaml(&format!("{base}/publish.yaml"), "publish.yaml", &fetch)?;
    let trust = fetch_yaml(&format!("{base}/trust.yaml"), "trust.yaml", &fetch)?;
    let version_status = fetch_yaml(
        &format!("{base}/package-version-status.yaml"),
        "package-version-status.yaml",
        &fetch,
    )?;
    verify(&NpmOpenApiBundle {
        oidc,
        publish,
        trust,
        version_status,
    })
}

/// Verify all npm registry REST expectations against `bundle`.
///
/// # Errors
///
/// Returns an error listing every drifted path, parameter, status code, or
/// schema property.
pub fn verify(bundle: &NpmOpenApiBundle) -> Result<()> {
    let mut problems = Vec::new();
    check_oidc(&bundle.oidc, &mut problems);
    check_publish(&bundle.publish, &mut problems);
    check_trust(&bundle.trust, &mut problems);
    check_version_status(&bundle.version_status, &mut problems);
    finish_contract("npm", &problems)
}

fn fetch_yaml<F>(url: &str, label: &str, fetch: &F) -> Result<Value>
where
    F: Fn(&str) -> Result<String>,
{
    let text = fetch(url)?;
    Input::new(label, &text)
        .parse::<Value>()
        .with_context(|| format!("parse npm OpenAPI YAML from {url}"))
}

fn npm_spec(spec: &Value) -> OpenApiSpec<'_> {
    OpenApiSpec::builder(spec)
        .property_check(PropertyCheck::KeyPresent)
        .build()
}

fn check_oidc(spec: &Value, problems: &mut Vec<String>) {
    let api = npm_spec(spec);
    let path = "/-/npm/v1/oidc/token/exchange/package/{package_name}";
    let target = api.endpoint_op(path, "post");
    let schema = if target.is_present() {
        target
            .response_schema("201")
            .ok_or_else(|| format!("POST {path} missing 201 JSON schema"))
    } else {
        Err(format!("missing POST {path}"))
    };
    match schema {
        Err(problem) => problems.push(problem),
        Ok(schema) => problems.extend(
            api.missing_properties(schema, &["token", "token_type", "created", "expires"])
                .map(|field| format!("POST {path} 201 schema missing `{field}`")),
        ),
    }
}

// Note: npm's publish.yaml places `dist` at root whereas the live registry
// (and pnpm 12 / libnpmpublish) requires `dist` under `versions[version]`.
fn check_publish(spec: &Value, problems: &mut Vec<String>) {
    let api = npm_spec(spec);
    let path = "/{escapedPackageName}";
    let target = api.endpoint_op(path, "put");
    let schema = if target.is_present() {
        target
            .request_schema()
            .ok_or_else(|| format!("PUT {path} missing JSON request body schema"))
    } else {
        Err(format!("missing PUT {path}"))
    };
    match schema {
        Err(problem) => problems.push(problem),
        Ok(schema) => problems.extend(
            api.missing_properties(
                schema,
                &[
                    "_id",
                    "name",
                    "dist-tags",
                    "versions",
                    "access",
                    "_attachments",
                ],
            )
            .map(|field| format!("PUT {path} request body missing `{field}`")),
        ),
    }
}

fn check_trust(spec: &Value, problems: &mut Vec<String>) {
    let api = npm_spec(spec);
    let path = "/-/package/{package}/trust";
    let path_node = api.endpoint(path);
    for (method, label) in [("get", "GET"), ("post", "POST")] {
        let Some(target) = api.endpoint_op_from(path_node, method) else {
            problems.push(format!("missing {label} {path}"));
            continue;
        };
        problems.extend(
            target
                .missing_parameters(ParamLocation::Header, &["npm-otp"])
                .map(|param| format!("{label} {path} missing header parameter `{param}`")),
        );
        if !target.has_response("401") {
            problems.push(format!("{label} {path} missing 401 OTP/auth response"));
        }
    }
    if let Some(get_op) = api.endpoint_op_from(path_node, "get")
        && let Some(schema) = get_op.response_schema("200")
        && schema.get("type").and_then(Value::as_str) != Some("array")
    {
        problems.push(format!("GET {path} 200 schema is not an array"));
    }
}

fn check_version_status(spec: &Value, problems: &mut Vec<String>) {
    let api = npm_spec(spec);
    let path = "/-/package/{package-name}/version/{version}/status";
    let target = api.endpoint_op(path, "get");
    let schema = if target.is_present() {
        target
            .response_schema("200")
            .ok_or_else(|| format!("GET {path} missing 200 JSON schema"))
    } else {
        Err(format!("missing GET {path}"))
    };
    match schema {
        Err(problem) => problems.push(problem),
        Ok(schema) => {
            problems.extend(
                api.missing_properties(schema, &["packageName", "version", "status"])
                    .map(|field| format!("GET {path} 200 schema missing `{field}`")),
            );
            if let Some(values) = api
                .property(schema, "status")
                .and_then(|s| s.get("enum"))
                .and_then(Value::as_array)
            {
                problems.extend(
                    ["published", "validating", "staged", "blocked", "deleted"]
                        .into_iter()
                        .filter(|&expected| {
                            !values.iter().any(|entry| entry.as_str() == Some(expected))
                        })
                        .map(|expected| {
                            format!("GET {path} 200 `status` enum missing `{expected}`")
                        }),
                );
            } else {
                problems.push(format!("GET {path} 200 `status` missing enum values"));
            }
        }
    }
}

#[cfg(test)]
mod tests;
