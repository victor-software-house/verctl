//! Deterministic renderers for `.config/ver.*`, `mise.toml`,
//! `.github/workflows/release.yml`, `.config/packslip.toml`, and
//! `.changeset/README.md`.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use ctl_core::formatdoc;
use serde_json::{Map, Value as JsonValue};
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, Value, value};
use verctl_core::config::Config;

use super::{
    ConfigFormat, DetectedPackage, InitOptions, PackageEcosystem, PackslipMode, RepoInspection,
};

/// `mise.toml` `[tools]` key installing `ver` via mise's packslip backend.
pub const VERCTL_TOOL_KEY: &str = "packslip:victor-software-house/verctl";

/// `mise.toml` `[tools]` key installing `packslip` when `[packslip]` is
/// enabled.
pub const PACKSLIP_TOOL_KEY: &str = "packslip";

/// Minimum `mise` version emitted in starter `mise.toml` files.
pub const DEFAULT_MISE_MIN_VERSION: &str = "2026.12.4";

/// Default `packslip` tool version pinned when `[packslip]` is enabled.
pub const DEFAULT_PACKSLIP_VERSION: &str = "1.11.5";

/// Render `.config/ver.{toml,yaml,jsonc}` for the selected packages and
/// options, validating the generated document through [`Config::parse_as`]
/// before returning.
///
/// # Errors
///
/// Returns an error when no packages are selected or when the rendered document
/// fails `verctl` schema validation.
pub fn render_ver_config(inspection: &RepoInspection, options: &InitOptions) -> Result<String> {
    let selected = selected_packages(inspection, options)?;
    let rendered = match options.config_format {
        ConfigFormat::Toml => render_ver_toml(&selected, options),
        ConfigFormat::Yaml => render_ver_yaml(&selected, options),
        ConfigFormat::Jsonc => render_ver_jsonc(&selected, options)?,
    };
    Config::parse_as(Path::new(options.config_format.path()), &rendered)
        .context("generated verctl config failed schema validation")?;
    Ok(rendered)
}

fn selected_packages<'a>(
    inspection: &'a RepoInspection,
    options: &InitOptions,
) -> Result<Vec<&'a DetectedPackage>> {
    let packages: Vec<&DetectedPackage> = inspection
        .packages
        .iter()
        .filter(|pkg| {
            options.selected_packages.is_empty()
                || options
                    .selected_packages
                    .iter()
                    .any(|name| name == &pkg.name)
        })
        .collect();
    ensure!(
        !packages.is_empty(),
        "no packages selected or detected; add a package manifest (Cargo.toml, package.json, pyproject.toml, go.mod, or VERSION) first"
    );
    Ok(packages)
}

fn resolved_publisher<'a>(pkg: &'a DetectedPackage, options: &'a InitOptions) -> &'a str {
    options
        .publisher_override
        .as_deref()
        .unwrap_or(pkg.inferred_publisher.as_str())
}

fn resolved_registry<'a>(
    pkg: &'a DetectedPackage,
    publisher: &str,
    options: &'a InitOptions,
) -> Option<&'a str> {
    if publisher == "none" {
        return None;
    }
    options
        .registry_override
        .as_deref()
        .or(pkg.inferred_registry.as_deref())
}

fn should_write_publisher(pkg: &DetectedPackage, publisher: &str) -> bool {
    match pkg.ecosystem {
        PackageEcosystem::Cargo => publisher != "cargo",
        PackageEcosystem::Npm
        | PackageEcosystem::Python
        | PackageEcosystem::Go
        | PackageEcosystem::Version => true,
    }
}

const CARGO_LOCK_PREPARE_CMD: &[&str] = &["cargo", "update", "--workspace"];

fn cargo_lock_prepare(
    selected: &[&DetectedPackage],
) -> Option<(&'static [&'static str], &'static str)> {
    let has_cargo_lock = selected.iter().any(|pkg| {
        pkg.ecosystem == PackageEcosystem::Cargo
            && pkg.lockfile_path.as_deref() == Some("Cargo.lock")
    });
    has_cargo_lock.then_some((CARGO_LOCK_PREPARE_CMD, "Cargo.lock"))
}

