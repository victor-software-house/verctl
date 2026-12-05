//! Boundary validation rules for declarative macOS packaging under
//! `assets.<id>.macos`.

use std::path::{Component, Path};

use crate::asset_rules::{AssetFormat, MacosSigning, RAW_FILE_PLACEHOLDERS, target_os};
use crate::config::{
    AssetTarget, MacosBundle, MacosMobileconfig, MacosPackage, MacosPkg, MacosVerify, MacosXcode,
};

/// Returns the first validation problem on `assets.<id>.macos`, or `None` when
/// valid.
#[must_use]
pub fn macos_package_problem(id: &str, spec: &AssetTarget) -> Option<String> {
    let macos = spec.macos.as_ref()?;
    if spec.external {
        return Some(format!(
            "assets.{id}.macos cannot be set when external is true"
        ));
    }
    if spec.format != AssetFormat::Raw {
        return Some(format!(
            "assets.{id}.macos requires format: raw (got {})",
            spec.format
        ));
    }
    if !spec.macos_signing.is_enabled() {
        return Some(format!(
            "assets.{id}.macos requires macos_signing to be app or installer"
        ));
    }
    let os = target_os(id, spec);
    if !matches!(os, Some("darwin" | "macos")) {
        return Some(format!(
            "assets.{id}.macos is valid only for macOS targets (os: darwin or macos)"
        ));
    }
    if spec.file.is_some() {
        return Some(format!(
            "assets.{id}.file cannot be set beside macos; omit file or use outputs"
        ));
    }
    if spec.name.is_some() {
        return Some(format!(
            "assets.{id}.name cannot be set beside macos; set pkg_name, mobileconfig.name, or outputs"
        ));
    }
    validate_package_body(id, spec.macos_signing, macos)
}

fn validate_package_body(id: &str, signing: MacosSigning, macos: &MacosPackage) -> Option<String> {
    match (&macos.bundle, &macos.xcode) {
        (None, None) => {
            return Some(format!(
                "assets.{id}.macos must declare either `bundle` (Tier 2) or `xcode` (Tier 3)"
            ));
        }
        (Some(_), Some(_)) => {
            return Some(format!(
                "assets.{id}.macos cannot declare both `bundle` and `xcode`"
            ));
        }
        (Some(bundle), None) => {
            if let Some(problem) = validate_bundle(id, bundle) {
                return Some(problem);
            }
        }
        (None, Some(xcode)) => {
            if let Some(problem) = validate_xcode(id, xcode) {
                return Some(problem);
            }
        }
    }
    if let Some(pkg) = &macos.pkg {
        if signing != MacosSigning::Installer {
            return Some(format!(
                "assets.{id}.macos.pkg requires macos_signing: installer"
            ));
        }
        if let Some(problem) = validate_pkg(id, pkg) {
            return Some(problem);
        }
    }
    if let Some(mc) = &macos.mobileconfig
        && let Some(problem) = validate_mobileconfig(id, mc)
    {
        return Some(problem);
    }
    if let Some(verify) = &macos.verify
        && let Some(problem) = validate_verify(id, macos, verify)
    {
        return Some(problem);
    }
    None
}

fn validate_plain_name(value: &str, key: &str) -> Option<String> {
    if value.trim().is_empty() || value == "." || value == ".." || value.contains(['/', '\\']) {
        return Some(format!(
            "{key} ({value:?}) must be one plain name with no / or \\"
        ));
    }
    None
}

fn validate_non_empty(value: &str, key: &str) -> Option<String> {
    if value.trim().is_empty() {
        return Some(format!("{key} cannot be empty"));
    }
    None
}

fn validate_bundle(id: &str, bundle: &MacosBundle) -> Option<String> {
    if let Some(problem) = validate_plain_name(
        &bundle.app_name,
        &format!("assets.{id}.macos.bundle.app_name"),
    ) {
        return Some(problem);
    }
    if let Some(problem) = validate_non_empty(
        &bundle.bundle_id,
        &format!("assets.{id}.macos.bundle.bundle_id"),
    ) {
        return Some(problem);
    }
    if let Some(problem) =
        validate_binary_template(&bundle.binary, &format!("assets.{id}.macos.bundle.binary"))
    {
        return Some(problem);
    }
    if let Some(problem) = validate_non_empty(
        &bundle.icon_name,
        &format!("assets.{id}.macos.bundle.icon_name"),
    ) {
        return Some(problem);
    }
    if let Some(problem) = validate_non_empty(
        &bundle.deployment_target,
        &format!("assets.{id}.macos.bundle.deployment_target"),
    ) {
        return Some(problem);
    }
    validate_non_empty(
        &bundle.app_identity,
        &format!("assets.{id}.macos.bundle.app_identity"),
    )
}

