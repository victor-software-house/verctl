//! The lockfiles a Version PR may change, read to prove it moved only
//! workspace versions.
//!
//! verctl never writes a lockfile: each moves through its owner
//! ([`crate::detect::owner`]). `check` parses the merge-base and HEAD copies
//! and compares them entry by entry with [`Lockfile::compare`].
//!
//! A registry entry and a workspace member can share a name, so they differ
//! by source:
//!
//! - `Cargo.lock`: a member has no `source`.
//! - `bun.lock`: a member sits under a `workspaces` key.
//! - `package-lock.json`: a member is a path outside `node_modules/`.
//! - `uv.lock`: a member has an `editable` or `virtual` source.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::{fmt, fs};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value};

/// How `check` treats a lockfile on a Version PR.
///
/// Not `#[non_exhaustive]`: `verctl-release` matches every variant
/// exhaustively.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// verctl parses it, and only workspace versions may move.
    Parsed(Format),
    /// It records no workspace version, so a Version PR leaves it unchanged:
    /// `pnpm-lock.yaml`, `poetry.lock`, and `pdm.lock`.
    Unchanged,
    /// verctl does not read it, so a Version PR that changes it fails:
    /// `yarn.lock` and the binary `bun.lockb`.
    Unreadable,
}

/// A lockfile format verctl parses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Format {
    /// `Cargo.lock`.
    Cargo,
    /// The text `bun.lock`, which is JSON with trailing commas.
    Bun,
    /// `package-lock.json` or `npm-shrinkwrap.json`, version 2 or 3.
    Npm,
    /// `uv.lock`.
    Uv,
}

/// How `check` treats the file at `path`, or `None` when it is no lockfile.
#[must_use]
pub fn kind(path: &Path) -> Option<Kind> {
    match path.file_name()?.to_str()? {
        "Cargo.lock" => Some(Kind::Parsed(Format::Cargo)),
        "bun.lock" => Some(Kind::Parsed(Format::Bun)),
        "package-lock.json" | "npm-shrinkwrap.json" => Some(Kind::Parsed(Format::Npm)),
        "uv.lock" => Some(Kind::Parsed(Format::Uv)),
        "pnpm-lock.yaml" | "poetry.lock" | "pdm.lock" => Some(Kind::Unchanged),
        "yarn.lock" | "bun.lockb" => Some(Kind::Unreadable),
        _ => None,
    }
}

/// One locked package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// What an error names: the package name, or the path of a JavaScript
    /// workspace member (`.` for the root) or of a `node_modules` entry.
    pub label: String,
    /// The package name, as its manifest writes it.
    pub name: String,
    /// The locked version, when the entry records one.
    pub version: Option<String>,
    /// Whether the entry is a workspace member.
    pub member: bool,
    /// Every other field, written with sorted keys. A reference to a member
    /// carries no version, so a member's bump leaves its dependents' entries
    /// unchanged.
    rest: String,
}

/// A parsed lockfile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lockfile {
    /// Every top-level field but the entries, written with sorted keys.
    header: String,
    /// Entries by a key unique within the file.
    entries: BTreeMap<String, Entry>,
}

impl Entry {
    /// Whether a bump of the member this entry records changes the entry.
    ///
    /// The root workspace of a `bun.lock` records no `version` key, so a
    /// bump leaves it as it is. Every other member entry follows its
    /// manifest's version, even one that records none, because the lockfile
    /// cannot say it never will.
    #[must_use]
    pub fn follows_version(&self, format: Format) -> bool {
        !(format == Format::Bun && self.member && self.label == "." && self.version.is_none())
    }
}

/// A workspace member whose version a bump moves.
///
/// One rule decides which lockfile entry records it, for `check` when it
/// explains a lockfile change and for the version step when it decides whether
/// a lockfile owner has anything to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The member's manifest. It and the lockfile directory passed to
    /// [`Member::records`] are relative to one root, or absolute under it.
    manifest: PathBuf,
    /// The names a lockfile may record it under: the configured name and the
    /// name its manifest declares.
    names: BTreeSet<String>,
}

