//! Shared `OpenAPI` 3.1 schema navigation and outage-resilient contract
//! reporting helpers used by both [`crate::openapi_contract`] (crates.io) and
//! [`crate::npm_contract`] (npm).

use std::fmt::Write as _;
use std::path::Path;
use std::{env, fs};

use anyhow::{Context as _, Result, bail};
use bok::{Builder, EnumStr};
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

/// Where an `OpenAPI` parameter sits and how its name is matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, EnumStr)]
#[bok(rename_all = "lowercase", copy, no_display, no_from_str)]
pub(crate) enum ParamLocation {
    /// Query parameter (`in: "query"`, exact name match).
    Query,
    /// HTTP header parameter (`in: "header"`, ASCII case-insensitive match).
    Header,
}

impl ParamLocation {
    fn matches(self, actual: &str, expected: &str) -> bool {
        match self {
            Self::Query => actual == expected,
            Self::Header => actual.eq_ignore_ascii_case(expected),
        }
    }
}

/// How [`OpenApiSpec::missing_properties`] validates each field under
/// `schema.properties`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PropertyCheck {
    /// Require the key to exist and any local `$ref` target to resolve.
    ResolveRefs,
    /// Require only key presence (for split multi-file `OpenAPI` specs whose
    /// property `$ref`s may point to sibling files).
    KeyPresent,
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

/// Borrowed view over a parsed `OpenAPI` 3.1 document paired with its property
/// `$ref` validation policy.
#[derive(Debug, Clone, Copy, Builder)]
#[bok(const, no_to_builder, builder(vis = pub(crate)))]
pub(crate) struct OpenApiSpec<'a> {
    #[bok(start_fn)]
    root: &'a Value,
    #[bok(default = PropertyCheck::ResolveRefs)]
    property_check: PropertyCheck,
}

impl<'a> OpenApiSpec<'a> {
    /// Follow `#/components/schemas/<name>` `$ref` links up to a bounded depth.
    fn resolve_schema(self, mut node: &'a Value) -> Option<&'a Value> {
        for _ in 0..32 {
            let Some(reference) = node.get("$ref").and_then(Value::as_str) else {
                return Some(node);
            };
            let name = reference.strip_prefix("#/components/schemas/")?;
            node = self.component_schema(name)?;
        }
        None
    }

    /// Follow `#/components/parameters/<name>` `$ref` links up to a bounded
    /// depth.
    fn resolve_parameter(self, mut node: &'a Value) -> Option<&'a Value> {
        for _ in 0..32 {
            let Some(reference) = node.get("$ref").and_then(Value::as_str) else {
                return Some(node);
            };
            let name = reference.strip_prefix("#/components/parameters/")?;
            node = self.root.get("components")?.get("parameters")?.get(name)?;
        }
        None
    }

    /// Look up `components.schemas[name]`.
    pub(crate) fn component_schema(self, name: &str) -> Option<&'a Value> {
        self.root.get("components")?.get("schemas")?.get(name)
    }

    /// Look up an endpoint path object at `paths[path]`.
    pub(crate) fn endpoint(self, path: &str) -> Option<&'a Value> {
        self.root.get("paths")?.get(path)
    }