fn validate_binary_template(template: &str, key: &str) -> Option<String> {
    if let Some(problem) = validate_non_empty(template, key) {
        return Some(problem);
    }
    let rest = RAW_FILE_PLACEHOLDERS
        .iter()
        .fold(template.to_owned(), |rest, placeholder| {
            rest.replace(placeholder, "")
        });
    if rest.contains(['{', '}']) {
        return Some(format!(
            "{key} has a '{{' or '}}' that is not {}",
            RAW_FILE_PLACEHOLDERS.join(", ")
        ));
    }
    let path = Path::new(template);
    if path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Some(format!("{key} must stay inside the repository"));
    }
    if template.ends_with('/') || path.file_name().is_none() {
        return Some(format!("{key} must name a file, not a directory"));
    }
    None
}

fn validate_xcode(id: &str, xcode: &MacosXcode) -> Option<String> {
    if let Some(problem) =
        validate_non_empty(&xcode.scheme, &format!("assets.{id}.macos.xcode.scheme"))
    {
        return Some(problem);
    }
    if let Some(problem) = validate_non_empty(
        &xcode.bundle_id,
        &format!("assets.{id}.macos.xcode.bundle_id"),
    ) {
        return Some(problem);
    }
    if let Some(app_name) = &xcode.app_name
        && let Some(problem) =
            validate_plain_name(app_name, &format!("assets.{id}.macos.xcode.app_name"))
    {
        return Some(problem);
    }
    if let Some(problem) = validate_plain_name(
        xcode.resolved_app_name(),
        &format!("assets.{id}.macos.xcode.scheme"),
    ) {
        return Some(problem);
    }
    if let Some(problem) = validate_non_empty(
        &xcode.team_setting,
        &format!("assets.{id}.macos.xcode.team_setting"),
    ) {
        return Some(problem);
    }
    if let Some(problem) = validate_non_empty(
        &xcode.profile_uuid_setting,
        &format!("assets.{id}.macos.xcode.profile_uuid_setting"),
    ) {
        return Some(problem);
    }
    for (bundle_id, profile) in &xcode.extra_profiles {
        if let Some(problem) = validate_non_empty(
            bundle_id,
            &format!("assets.{id}.macos.xcode.extra_profiles key"),
        ) {
            return Some(problem);
        }
        if let Some(problem) = validate_non_empty(
            profile,
            &format!("assets.{id}.macos.xcode.extra_profiles[{bundle_id:?}]"),
        ) {
            return Some(problem);
        }
    }
    validate_non_empty(
        &xcode.app_identity,
        &format!("assets.{id}.macos.xcode.app_identity"),
    )
}

fn validate_pkg(id: &str, pkg: &MacosPkg) -> Option<String> {
    if let Some(problem) = validate_non_empty(
        &pkg.identifier,
        &format!("assets.{id}.macos.pkg.identifier"),
    ) {
        return Some(problem);
    }
    if let Some(name) = &pkg.pkg_name {
        let key = format!("assets.{id}.macos.pkg.pkg_name");
        if let Some(problem) = validate_plain_name(name, &key) {
            return Some(problem);
        }
        if !Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pkg"))
        {
            return Some(format!("{key} ({name:?}) must end in .pkg"));
        }
    }
    if let Some(problem) = validate_non_empty(
        &pkg.installer_identity,
        &format!("assets.{id}.macos.pkg.installer_identity"),
    ) {
        return Some(problem);
    }
    if let Some(problem) = validate_non_empty(&pkg.min_os, &format!("assets.{id}.macos.pkg.min_os"))
    {
        return Some(problem);
    }
    for (index, payload) in pkg.extra_payload.iter().enumerate() {
        let dest_key = format!("assets.{id}.macos.pkg.extra_payload[{index}].dest");
        if let Some(problem) = validate_payload_dest(&payload.dest, &dest_key) {
            return Some(problem);
        }
        let mode_key = format!("assets.{id}.macos.pkg.extra_payload[{index}].mode");
        if let Some(problem) = validate_octal_mode(&payload.mode, &mode_key) {
            return Some(problem);
        }
    }
    None
}