fn render_ver_toml(selected: &[&DetectedPackage], options: &InitOptions) -> String {
    let mut doc = DocumentMut::new();

    if !options.owners.is_empty() {
        doc.insert("owners", value(string_array(&options.owners)));
    }

    if let Some((after, stage)) = cargo_lock_prepare(selected) {
        doc.insert(
            "prepare",
            Item::Table(Table::from_iter([
                ("after", value(str_array(after))),
                ("stage", value(str_array(&[stage]))),
            ])),
        );
    }

    let mut packages = ArrayOfTables::new();
    for pkg in selected {
        let publisher = resolved_publisher(pkg, options);
        let mut table = Table::from_iter([
            ("name", value(pkg.name.as_str())),
            ("path", value(pkg.path.as_str())),
        ]);
        if should_write_publisher(pkg, publisher) {
            table.insert("publisher", value(publisher));
        }
        if let Some(registry) = resolved_registry(pkg, publisher, options) {
            table.insert("registry", value(registry));
        }
        if let Some(pre) = &options.prerelease {
            table.insert("prerelease", value(pre.as_str()));
        }
        packages.push(table);
    }
    doc.insert("packages", Item::ArrayOfTables(packages));

    append_internal_pins_toml(&mut doc, selected);

    if options.packslip == PackslipMode::Enabled && !options.targets.is_empty() {
        doc.insert(
            "packslip",
            Item::Table(Table::from_iter([
                ("manifest", value(".config/packslip.toml")),
                ("attest", value(true)),
            ])),
        );
    }

    if !options.targets.is_empty() {
        let mut assets = Table::new();
        if let Some(bin) = &options.asset_bin {
            assets.insert("bin", value(bin.as_str()));
        }
        for target in &options.targets {
            assets.insert(target.as_str(), Item::Table(Table::new()));
        }
        doc.insert("assets", Item::Table(assets));
    }

    ensure_trailing_newline(doc.to_string())
}

fn append_internal_pins_toml(doc: &mut DocumentMut, selected: &[&DetectedPackage]) {
    let Some(cargo_ws) = selected
        .iter()
        .find(|pkg| pkg.path == "Cargo.toml" && !pkg.internal_pins.is_empty())
    else {
        return;
    };
    let mut patterns = Table::new();
    patterns.set_implicit(true);
    let mut ids = Vec::new();
    for pin in &cargo_ws.internal_pins {
        let id = format!("{}-requirement", pin.crate_name);
        let pattern_match = format!(
            r#"{name} = {{ path = "{path}", version = "={{version}}" }}"#,
            name = pin.crate_name,
            path = pin.member_path
        );
        let entry = Table::from_iter([
            ("match", value(pattern_match)),
            ("occurrences", value("once")),
            ("whole_line", value(true)),
        ]);
        patterns.insert(&id, Item::Table(entry));
        ids.push(id);
    }
    doc.insert("patterns", Item::Table(patterns));

    let mut pins = ArrayOfTables::new();
    pins.push(Table::from_iter([
        ("file", value("Cargo.toml")),
        ("package", value(cargo_ws.name.as_str())),
        ("patterns", value(string_array(&ids))),
    ]));
    doc.insert("pins", Item::ArrayOfTables(pins));
}

fn render_ver_yaml(selected: &[&DetectedPackage], options: &InitOptions) -> String {
    let mut out = String::new();
    if !options.owners.is_empty() {
        let _ = writeln!(out, "owners:");
        for owner in &options.owners {
            let _ = writeln!(out, "  - {}", yaml_scalar(owner));
        }
        out.push('\n');
    }
    if let Some((after, stage)) = cargo_lock_prepare(selected) {
        let joined_after = after.join(", ");
        let _ = writeln!(out, "prepare:");
        let _ = writeln!(out, "  after: [{joined_after}]");
        let _ = writeln!(out, "  stage: [{stage}]");
        out.push('\n');
    }
    let _ = writeln!(out, "packages:");
    for pkg in selected {
        let publisher = resolved_publisher(pkg, options);
        let _ = writeln!(out, "  - name: {}", yaml_scalar(&pkg.name));
        let _ = writeln!(out, "    path: {}", yaml_scalar(&pkg.path));
        if should_write_publisher(pkg, publisher) {
            let _ = writeln!(out, "    publisher: {}", yaml_scalar(publisher));
        }
        if let Some(registry) = resolved_registry(pkg, publisher, options) {
            let _ = writeln!(out, "    registry: {}", yaml_scalar(registry));
        }
        if let Some(pre) = &options.prerelease {
            let _ = writeln!(out, "    prerelease: {}", yaml_scalar(pre.as_str()));
        }
    }
    append_internal_pins_yaml(&mut out, selected);
    if options.packslip == PackslipMode::Enabled && !options.targets.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "packslip:");
        let _ = writeln!(out, "  manifest: .config/packslip.toml");
        let _ = writeln!(out, "  attest: true");
    }
    if !options.targets.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "assets:");
        if let Some(bin) = &options.asset_bin {
            let _ = writeln!(out, "  bin: {}", yaml_scalar(bin));
        }
        for target in &options.targets {
            let _ = writeln!(out, "  {}: {{}}", target.as_str());
        }
    }
    ensure_trailing_newline(out)
}

