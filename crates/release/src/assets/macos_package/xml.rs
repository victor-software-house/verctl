//! Pure XML/plist generators and parsers for declarative macOS packaging.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use anyhow::{Context, Result, bail, ensure};
use ctl_core::formatdoc;
use minijinja::Environment;
use verctl_core::config::IcloudEnvironment;

use crate::assets::SERVICEMANAGEMENT_TEMPLATE;

/// Validates that `team_id` is a 10-character uppercase ASCII alphanumeric
/// Apple Developer Team Identifier (`^[A-Z0-9]{10}$`).
///
/// # Errors
///
/// Returns an error when `team_id` does not match the 10-character format.
pub(super) fn validate_team_id(team_id: &str) -> Result<&str> {
    let trimmed = team_id.trim();
    ensure!(
        trimmed.len() == 10
            && trimmed
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit()),
        "invalid Apple Team ID {trimmed:?}: expected exactly 10 uppercase ASCII letters or digits"
    );
    Ok(trimmed)
}

/// Escapes XML special characters for text nodes and double-quoted attributes.
#[must_use]
pub(super) fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// Renders an `ExportOptions.plist` for `xcodebuild -exportArchive` from
/// runtime signing variables with zero hardcoded Team IDs.
///
/// # Errors
///
/// Returns an error when `team_id` fails [`validate_team_id`] or `profile_uuid`
/// is empty.
pub(super) fn render_export_options_plist(
    team_id: &str,
    bundle_id: &str,
    profile_uuid: &str,
    extra_profiles: &BTreeMap<String, String>,
    icloud_environment: Option<IcloudEnvironment>,
) -> Result<String> {
    let team_id = validate_team_id(team_id)?;
    let profile_uuid = profile_uuid.trim();
    ensure!(
        !profile_uuid.is_empty(),
        "MACOS_PROFILE_UUID is empty; cannot generate ExportOptions.plist"
    );
    let mut profiles = BTreeMap::new();
    profiles.insert(bundle_id.to_owned(), profile_uuid.to_owned());
    for (extra_bundle, extra_profile) in extra_profiles {
        profiles.insert(extra_bundle.clone(), extra_profile.clone());
    }
    let mut profile_entries = String::new();
    for (id, uuid) in &profiles {
        let _ = writeln!(profile_entries, "        <key>{}</key>", xml_escape(id));
        let _ = writeln!(
            profile_entries,
            "        <string>{}</string>",
            xml_escape(uuid)
        );
    }
    let icloud_block = icloud_environment.map_or_else(String::new, |env| {
        let mut out = String::new();
        let _ = writeln!(out, "    <key>iCloudContainerEnvironment</key>");
        let _ = writeln!(out, "    <string>{}</string>", xml_escape(env.as_str()));
        out
    });
    Ok(formatdoc! {r#"
        <?xml version="1.0" encoding="UTF-8"?>
        <!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
        <plist version="1.0">
        <dict>
            <key>method</key>
            <string>developer-id</string>
            <key>signingStyle</key>
            <string>manual</string>
            <key>teamID</key>
            <string>{team}</string>
            <key>signingCertificate</key>
            <string>Developer ID Application</string>
        {icloud}    <key>provisioningProfiles</key>
            <dict>
        {profiles}    </dict>
        </dict>
        </plist>
    "#,
        team = xml_escape(team_id),
        icloud = icloud_block,
        profiles = profile_entries,
    })
}

/// Renders a non-relocatable `arm64` macOS installer `Distribution` XML.
#[must_use]
pub(super) fn render_distribution_xml(
    title: &str,
    pkg_id: &str,
    component_pkg_filename: &str,
    min_os: &str,
) -> String {
    formatdoc! {r#"
        <?xml version="1.0" encoding="utf-8"?>
        <installer-gui-script minSpecVersion="2">
            <title>{title}</title>
            <options customize="never" require-scripts="false" hostArchitectures="arm64"/>
            <domains enable_localSystem="true"/>
            <allowed-os-versions>
                <os-version min="{min_os}"/>
            </allowed-os-versions>
            <choices-outline>
                <line choice="default">
                    <line choice="{pkg_id}"/>
                </line>
            </choices-outline>
            <choice id="default"/>
            <choice id="{pkg_id}" visible="false">
                <pkg-ref id="{pkg_id}"/>
            </choice>
            <pkg-ref id="{pkg_id}" version="0" onConclusion="none">{component}</pkg-ref>
        </installer-gui-script>
    "#,
        title = xml_escape(title),
        pkg_id = xml_escape(pkg_id),
        min_os = xml_escape(min_os),
        component = xml_escape(component_pkg_filename),
    }
}

/// Renders a built-in `com.apple.servicemanagement` `.mobileconfig` XML plist
/// bound to `team_id`.
///
/// # Errors
///
/// Returns an error when `team_id` fails [`validate_team_id`] or the template
/// fails to render.
pub(super) fn render_servicemanagement_mobileconfig(
    app_name: &str,
    bundle_id: &str,
    team_id: &str,
    display_name: Option<&str>,
    profile_uuid: &str,
    payload_uuid: &str,
) -> Result<String> {
    let team_id = validate_team_id(team_id)?;
    let title = display_name.unwrap_or(app_name);
    let profile_id = format!("{bundle_id}.servicemanagement");
    let rule_id = format!("{bundle_id}.servicemanagement.rule");
    let mut env = Environment::new();
    env.set_keep_trailing_newline(true);
    env.render_str(
        SERVICEMANAGEMENT_TEMPLATE,
        minijinja::context! {
            title => xml_escape(title),
            rule_id => xml_escape(&rule_id),
            payload_uuid => xml_escape(payload_uuid),
            team_id => xml_escape(team_id),
            profile_id => xml_escape(&profile_id),
            profile_uuid => xml_escape(profile_uuid),
        },
    )
    .context("render servicemanagement.mobileconfig template")
}

/// Converts a dot-separated plist key path such as
/// `PayloadContent.0.Rules.0.TeamIdentifier` into `PlistBuddy` colon syntax
/// `:PayloadContent:0:Rules:0:TeamIdentifier`.
///
/// # Errors
///
/// Returns an error when `dot_path` is empty or contains an empty segment.
pub(super) fn plist_buddy_key_path(dot_path: &str) -> Result<String> {
    let trimmed = dot_path.trim().trim_start_matches(':');
    ensure!(!trimmed.is_empty(), "team_key_path cannot be empty");
    let parts: Vec<&str> = trimmed.split(['.', ':']).collect();
    ensure!(
        parts.iter().all(|part| !part.is_empty()),
        "team_key_path {dot_path:?} contains an empty segment"
    );
    Ok(format!(":{}", parts.join(":")))
}

/// Extracts and validates the 10-character `TeamIdentifier` from `codesign -dv`
/// stdout/stderr streams.
///
/// # Errors
///
/// Returns an error when `TeamIdentifier=` is absent, `"not set"`, or fails
/// [`validate_team_id`].
pub(super) fn extract_team_identifier_from_codesign(stdout: &str, stderr: &str) -> Result<String> {
    let raw = stdout
        .lines()
        .chain(stderr.lines())
        .find_map(|line| line.trim().strip_prefix("TeamIdentifier="))
        .context("codesign output does not contain TeamIdentifier")?;
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("not set") {
        bail!("signed app has TeamIdentifier=not set; Developer ID signing is required");
    }
    Ok(validate_team_id(trimmed)?.to_owned())
}
