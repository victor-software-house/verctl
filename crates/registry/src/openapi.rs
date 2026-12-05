//! Shared `OpenAPI` 3.1 schema navigation helpers used by both
//! [`crate::openapi_contract`] (crates.io) and [`crate::npm_contract`] (npm).

use serde_json::Value;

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

/// Follow `#/components/parameters/<name>` `$ref` links up to a bounded depth.
pub(crate) fn resolve_parameter<'a>(spec: &'a Value, mut node: &'a Value) -> Option<&'a Value> {
    for _ in 0..32 {
        let Some(reference) = node.get("$ref").and_then(Value::as_str) else {
            return Some(node);
        };
        let name = reference.strip_prefix("#/components/parameters/")?;
        node = spec.get("components")?.get("parameters")?.get(name)?;
    }
    None
}

/// Look up an operation object at `paths[path][method]`.
pub(crate) fn operation<'a>(spec: &'a Value, path: &str, method: &str) -> Option<&'a Value> {
    spec.get("paths")?.get(path)?.get(method)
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