impl Member {
    /// The member whose manifest is `manifest`, recorded under any of
    /// `names`.
    #[must_use]
    pub fn new(manifest: impl Into<PathBuf>, names: BTreeSet<String>) -> Self {
        Self {
            manifest: manifest.into(),
            names,
        }
    }

    /// The member's manifest.
    #[must_use]
    pub fn manifest(&self) -> &Path {
        &self.manifest
    }

    /// The directory a JavaScript lockfile at `lock_dir` names this member
    /// by: `.` for the lockfile's own directory.
    fn label(&self, lock_dir: &Path) -> Option<String> {
        let dir = self.manifest.parent()?;
        let label = dir.strip_prefix(lock_dir).ok()?;
        Some(if label.as_os_str().is_empty() {
            ".".to_owned()
        } else {
            label.display().to_string()
        })
    }

    /// Whether the entry called `name`, labelled `label`, in the `format`
    /// lockfile at `lock_dir` records this member.
    ///
    /// `Cargo.lock` and `uv.lock` name a member, `uv.lock` by its [PEP 503]
    /// normalised name. `bun.lock` and `package-lock.json` name it by its
    /// directory.
    ///
    /// [PEP 503]: https://peps.python.org/pep-0503/#normalized-names
    #[must_use]
    pub fn records(&self, format: Format, lock_dir: &Path, name: &str, label: &str) -> bool {
        match format {
            Format::Cargo => self.names.contains(name),
            Format::Uv => {
                let name = pep503(name);
                self.names.iter().any(|known| pep503(known) == name)
            }
            Format::Bun | Format::Npm => self.label(lock_dir).as_deref() == Some(label),
        }
    }
}

/// A Python project name as uv writes it in `uv.lock`: lowercase, with each
/// run of `-`, `_`, and `.` as one `-` ([PEP 503]).
///
/// [PEP 503]: https://peps.python.org/pep-0503/#normalized-names
fn pep503(name: &str) -> String {
    let mut normalized = String::with_capacity(name.len());
    for character in name.chars() {
        if matches!(character, '-' | '_' | '.') {
            if !normalized.ends_with('-') {
                normalized.push('-');
            }
        } else {
            normalized.extend(character.to_lowercase());
        }
    }
    normalized
}

/// The package name a manifest declares, when its format has one verctl
/// reads: `package.name` in `Cargo.toml`, `project.name` in
/// `pyproject.toml`, and `name` in `package.json`.
#[must_use]
pub fn declared_name(manifest: &Path) -> Option<String> {
    let text = fs::read_to_string(manifest).ok()?;
    match manifest.file_name()?.to_str()? {
        "Cargo.toml" => toml_name(&text, "package"),
        "pyproject.toml" => toml_name(&text, "project"),
        "package.json" => serde_json::from_str::<Value>(&text)
            .ok()?
            .get("name")?
            .as_str()
            .map(str::to_owned),
        _ => None,
    }
}

fn toml_name(text: &str, table: &str) -> Option<String> {
    let document = text.parse::<toml_edit::DocumentMut>().ok()?;
    document
        .get(table)?
        .get("name")?
        .as_str()
        .map(str::to_owned)
}

/// One difference between two copies of a lockfile.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Change {
    /// A top-level field changed, such as the format version.
    Header,
    /// An entry exists only in the newer copy.
    Added(String),
    /// An entry exists only in the older copy.
    Removed(String),
    /// An entry changed in a field other than a member's version, or a
    /// registry entry changed its version.
    Changed(String),
    /// A workspace member's version moved and nothing else in its entry did.
    Member {
        /// The entry's label.
        label: String,
        /// The member's package name.
        name: String,
        /// The version in the older copy.
        from: Option<String>,
        /// The version in the newer copy.
        to: Option<String>,
    },
}

