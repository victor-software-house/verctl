//! Boundary validation rules for declarative macOS packaging under
//! `assets.<id>.macos`.

use std::path::{Component, Path};

use ctl_core::text::StrExt;

use crate::{
    asset_rules::{AssetFormat, MacosSigning, RAW_FILE_PLACEHOLDERS, check_rule, target_os},
    config::{
        AssetTarget, MacosBundle, MacosMobileconfig, MacosPackage, MacosPkg, MacosVerify,
        MacosXcode,
    },
};

/// Returns the first validation problem on `assets.<id>.macos`, or `None` when
/// valid.
#[must_use]
pub fn macos_package_problem(id: &str, spec: &AssetTarget) -> Option<String> {
    let macos = spec.macos.as_ref()?;
    validate_macos_package(id, spec, macos).err()
}

fn validate_macos_package(
    id: &str,
    spec: &AssetTarget,
    macos: &MacosPackage,
) -> Result<(), String> {
    check_rule!(!spec.external, || {
        format!("assets.{id}.macos cannot be set when external is true")
    })?;
    check_rule!(spec.format == AssetFormat::Raw, || {
        format!(
            "assets.{id}.macos requires format: raw (got {})",
            spec.format
        )
    })?;
    check_rule!(spec.macos_signing.is_enabled(), || {
        format!("assets.{id}.macos requires macos_signing to be app or installer")
    })?;
    let os = target_os(id, spec);
    check_rule!(matches!(os, Some("darwin" | "macos")), || {
        format!("assets.{id}.macos is valid only for macOS targets (os: darwin or macos)")
    })?;
    check_rule!(spec.file.is_none(), || {
        format!("assets.{id}.file cannot be set beside macos; omit file or use outputs")
    })?;
    check_rule!(spec.name.is_none(), || {
        format!(
            "assets.{id}.name cannot be set beside macos; set pkg_name, mobileconfig.name, or outputs"
        )
    })?;
    validate_package_body(id, spec.macos_signing, macos)
}

fn validate_package_body(
    id: &str,
    signing: MacosSigning,
    macos: &MacosPackage,
) -> Result<(), String> {
    match (&macos.bundle, &macos.xcode) {
        (None, None) => {
            return Err(format!(
                "assets.{id}.macos must declare either `bundle` (Tier 2) or `xcode` (Tier 3)"
            ));
        }
        (Some(_), Some(_)) => {
            return Err(format!(
                "assets.{id}.macos cannot declare both `bundle` and `xcode`"
            ));
        }
        (Some(bundle), None) => validate_bundle(id, bundle)?,
        (None, Some(xcode)) => validate_xcode(id, xcode)?,
    }
    if let Some(pkg) = &macos.pkg {
        check_rule!(signing == MacosSigning::Installer, || {
            format!("assets.{id}.macos.pkg requires macos_signing: installer")
        })?;
        validate_pkg(id, pkg)?;
    }
    if let Some(mc) = &macos.mobileconfig {
        validate_mobileconfig(id, mc)?;
    }
    if let Some(verify) = &macos.verify {
        validate_verify(id, macos, verify)?;
    }
    Ok(())
}

fn validate_plain_name(value: &str, key: &str) -> Result<(), String> {
    check_rule!(
        !value.is_blank() && value != "." && value != ".." && !value.contains(['/', '\\']),
        || format!("{key} ({value:?}) must be one plain name with no / or \\"),
    )
}

fn validate_non_empty(value: &str, key: &str) -> Result<(), String> {
    check_rule!(!value.is_blank(), || format!("{key} cannot be empty"))
}

fn validate_bundle(id: &str, bundle: &MacosBundle) -> Result<(), String> {
    validate_plain_name(
        &bundle.app_name,
        &format!("assets.{id}.macos.bundle.app_name"),
    )?;
    validate_non_empty(
        &bundle.bundle_id,
        &format!("assets.{id}.macos.bundle.bundle_id"),
    )?;
    validate_binary_template(&bundle.binary, &format!("assets.{id}.macos.bundle.binary"))?;
    validate_non_empty(
        &bundle.icon_name,
        &format!("assets.{id}.macos.bundle.icon_name"),
    )?;
    validate_non_empty(
        &bundle.deployment_target,
        &format!("assets.{id}.macos.bundle.deployment_target"),
    )?;
    validate_non_empty(
        &bundle.app_identity,
        &format!("assets.{id}.macos.bundle.app_identity"),
    )
}

