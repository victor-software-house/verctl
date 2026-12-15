//! Declarative post-build verification checks (`assets.<id>.macos.verify`):
//! icon presence, entitlements XML assertions, expanded `Distribution` XML,
//! and `.pkg` payload ownership via `pkgutil` and `lsbom`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use tempfile::TempDir;
use verctl_core::config::{
    DistributionCheck, EntitlementCheck, EntitlementMatcher, MacosVerify, PayloadOwnerCheck,
};
use verctl_core::process;

use super::super::commands::Commands;
use super::super::macos_signing::{SIGN_TIMEOUT, path_str};
use super::xml;

/// Parsed entitlement values extracted from `codesign -d --entitlements :-`
/// XML plist output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum EntitlementEntry {
    /// `<true/>` or `<false/>`.
    Bool(bool),
    /// `<string>...</string>` or `<integer>...</integer>`.
    Scalar(String),
    /// `<array><string>...</string>...</array>`.
    Array(Vec<String>),
}

/// Runs every declared `macos.verify` assertion against the built `.app` and
/// optional `.pkg` before any file is staged into the repository root.
///
/// # Errors
///
/// Returns an error naming the failing assertion when any declared check fails.
pub(super) fn run_verify(
    verify: &MacosVerify,
    app: &Path,
    pkg: Option<&Path>,
    commands: &Commands,
) -> Result<()> {
    if let Some(icon_name) = &verify.icon_name {
        verify_icon(app, icon_name, commands)?;
    }
    if !verify.entitlements.is_empty() {
        let argv = process::argv(&[
            "codesign",
            "-d",
            "--entitlements",
            "-",
            "--xml",
            path_str(app, "app bundle")?,
        ]);
        let output = commands
            .captured(&argv, SIGN_TIMEOUT)
            .with_context(|| format!("read entitlements from {}", app.display()))?;
        let entitlements = parse_entitlements_xml(&output.stdout)?;
        verify_entitlements(&entitlements, &verify.entitlements)?;
    }
    if verify.distribution.is_some() || !verify.payload_owners.is_empty() {
        let pkg_path = pkg.context("macos.verify requires a built .pkg")?;
        let expanded = TempDir::new().context("create pkg expand directory")?;
        let expand_dest = expanded.path().join("pkg");
        let expand = process::argv(&[
            "pkgutil",
            "--expand-full",
            path_str(pkg_path, "pkg")?,
            path_str(&expand_dest, "expand destination")?,
        ]);
        commands
            .inherit(&expand, SIGN_TIMEOUT)
            .with_context(|| format!("pkgutil --expand-full {}", pkg_path.display()))?;

        if let Some(dist_check) = &verify.distribution {
            let dist_path = expand_dest.join("Distribution");
            let xml = fs::read_to_string(&dist_path)
                .with_context(|| format!("read {}", dist_path.display()))?;
            verify_distribution_xml(&xml, dist_check)?;
        }
        if !verify.payload_owners.is_empty() {
            let list_argv =
                process::argv(&["pkgutil", "--payload-files", path_str(pkg_path, "pkg")?]);
            let payload_files = commands
                .limited(&list_argv, SIGN_TIMEOUT)
                .with_context(|| format!("pkgutil --payload-files {}", pkg_path.display()))?;
            let bom = find_component_bom(&expand_dest)?;
            let bom_argv = process::argv(&["lsbom", path_str(&bom, "Bom")?]);
            let lsbom_out = commands
                .limited(&bom_argv, SIGN_TIMEOUT)
                .with_context(|| format!("lsbom {}", bom.display()))?;
            verify_payload_owners(&payload_files, &lsbom_out, &verify.payload_owners)?;
        }
    }
    Ok(())
}