fn append_internal_pins_yaml(out: &mut String, selected: &[&DetectedPackage]) {
    let Some(cargo_ws) = selected
        .iter()
        .find(|pkg| pkg.path == "Cargo.toml" && !pkg.internal_pins.is_empty())
    else {
        return;
    };
    let _ = writeln!(out);
    let _ = writeln!(out, "patterns:");
    let mut ids = Vec::new();
    for pin in &cargo_ws.internal_pins {
        let id = format!("{}-requirement", pin.crate_name);
        let pattern_match = format!(
            r#"{name} = {{ path = "{path}", version = "={{version}}" }}"#,
            name = pin.crate_name,
            path = pin.member_path
        );
        let _ = writeln!(out, "  {id}:");
        let _ = writeln!(out, "    match: '{}'", pattern_match.replace('\'', "''"));
        let _ = writeln!(out, "    occurrences: once");
        let _ = writeln!(out, "    whole_line: true");
        ids.push(id);
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "pins:");
    let _ = writeln!(out, "  - file: Cargo.toml");
    let _ = writeln!(out, "    package: {}", yaml_scalar(&cargo_ws.name));
    let _ = writeln!(out, "    patterns: [{}]", ids.join(", "));
}

fn render_ver_jsonc(selected: &[&DetectedPackage], options: &InitOptions) -> Result<String> {
    let mut root = Map::new();
    if !options.owners.is_empty() {
        root.insert(
            "owners".to_owned(),
            JsonValue::Array(
                options
                    .owners
                    .iter()
                    .cloned()
                    .map(JsonValue::String)
                    .collect(),
            ),
        );
    }
    if let Some((after, stage)) = cargo_lock_prepare(selected) {
        let mut prepare = Map::new();
        prepare.insert(
            "after".to_owned(),
            JsonValue::Array(
                after
                    .iter()
                    .map(|item| JsonValue::String((*item).to_owned()))
                    .collect(),
            ),
        );
        prepare.insert(
            "stage".to_owned(),
            JsonValue::Array(vec![JsonValue::String(stage.to_owned())]),
        );
        root.insert("prepare".to_owned(), JsonValue::Object(prepare));
    }
    let packages = selected
        .iter()
        .map(|pkg| {
            let publisher = resolved_publisher(pkg, options);
            let mut map = Map::new();
            map.insert("name".to_owned(), JsonValue::String(pkg.name.clone()));
            map.insert("path".to_owned(), JsonValue::String(pkg.path.clone()));
            if should_write_publisher(pkg, publisher) {
                map.insert(
                    "publisher".to_owned(),
                    JsonValue::String(publisher.to_owned()),
                );
            }
            if let Some(registry) = resolved_registry(pkg, publisher, options) {
                map.insert(
                    "registry".to_owned(),
                    JsonValue::String(registry.to_owned()),
                );
            }
            if let Some(pre) = &options.prerelease {
                map.insert(
                    "prerelease".to_owned(),
                    JsonValue::String(pre.as_str().to_owned()),
                );
            }
            JsonValue::Object(map)
        })
        .collect();
    root.insert("packages".to_owned(), JsonValue::Array(packages));
    append_internal_pins_json(&mut root, selected);
    if options.packslip == PackslipMode::Enabled && !options.targets.is_empty() {
        let mut packslip = Map::new();
        packslip.insert(
            "manifest".to_owned(),
            JsonValue::String(".config/packslip.toml".to_owned()),
        );
        packslip.insert("attest".to_owned(), JsonValue::Bool(true));
        root.insert("packslip".to_owned(), JsonValue::Object(packslip));
    }
    if !options.targets.is_empty() {
        let mut assets = Map::new();
        if let Some(bin) = &options.asset_bin {
            assets.insert("bin".to_owned(), JsonValue::String(bin.clone()));
        }
        for target in &options.targets {
            assets.insert(target.as_str().to_owned(), JsonValue::Object(Map::new()));
        }
        root.insert("assets".to_owned(), JsonValue::Object(assets));
    }
    let rendered =
        serde_json::to_string_pretty(&JsonValue::Object(root)).context("serialize ver.jsonc")?;
    Ok(ensure_trailing_newline(rendered))
}