fn validate_payload_dest(dest: &Path, key: &str) -> Option<String> {
    if dest.as_os_str().is_empty() {
        return Some(format!("{key} cannot be empty"));
    }
    if dest.is_absolute()
        || dest
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Some(format!(
            "{key} must be a relative path under the package root with no `..`"
        ));
    }
    if dest.file_name().is_none() {
        return Some(format!("{key} must name a file, not a directory"));
    }
    None
}

fn validate_octal_mode(mode: &str, key: &str) -> Option<String> {
    let valid_len = matches!(mode.len(), 3 | 4);
    let valid_digits = mode.bytes().all(|byte| matches!(byte, b'0'..=b'7'));
    if !valid_len || !valid_digits {
        return Some(format!(
            r#"{key} ({mode:?}) must be a 3- or 4-digit octal file mode such as "0644""#
        ));
    }
    None
}

fn validate_mobileconfig(id: &str, mc: &MacosMobileconfig) -> Option<String> {
    let key = format!("assets.{id}.macos.mobileconfig");
    match (&mc.template, &mc.team_key_path, &mc.display_name) {
        (Some(_), None, _) => {
            return Some(format!(
                "{key}.team_key_path is required when `template` is set"
            ));
        }
        (Some(_), Some(path), Some(_)) => {
            if path.trim().is_empty() {
                return Some(format!("{key}.team_key_path cannot be empty"));
            }
            return Some(format!(
                "{key}.display_name cannot be set beside `template`"
            ));
        }
        (Some(_), Some(path), None) => {
            if path.trim().is_empty() {
                return Some(format!("{key}.team_key_path cannot be empty"));
            }
        }
        (None, Some(_), _) => {
            return Some(format!("{key}.team_key_path requires `template` to be set"));
        }
        (None, None, Some(display_name)) => {
            if display_name.trim().is_empty() {
                return Some(format!("{key}.display_name cannot be empty"));
            }
        }
        (None, None, None) => {}
    }
    if let Some(name) = &mc.name {
        let name_key = format!("{key}.name");
        if let Some(problem) = validate_plain_name(name, &name_key) {
            return Some(problem);
        }
        if !Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mobileconfig"))
        {
            return Some(format!("{name_key} ({name:?}) must end in .mobileconfig"));
        }
    }
    None
}

fn validate_verify(id: &str, macos: &MacosPackage, verify: &MacosVerify) -> Option<String> {
    if let Some(icon) = &verify.icon_name
        && icon.trim().is_empty()
    {
        return Some(format!(
            "assets.{id}.macos.verify.icon_name cannot be empty"
        ));
    }
    for (index, check) in verify.entitlements.iter().enumerate() {
        let key = format!("assets.{id}.macos.verify.entitlements[{index}]");
        if check.key.trim().is_empty() {
            return Some(format!("{key}.key cannot be empty"));
        }
        if check.matcher().is_none() {
            return Some(format!(
                "{key} must set exactly one of `present: true`, `equals`, `exact_single_list`, or `suffix_match`"
            ));
        }
    }
    if let Some(dist) = &verify.distribution {
        if macos.pkg.is_none() {
            return Some(format!(
                "assets.{id}.macos.verify.distribution requires `macos.pkg` to be configured"
            ));
        }
        if dist.host_architectures.trim().is_empty() {
            return Some(format!(
                "assets.{id}.macos.verify.distribution.host_architectures cannot be empty"
            ));
        }
        if let Some(title) = &dist.title
            && title.trim().is_empty()
        {
            return Some(format!(
                "assets.{id}.macos.verify.distribution.title cannot be empty"
            ));
        }
        if let Some(min_os) = &dist.min_os
            && min_os.trim().is_empty()
        {
            return Some(format!(
                "assets.{id}.macos.verify.distribution.min_os cannot be empty"
            ));
        }
    }
    if !verify.payload_owners.is_empty() && macos.pkg.is_none() {
        return Some(format!(
            "assets.{id}.macos.verify.payload_owners requires `macos.pkg` to be configured"
        ));
    }
    for (index, owner_check) in verify.payload_owners.iter().enumerate() {
        let key = format!("assets.{id}.macos.verify.payload_owners[{index}]");
        if owner_check.path.trim().is_empty() {
            return Some(format!("{key}.path cannot be empty"));
        }
        if owner_check.owner.trim().is_empty() {
            return Some(format!("{key}.owner cannot be empty"));
        }
        if owner_check.mode.trim().is_empty()
            || !owner_check
                .mode
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'7'))
        {
            return Some(format!(
                r#"{key}.mode ({:?}) must be an octal mode string such as "100644""#,
                owner_check.mode
            ));
        }
    }
    None
}

#[cfg(test)]
mod tests;