fn verify_icon(app: &Path, expected_icon: &str, commands: &Commands) -> Result<()> {
    let info_plist = app.join("Contents").join("Info.plist");
    ensure!(
        info_plist.is_file(),
        "verify.icon_name: {} is missing",
        info_plist.display()
    );
    let plist_argv = process::argv(&[
        "plutil",
        "-convert",
        "json",
        "-o",
        "-",
        path_str(&info_plist, "Info.plist")?,
    ]);
    let plist_json = commands
        .limited(&plist_argv, SIGN_TIMEOUT)
        .with_context(|| format!("plutil -convert json {}", info_plist.display()))?;
    verify_info_plist_icon_json(&plist_json, expected_icon)?;

    let assets_car = app.join("Contents").join("Resources").join("Assets.car");
    ensure!(
        assets_car.is_file(),
        "verify.icon_name: {} is missing",
        assets_car.display()
    );
    let assetutil_argv = process::argv(&[
        "xcrun",
        "assetutil",
        "--info",
        path_str(&assets_car, "Assets.car")?,
    ]);
    let car_json = commands
        .limited(&assetutil_argv, SIGN_TIMEOUT)
        .with_context(|| format!("xcrun assetutil --info {}", assets_car.display()))?;
    verify_assetutil_icon_json(&car_json, expected_icon)
}

/// Checks `CFBundleIconName` in `plutil -convert json` output of `Info.plist`.
///
/// # Errors
///
/// Returns an error when `CFBundleIconName` is missing or differs from
/// `expected_icon`.
pub(super) fn verify_info_plist_icon_json(json: &str, expected_icon: &str) -> Result<()> {
    let parsed: Value = serde_json::from_str(json).context("parse Info.plist JSON")?;
    let actual = parsed
        .get("CFBundleIconName")
        .and_then(Value::as_str)
        .context("Info.plist is missing string key CFBundleIconName")?;
    ensure!(
        actual == expected_icon,
        "Info.plist CFBundleIconName is {actual:?}, expected {expected_icon:?}"
    );
    Ok(())
}

/// Checks that `expected_icon` appears in `xcrun assetutil --info` JSON output.
///
/// # Errors
///
/// Returns an error when `Assets.car` does not list an asset named
/// `expected_icon`.
pub(super) fn verify_assetutil_icon_json(json: &str, expected_icon: &str) -> Result<()> {
    let parsed: Value = serde_json::from_str(json).context("parse assetutil --info JSON")?;
    let entries = parsed
        .as_array()
        .context("assetutil --info JSON is not an array")?;
    let found = entries.iter().any(|entry| {
        entry.get("Name").and_then(Value::as_str) == Some(expected_icon)
            || entry.get("RenditionName").and_then(Value::as_str) == Some(expected_icon)
    });
    ensure!(
        found,
        "Assets.car does not contain icon asset {expected_icon:?}"
    );
    Ok(())
}

/// Parses a top-level `<dict>` from `codesign -d --entitlements - --xml`
/// output.
///
/// # Errors
///
/// Returns an error when the input does not contain a `<dict>...</dict>` body.
pub(super) fn parse_entitlements_xml(xml: &str) -> Result<BTreeMap<String, EntitlementEntry>> {
    let start = xml
        .find("<dict>")
        .context("entitlements XML does not contain <dict>")?
        + "<dict>".len();
    let end = xml
        .rfind("</dict>")
        .context("entitlements XML does not contain </dict>")?;
    ensure!(end >= start, "malformed <dict> in entitlements XML");
    let mut cursor = &xml[start..end];
    let mut map = BTreeMap::new();
    while let Some(key_pos) = cursor.find("<key>") {
        let after_key = &cursor[key_pos + "<key>".len()..];
        let key_end = after_key
            .find("</key>")
            .context("unterminated <key> in entitlements XML")?;
        let key = unescape_xml(after_key[..key_end].trim());
        let rest = after_key[key_end + "</key>".len()..].trim_start();
        let (value, remaining) = parse_plist_entry(rest)?;
        map.insert(key, value);
        cursor = remaining;
    }
    Ok(map)
}