fn validate_binary_template(template: &str, key: &str) -> Result<(), String> {
    validate_non_empty(template, key)?;
    let rest = RAW_FILE_PLACEHOLDERS
        .iter()
        .fold(template.to_owned(), |rest, placeholder| {
            rest.replace(placeholder, "")
        });
    check_rule!(!rest.contains(['{', '}']), || {
        format!(
            "{key} has a '{{' or '}}' that is not {}",
            RAW_FILE_PLACEHOLDERS.join(", ")
        )
    })?;
    let path = Path::new(template);
    check_rule!(
        !path.is_absolute()
            && !path
                .components()
                .any(|part| matches!(part, Component::ParentDir)),
        || format!("{key} must stay inside the repository"),
    )?;
    check_rule!(
        !template.ends_with('/') && path.file_name().is_some(),
        || format!("{key} must name a file, not a directory"),
    )
}

fn validate_xcode(id: &str, xcode: &MacosXcode) -> Result<(), String> {
    validate_non_empty(&xcode.scheme, &format!("assets.{id}.macos.xcode.scheme"))?;
    validate_non_empty(
        &xcode.bundle_id,
        &format!("assets.{id}.macos.xcode.bundle_id"),
    )?;
    if let Some(app_name) = &xcode.app_name {
        validate_plain_name(app_name, &format!("assets.{id}.macos.xcode.app_name"))?;
    }
    validate_plain_name(
        xcode.resolved_app_name(),
        &format!("assets.{id}.macos.xcode.scheme"),
    )?;
    validate_non_empty(
        &xcode.team_setting,
        &format!("assets.{id}.macos.xcode.team_setting"),
    )?;
    validate_non_empty(
        &xcode.profile_uuid_setting,
        &format!("assets.{id}.macos.xcode.profile_uuid_setting"),
    )?;
    for (bundle_id, profile) in &xcode.extra_profiles {
        validate_non_empty(
            bundle_id,
            &format!("assets.{id}.macos.xcode.extra_profiles key"),
        )?;
        validate_non_empty(
            profile,
            &format!("assets.{id}.macos.xcode.extra_profiles[{bundle_id:?}]"),
        )?;
    }
    validate_non_empty(
        &xcode.app_identity,
        &format!("assets.{id}.macos.xcode.app_identity"),
    )
}

fn validate_pkg(id: &str, pkg: &MacosPkg) -> Result<(), String> {
    validate_non_empty(
        &pkg.identifier,
        &format!("assets.{id}.macos.pkg.identifier"),
    )?;
    if let Some(name) = &pkg.pkg_name {
        let key = format!("assets.{id}.macos.pkg.pkg_name");
        validate_plain_name(name, &key)?;
        check_rule!(
            Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("pkg")),
            || format!("{key} ({name:?}) must end in .pkg"),
        )?;
    }
    validate_non_empty(
        &pkg.installer_identity,
        &format!("assets.{id}.macos.pkg.installer_identity"),
    )?;
    validate_non_empty(&pkg.min_os, &format!("assets.{id}.macos.pkg.min_os"))?;
    for (index, payload) in pkg.extra_payload.iter().enumerate() {
        let dest_key = format!("assets.{id}.macos.pkg.extra_payload[{index}].dest");
        validate_payload_dest(&payload.dest, &dest_key)?;
        let mode_key = format!("assets.{id}.macos.pkg.extra_payload[{index}].mode");
        validate_octal_mode(&payload.mode, &mode_key)?;
    }
    Ok(())
}

fn validate_payload_dest(dest: &Path, key: &str) -> Result<(), String> {
    check_rule!(!dest.as_os_str().is_empty(), || {
        format!("{key} cannot be empty")
    })?;
    check_rule!(
        !dest.is_absolute()
            && !dest
                .components()
                .any(|part| matches!(part, Component::ParentDir)),
        || format!("{key} must be a relative path under the package root with no `..`"),
    )?;
    check_rule!(dest.file_name().is_some(), || {
        format!("{key} must name a file, not a directory")
    })
}

