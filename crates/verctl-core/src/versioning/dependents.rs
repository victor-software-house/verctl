//! Rewriting workspace dependency requirements that a version bump leaves out
//! of range.
//!
//! When a workspace package moves to a new version that a dependent's explicit
//! requirement no longer admits, `verctl version` rewrites that requirement
//! preserving its operator and precision, bumps the dependent by a patch, and
//! records the update in the dependent's changelog.
//!
//! Dynamic workspace and catalog specifiers (`workspace:*`, `workspace:^`,
//! `workspace:~`, `catalog:`, path-only, and `{ workspace = true }`) stay
//! untouched.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use jsonc_parser::ParseOptions;
use jsonc_parser::cst::{CstInputValue, CstObject, CstRootNode};
use semver::{Version, VersionReq};
use toml_edit::{DocumentMut, Formatted, Item, TableLike, Value};

/// One out-of-range workspace dependency requirement rewritten by the version
/// step.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Rewrite {
    /// Declared package name of the dependency.
    pub name: String,
    /// The dependency's new version.
    pub new_version: String,
    /// The requirement before the rewrite.
    pub from: String,
    /// The requirement after the rewrite.
    pub to: String,
}

/// Dependency sections scanned in a `Cargo.toml` manifest.
const CARGO_SECTIONS: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];

/// Dependency sections scanned in a `package.json` manifest.
const NPM_SECTIONS: [&str; 4] = [
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];

/// Plan out-of-range dependency rewrites for `manifest` without modifying disk.
///
/// # Errors
///
/// Returns an error when a `Cargo.toml` or `package.json` manifest fails to
/// parse.
pub fn plan_rewrites(
    manifest: &Path,
    raw: &str,
    bumped: &BTreeMap<String, Version>,
) -> Result<Vec<Rewrite>> {
    let (_, rewrites) = apply_rewrites(manifest, raw, bumped)?;
    Ok(rewrites)
}

/// Rewrite every out-of-range dependency requirement in `raw` for `manifest`,
/// returning the updated manifest text and every rewrite performed.
///
/// Non-Cargo, non-`package.json` manifests return `raw` unchanged with no
/// rewrites.
///
/// # Errors
///
/// Returns an error when a `Cargo.toml` or `package.json` manifest fails to
/// parse.
pub fn apply_rewrites(
    manifest: &Path,
    raw: &str,
    bumped: &BTreeMap<String, Version>,
) -> Result<(String, Vec<Rewrite>)> {
    if bumped.is_empty() {
        return Ok((raw.to_owned(), Vec::new()));
    }
    match manifest.file_name().and_then(|name| name.to_str()) {
        Some("Cargo.toml") => rewrite_cargo(raw, bumped),
        Some("package.json") => rewrite_npm(raw, bumped),
        _ => Ok((raw.to_owned(), Vec::new())),
    }
}

fn rewrite_cargo(raw: &str, bumped: &BTreeMap<String, Version>) -> Result<(String, Vec<Rewrite>)> {
    let mut doc: DocumentMut = raw.parse().context("parse Cargo.toml")?;
    let mut rewrites = Vec::new();
    for section in CARGO_SECTIONS {
        if let Some(table) = doc.get_mut(section).and_then(Item::as_table_like_mut) {
            rewrite_cargo_table(table, bumped, &mut rewrites);
        }
    }
    if let Some(ws) = doc.get_mut("workspace").and_then(Item::as_table_like_mut)
        && let Some(table) = ws.get_mut("dependencies").and_then(Item::as_table_like_mut)
    {
        rewrite_cargo_table(table, bumped, &mut rewrites);
    }
    if let Some(targets) = doc.get_mut("target").and_then(Item::as_table_like_mut) {
        let keys: Vec<String> = targets.iter().map(|(key, _)| key.to_owned()).collect();
        for key in keys {
            if let Some(target) = targets.get_mut(&key).and_then(Item::as_table_like_mut) {
                for section in CARGO_SECTIONS {
                    if let Some(table) = target.get_mut(section).and_then(Item::as_table_like_mut) {
                        rewrite_cargo_table(table, bumped, &mut rewrites);
                    }
                }
            }
        }
    }
    let updated = if rewrites.is_empty() {
        raw.to_owned()
    } else {
        doc.to_string()
    };
    Ok((updated, rewrites))
}

