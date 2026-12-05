//! Declarative Tier 2 (`bundle`) and Tier 3 (`xcode`) macOS packaging schema
//! under `assets.<id>.macos`.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use ctl_core::validate::inside_the_repo;
use garde::Validate;
use serde::Deserialize;

use super::Config;

/// Declarative macOS `.app`, `.pkg`, `.app.zip`, `.mobileconfig`, and deep
/// verification configuration under `assets.<id>.macos`.
///
/// Exactly one of `bundle` (Tier 2 native binary-to-`.app` assembly) or `xcode`
/// (Tier 3 XcodeGen/Xcode archive and export) must be set.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default, Validate)]
#[serde(deny_unknown_fields)]
#[garde(context(Config))]
#[garde(allow_unvalidated)]
#[non_exhaustive]
pub struct MacosPackage {
    /// Tier 2 native binary-to-`.app` bundle specification. Mutually exclusive
    /// with `xcode`.
    #[serde(default)]
    #[garde(dive)]
    pub bundle: Option<MacosBundle>,
    /// Tier 3 Xcode project archive and export specification. Mutually
    /// exclusive with `bundle`.
    #[serde(default)]
    #[garde(dive)]
    pub xcode: Option<MacosXcode>,
    /// Optional `.pkg` installer assembly and single-ticket notarization
    /// settings. Requires `macos_signing: installer`.
    #[serde(default)]
    #[garde(dive)]
    pub pkg: Option<MacosPkg>,
    /// Optional `.mobileconfig` configuration profile rendering and CMS
    /// signing settings.
    #[serde(default)]
    #[garde(dive)]
    pub mobileconfig: Option<MacosMobileconfig>,
    /// Optional declarative post-build verification assertions layered on top
    /// of baseline signature, Gatekeeper, stapler, and CMS checks.
    #[serde(default)]
    pub verify: Option<MacosVerify>,
}

/// The selected macOS app build source on a validated [`MacosPackage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MacosAppSource<'a> {
    /// Tier 2 binary-to-`.app` assembly.
    Bundle(&'a MacosBundle),
    /// Tier 3 Xcode archive and export.
    Xcode(&'a MacosXcode),
}

impl MacosPackage {
    /// Returns the declared app source (`bundle` or `xcode`), or `None` when
    /// neither or both are set (refused by boundary validation).
    #[must_use]
    pub const fn source(&self) -> Option<MacosAppSource<'_>> {
        match (&self.bundle, &self.xcode) {
            (Some(bundle), None) => Some(MacosAppSource::Bundle(bundle)),
            (None, Some(xcode)) => Some(MacosAppSource::Xcode(xcode)),
            (None, None) | (Some(_), Some(_)) => None,
        }
    }

    /// The resolved `.app` bundle base name (without `.app`).
    #[must_use]
    pub fn app_name(&self) -> Option<&str> {
        match self.source()? {
            MacosAppSource::Bundle(bundle) => Some(bundle.app_name.as_str()),
            MacosAppSource::Xcode(xcode) => Some(xcode.resolved_app_name()),
        }
    }

    /// The resolved Developer ID Application signing identity.
    #[must_use]
    pub fn app_identity(&self) -> &str {
        match self.source() {
            Some(MacosAppSource::Bundle(bundle)) => bundle.app_identity.as_str(),
            Some(MacosAppSource::Xcode(xcode)) => xcode.app_identity.as_str(),
            None => DEFAULT_APP_IDENTITY,
        }
    }

    /// The uploaded asset file names derived when `assets.<id>.outputs` is
    /// omitted.
    #[must_use]
    pub fn derived_output_names(&self) -> Vec<String> {
        let Some(app_name) = self.app_name() else {
            return Vec::new();
        };
        let mut names = Vec::new();
        if let Some(pkg) = &self.pkg {
            names.push(pkg.resolved_pkg_name(app_name));
            if pkg.app_zip {
                names.push(format!("{app_name}.app.zip"));
            }
        } else {
            names.push(format!("{app_name}.app.zip"));
        }
        if let Some(mc) = &self.mobileconfig {
            names.push(mc.resolved_name(app_name));
        }
        names
    }
}

/// Default Developer ID Application identity name.
pub const DEFAULT_APP_IDENTITY: &str = "Developer ID Application";
/// Default Developer ID Installer identity name.
pub const DEFAULT_INSTALLER_IDENTITY: &str = "Developer ID Installer";
/// Default macOS deployment target version.
pub const DEFAULT_DEPLOYMENT_TARGET: &str = "27.0";