fn validate_octal_mode(mode: &str, key: &str) -> Result<(), String> {
    let valid_len = matches!(mode.len(), 3 | 4);
    let valid_digits = mode.bytes().all(|byte| matches!(byte, b'0'..=b'7'));
    check_rule!(valid_len && valid_digits, || {
        format!(r#"{key} ({mode:?}) must be a 3- or 4-digit octal file mode such as "0644""#)
    })
}

fn validate_mobileconfig(id: &str, mc: &MacosMobileconfig) -> Result<(), String> {
    let key = format!("assets.{id}.macos.mobileconfig");
    match (&mc.template, &mc.team_key_path, &mc.display_name) {
        (Some(_), None, _) => {
            return Err(format!(
                "{key}.team_key_path is required when `template` is set"
            ));
        }
        (Some(_), Some(path), Some(_)) => {
            validate_non_empty(path, &format!("{key}.team_key_path"))?;
            return Err(format!(
                "{key}.display_name cannot be set beside `template`"
            ));
        }
        (Some(_), Some(path), None) => {
            validate_non_empty(path, &format!("{key}.team_key_path"))?;
        }
        (None, Some(_), _) => {
            return Err(format!("{key}.team_key_path requires `template` to be set"));
        }
        (None, None, Some(display_name)) => {
            validate_non_empty(display_name, &format!("{key}.display_name"))?;
        }
        (None, None, None) => {}
    }
    if let Some(name) = &mc.name {
        let name_key = format!("{key}.name");
        validate_plain_name(name, &name_key)?;
        check_rule!(
            Path::new(name)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("mobileconfig")),
            || format!("{name_key} ({name:?}) must end in .mobileconfig"),
        )?;
    }
    Ok(())
}

fn validate_verify(id: &str, macos: &MacosPackage, verify: &MacosVerify) -> Result<(), String> {
    if let Some(icon) = &verify.icon_name {
        validate_non_empty(icon, &format!("assets.{id}.macos.verify.icon_name"))?;
    }
    for (index, check) in verify.entitlements.iter().enumerate() {
        let key = format!("assets.{id}.macos.verify.entitlements[{index}]");
        validate_non_empty(&check.key, &format!("{key}.key"))?;
        check_rule!(check.matcher().is_some(), || {
            format!(
                "{key} must set exactly one of `present: true`, `equals`, `exact_single_list`, or `suffix_match`"
            )
        })?;
    }
    if let Some(dist) = &verify.distribution {
        check_rule!(macos.pkg.is_some(), || {
            format!("assets.{id}.macos.verify.distribution requires `macos.pkg` to be configured")
        })?;
        validate_non_empty(
            &dist.host_architectures,
            &format!("assets.{id}.macos.verify.distribution.host_architectures"),
        )?;
        if let Some(title) = &dist.title {
            validate_non_empty(
                title,
                &format!("assets.{id}.macos.verify.distribution.title"),
            )?;
        }
        if let Some(min_os) = &dist.min_os {
            validate_non_empty(
                min_os,
                &format!("assets.{id}.macos.verify.distribution.min_os"),
            )?;
        }
    }
    check_rule!(
        verify.payload_owners.is_empty() || macos.pkg.is_some(),
        || format!("assets.{id}.macos.verify.payload_owners requires `macos.pkg` to be configured"),
    )?;
    for (index, owner_check) in verify.payload_owners.iter().enumerate() {
        let key = format!("assets.{id}.macos.verify.payload_owners[{index}]");
        validate_non_empty(&owner_check.path, &format!("{key}.path"))?;
        validate_non_empty(&owner_check.owner, &format!("{key}.owner"))?;
        check_rule!(
            !owner_check.mode.is_blank()
                && owner_check
                    .mode
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'7')),
            || {
                format!(
                    r#"{key}.mode ({:?}) must be an octal mode string such as "100644""#,
                    owner_check.mode
                )
            },
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