fn rewrite_cargo_table(
    table: &mut dyn TableLike,
    bumped: &BTreeMap<String, Version>,
    rewrites: &mut Vec<Rewrite>,
) {
    let keys: Vec<String> = table.iter().map(|(key, _)| key.to_owned()).collect();
    for key in keys {
        let Some(item) = table.get_mut(&key) else {
            continue;
        };
        match item {
            Item::Value(Value::String(existing)) => {
                rewrite_cargo_version(existing, &key, bumped, rewrites);
            }
            Item::Value(Value::InlineTable(inline)) => {
                let dep_name = inline
                    .get("package")
                    .and_then(Value::as_str)
                    .map_or_else(|| key.clone(), str::to_owned);
                if let Some(Value::String(existing)) = inline.get_mut("version") {
                    rewrite_cargo_version(existing, &dep_name, bumped, rewrites);
                }
            }
            Item::Table(subtable) => {
                let dep_name = subtable
                    .get("package")
                    .and_then(Item::as_str)
                    .map_or_else(|| key.clone(), str::to_owned);
                if let Some(Item::Value(Value::String(existing))) = subtable.get_mut("version") {
                    rewrite_cargo_version(existing, &dep_name, bumped, rewrites);
                }
            }
            Item::Value(
                Value::Integer(_)
                | Value::Float(_)
                | Value::Boolean(_)
                | Value::Datetime(_)
                | Value::Array(_),
            )
            | Item::None
            | Item::ArrayOfTables(_) => {}
        }
    }
}

fn rewrite_cargo_version(
    existing: &mut Formatted<String>,
    dep_name: &str,
    bumped: &BTreeMap<String, Version>,
    rewrites: &mut Vec<Rewrite>,
) {
    let Some(new_version) = bumped.get(dep_name) else {
        return;
    };
    let old_req = existing.value().clone();
    let Some(new_req) = rewrite_cargo_req(&old_req, new_version) else {
        return;
    };
    let decor = existing.decor().clone();
    let mut next = Formatted::new(new_req.clone());
    *next.decor_mut() = decor;
    *existing = next;
    rewrites.push(Rewrite {
        name: dep_name.to_owned(),
        new_version: new_version.to_string(),
        from: old_req,
        to: new_req,
    });
}

fn rewrite_npm(raw: &str, bumped: &BTreeMap<String, Version>) -> Result<(String, Vec<Rewrite>)> {
    let root = CstRootNode::parse(raw, &ParseOptions::default()).context("parse package.json")?;
    let Some(object) = root.object_value() else {
        return Ok((raw.to_owned(), Vec::new()));
    };
    let mut rewrites = Vec::new();
    for section in NPM_SECTIONS {
        let Some(deps) = object.object_value(section) else {
            continue;
        };
        rewrite_npm_section(&deps, bumped, &mut rewrites);
    }
    let updated = if rewrites.is_empty() {
        raw.to_owned()
    } else {
        root.to_string()
    };
    Ok((updated, rewrites))
}

fn rewrite_npm_section(
    deps: &CstObject,
    bumped: &BTreeMap<String, Version>,
    rewrites: &mut Vec<Rewrite>,
) {
    for prop in deps.properties() {
        let Some(name) = prop.name().and_then(|name| name.decoded_value().ok()) else {
            continue;
        };
        let Some(new_version) = bumped.get(&name) else {
            continue;
        };
        let Some(old_req) = prop
            .value()
            .and_then(|value| value.as_string_lit())
            .and_then(|lit| lit.decoded_value().ok())
        else {
            continue;
        };
        if let Some(new_req) = rewrite_npm_req(&old_req, new_version) {
            prop.set_value(CstInputValue::String(new_req.clone()));
            rewrites.push(Rewrite {
                name,
                new_version: new_version.to_string(),
                from: old_req,
                to: new_req,
            });
        }
    }
}

