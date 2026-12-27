//! Shared `OpenAPI` 3.1 schema navigation and outage-resilient contract
//! reporting helpers used by both [`crate::openapi_contract`] (crates.io) and
//! [`crate::npm_contract`] (npm).

use std::fmt::Write as _;
use std::path::Path;
use std::{env, fs};

use anyhow::{Context as _, Result, bail};
use serde::Serialize;
use serde_json::Value;
use verctl_core::lookup;

/// Classified result of verifying a live upstream `OpenAPI` contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ContractStatus {
    /// Upstream `OpenAPI` schema matches every expectation.
    Clean,
    /// Upstream `OpenAPI` schema drifted from our client expectations.
    Drift {
        /// Human-readable list of drifted paths, headers, or schema fields.
        detail: String,
    },
    /// Upstream host or CDN suffered a transient outage across retries.
    Outage {
        /// Transport or HTTP status error detail.
        detail: String,
    },
}

/// Machine-readable report written for
/// `.github/workflows/registry-contracts.yml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ContractReport {
    /// Ecosystem identifier (`"crates-io"` or `"npm"`).
    pub ecosystem: String,
    /// Classified outcome (`clean`, `drift`, or `outage`).
    #[serde(flatten)]
    pub status: ContractStatus,
}

impl ContractReport {
    /// Classify a contract verification `Result` into a [`ContractReport`],
    /// separating transient [`lookup::Unavailable`] outages from real schema
    /// drift.
    #[must_use]
    pub fn from_result(ecosystem: impl Into<String>, result: Result<()>) -> Self {
        let status = match result {
            Ok(()) => ContractStatus::Clean,
            Err(err) if err.is::<lookup::Unavailable>() => ContractStatus::Outage {
                detail: format!("{err:#}"),
            },
            Err(err) => ContractStatus::Drift {
                detail: format!("{err:#}"),
            },
        };
        Self {
            ecosystem: ecosystem.into(),
            status,
        }
    }

    /// Serialize this report as pretty JSON and write it to `path`, creating
    /// missing parent directories first.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization, directory creation, or writing fails.
    pub fn write_json(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(self).context("serialize contract report")?;
        fs::write(path, json).with_context(|| format!("write {}", path.display()))
    }

    /// Write this report to the path named by `VERCTL_CONTRACT_REPORT_PATH`
    /// when set and non-empty.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization, directory creation, or writing fails.
    pub fn write_if_env_configured(&self) -> Result<()> {
        if let Ok(path) = env::var("VERCTL_CONTRACT_REPORT_PATH")
            && !path.is_empty()
        {
            self.write_json(Path::new(&path))?;
        }
        Ok(())
    }
}

/// Follow `#/components/schemas/<name>` `$ref` links up to a bounded depth.
pub(crate) fn resolve_schema<'a>(spec: &'a Value, mut node: &'a Value) -> Option<&'a Value> {
    for _ in 0..32 {
        let Some(reference) = node.get("$ref").and_then(Value::as_str) else {
            return Some(node);
        };
        let name = reference.strip_prefix("#/components/schemas/")?;
        node = spec.get("components")?.get("schemas")?.get(name)?;
    }
    None
}

/// Where an OpenAPI parameter sits and how its name is matched.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ParamLocation {
    /// Query parameter (`in: "query"`, exact name match).
    Query,
    /// HTTP header parameter (`in: "header"`, ASCII case-insensitive match).
    Header,
}

impl ParamLocation {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Query => "query",
            Self::Header => "header",
        }
    }

    fn matches(self, actual: &str, expected: &str) -> bool {
        match self {
            Self::Query => actual == expected,
            Self::Header => actual.eq_ignore_ascii_case(expected),
        }
    }
}

/// Return `Ok(())` when `problems` is empty, or an error listing every
/// contract drift item for `ecosystem`.
pub(crate) fn finish_contract(ecosystem: &str, problems: &[String]) -> Result<()> {
    if problems.is_empty() {
        return Ok(());
    }
    let mut message = format!("{ecosystem} OpenAPI contract drift detected:");
    for problem in problems {
        message.push('\n');
        let _ = write!(message, "- {problem}");
    }
    bail!("{message}")
}

/// Follow `#/components/parameters/<name>` `$ref` links up to a bounded depth.
fn resolve_parameter<'a>(spec: &'a Value, mut node: &'a Value) -> Option<&'a Value> {
    for _ in 0..32 {
        let Some(reference) = node.get("$ref").and_then(Value::as_str) else {
            return Some(node);
        };
        let name = reference.strip_prefix("#/components/parameters/")?;
        node = spec.get("components")?.get("parameters")?.get(name)?;
    }
    None
}

