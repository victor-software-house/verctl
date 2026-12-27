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

use crate::openapi::{
    ParamLocation, PropertyCheck, endpoint, finish_contract, missing_parameters,
    missing_properties, op_request_schema, op_response_schema, operation, property,
};
use crate::{fetch_text, fetch_text_resilient};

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

fn check_oidc(spec: &Value, problems: &mut Vec<String>) {
    let path = "/-/npm/v1/oidc/token/exchange/package/{package_name}";
    let Some(op) = operation(spec, path, "post") else {
        problems.push(format!("missing POST {path}"));
        return;
    };
    let Some(schema) = op_response_schema(spec, op, "201") else {
        problems.push(format!("POST {path} missing 201 JSON schema"));
        return;
    };
    problems.extend(
        missing_properties(
            spec,
            schema,
            &["token", "token_type", "created", "expires"],
            PropertyCheck::KeyPresent,
        )
        .map(|field| format!("POST {path} 201 schema missing `{field}`")),
    );
}

fn check_publish(spec: &Value, problems: &mut Vec<String>) {
    let path = "/{escapedPackageName}";
    let Some(op) = operation(spec, path, "put") else {
        problems.push(format!("missing PUT {path}"));
        return;
    };
    let Some(schema) = op_request_schema(spec, op) else {
        problems.push(format!("PUT {path} missing JSON request body schema"));
        return;
    };
    // Note: npm's publish.yaml places `dist` at root whereas the live registry
    // (and pnpm 12 / libnpmpublish) requires `dist` under `versions[version]`.
    problems.extend(
        missing_properties(
            spec,
            schema,
            &[
                "_id",
                "name",
                "dist-tags",
                "versions",
                "access",
                "_attachments",
            ],
            PropertyCheck::KeyPresent,
        )
        .map(|field| format!("PUT {path} request body missing `{field}`")),
    );
}

fn check_trust(spec: &Value, problems: &mut Vec<String>) {
    let path = "/-/package/{package}/trust";
    let path_node = endpoint(spec, path);
    for (method, label) in [("get", "GET"), ("post", "POST")] {
        let Some(op) = path_node.and_then(|node| node.get(method)) else {
            problems.push(format!("missing {label} {path}"));
            continue;
        };
        problems.extend(
            missing_parameters(
                spec,
                path_node,
                Some(op),
                ParamLocation::Header,
                &["npm-otp"],
            )
            .map(|param| format!("{label} {path} missing header parameter `{param}`")),
        );
        if op.get("responses").and_then(|r| r.get("401")).is_none() {
            problems.push(format!("{label} {path} missing 401 OTP/auth response"));
        }
    }
    if let Some(get_op) = path_node.and_then(|node| node.get("get"))
        && let Some(schema) = op_response_schema(spec, get_op, "200")
        && schema.get("type").and_then(Value::as_str) != Some("array")
    {
        problems.push(format!("GET {path} 200 schema is not an array"));
    }
}

fn check_version_status(spec: &Value, problems: &mut Vec<String>) {
    let path = "/-/package/{package-name}/version/{version}/status";
    let Some(op) = operation(spec, path, "get") else {
        problems.push(format!("missing GET {path}"));
        return;
    };
    let Some(schema) = op_response_schema(spec, op, "200") else {
        problems.push(format!("GET {path} missing 200 JSON schema"));
        return;
    };
    problems.extend(
        missing_properties(
            spec,
            schema,
            &["packageName", "version", "status"],
            PropertyCheck::KeyPresent,
        )
        .map(|field| format!("GET {path} 200 schema missing `{field}`")),
    );
    let Some(values) = property(spec, schema, "status")
        .and_then(|s| s.get("enum"))
        .and_then(Value::as_array)
    else {
        problems.push(format!("GET {path} 200 `status` missing enum values"));
        return;
    };
    problems.extend(
        ["published", "validating", "staged", "blocked", "deleted"]
            .into_iter()
            .filter(|&expected| !values.iter().any(|item| item.as_str() == Some(expected)))
            .map(|expected| format!("GET {path} 200 `status` enum missing `{expected}`")),
    );
}

#[cfg(test)]
mod tests;