fn append_internal_pins_json(root: &mut Map<String, JsonValue>, selected: &[&DetectedPackage]) {
    let Some(cargo_ws) = selected
        .iter()
        .find(|pkg| pkg.path == "Cargo.toml" && !pkg.internal_pins.is_empty())
    else {
        return;
    };
    let mut patterns = Map::new();
    let mut ids = Vec::new();
    for pin in &cargo_ws.internal_pins {
        let id = format!("{}-requirement", pin.crate_name);
        let pattern_match = format!(
            r#"{name} = {{ path = "{path}", version = "={{version}}" }}"#,
            name = pin.crate_name,
            path = pin.member_path
        );
        let mut entry = Map::new();
        entry.insert("match".to_owned(), JsonValue::String(pattern_match));
        entry.insert(
            "occurrences".to_owned(),
            JsonValue::String("once".to_owned()),
        );
        entry.insert("whole_line".to_owned(), JsonValue::Bool(true));
        patterns.insert(id.clone(), JsonValue::Object(entry));
        ids.push(JsonValue::String(id));
    }
    root.insert("patterns".to_owned(), JsonValue::Object(patterns));
    let mut pin_entry = Map::new();
    pin_entry.insert(
        "file".to_owned(),
        JsonValue::String("Cargo.toml".to_owned()),
    );
    pin_entry.insert(
        "package".to_owned(),
        JsonValue::String(cargo_ws.name.clone()),
    );
    pin_entry.insert("patterns".to_owned(), JsonValue::Array(ids));
    root.insert(
        "pins".to_owned(),
        JsonValue::Array(vec![JsonValue::Object(pin_entry)]),
    );
}

/// Render a new `mise.toml` or surgically patch an existing `mise.toml` in
/// place with `toml_edit`, preserving comments, tasks, env vars, and other
/// tools.
///
/// # Errors
///
/// Returns an error when `existing` is invalid TOML or has a non-table `tools`
/// entry.
pub fn render_mise_toml(
    existing: Option<&str>,
    verctl_version: &str,
    packslip: PackslipMode,
) -> Result<String> {
    let mut doc = if let Some(raw) = existing {
        raw.parse::<DocumentMut>()
            .context("parse existing mise.toml")?
    } else {
        let mut starter = DocumentMut::new();
        starter.extend([
            ("min_version", value(DEFAULT_MISE_MIN_VERSION)),
            (
                "settings",
                Item::Table(Table::from_iter([
                    ("lockfile", value(true)),
                    ("locked", value(true)),
                ])),
            ),
        ]);
        starter
    };

    if !doc.contains_key("tools") {
        doc.insert("tools", Item::Table(Table::new()));
    }
    let Some(tools) = doc.get_mut("tools").and_then(Item::as_table_like_mut) else {
        bail!("existing mise.toml has a non-table [tools] entry");
    };

    let needs_verctl_update = tools
        .get(VERCTL_TOOL_KEY)
        .and_then(tool_version_of)
        .is_none_or(|current| current != verctl_version);
    if needs_verctl_update {
        tools.insert(
            VERCTL_TOOL_KEY,
            Item::Value(Value::InlineTable(lazy_tool_table(verctl_version, "ver"))),
        );
    }

    if packslip == PackslipMode::Enabled && !tools.contains_key(PACKSLIP_TOOL_KEY) {
        tools.insert(
            PACKSLIP_TOOL_KEY,
            Item::Value(Value::InlineTable(lazy_tool_table(
                DEFAULT_PACKSLIP_VERSION,
                "packslip",
            ))),
        );
    }

    Ok(ensure_trailing_newline(doc.to_string()))
}