impl Change {
    /// Whether the change is a member's version alone, the only change a
    /// lockfile owner makes for a bump.
    #[must_use]
    pub fn is_member_version(&self) -> bool {
        matches!(
            self,
            Self::Member {
                label: _,
                name: _,
                from: _,
                to: _
            }
        )
    }
}

impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Header => write!(f, "its header changed"),
            Self::Added(label) => write!(f, "`{label}` was added"),
            Self::Removed(label) => write!(f, "`{label}` was removed"),
            Self::Changed(label) => write!(f, "`{label}` changed"),
            Self::Member {
                label,
                from,
                to,
                name: _,
            } => write!(
                f,
                "`{label}` moved from {} to {}",
                from.as_deref().unwrap_or("no version"),
                to.as_deref().unwrap_or("no version")
            ),
        }
    }
}

impl Lockfile {
    /// Parse `text` as `format`.
    ///
    /// # Errors
    ///
    /// Returns an error when the text does not parse, or an entry lacks the
    /// fields its format requires, such as a `Cargo.lock` package without a
    /// name.
    pub fn parse(format: Format, text: &str) -> Result<Self> {
        match format {
            Format::Cargo => parse_cargo(text),
            Format::Bun => parse_bun(text),
            Format::Npm => parse_npm(text),
            Format::Uv => parse_uv(text),
        }
    }

    /// Every entry, in key order.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.values()
    }

    /// The workspace members.
    pub fn members(&self) -> impl Iterator<Item = &Entry> {
        self.entries().filter(|entry| entry.member)
    }

    /// Whether a bump of `member` cannot change this `format` lockfile at
    /// `lock_dir`, so its owner has nothing to do.
    ///
    /// That applies only when the lockfile has an entry for the member and no
    /// such entry follows the member's version. A member with no entry stays
    /// uncertain in every format, so the owner runs. A `Cargo.lock` or
    /// `uv.lock` may name it by a name this check does not know. That happens
    /// when a virtual workspace's bump moves members that inherit its version.
    /// In a `bun.lock` or `package-lock.json`, a directory that fails to
    /// match must not skip a needed refresh either.
    #[must_use]
    pub fn is_idle_for(&self, format: Format, lock_dir: &Path, member: &Member) -> bool {
        let mut recorded = self
            .members()
            .filter(|entry| member.records(format, lock_dir, &entry.name, &entry.label))
            .peekable();
        let found = recorded.peek().is_some();
        found && recorded.all(|entry| !entry.follows_version(format))
    }

    /// What changed from `self` to `newer`, in key order. An entry whose key
    /// carries its version, a registry package's, shows a version move as
    /// one [`Change::Changed`] instead of a removal and an addition.
    #[must_use]
    pub fn compare(&self, newer: &Self) -> Vec<Change> {
        let mut changes = Vec::new();
        if self.header != newer.header {
            changes.push(Change::Header);
        }
        let mut removed = BTreeSet::new();
        let mut added = BTreeSet::new();
        for (key, old) in &self.entries {
            match newer.entries.get(key) {
                None => {
                    removed.insert(old.label.clone());
                }
                Some(new) if new == old => {}
                Some(new)
                    if new.member && old.member && new.name == old.name && new.rest == old.rest =>
                {
                    changes.push(Change::Member {
                        label: new.label.clone(),
                        name: new.name.clone(),
                        from: old.version.clone(),
                        to: new.version.clone(),
                    });
                }
                Some(new) => changes.push(Change::Changed(new.label.clone())),
            }
        }
        for (key, new) in &newer.entries {
            if !self.entries.contains_key(key) {
                added.insert(new.label.clone());
            }
        }
        for label in removed.intersection(&added) {
            changes.push(Change::Changed(label.clone()));
        }
        changes.extend(removed.difference(&added).cloned().map(Change::Removed));
        changes.extend(added.difference(&removed).cloned().map(Change::Added));
        changes
    }

    fn insert(&mut self, key: String, entry: Entry) -> Result<()> {
        let label = entry.label.clone();
        if self.entries.insert(key, entry).is_some() {
            bail!("`{label}` is locked twice");
        }
        Ok(())
    }
}