fn parse_plist_entry(input: &str) -> Result<(EntitlementEntry, &str)> {
    if let Some(rest) = input.strip_prefix("<true/>") {
        return Ok((EntitlementEntry::Bool(true), rest));
    }
    if let Some(rest) = input.strip_prefix("<false/>") {
        return Ok((EntitlementEntry::Bool(false), rest));
    }
    if let Some(after) = input.strip_prefix("<string>") {
        let end = after
            .find("</string>")
            .context("unterminated <string> in entitlements XML")?;
        return Ok((
            EntitlementEntry::Scalar(unescape_xml(&after[..end])),
            &after[end + "</string>".len()..],
        ));
    }
    if let Some(after) = input.strip_prefix("<integer>") {
        let end = after
            .find("</integer>")
            .context("unterminated <integer> in entitlements XML")?;
        return Ok((
            EntitlementEntry::Scalar(after[..end].trim().to_owned()),
            &after[end + "</integer>".len()..],
        ));
    }
    if let Some(rest) = input.strip_prefix("<array/>") {
        return Ok((EntitlementEntry::Array(Vec::new()), rest));
    }
    if let Some(after) = input.strip_prefix("<array>") {
        let end = after
            .find("</array>")
            .context("unterminated <array> in entitlements XML")?;
        let body = &after[..end];
        let mut items = Vec::new();
        let mut slice = body;
        while let Some(pos) = slice.find("<string>") {
            let item_start = &slice[pos + "<string>".len()..];
            let item_end = item_start
                .find("</string>")
                .context("unterminated <string> inside <array>")?;
            items.push(unescape_xml(&item_start[..item_end]));
            slice = &item_start[item_end + "</string>".len()..];
        }
        return Ok((
            EntitlementEntry::Array(items),
            &after[end + "</array>".len()..],
        ));
    }
    bail!(
        "unsupported entitlement plist value starting with {:?}",
        &input[..input.len().min(32)]
    )
}