/// Look up an endpoint path object at `paths[path]`.
pub(crate) fn endpoint<'a>(spec: &'a Value, path: &str) -> Option<&'a Value> {
    spec.get("paths")?.get(path)
}

/// Look up an operation object at `paths[path][method]`.
pub(crate) fn operation<'a>(spec: &'a Value, path: &str, method: &str) -> Option<&'a Value> {
    endpoint(spec, path)?.get(method)
}

/// Yield every name in `expected` absent from `path_node.parameters` and
/// `op.parameters` at `location`, resolving each `$ref` once.
pub(crate) fn missing_parameters<'a>(
    spec: &'a Value,
    path_node: Option<&'a Value>,
    op: Option<&'a Value>,
    location: ParamLocation,
    expected: &'a [&'a str],
) -> impl Iterator<Item = &'a str> {
    let loc = location.as_str();
    let path_params = path_node
        .and_then(|node| node.get("parameters"))
        .and_then(Value::as_array);
    let op_params = op
        .and_then(|node| node.get("parameters"))
        .and_then(Value::as_array);
    let present: Vec<&str> = path_params
        .into_iter()
        .chain(op_params)
        .flatten()
        .filter_map(|param| resolve_parameter(spec, param))
        .filter(|param| param.get("in").and_then(Value::as_str) == Some(loc))
        .filter_map(|param| param.get("name").and_then(Value::as_str))
        .collect();
    expected.iter().copied().filter(move |&expected_name| {
        !present
            .iter()
            .any(|actual| location.matches(actual, expected_name))
    })
}

/// How [`missing_properties`] validates each field under `schema.properties`.
#[derive(Debug, Clone, Copy)]
pub(crate) enum PropertyCheck {
    /// Require the key to exist and any local `$ref` target to resolve.
    ResolveRefs,
    /// Require only key presence (for split multi-file `OpenAPI` specs whose
    /// property `$ref`s may point to sibling files).
    KeyPresent,
}

/// Yield every field in `expected` missing under `schema.properties` per
/// `policy`, resolving the parent `schema` once.
pub(crate) fn missing_properties<'a>(
    spec: &'a Value,
    schema: &'a Value,
    expected: &'a [&'a str],
    policy: PropertyCheck,
) -> impl Iterator<Item = &'a str> {
    let props = resolve_schema(spec, schema)
        .and_then(|resolved| resolved.get("properties"))
        .and_then(Value::as_object);
    expected
        .iter()
        .copied()
        .filter(move |&field| match props.and_then(|map| map.get(field)) {
            None => true,
            Some(node) => match policy {
                PropertyCheck::ResolveRefs => resolve_schema(spec, node).is_none(),
                PropertyCheck::KeyPresent => false,
            },
        })
}

/// Resolve the `application/json` response schema for `status` on `op`.
pub(crate) fn op_response_schema<'a>(
    spec: &'a Value,
    op: &'a Value,
    status: &str,
) -> Option<&'a Value> {
    let node = op
        .get("responses")?
        .get(status)?
        .get("content")?
        .get("application/json")?
        .get("schema")?;
    resolve_schema(spec, node)
}

/// Resolve the `application/json` request body schema on `op`.
pub(crate) fn op_request_schema<'a>(spec: &'a Value, op: &'a Value) -> Option<&'a Value> {
    let node = op
        .get("requestBody")?
        .get("content")?
        .get("application/json")?
        .get("schema")?;
    resolve_schema(spec, node)
}

/// Resolve `paths[path][method]` `application/json` response schema for
/// `status`.
pub(crate) fn response_schema<'a>(
    spec: &'a Value,
    path: &str,
    method: &str,
    status: &str,
) -> Option<&'a Value> {
    let op = operation(spec, path, method)?;
    op_response_schema(spec, op, status)
}

/// Resolve `paths[path][method]` `application/json` request body schema.
pub(crate) fn request_schema<'a>(spec: &'a Value, path: &str, method: &str) -> Option<&'a Value> {
    let op = operation(spec, path, method)?;
    op_request_schema(spec, op)
}

/// Resolve `properties[name]` under `schema`, following any `$ref`.
pub(crate) fn property<'a>(spec: &'a Value, schema: &'a Value, name: &str) -> Option<&'a Value> {
    let resolved = resolve_schema(spec, schema)?;
    let prop = resolved.get("properties")?.get(name)?;
    resolve_schema(spec, prop)
}

/// Resolve `items` under an array `schema`, following any `$ref`.
pub(crate) fn array_element_schema<'a>(spec: &'a Value, schema: &'a Value) -> Option<&'a Value> {
    let items = resolve_schema(spec, schema)?.get("items")?;
    resolve_schema(spec, items)
}

#[cfg(test)]
mod tests;
