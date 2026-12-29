//! Package-manager-agnostic npm registry client, tarball packer/validator,
//! GitHub Actions OIDC token exchange, keyless Sigstore v0.3 provenance
//! signer, web-auth OTP session, and trust API.
//!
//! Aligned with `pnpm v12.27.0` (`pnpm-publish`), `npm/cli` (`libnpmpublish`),
//! `npm/api-documentation` `OpenAPI` 3.1 specs (checked continuously by
//! [`crate::npm_contract`]), and `bun-release`'s registry contract.

use reqwest::Url;

mod client;
/// Automated contract check against npm's official `OpenAPI` 3.1 YAML specs.
pub mod contract;
mod oidc;
mod pack;
/// Keyless Sigstore v0.3 provenance builder and Fulcio v2 / Rekor v1 signer.
pub mod provenance;
mod session;
mod sha1;
mod trust;
mod web_auth;

pub use client::{
    NpmPublishOutcome, NpmVersionLifecycle, npm_package_is_public, npm_packument_lists,
    npm_publish, npm_version_ready, npm_version_status,
};
pub use oidc::{npm_exchange_oidc_token, npm_oidc_audience};
pub use pack::{
    PackedNpmPackage, clean_npm_version, inspect_packed_tarball, is_valid_npm_package_name,
    pack_publish_document, pack_publish_document_with, validate_packed_manifest,
};
pub use provenance::{
    FULCIO_URL, GithubProvenanceContext, IN_TOTO_PAYLOAD_TYPE, REKOR_URL,
    SIGSTORE_BUNDLE_V03_MEDIA_TYPE, SIGSTORE_OIDC_AUDIENCE, build_github_slsa_statement, npm_purl,
    sign_npm_provenance,
};
pub use session::{NpmTrustEnsure, NpmWebSession, matches_github_target};
pub use trust::{
    GITHUB_TRUST_MANAGE_DIST_TAGS, GITHUB_TRUST_PUBLISH, GITHUB_TRUST_STAGE,
    GithubTrustedPublisher, NpmTrustOutcome, TrustEntry, npm_create_github_trust,
    npm_create_github_trust_checked, npm_list_trust, npm_list_trust_checked,
};
pub use web_auth::{
    NpmTokenRevocation, WebAuthUrls, extract_otp_challenge, is_otp_challenge, poll_web_token,
    request_login_urls, revoke_web_token, rewrite_registry_done_url,
};

/// Default public npm registry URL.
pub const NPM_REGISTRY: &str = "https://registry.npmjs.org";

/// Default GitHub Packages npm registry URL.
pub const GITHUB_PACKAGES_REGISTRY: &str = "https://npm.pkg.github.com";

const GITHUB_PACKAGES_HOST: &str = "npm.pkg.github.com";

/// Whether `registry` targets GitHub Packages (`https://npm.pkg.github.com` on
/// the default HTTPS port, with no embedded credentials).
#[must_use]
pub fn is_github_packages_registry(registry: &str) -> bool {
    let Ok(parsed) = Url::parse(registry) else {
        return false;
    };
    parsed.scheme() == "https"
        && parsed.host_str() == Some(GITHUB_PACKAGES_HOST)
        && parsed.port().is_none()
        && parsed.username().is_empty()
        && parsed.password().is_none()
}

/// Escape a package name for npm registry URLs (`@scope/pkg` becomes
/// `@scope%2fpkg`, unscoped names stay as written).
#[must_use]
pub fn escaped_package_name(name: &str) -> String {
    name.replace('/', "%2f")
}

/// Escape a package name with a leading slash for registry path concatenation.
#[must_use]
pub fn escaped_package_path(name: &str) -> String {
    format!("/{}", escaped_package_name(name))
}

/// Trim trailing slashes from a registry base URL so path joining never
/// produces double slashes.
#[must_use]
pub(crate) fn trimmed_registry(registry: &str) -> &str {
    registry.trim_end_matches('/')
}

#[cfg(test)]
mod tests;