fn unescape_xml(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", r#"""#)
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Evaluates every [`EntitlementCheck`] against parsed entitlements.
///
/// # Errors
///
/// Returns an error naming the failing entitlement key and mismatch.
pub(super) fn verify_entitlements(
    actual: &BTreeMap<String, EntitlementEntry>,
    checks: &[EntitlementCheck],
) -> Result<()> {
    for check in checks {
        let matcher = check
            .matcher()
            .with_context(|| format!("entitlement {:?} has invalid matcher", check.key))?;
        let value = actual
            .get(&check.key)
            .with_context(|| format!("missing required entitlement {:?}", check.key))?;
        match matcher {
            EntitlementMatcher::Present => match value {
                EntitlementEntry::Bool(_) => {}
                EntitlementEntry::Scalar(text) => ensure!(
                    !text.trim().is_empty(),
                    "entitlement {:?} is present but empty",
                    check.key
                ),
                EntitlementEntry::Array(items) => ensure!(
                    !items.is_empty(),
                    "entitlement {:?} is present but empty array",
                    check.key
                ),
            },
            EntitlementMatcher::Equals(expected) => match value {
                EntitlementEntry::Bool(flag) => {
                    let actual_str = if *flag { "true" } else { "false" };
                    ensure!(
                        actual_str == expected,
                        "entitlement {:?} is {actual_str:?}, expected {expected:?}",
                        check.key
                    );
                }
                EntitlementEntry::Scalar(text) => ensure!(
                    text == expected,
                    "entitlement {:?} is {text:?}, expected {expected:?}",
                    check.key
                ),
                EntitlementEntry::Array(items) => bail!(
                    "entitlement {:?} is array {items:?}, expected scalar {expected:?}",
                    check.key
                ),
            },
            EntitlementMatcher::ExactSingleList(expected) => match value {
                EntitlementEntry::Array(items) => ensure!(
                    items.len() == 1 && items[0] == expected,
                    "entitlement {:?} is {items:?}, expected single-element list [{expected:?}]",
                    check.key
                ),
                other @ (EntitlementEntry::Bool(_) | EntitlementEntry::Scalar(_)) => bail!(
                    "entitlement {:?} is {other:?}, expected single-element list [{expected:?}]",
                    check.key
                ),
            },
            EntitlementMatcher::SuffixMatch(suffix) => {
                let found = match value {
                    EntitlementEntry::Scalar(text) => text.ends_with(suffix),
                    EntitlementEntry::Array(items) => {
                        items.iter().any(|item| item.ends_with(suffix))
                    }
                    EntitlementEntry::Bool(_) => false,
                };
                ensure!(
                    found,
                    "entitlement {:?} ({value:?}) has no entry ending with {suffix:?}",
                    check.key
                );
            }
        }
    }
    Ok(())
}

/// Evaluates a [`DistributionCheck`] against expanded `.pkg` `Distribution`
/// XML.
///
/// # Errors
///
/// Returns an error when any declared attribute or element assertion fails.
pub(super) fn verify_distribution_xml(xml: &str, check: &DistributionCheck) -> Result<()> {
    if let Some(expected_title) = &check.title {
        let title_tag = format!("<title>{}</title>", xml::xml_escape(expected_title));
        ensure!(
            xml.contains(&title_tag),
            "Distribution XML is missing expected {title_tag}"
        );
    }
    let arch_attr = format!(r#"hostArchitectures="{}""#, check.host_architectures);
    ensure!(
        xml.contains(&arch_attr),
        "Distribution XML is missing {arch_attr}"
    );
    if check.require_local_system {
        ensure!(
            xml.contains(r#"enable_localSystem="true""#),
            r#"Distribution XML is missing enable_localSystem="true""#
        );
    }
    if let Some(min_os) = &check.min_os {
        let min_attr = format!(r#"min="{min_os}""#);
        ensure!(
            xml.contains("<allowed-os-versions>") && xml.contains(&min_attr),
            "Distribution XML is missing <allowed-os-versions> with {min_attr}"
        );
    }
    Ok(())
}

/// Evaluates every [`PayloadOwnerCheck`] against `pkgutil --payload-files` and
/// `lsbom` output.
///
/// # Errors
///
/// Returns an error naming any missing payload file or mismatched owner/mode.
pub(super) fn verify_payload_owners(
    payload_files: &str,
    lsbom_output: &str,
    checks: &[PayloadOwnerCheck],
) -> Result<()> {
    let listed: Vec<&str> = payload_files.lines().map(str::trim).collect();
    let mut bom_entries: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
    for line in lsbom_output.lines() {
        let mut fields = line.split('\t');
        let (Some(path), Some(mode), Some(uid_gid)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        bom_entries.insert(path.trim(), (mode.trim(), uid_gid.trim()));
    }
    for check in checks {
        ensure!(
            listed.contains(&check.path.as_str()),
            "payload path {:?} is missing from pkgutil --payload-files",
            check.path
        );
        let (actual_mode, actual_owner) = bom_entries
            .get(check.path.as_str())
            .copied()
            .with_context(|| {
                format!("payload path {:?} is missing from lsbom output", check.path)
            })?;
        let expected_owner = normalize_owner(&check.owner);
        ensure!(
            actual_owner == expected_owner && actual_mode == check.mode,
            "payload {:?} has {actual_owner} {actual_mode}, expected {} {}",
            check.path,
            check.owner,
            check.mode
        );
    }
    Ok(())
}

fn normalize_owner(owner: &str) -> String {
    match owner.trim() {
        "root:wheel" | "root/wheel" | "0:0" | "0/0" => "0/0".to_owned(),
        other => other.replace(':', "/"),
    }
}

fn find_component_bom(expand_dir: &Path) -> Result<PathBuf> {
    let direct = expand_dir.join("Bom");
    if direct.is_file() {
        return Ok(direct);
    }
    for entry in
        fs::read_dir(expand_dir).with_context(|| format!("read {}", expand_dir.display()))?
    {
        let entry = entry.with_context(|| format!("list {}", expand_dir.display()))?;
        let candidate = entry.path().join("Bom");
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    bail!(
        "no component Bom file found under expanded pkg directory {}",
        expand_dir.display()
    )
}