    /// Look up `paths[path]` and its `method` operation once, keeping both
    /// handles together for parameter and schema checks.
    pub(crate) fn endpoint_op(self, path: &str, method: &str) -> EndpointOp<'a> {
        let path_node = self.endpoint(path);
        let op = path_node.and_then(|node| node.get(method));
        EndpointOp {
            spec: self,
            path_node,
            op,
        }
    }

    /// Pair an already-resolved `path_node` with its `method` operation,
    /// returning `None` when that operation is absent.
    pub(crate) fn endpoint_op_from(
        self,
        path_node: Option<&'a Value>,
        method: &str,
    ) -> Option<EndpointOp<'a>> {
        let op = path_node.and_then(|node| node.get(method))?;
        Some(EndpointOp {
            spec: self,
            path_node,
            op: Some(op),
        })
    }

    /// Yield every field in `expected` missing under `schema.properties` per
    /// this spec's [`PropertyCheck`] policy, resolving the parent `schema`
    /// once.
    pub(crate) fn missing_properties(
        self,
        schema: &'a Value,
        expected: &'a [&'a str],
    ) -> impl Iterator<Item = &'a str> {
        let props = self
            .resolve_schema(schema)
            .and_then(|resolved| resolved.get("properties"))
            .and_then(Value::as_object);
        expected.iter().copied().filter(move |&field| {
            props
                .and_then(|map| map.get(field))
                .is_none_or(|node| match self.property_check {
                    PropertyCheck::ResolveRefs => self.resolve_schema(node).is_none(),
                    PropertyCheck::KeyPresent => false,
                })
        })
    }

    /// Resolve `properties[name]` under `schema`, following any `$ref`.
    pub(crate) fn property(self, schema: &'a Value, name: &str) -> Option<&'a Value> {
        let resolved = self.resolve_schema(schema)?;
        let prop = resolved.get("properties")?.get(name)?;
        self.resolve_schema(prop)
    }

    /// Resolve a chain of nested `properties` names under `schema`, following
    /// `$ref` links at each step.
    pub(crate) fn nested_property(self, schema: &'a Value, path: &[&str]) -> Option<&'a Value> {
        path.iter()
            .try_fold(schema, |current, name| self.property(current, name))
    }

    /// Resolve `items` under an array `schema`, following any `$ref`.
    pub(crate) fn array_element_schema(self, schema: &'a Value) -> Option<&'a Value> {
        let items = self.resolve_schema(schema)?.get("items")?;
        self.resolve_schema(items)
    }
}

/// Resolved `OpenAPI` path object paired with one HTTP operation beneath it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct EndpointOp<'a> {
    spec: OpenApiSpec<'a>,
    path_node: Option<&'a Value>,
    op: Option<&'a Value>,
}

impl<'a> EndpointOp<'a> {
    /// Whether the HTTP operation object exists on the path.
    pub(crate) const fn is_present(self) -> bool {
        self.op.is_some()
    }

    /// Whether the operation defines a response entry for `status`.
    pub(crate) fn has_response(self, status: &str) -> bool {
        self.op
            .and_then(|op| op.get("responses"))
            .and_then(|responses| responses.get(status))
            .is_some()
    }

    /// Resolve the `application/json` response schema for `status`.
    pub(crate) fn response_schema(self, status: &str) -> Option<&'a Value> {
        let node = self
            .op?
            .get("responses")?
            .get(status)?
            .get("content")?
            .get("application/json")?
            .get("schema")?;
        self.spec.resolve_schema(node)
    }

    /// Resolve the `application/json` request body schema.
    pub(crate) fn request_schema(self) -> Option<&'a Value> {
        let node = self
            .op?
            .get("requestBody")?
            .get("content")?
            .get("application/json")?
            .get("schema")?;
        self.spec.resolve_schema(node)
    }

    /// Yield every name in `expected` absent from `path_node.parameters` and
    /// `op.parameters` at `location`, resolving each `$ref` once.
    pub(crate) fn missing_parameters(
        self,
        location: ParamLocation,
        expected: &'a [&'a str],
    ) -> impl Iterator<Item = &'a str> {
        let path_params = self
            .path_node
            .and_then(|node| node.get("parameters"))
            .and_then(Value::as_array);
        let op_params = self
            .op
            .and_then(|node| node.get("parameters"))
            .and_then(Value::as_array);
        let present: Vec<&str> = path_params
            .into_iter()
            .chain(op_params)
            .flatten()
            .filter_map(|param| self.spec.resolve_parameter(param))
            .filter(|param| param.get("in").and_then(Value::as_str) == Some(location.as_str()))
            .filter_map(|param| param.get("name").and_then(Value::as_str))
            .collect();
        expected.iter().copied().filter(move |&expected_name| {
            !present
                .iter()
                .any(|actual| location.matches(actual, expected_name))
        })
    }
}

#[cfg(test)]
mod tests;