fn default_app_identity() -> String {
    DEFAULT_APP_IDENTITY.to_owned()
}

fn default_installer_identity() -> String {
    DEFAULT_INSTALLER_IDENTITY.to_owned()
}

fn default_deployment_target() -> String {
    DEFAULT_DEPLOYMENT_TARGET.to_owned()
}

const fn default_true() -> bool {
    true
}

/// Tier 2 macOS `.app` bundle assembly specification under
/// `assets.<id>.macos.bundle`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Validate)]
#[serde(deny_unknown_fields)]
#[garde(context(Config))]
#[garde(allow_unvalidated)]
#[non_exhaustive]
pub struct MacosBundle {
    /// Application bundle base name without `.app`, such as `Demo`.
    pub app_name: String,
    /// Reverse-DNS bundle identifier, such as `com.example.demo`.
    pub bundle_id: String,
    /// Repository-relative path template to the compiled `arm64` Mach-O binary,
    /// with `{bin}`, `{version}`, `{id}`, `{os}`, `{arch}`, and `{triple}`.
    pub binary: String,
    /// Repository-relative path to `Info.plist` copied into
    /// `Contents/Info.plist`.
    #[garde(custom(inside_the_repo))]
    pub info_plist: PathBuf,
    /// Optional repository-relative path to an entitlements plist passed to
    /// `codesign --entitlements`. Omit when no entitlements are needed.
    #[serde(default)]
    #[garde(inner(custom(inside_the_repo)))]
    pub entitlements: Option<PathBuf>,
    /// Optional repository-relative path to an `.xcassets` catalog compiled
    /// with `xcrun actool`. Omit when no asset catalog is bundled.
    #[serde(default)]
    #[garde(inner(custom(inside_the_repo)))]
    pub icon_catalog: Option<PathBuf>,
    /// App icon asset name passed to `actool`. Defaults to `"AppIcon"`.
    #[serde(default = "MacosBundle::default_icon_name")]
    pub icon_name: String,
    /// Minimum macOS deployment target passed to `actool`. Defaults to
    /// `"27.0"`.
    #[serde(default = "default_deployment_target")]
    pub deployment_target: String,
    /// Whether to embed `MACOS_PROFILE_PATH` into
    /// `Contents/embedded.provisionprofile`. Omit to embed automatically when
    /// `MACOS_PROFILE_PATH` is set.
    #[serde(default)]
    pub embed_profile: Option<bool>,
    /// Optional repository-relative `LaunchAgent` plist files copied into
    /// `Contents/Library/LaunchAgents/`. Omit when none are bundled.
    #[serde(default)]
    #[garde(inner(custom(inside_the_repo)))]
    pub launch_agents: Vec<PathBuf>,
    /// Developer ID Application signing identity. Defaults to
    /// `"Developer ID Application"`.
    #[serde(default = "default_app_identity")]
    pub app_identity: String,
}

impl MacosBundle {
    fn default_icon_name() -> String {
        "AppIcon".to_owned()
    }
}

/// `CloudKit` / iCloud container environment written into generated
/// `ExportOptions.plist`.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "PascalCase")]
#[non_exhaustive]
pub enum IcloudEnvironment {
    /// Production `CloudKit` container environment.
    Production,
    /// Development `CloudKit` container environment.
    Development,
}

impl IcloudEnvironment {
    /// Plist string value for `iCloudContainerEnvironment`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Production => "Production",
            Self::Development => "Development",
        }
    }
}

