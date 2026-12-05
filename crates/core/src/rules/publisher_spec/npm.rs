//! Typed options and package-manager selection for stock npm-registry
//! publishers (`bun`, `pnpm`, `npm`, `yarn`).

use std::path::Path;

use crate::config::PublishOptions;

/// Package manager invoked solely to pack a `.tgz` archive before verctl
/// validates and uploads it through the shared npm registry client.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NpmPacker {
    /// Pack via `bun pm pack`.
    #[default]
    Bun,
    /// Pack via `pnpm pack`.
    Pnpm,
    /// Pack via `npm pack`.
    Npm,
    /// Pack via `yarn pack`.
    Yarn,
}

impl NpmPacker {
    /// Resolve a stock publisher name (`bun`, `pnpm`, `npm`, `yarn`) to its
    /// [`NpmPacker`].
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "bun" => Some(Self::Bun),
            "pnpm" => Some(Self::Pnpm),
            "npm" => Some(Self::Npm),
            "yarn" => Some(Self::Yarn),
            _ => None,
        }
    }

    /// Infer the packer from lockfiles near `manifest_dir`, defaulting to
    /// [`Self::Bun`] when none are found.
    #[must_use]
    pub fn detect(manifest_dir: &Path, root: &Path) -> Self {
        let mut cursor = Some(manifest_dir);
        while let Some(dir) = cursor {
            if dir.join("bun.lock").exists() || dir.join("bun.lockb").exists() {
                return Self::Bun;
            }
            if dir.join("pnpm-lock.yaml").exists() {
                return Self::Pnpm;
            }
            if dir.join("yarn.lock").exists() {
                return Self::Yarn;
            }
            if dir.join("package-lock.json").exists() {
                return Self::Npm;
            }
            if dir == root {
                break;
            }
            cursor = dir.parent();
        }
        Self::Bun
    }

    /// Publisher name as displayed in plan output (`bun`, `pnpm`, `npm`,
    /// `yarn`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bun => "bun",
            Self::Pnpm => "pnpm",
            Self::Npm => "npm",
            Self::Yarn => "yarn",
        }
    }
}

/// Authentication mode for npm-compatible registry uploads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NpmAuth {
    /// Use a configured registry token when provided, or exchange a GitHub
    /// Actions OIDC token for public npm automatically when running in CI.
    #[default]
    Auto,
    /// Authenticate with a static registry token (`VERCTL_REGISTRY_TOKEN` or
    /// `GITHUB_TOKEN`).
    Token,
    /// Exchange a GitHub Actions OIDC ID token (`npm:<host>`) for a
    /// short-lived npm publish token with no static secret.
    Oidc,
}

/// Package visibility passed in the npm publish document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NpmAccess {
    /// Publicly downloadable package (`"public"`).
    Public,
    /// Restricted / private package (`"restricted"`).
    Restricted,
}

impl NpmAccess {
    /// Wire value expected by npm-compatible registries.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Public => "public",
            Self::Restricted => "restricted",
        }
    }
}

/// Sigstore v0.3 provenance attestation policy for npm OIDC uploads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NpmProvenance {
    /// Attach provenance automatically on public GitHub Actions repositories
    /// publishing a public package via OIDC (matching npm 11 and pnpm 12).
    #[default]
    Auto,
    /// Always sign and attach a Sigstore v0.3 provenance bundle.
    Always,
    /// Never attach a provenance bundle.
    Never,
}

/// Typed options for any npm-registry publisher (`bun`, `npm`, `pnpm`, `yarn`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct NpmPublish {
    /// Package visibility override (`public` or `restricted`), or `None` to
    /// inherit from `package.json` `publishConfig.access` / registry default.
    pub access: Option<NpmAccess>,
    /// Authentication strategy (`auto`, `token`, or `oidc`).
    pub auth: NpmAuth,
    /// Keyless Sigstore v0.3 provenance policy (`auto`, `true`, or `false`).
    pub provenance: NpmProvenance,
}

impl NpmPublish {
    /// Every option npm-family publishers accept, for the error message naming
    /// valid keys.
    const OPTIONS: [&'static str; 3] = ["access", "auth", "provenance"];

    /// Parse the `publish:` table for an npm-registry package.
    ///
    /// # Errors
    ///
    /// Returns a human-readable message naming the bad key or value when an
    /// option is unknown or has an invalid type or variant.
    pub fn read(
        package: &str,
        publisher_name: &str,
        written: Option<&PublishOptions>,
    ) -> Result<Self, String> {
        let mut options = Self::default();
        for (key, value) in written.into_iter().flatten() {
            match key.as_str() {
                "access" => {
                    options.access = Some(match value.as_str() {
                        Some("public") => NpmAccess::Public,
                        Some("restricted") => NpmAccess::Restricted,
                        _ => {
                            return Err(format!(
                                r#"package {package:?}: publish.access is "public" or "restricted""#
                            ));
                        }
                    });
                }
                "auth" => {
                    options.auth = match value.as_str() {
                        Some("auto") => NpmAuth::Auto,
                        Some("token") => NpmAuth::Token,
                        Some("oidc") => NpmAuth::Oidc,
                        _ => {
                            return Err(format!(
                                r#"package {package:?}: publish.auth is "auto", "token", or "oidc""#
                            ));
                        }
                    };
                }
                "provenance" => {
                    options.provenance = match (value.as_bool(), value.as_str()) {
                        (Some(true), _) | (_, Some("always")) => NpmProvenance::Always,
                        (Some(false), _) | (_, Some("never")) => NpmProvenance::Never,
                        (_, Some("auto")) => NpmProvenance::Auto,
                        _ => {
                            return Err(format!(
                                r#"package {package:?}: publish.provenance is true, false, or "auto""#
                            ));
                        }
                    };
                }
                _ => {
                    return Err(format!(
                        "package {package:?}: {publisher_name} has no publish option {key:?}; its options are: {}",
                        Self::OPTIONS.join(", ")
                    ));
                }
            }
        }
        Ok(options)
    }

    /// Non-default option summary shown beside the publisher in plan output.
    #[must_use]
    pub fn note(self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(access) = self.access {
            parts.push(format!("access {}", access.as_str()));
        }
        match self.auth {
            NpmAuth::Auto => {}
            NpmAuth::Token => parts.push("auth token".to_owned()),
            NpmAuth::Oidc => parts.push("auth oidc".to_owned()),
        }
        match self.provenance {
            NpmProvenance::Auto => {}
            NpmProvenance::Always => parts.push("provenance".to_owned()),
            NpmProvenance::Never => parts.push("no provenance".to_owned()),
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}