fn tool_version_of(item: &Item) -> Option<&str> {
    item.as_str()
        .or_else(|| item.as_table_like()?.get("version")?.as_str())
}

fn lazy_tool_table(version: &str, bin: &str) -> InlineTable {
    let mut table = InlineTable::from_iter([
        ("version", Value::from(version)),
        ("lazy", Value::from(true)),
        ("lazy_bins", Value::Array(str_array(&[bin]))),
    ]);
    table.fmt();
    table
}

/// Render a thin `.github/workflows/release.yml` caller for `verctl`'s reusable
/// release workflow.
#[must_use]
pub fn render_release_workflow(inspection: &RepoInspection, options: &InitOptions) -> String {
    let uses_ref = match options.workflow_ref.as_deref() {
        Some(reference) if is_full_sha(reference) => {
            format!("{reference} # v{}", options.verctl_version)
        }
        Some(reference) => reference.to_owned(),
        None => format!(
            "v{} # Pin to a 40-character commit SHA",
            options.verctl_version
        ),
    };
    let branch = &inspection.default_branch;
    let header = formatdoc! {"
        name: Release

        on:
          push:
            branches: [{branch}]
          workflow_dispatch:

        concurrency:
          group: ${{{{ github.workflow }}}}-caller-${{{{ github.ref }}}}
          cancel-in-progress: false

        permissions: {{}}
    "};
    let job = formatdoc! {"
        jobs:
          release:
            permissions:
              contents: write
              pull-requests: write
              id-token: write
              attestations: write
            uses: victor-software-house/verctl/.github/workflows/release.yml@{uses_ref}
            secrets:
              app-client-id: ${{{{ secrets.CHANGESET_VERSION_APP_CLIENT_ID }}}}
              app-private-key: ${{{{ secrets.CHANGESET_VERSION_APP_PRIVATE_KEY }}}}
    "};
    let mut rendered = header;
    rendered.push('\n');
    rendered.push_str(&job);
    rendered
}

/// Render a minimal `.config/packslip.toml` manifest for binary releases.
#[must_use]
pub fn render_packslip_manifest(bin: &str) -> String {
    let mut doc = DocumentMut::new();
    doc.insert("bin", value(str_array(&[bin])));
    ensure_trailing_newline(doc.to_string())
}

/// Render a starter `.changeset/README.md` showing the repository's real
/// package name.
#[must_use]
pub fn render_changeset_readme(inspection: &RepoInspection) -> String {
    let example_pkg = inspection
        .packages
        .first()
        .map_or("package", |pkg| pkg.name.as_str());
    let quoted_pkg = yaml_scalar(example_pkg);
    formatdoc! {"
        # Changesets

        Add one `.changeset/<slug>.md` fragment on each pull request that ships a
        user-visible change:

        ```md
        ---
        {quoted_pkg}: patch
        ---

        Describe the change for the changelog.
        ```

        Run `ver check` to validate pending fragments and `ver bump --dry-run` to
        preview the next release.
    "}
}

fn is_full_sha(reference: &str) -> bool {
    reference.len() == 40 && reference.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn string_array(items: &[String]) -> Array {
    let mut array = Array::new();
    for item in items {
        array.push(item.as_str());
    }
    array
}

fn str_array(items: &[&str]) -> Array {
    let mut array = Array::new();
    for item in items {
        array.push(*item);
    }
    array
}

fn yaml_scalar(raw: &str) -> String {
    let needs_quotes = raw.is_empty()
        || raw.starts_with([
            '@', '*', '&', '!', '?', '-', ':', '{', '}', '[', ']', '#', ',', '|', '>', '\'', '"',
            '%', '`',
        ])
        || raw.contains(": ")
        || raw.contains('\n')
        || matches!(raw, "true" | "false" | "null" | "yes" | "no" | "on" | "off");
    if needs_quotes {
        format!(r#""{}""#, raw.replace('\\', r"\\").replace('"', r#"\""#))
    } else {
        raw.to_owned()
    }
}

fn ensure_trailing_newline(mut text: String) -> String {
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}