impl fmt::Display for IcloudEnvironment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Tier 3 Xcode archive and export specification under
/// `assets.<id>.macos.xcode`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Validate)]
#[serde(deny_unknown_fields)]
#[garde(context(Config))]
#[garde(allow_unvalidated)]
#[non_exhaustive]
pub struct MacosXcode {
    /// Repository-relative path to the `.xcodeproj` bundle (or project path
    /// generated by `generate_cmd`).
    #[garde(custom(inside_the_repo))]
    pub project: PathBuf,
    /// Xcode scheme passed to `xcodebuild archive -scheme`.
    pub scheme: String,
    /// Primary reverse-DNS bundle identifier mapped to `MACOS_PROFILE_UUID` in
    /// generated `ExportOptions.plist`.
    pub bundle_id: String,
    /// Optional `.app` bundle base name without `.app`. Omit to default to
    /// `scheme`.
    #[serde(default)]
    pub app_name: Option<String>,
    /// Optional project-generation command argv run before `xcodebuild
    /// archive`. Omit to run `["xcodegen", "generate"]` when `project.yml`
    /// exists; set to `[]` to disable generation.
    #[serde(default)]
    pub generate_cmd: Option<Vec<String>>,
    /// Optional repository-relative path to a static `ExportOptions.plist`
    /// passed unchanged to `xcodebuild -exportArchive`. Omit to generate
    /// `ExportOptions.plist` dynamically from `MACOS_TEAM_ID` and
    /// `MACOS_PROFILE_UUID`.
    #[serde(default)]
    #[garde(inner(custom(inside_the_repo)))]
    pub export_options: Option<PathBuf>,
    /// Additional bundle ID to provisioning profile UUID (or specifier) entries
    /// included in generated `ExportOptions.plist`, such as app extensions.
    #[serde(default)]
    pub extra_profiles: BTreeMap<String, String>,
    /// Optional `iCloudContainerEnvironment` written into generated
    /// `ExportOptions.plist`. Omit when the app does not use `CloudKit`.
    #[serde(default)]
    pub icloud_environment: Option<IcloudEnvironment>,
    /// Xcode build setting key receiving `MACOS_TEAM_ID`. Defaults to
    /// `"DEVELOPMENT_TEAM"`.
    #[serde(default = "MacosXcode::default_team_setting")]
    pub team_setting: String,
    /// Xcode build setting key receiving `MACOS_PROFILE_UUID`. Defaults to
    /// `"PROVISIONING_PROFILE_SPECIFIER"`.
    #[serde(default = "MacosXcode::default_profile_uuid_setting")]
    pub profile_uuid_setting: String,
    /// Extra arguments appended to `xcodebuild archive`. Omit for none.
    #[serde(default)]
    pub archive_args: Vec<String>,
    /// Developer ID Application signing identity used for `.mobileconfig`
    /// signing when enabled. Defaults to `"Developer ID Application"`.
    #[serde(default = "default_app_identity")]
    pub app_identity: String,
}

impl MacosXcode {
    fn default_team_setting() -> String {
        "DEVELOPMENT_TEAM".to_owned()
    }

    fn default_profile_uuid_setting() -> String {
        "PROVISIONING_PROFILE_SPECIFIER".to_owned()
    }

    /// Resolved `.app` bundle base name (`app_name`, else `scheme`).
    #[must_use]
    pub fn resolved_app_name(&self) -> &str {
        self.app_name.as_deref().unwrap_or(&self.scheme)
    }
}

/// One extra file copied into the `.pkg` payload root before `pkgbuild`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Validate)]
#[serde(deny_unknown_fields)]
#[garde(context(Config))]
#[garde(allow_unvalidated)]
#[non_exhaustive]
pub struct PayloadFile {
    /// Repository-relative source file path.
    #[garde(custom(inside_the_repo))]
    pub src: PathBuf,
    /// Destination path relative to the package root (for example
    /// `Library/LaunchDaemons/com.example.daemon.plist`).
    pub dest: PathBuf,
    /// Octal Unix permission mode applied to the staged file. Defaults to
    /// `"0644"`.
    #[serde(default = "PayloadFile::default_mode")]
    pub mode: String,
}

impl PayloadFile {
    fn default_mode() -> String {
        "0644".to_owned()
    }
}

/// Installer `.pkg` assembly and single-ticket notarization settings under
/// `assets.<id>.macos.pkg`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Validate)]
#[serde(deny_unknown_fields)]
#[garde(context(Config))]
#[garde(allow_unvalidated)]
#[non_exhaustive]
pub struct MacosPkg {
    /// Reverse-DNS installer package identifier passed to `pkgbuild
    /// --identifier`.
    pub identifier: String,
    /// Optional uploaded `.pkg` file name. Omit for `<app_name>.pkg`.
    #[serde(default)]
    pub pkg_name: Option<String>,
    /// Developer ID Installer signing identity. Defaults to
    /// `"Developer ID Installer"`.
    #[serde(default = "default_installer_identity")]
    pub installer_identity: String,
    /// Optional repository-relative path to a component plist passed to
    /// `pkgbuild --component-plist`. Omit to run `pkgbuild --analyze` and set
    /// `BundleIsRelocatable = false`.
    #[serde(default)]
    #[garde(inner(custom(inside_the_repo)))]
    pub component_plist: Option<PathBuf>,
    /// Optional repository-relative path to a `Distribution` XML file passed to
    /// `productbuild --distribution`. Omit to generate an `arm64`,
    /// `enable_localSystem="true"` Distribution XML.
    #[serde(default)]
    #[garde(inner(custom(inside_the_repo)))]
    pub distribution_xml: Option<PathBuf>,
    /// Optional repository-relative directory of installer scripts passed to
    /// `pkgbuild --scripts`. Omit when no scripts are bundled.
    #[serde(default)]
    #[garde(inner(custom(inside_the_repo)))]
    pub scripts_dir: Option<PathBuf>,
    /// Optional repository-relative directory of installer resources passed to
    /// `productbuild --resources`. Omit when no resources are bundled.
    #[serde(default)]
    #[garde(inner(custom(inside_the_repo)))]
    pub resources_dir: Option<PathBuf>,
    /// Extra files staged into the package payload root alongside
    /// `Applications/<app_name>.app`. Omit for none.
    #[serde(default)]
    #[garde(dive)]
    pub extra_payload: Vec<PayloadFile>,
    /// Whether to also stage `<app_name>.app.zip` after stapling `.app` from
    /// the `.pkg` notarization ticket. Defaults to `true`.
    #[serde(default = "default_true")]
    pub app_zip: bool,
    /// Minimum macOS version written into generated `Distribution` XML when
    /// `distribution_xml` is omitted. Defaults to `"27.0"`.
    #[serde(default = "default_deployment_target")]
    pub min_os: String,
}

