use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value};

use super::{Entry, Lockfile};

/// Shared TOML `[[package]]` lockfile parser used by `Cargo.lock` and
/// `uv.lock`.
fn parse_toml_lock(
    text: &str,
    label: &str,
    is_member: impl Fn(&Value) -> bool,
    scrub_deps: impl Fn(&mut Map<String, Value>, &BTreeSet<String>),
) -> Result<Lockfile> {
    let doc: toml_edit::DocumentMut = text.parse().with_context(|| format!("parse {label}"))?;
    let mut top = to_json_table(doc.as_table());
    let packages = take_array(&mut top, "package");
    let members: BTreeSet<String> = packages
        .iter()
        .filter(|package| is_member(package))
        .filter_map(|package| package.get("name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    let mut lock = Lockfile {
        header: canonical(&Value::Object(top)),
        entries: BTreeMap::new(),
    };
    for package in packages {
        let member = is_member(&package);
        let Value::Object(mut fields) = package else {
            bail!("{label}: a [[package]] is not a table");
        };
        let name = take_string(&mut fields, "name")
            .with_context(|| format!("{label}: a package has no name"))?;
        let version = take_string(&mut fields, "version");
        scrub_deps(&mut fields, &members);
        let key = if member {
            format!("member {name}")
        } else {
            format!(
                "{name} {} {}",
                version.as_deref().unwrap_or_default(),
                fields.get("source").map_or_default(canonical)
            )
        };
        let entry = Entry {
            label: name.clone(),
            name,
            version,
            member,
            rest: canonical(&Value::Object(fields)),
        };
        lock.insert(key, entry)?;
    }
    Ok(lock)
}

/// `Cargo.lock`: `[[package]]` tables. A member has no `source`, and neither
/// has a path dependency outside the workspace, so both read as members here.
/// The content check explains a member's move only by a version the plan
/// moves, so a path dependency that moves still fails there. A
/// dependency reference is `name`, `name version`, or `name version
/// (source)`; a reference to a member drops its version.
pub(super) fn parse_cargo(text: &str) -> Result<Lockfile> {
    parse_toml_lock(
        text,
        "Cargo.lock",
        |package| package.get("source").is_none(),
        |fields, members| {
            if let Some(Value::Array(dependencies)) = fields.get_mut("dependencies") {
                for dependency in dependencies.iter_mut() {
                    if let Value::String(reference) = dependency
                        && !reference.contains('(')
                        && let Some(target) = reference.split_whitespace().next()
                        && members.contains(target)
                    {
                        *reference = target.to_owned();
                    }
                }
            }
        },
    )
}

/// `uv.lock`: `[[package]]` tables. A member's `source` is `editable` or
/// `virtual`. A dependency is an inline table; a reference to a member drops
/// its `version`.
pub(super) fn parse_uv(text: &str) -> Result<Lockfile> {
    parse_toml_lock(
        text,
        "uv.lock",
        |package| {
            package.get("source").is_some_and(|source| {
                source.get("editable").is_some() || source.get("virtual").is_some()
            })
        },
        |fields, members| {
            for list in ["dependencies", "dev-dependencies", "optional-dependencies"] {
                if let Some(value) = fields.get_mut(list) {
                    drop_member_versions(value, members);
                }
            }
        },
    )
}

/// Drop `version` from each `{ name = ... }` reference to a member, at any
/// depth: `optional-dependencies` and `dev-dependencies` nest the lists in a
/// table of groups.
fn drop_member_versions(value: &mut Value, members: &BTreeSet<String>) {
    match value {
        Value::Array(items) => {
            for item in items {
                drop_member_versions(item, members);
            }
        }
        Value::Object(fields) => {
            let names_member = fields
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| members.contains(name));
            if names_member {
                fields.remove("version");
            } else {
                for nested in fields.values_mut() {
                    drop_member_versions(nested, members);
                }
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// `bun.lock`: each `workspaces` entry is a member, keyed by its path; each
/// `packages` entry is a resolved package, whose first element is
/// `name@version` or `name@workspace:path`.
pub(super) fn parse_bun(text: &str) -> Result<Lockfile> {
    let value = jsonc_parser::parse_to_value(text, &jsonc_parser::ParseOptions::default())
        .context("parse bun.lock")?
        .context("bun.lock is empty")?;
    let Value::Object(mut top) = from_jsonc(value) else {
        bail!("bun.lock is not an object");
    };
    let workspaces = take_object(&mut top, "workspaces");
    let packages = take_object(&mut top, "packages");
    let mut lock = Lockfile {
        header: canonical(&Value::Object(top)),
        entries: BTreeMap::new(),
    };
    for (path, workspace) in workspaces {
        let Value::Object(mut fields) = workspace else {
            bail!("bun.lock: workspace `{path}` is not an object");
        };
        let name = take_string(&mut fields, "name").unwrap_or_default();
        let version = take_string(&mut fields, "version");
        let label = if path.is_empty() {
            ".".to_owned()
        } else {
            path.clone()
        };
        let entry = Entry {
            label,
            name,
            version,
            member: true,
            rest: canonical(&Value::Object(fields)),
        };
        lock.insert(format!("workspace {path}"), entry)?;
    }
    for (key, package) in packages {
        let ident = package
            .get(0)
            .and_then(Value::as_str)
            .with_context(|| format!("bun.lock: package `{key}` has no name@version"))?;
        let (name, resolved) = ident
            .rsplit_once('@')
            .filter(|(name, _)| !name.is_empty())
            .with_context(|| format!("bun.lock: package `{key}` is `{ident}`, not name@version"))?;
        let version = (!resolved.starts_with("workspace:")).then(|| resolved.to_owned());
        let entry = Entry {
            label: key.clone(),
            name: name.to_owned(),
            version,
            member: false,
            rest: canonical(&package),
        };
        lock.insert(format!("package {key}"), entry)?;
    }
    Ok(lock)
}

/// `package-lock.json`, lockfile version 2 or 3: `packages` keyed by path.
/// `""` is the root, and a path outside `node_modules/` is a workspace member.
/// A `node_modules/` path is an installed package or a link to a member, and a
/// link records no version. The top-level `version` is the root's.
pub(super) fn parse_npm(text: &str) -> Result<Lockfile> {
    let Value::Object(mut top) =
        serde_json::from_str::<Value>(text).context("parse package-lock.json")?
    else {
        bail!("package-lock.json is not an object");
    };
    let packages = take_object(&mut top, "packages");
    let root_version = take_string(&mut top, "version");
    let mut lock = Lockfile {
        header: canonical(&Value::Object(top)),
        entries: BTreeMap::new(),
    };
    for (path, package) in packages {
        let Value::Object(mut fields) = package else {
            bail!("package-lock.json: `{path}` is not an object");
        };
        let member = path.is_empty() || !path.contains("node_modules/");
        let version = take_string(&mut fields, "version");
        if path.is_empty() && version != root_version {
            bail!("package-lock.json: the top-level version differs from the root package's");
        }
        let name = fields
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                path.rsplit_once("node_modules/")
                    .map(|(_, name)| name.to_owned())
            })
            .unwrap_or_else(|| path.rsplit('/').next().unwrap_or_default().to_owned());
        let label = if path.is_empty() {
            ".".to_owned()
        } else {
            path.clone()
        };
        let rest = if member {
            canonical(&Value::Object(fields))
        } else {
            let mut whole = fields;
            if let Some(version) = &version {
                whole.insert("version".to_owned(), Value::String(version.clone()));
            }
            canonical(&Value::Object(whole))
        };
        let entry = Entry {
            label,
            name,
            version,
            member,
            rest,
        };
        lock.insert(format!("path {path}"), entry)?;
    }
    Ok(lock)
}

fn take_string(fields: &mut Map<String, Value>, key: &str) -> Option<String> {
    match fields.remove(key) {
        Some(Value::String(text)) => Some(text),
        Some(other) => {
            fields.insert(key.to_owned(), other);
            None
        }
        None => None,
    }
}

fn take_array(fields: &mut Map<String, Value>, key: &str) -> Vec<Value> {
    match fields.remove(key) {
        Some(Value::Array(items)) => items,
        Some(other) => {
            fields.insert(key.to_owned(), other);
            Vec::new()
        }
        None => Vec::new(),
    }
}

fn take_object(fields: &mut Map<String, Value>, key: &str) -> Map<String, Value> {
    match fields.remove(key) {
        Some(Value::Object(object)) => object,
        Some(other) => {
            fields.insert(key.to_owned(), other);
            Map::new()
        }
        None => Map::new(),
    }
}

/// `value` as JSON with object keys sorted at every depth, so two copies
/// that differ only in key order or formatting compare equal.
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(fields) => {
            let sorted: BTreeMap<&String, String> = fields
                .iter()
                .map(|(key, value)| (key, canonical(value)))
                .collect();
            let body: Vec<String> = sorted
                .into_iter()
                .map(|(key, value)| format!("{}:{value}", Value::String(key.clone())))
                .collect();
            format!("{{{}}}", body.join(","))
        }
        Value::Array(items) => {
            let body: Vec<String> = items.iter().map(canonical).collect();
            format!("[{}]", body.join(","))
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => value.to_string(),
    }
}

fn from_jsonc(value: jsonc_parser::JsonValue<'_>) -> Value {
    use jsonc_parser::JsonValue;
    match value {
        JsonValue::String(text) => Value::String(text.into_owned()),
        JsonValue::Number(raw) => {
            serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_owned()))
        }
        JsonValue::Boolean(flag) => Value::Bool(flag),
        JsonValue::Object(object) => Value::Object(
            object
                .into_iter()
                .map(|(key, value)| (key.into_owned(), from_jsonc(value)))
                .collect(),
        ),
        JsonValue::Array(items) => Value::Array(items.into_iter().map(from_jsonc).collect()),
        JsonValue::Null => Value::Null,
    }
}