/// `Cargo.lock`: `[[package]]` tables. A member has no `source`, and neither
/// has a path dependency outside the workspace, so both read as members here.
/// The content check explains a member's move only by a version the plan
/// moves, so a path dependency that moves still fails there. A
/// dependency reference is `name`, `name version`, or `name version
/// (source)`; a reference to a member drops its version.
fn parse_cargo(text: &str) -> Result<Lockfile> {
    let doc: toml_edit::DocumentMut = text.parse().context("parse Cargo.lock")?;
    let mut top = to_json_table(doc.as_table());
    let packages = take_array(&mut top, "package");
    let members: BTreeSet<String> = packages
        .iter()
        .filter(|package| package.get("source").is_none())
        .filter_map(|package| package.get("name").and_then(Value::as_str))
        .map(str::to_owned)
        .collect();
    let mut lock = Lockfile {
        header: canonical(&Value::Object(top)),
        entries: BTreeMap::new(),
    };
    for package in packages {
        let Value::Object(mut fields) = package else {
            bail!("Cargo.lock: a [[package]] is not a table");
        };
        let name = take_string(&mut fields, "name").context("Cargo.lock: a package has no name")?;
        let version = take_string(&mut fields, "version");
        let member = !fields.contains_key("source");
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

/// `uv.lock`: `[[package]]` tables. A member's `source` is `editable` or
/// `virtual`. A dependency is an inline table; a reference to a member drops
/// its `version`.
fn parse_uv(text: &str) -> Result<Lockfile> {
    let doc: toml_edit::DocumentMut = text.parse().context("parse uv.lock")?;
    let mut top = to_json_table(doc.as_table());
    let packages = take_array(&mut top, "package");
    let is_member = |package: &Value| {
        package.get("source").is_some_and(|source| {
            source.get("editable").is_some() || source.get("virtual").is_some()
        })
    };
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
            bail!("uv.lock: a [[package]] is not a table");
        };
        let name = take_string(&mut fields, "name").context("uv.lock: a package has no name")?;
        let version = take_string(&mut fields, "version");
        for list in ["dependencies", "dev-dependencies", "optional-dependencies"] {
            if let Some(value) = fields.get_mut(list) {
                drop_member_versions(value, &members);
            }
        }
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
fn parse_bun(text: &str) -> Result<Lockfile> {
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
fn parse_npm(text: &str) -> Result<Lockfile> {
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
        .filter_map(|(key, item)| to_json_item(item).map(|value| (key.to_owned(), value)))
        .collect()
}

fn to_json_item(item: &toml_edit::Item) -> Option<Value> {
    match item {
        toml_edit::Item::None => None,
        toml_edit::Item::Value(value) => Some(to_json_value(value)),
        toml_edit::Item::Table(table) => Some(Value::Object(to_json_table(table))),
        toml_edit::Item::ArrayOfTables(tables) => Some(Value::Array(
            tables
                .iter()
                .map(|table| Value::Object(to_json_table(table)))
                .collect(),
        )),
    }
}

fn to_json_value(value: &toml_edit::Value) -> Value {
    match value {
        toml_edit::Value::String(text) => Value::String(text.value().clone()),
        toml_edit::Value::Integer(number) => Value::from(*number.value()),
        toml_edit::Value::Float(number) => Value::from(*number.value()),
        toml_edit::Value::Boolean(flag) => Value::Bool(*flag.value()),
        toml_edit::Value::Datetime(when) => Value::String(when.value().to_string()),
        toml_edit::Value::Array(items) => Value::Array(items.iter().map(to_json_value).collect()),
        toml_edit::Value::InlineTable(table) => Value::Object(
            table
                .iter()
                .map(|(key, value)| (key.to_owned(), to_json_value(value)))
                .collect(),
        ),
    }
}