impl MacosPkg {
    /// Resolved `.pkg` file name (`pkg_name`, else `<app_name>.pkg`).
    #[must_use]
    pub fn resolved_pkg_name(&self, app_name: &str) -> String {
        self.pkg_name
            .clone()
            .unwrap_or_else(|| format!("{app_name}.pkg"))
    }
}

/// Selected rendering mode of [`MacosMobileconfig`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum MobileconfigMode<'a> {
    /// Patch `team_key_path` in a committed plist template.
    Template {
        /// Repository-relative plist template path.
        template: &'a Path,
        /// Dot-separated `PlistBuddy` key path patched with the verified Team
        /// ID.
        team_key_path: &'a str,
    },
    /// Generate a built-in `com.apple.servicemanagement` configuration profile.
    ServiceManagement {
        /// Optional `PayloadDisplayName` override.
        display_name: Option<&'a str>,
    },
}

/// Optional `.mobileconfig` rendering and CMS signing specification under
/// `assets.<id>.macos.mobileconfig`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default, Validate)]
#[serde(deny_unknown_fields)]
#[garde(context(Config))]
#[garde(allow_unvalidated)]
#[non_exhaustive]
pub struct MacosMobileconfig {
    /// Optional repository-relative `.mobileconfig` plist template. When set,
    /// `team_key_path` is required and `display_name` must be omitted.
    #[serde(default)]
    #[garde(inner(custom(inside_the_repo)))]
    pub template: Option<PathBuf>,
    /// Dot-separated plist key path patched with the verified 10-character
    /// `TeamIdentifier` from the signed `.app`. Required when `template` is
    /// set.
    #[serde(default)]
    pub team_key_path: Option<String>,
    /// Optional `PayloadDisplayName` for the built-in
    /// `com.apple.servicemanagement` profile when `template` is omitted.
    #[serde(default)]
    pub display_name: Option<String>,
    /// Optional uploaded `.mobileconfig` file name. Omit for
    /// `<lowercase app_name>.mobileconfig`.
    #[serde(default)]
    pub name: Option<String>,
}

impl MacosMobileconfig {
    /// Returns the rendering mode of this configuration profile, or `None`
    /// when `template` and `team_key_path` are inconsistent.
    #[must_use]
    pub fn mode(&self) -> Option<MobileconfigMode<'_>> {
        match (&self.template, &self.team_key_path, &self.display_name) {
            (Some(template), Some(team_key_path), None) => Some(MobileconfigMode::Template {
                template: template.as_path(),
                team_key_path: team_key_path.as_str(),
            }),
            (None, None, display_name) => Some(MobileconfigMode::ServiceManagement {
                display_name: display_name.as_deref(),
            }),
            _ => None,
        }
    }

    /// Resolved `.mobileconfig` file name (`name`, else
    /// `<lowercase app_name>.mobileconfig`).
    #[must_use]
    pub fn resolved_name(&self, app_name: &str) -> String {
        self.name
            .clone()
            .unwrap_or_else(|| format!("{}.mobileconfig", app_name.to_ascii_lowercase()))
    }
}