/// Compute the replacement Cargo requirement string when `old_req` no longer
/// admits `new_version`, preserving operator and component precision.
pub(crate) fn rewrite_cargo_req(old_req: &str, new_version: &Version) -> Option<String> {
    let trimmed = old_req.trim();
    if trimmed.is_empty() || trimmed == "*" {
        return None;
    }
    let parsed = VersionReq::parse(trimmed).ok()?;
    if parsed.matches(new_version) {
        return None;
    }
    let (op, rest) = split_simple_op(trimmed);
    let candidate = format_preserved(op, rest, new_version, "");
    if VersionReq::parse(&candidate).is_ok_and(|req| req.matches(new_version)) {
        Some(candidate)
    } else {
        Some(new_version.to_string())
    }
}

/// Compute the replacement npm/Bun requirement string when `old_req` is an
/// explicit range that no longer admits `new_version`.
pub(crate) fn rewrite_npm_req(old_req: &str, new_version: &Version) -> Option<String> {
    let trimmed = old_req.trim();
    if trimmed.is_empty()
        || trimmed == "*"
        || trimmed == "latest"
        || matches!(trimmed, "workspace:*" | "workspace:^" | "workspace:~")
        || trimmed.starts_with("catalog:")
        || trimmed.starts_with("file:")
        || trimmed.starts_with("link:")
        || trimmed.starts_with("git")
        || trimmed.starts_with("http")
    {
        return None;
    }
    let (ws_prefix, inner) = trimmed
        .strip_prefix("workspace:")
        .map_or(("", trimmed), |rest| ("workspace:", rest));
    if let Ok(exact) = Version::parse(inner) {
        return (exact != *new_version).then(|| format!("{ws_prefix}{new_version}"));
    }
    let (op, rest) = split_simple_op(inner);
    let is_bare_partial = op.is_empty()
        && !rest.is_empty()
        && rest
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()));
    let alternatives = if is_bare_partial {
        vec![VersionReq::parse(&format!("~{inner}")).ok()?]
    } else {
        parse_npm_alternatives(inner)?
    };
    if alternatives.iter().any(|req| req.matches(new_version)) {
        return None;
    }
    let candidate = format_preserved(op, rest, new_version, "^");
    let check_candidate = if is_bare_partial {
        format!("~{candidate}")
    } else {
        candidate.clone()
    };
    let final_inner =
        if VersionReq::parse(&check_candidate).is_ok_and(|req| req.matches(new_version)) {
            candidate
        } else {
            format!("^{new_version}")
        };
    Some(format!("{ws_prefix}{final_inner}"))
}

fn parse_npm_alternatives(inner: &str) -> Option<Vec<VersionReq>> {
    inner
        .split("||")
        .map(parse_npm_alternative)
        .collect::<Option<Vec<_>>>()
}

fn parse_npm_alternative(raw: &str) -> Option<VersionReq> {
    let trimmed = raw.trim();
    if let Some((low, high)) = trimmed.split_once(" - ") {
        let expr = format!(">={}, <={}", low.trim(), high.trim());
        return VersionReq::parse(&expr).ok();
    }
    let normalized = trimmed
        .split_whitespace()
        .map(|cmp| {
            if cmp.starts_with(|ch: char| ch.is_ascii_digit()) {
                if cmp.split('.').count() >= 3 {
                    format!("={cmp}")
                } else {
                    format!("~{cmp}")
                }
            } else {
                cmp.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    VersionReq::parse(&normalized).ok()
}

fn split_simple_op(req: &str) -> (&str, &str) {
    for prefix in ["^", "~", "="] {
        if let Some(rest) = req.strip_prefix(prefix) {
            return (prefix, rest.trim_start());
        }
    }
    ("", req)
}

fn format_preserved(op: &str, rest: &str, new_version: &Version, fallback_op: &str) -> String {
    let is_plain_version = !rest.is_empty()
        && rest
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|ch| ch.is_ascii_digit()));
    if !is_plain_version {
        return format!("{fallback_op}{new_version}");
    }
    if !new_version.pre.is_empty() {
        return format!("{op}{new_version}");
    }
    match rest.split('.').count() {
        1 if new_version.major > 0 => format!("{op}{}", new_version.major),
        1 | 2 if new_version.major > 0 || new_version.minor > 0 => {
            format!("{op}{}.{}", new_version.major, new_version.minor)
        }
        _ => format!("{op}{new_version}"),
    }
}

#[cfg(test)]
mod tests;