fn to_json_table(table: &toml_edit::Table) -> Map<String, Value> {
    table
        .iter()
        .filter_map(|(key, item)| item_as_json(item).map(|value| (key.to_owned(), value)))
        .collect()
}

fn item_as_json(item: &toml_edit::Item) -> Option<Value> {
    match item {
        toml_edit::Item::None => None,
        toml_edit::Item::Value(value) => Some(scalar_as_json(value)),
        toml_edit::Item::Table(table) => Some(Value::Object(to_json_table(table))),
        toml_edit::Item::ArrayOfTables(tables) => Some(Value::Array(
            tables
                .iter()
                .map(|table| Value::Object(to_json_table(table)))
                .collect(),
        )),
    }
}

fn scalar_as_json(value: &toml_edit::Value) -> Value {
    match value {
        toml_edit::Value::String(text) => Value::String(text.value().clone()),
        toml_edit::Value::Integer(number) => Value::from(*number.value()),
        toml_edit::Value::Float(number) => Value::from(*number.value()),
        toml_edit::Value::Boolean(flag) => Value::Bool(*flag.value()),
        toml_edit::Value::Datetime(when) => Value::String(when.value().to_string()),
        toml_edit::Value::Array(items) => Value::Array(items.iter().map(scalar_as_json).collect()),
        toml_edit::Value::InlineTable(table) => Value::Object(
            table
                .iter()
                .map(|(key, value)| (key.to_owned(), scalar_as_json(value)))
                .collect(),
        ),
    }
}