/// Optional declarative post-build verification assertions under
/// `assets.<id>.macos.verify`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct MacosVerify {
    /// Expected `CFBundleIconName` in `Info.plist` and icon name in
    /// `Assets.car`.
    #[serde(default)]
    pub icon_name: Option<String>,
    /// Entitlement assertions evaluated against `codesign -d --entitlements
    /// :-`.
    #[serde(default)]
    pub entitlements: Vec<EntitlementCheck>,
    /// Assertions evaluated against expanded `.pkg` `Distribution` XML.
    #[serde(default)]
    pub distribution: Option<DistributionCheck>,
    /// Assertions evaluated against `pkgutil --payload-files` and `lsbom`.
    #[serde(default)]
    pub payload_owners: Vec<PayloadOwnerCheck>,
}

/// Active matcher of one validated [`EntitlementCheck`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum EntitlementMatcher<'a> {
    /// Assert the entitlement key is present with any non-empty value.
    Present,
    /// Assert the entitlement string/bool value equals the expected text.
    Equals(&'a str),
    /// Assert the entitlement array contains exactly this single string entry.
    ExactSingleList(&'a str),
    /// Assert at least one string value (scalar or array item) ends with this
    /// suffix.
    SuffixMatch(&'a str),
}

/// One entitlement assertion under `assets.<id>.macos.verify.entitlements`.
///
/// Exactly one matcher (`present: true`, `equals`, `exact_single_list`, or
/// `suffix_match`) must be set.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct EntitlementCheck {
    /// Entitlement plist key name, such as `com.apple.security.app-sandbox`.
    pub key: String,
    /// Assert the key is present when `true`.
    #[serde(default)]
    pub present: Option<bool>,
    /// Assert the key's value equals this exact string (`"true"`/`"false"` for
    /// booleans).
    #[serde(default)]
    pub equals: Option<String>,
    /// Assert the key is an array containing exactly this one string item.
    #[serde(default)]
    pub exact_single_list: Option<String>,
    /// Assert the key's string value or array entry ends with this suffix.
    #[serde(default)]
    pub suffix_match: Option<String>,
}

impl EntitlementCheck {
    /// Returns the single active matcher, or `None` when zero or multiple
    /// matchers are set.
    #[must_use]
    pub fn matcher(&self) -> Option<EntitlementMatcher<'_>> {
        let present = self.present.unwrap_or(false);
        match (
            present,
            self.equals.as_deref(),
            self.exact_single_list.as_deref(),
            self.suffix_match.as_deref(),
        ) {
            (true, None, None, None) => Some(EntitlementMatcher::Present),
            (false, Some(value), None, None) => Some(EntitlementMatcher::Equals(value)),
            (false, None, Some(value), None) => Some(EntitlementMatcher::ExactSingleList(value)),
            (false, None, None, Some(value)) => Some(EntitlementMatcher::SuffixMatch(value)),
            _ => None,
        }
    }
}

/// Assertions evaluated against expanded `.pkg` `Distribution` XML under
/// `assets.<id>.macos.verify.distribution`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct DistributionCheck {
    /// Optional expected `<title>` text. Omit to skip title checking.
    #[serde(default)]
    pub title: Option<String>,
    /// Optional expected `allowed-os-versions/os-version/@min` value. Omit to
    /// skip minimum OS checking.
    #[serde(default)]
    pub min_os: Option<String>,
    /// Expected `options/@hostArchitectures` attribute. Defaults to `"arm64"`.
    #[serde(default = "DistributionCheck::default_host_architectures")]
    pub host_architectures: String,
    /// Whether `domains/@enable_localSystem="true"` must be present. Defaults
    /// to `true`.
    #[serde(default = "default_true")]
    pub require_local_system: bool,
}

impl DistributionCheck {
    fn default_host_architectures() -> String {
        "arm64".to_owned()
    }
}

/// One `.pkg` payload ownership assertion under
/// `assets.<id>.macos.verify.payload_owners`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct PayloadOwnerCheck {
    /// Payload path as reported by `pkgutil --payload-files` and `lsbom` (for
    /// example `./Library/LaunchDaemons/com.example.daemon.plist`).
    pub path: String,
    /// Expected `uid:gid` or `user:group` owner string. Defaults to
    /// `"root:wheel"`.
    #[serde(default = "PayloadOwnerCheck::default_owner")]
    pub owner: String,
    /// Expected octal mode string from `lsbom`. Defaults to `"100644"`.
    #[serde(default = "PayloadOwnerCheck::default_mode")]
    pub mode: String,
}

impl PayloadOwnerCheck {
    fn default_owner() -> String {
        "root:wheel".to_owned()
    }

    fn default_mode() -> String {
        "100644".to_owned()
    }
}
