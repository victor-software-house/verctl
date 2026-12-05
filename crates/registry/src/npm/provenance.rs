//! Keyless Sigstore v0.3 provenance attestation builder and signer for npm
//! packages published from GitHub Actions via OIDC.
//!
//! Built directly on `verctl`'s workspace dependencies (`aws-lc-rs`, `sha2`,
//! `base64`, `reqwest`, `serde_json`) with zero additional crates:
//!
//! 1. Build an in-toto Statement v1 + SLSA Provenance v1 predicate whose
//!    subject is the package PURL and lowercase hex SHA-512 of the packed
//!    `.tgz` archive (matching `npm 11` / `pnpm 12` / `@sigstore/sign`).
//! 2. Generate an ephemeral NIST P-256 ECDSA key pair with `aws-lc-rs` and sign
//!    the OIDC identity (`email` or `sub`) as proof of possession. Exchange the
//!    `sigstore`-audience GitHub Actions OIDC JWT at Fulcio v2 (`POST
//!    /api/v2/signingCert`) for a short-lived code-signing certificate.
//! 3. Sign the DSSE Pre-Authentication Encoding (`DSSEv1 ...`) with the same
//!    ephemeral P-256 key and submit the `dsse` v0.0.1 entry to Rekor v1 (`POST
//!    /api/v1/log/entries`). Serialize the resulting Sigstore Bundle v0.3 JSON
//!    document for `_attachments["<name>-<version>.sigstore"]`.

mod sigstore;

use std::fmt::Write as _;
use std::time::Duration;
use std::{env, str};

use anyhow::{Context, Result, bail, ensure};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha512};

use self::sigstore::{
    build_sigstore_bundle_v03, pem_to_der_b64, request_fulcio_cert, submit_rekor_dsse,
};
use crate::block;
use crate::protocol::RegistryError;
use crate::tls::http_client_for_url;

/// Sigstore Bundle v0.3 JSON media type expected by npm's `_attachments` entry
/// and `sigstore-js` / `sigstore-rs` verifiers.
pub const SIGSTORE_BUNDLE_V03_MEDIA_TYPE: &str = "application/vnd.dev.sigstore.bundle.v0.3+json";

/// in-toto DSSE payload type for provenance statements.
pub const IN_TOTO_PAYLOAD_TYPE: &str = "application/vnd.in-toto+json";

/// Public Sigstore Fulcio v2 CA root URL.
pub const FULCIO_URL: &str = "https://fulcio.sigstore.dev";

/// Public Sigstore Rekor v1 transparency log root URL.
pub const REKOR_URL: &str = "https://rekor.sigstore.dev";

/// OIDC audience required by Fulcio v2.
pub const SIGSTORE_OIDC_AUDIENCE: &str = "sigstore";

/// Timeout for Fulcio certificate issuance and Rekor transparency log calls.
const SIGSTORE_TIMEOUT: Duration = Duration::from_secs(30);

/// RFC 5480 / SEC1 `SubjectPublicKeyInfo` ASN.1 DER prefix for an uncompressed
/// 65-byte NIST P-256 (`prime256v1`) EC public key.
const P256_SPKI_DER_PREFIX: [u8; 26] = [
    0x30, 0x59, // SEQUENCE (89 bytes)
    0x30, 0x13, // SEQUENCE (19 bytes): AlgorithmIdentifier
    0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, // id-ecPublicKey
    0x06, 0x08, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, // prime256v1
    0x03, 0x42, 0x00, // BIT STRING (66 bytes, 0 unused bits)
];

/// GitHub Actions runtime metadata embedded into a SLSA v1 provenance
/// statement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GithubProvenanceContext {
    /// Repository slug (`owner/repo`), from `GITHUB_REPOSITORY`.
    pub repository: String,
    /// Numeric repository ID, from `GITHUB_REPOSITORY_ID`.
    pub repository_id: String,
    /// Numeric owner ID, from `GITHUB_REPOSITORY_OWNER_ID`.
    pub repository_owner_id: String,
    /// Full 40-character commit SHA, from `GITHUB_SHA`.
    pub sha: String,
    /// Full ref (such as `refs/heads/main`), from `GITHUB_REF`.
    pub git_ref: String,
    /// Workflow file path inside the repo (such as
    /// `.github/workflows/release.yml`), extracted from `GITHUB_WORKFLOW_REF`.
    pub workflow_path: String,
    /// Numeric workflow run ID, from `GITHUB_RUN_ID`.
    pub run_id: String,
    /// Workflow run attempt number, from `GITHUB_RUN_ATTEMPT`.
    pub run_attempt: String,
    /// Trigger event name (such as `push` or `workflow_dispatch`), from
    /// `GITHUB_EVENT_NAME`.
    pub event_name: String,
    /// GitHub server URL (default `https://github.com`), from `GITHUB_SERVER_URL`.
    pub server_url: String,
    /// Runner environment (`github-hosted` or `self-hosted`), from
    /// `RUNNER_ENVIRONMENT`.
    pub runner_environment: String,
}

impl GithubProvenanceContext {
    /// Read GitHub Actions provenance metadata from environment variables.
    ///
    /// # Errors
    ///
    /// Returns an error naming the first missing required GitHub Actions
    /// environment variable.
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|key| env::var(key).ok())
    }

    /// Read GitHub Actions provenance metadata through a custom lookup closure
    /// (used directly by unit tests).
    ///
    /// # Errors
    ///
    /// Returns an error when any required variable is missing or empty, or
    /// when `GITHUB_WORKFLOW_REF` does not contain a workflow path.
    pub fn from_lookup<F>(get: F) -> Result<Self>
    where
        F: Fn(&str) -> Option<String>,
    {
        let req = |key: &str| -> Result<String> {
            get(key)
                .filter(|v| !v.is_empty())
                .with_context(|| format!("missing {key} required for npm provenance attestation"))
        };
        let repository = req("GITHUB_REPOSITORY")?;
        let repository_id = req("GITHUB_REPOSITORY_ID")?;
        let repository_owner_id = req("GITHUB_REPOSITORY_OWNER_ID")?;
        let sha = req("GITHUB_SHA")?;
        let git_ref = req("GITHUB_REF")?;
        let workflow_ref = req("GITHUB_WORKFLOW_REF")?;
        let run_id = req("GITHUB_RUN_ID")?;
        let run_attempt = get("GITHUB_RUN_ATTEMPT")
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "1".to_owned());
        let event_name = req("GITHUB_EVENT_NAME")?;
        let server_url = get("GITHUB_SERVER_URL")
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "https://github.com".to_owned());
        let runner_environment = get("RUNNER_ENVIRONMENT")
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "github-hosted".to_owned());
        let workflow_path = extract_workflow_path(&workflow_ref, &repository)?;
        Ok(Self {
            repository,
            repository_id,
            repository_owner_id,
            sha,
            git_ref,
            workflow_path,
            run_id,
            run_attempt,
            event_name,
            server_url,
            runner_environment,
        })
    }
}

fn extract_workflow_path(workflow_ref: &str, repository: &str) -> Result<String> {
    let without_ref = workflow_ref
        .split_once('@')
        .map_or(workflow_ref, |(lhs, _)| lhs);
    let prefix = format!("{repository}/");
    let path = without_ref
        .strip_prefix(&prefix)
        .or_else(|| without_ref.splitn(3, '/').nth(2))
        .filter(|p| !p.is_empty())
        .with_context(|| {
            format!("cannot extract workflow path from GITHUB_WORKFLOW_REF={workflow_ref:?}")
        })?;
    Ok(path.to_owned())
}

/// Format an npm Package URL (`pkg:npm/%40scope/name@1.0.0` or
/// `pkg:npm/name@1.0.0`), matching `npm` and `pnpm`'s provenance subject.
#[must_use]
pub fn npm_purl(name: &str, version: &str) -> String {
    let encoded_name = name
        .strip_prefix('@')
        .map_or_else(|| name.to_owned(), |rest| format!("%40{rest}"));
    format!("pkg:npm/{encoded_name}@{version}")
}

/// Build the in-toto Statement v1 + SLSA Provenance v1 JSON document for a
/// packed npm tarball published from GitHub Actions.
#[must_use]
pub fn build_github_slsa_statement(
    package_name: &str,
    package_version: &str,
    tarball_bytes: &[u8],
    ctx: &GithubProvenanceContext,
) -> Value {
    let sha512_hex = hex_lower(&Sha512::digest(tarball_bytes));
    let server = ctx.server_url.trim_end_matches('/');
    let repo_url = format!("{server}/{}", ctx.repository);
    let invocation_id = format!(
        "{repo_url}/actions/runs/{}/attempts/{}",
        ctx.run_id, ctx.run_attempt
    );
    let builder_id = format!(
        "https://github.com/actions/runner/{}",
        ctx.runner_environment
    );
    json!({
        "_type": "https://in-toto.io/Statement/v1",
        "subject": [{
            "name": npm_purl(package_name, package_version),
            "digest": {
                "sha512": sha512_hex,
            },
        }],
        "predicateType": "https://slsa.dev/provenance/v1",
        "predicate": {
            "buildDefinition": {
                "buildType": "https://slsa-framework.github.io/github-actions-buildtypes/workflow/v1",
                "externalParameters": {
                    "workflow": {
                        "ref": ctx.git_ref,
                        "repository": repo_url,
                        "path": ctx.workflow_path,
                    },
                },
                "internalParameters": {
                    "github": {
                        "event_name": ctx.event_name,
                        "repository_id": ctx.repository_id,
                        "repository_owner_id": ctx.repository_owner_id,
                    },
                },
                "resolvedDependencies": [{
                    "uri": format!("git+{repo_url}@{}", ctx.git_ref),
                    "digest": {
                        "gitCommit": ctx.sha,
                    },
                }],
            },
            "runDetails": {
                "builder": {
                    "id": builder_id,
                },
                "metadata": {
                    "invocationId": invocation_id,
                },
            },
        },
    })
}

/// Sign `statement` using keyless Sigstore (ephemeral P-256 key via
/// `aws-lc-rs`, Fulcio v2 code-signing certificate, Rekor v1 DSSE transparency
/// log entry) and return the serialized Sigstore Bundle v0.3 JSON string.
///
/// # Errors
///
/// Returns an error when `oidc_token` is malformed, key generation or signing
/// fails, or Fulcio / Rekor reject or return an unexpected response.
pub fn sign_npm_provenance(
    statement: &Value,
    oidc_token: &str,
    fulcio_url: &str,
    rekor_url: &str,
) -> Result<String> {
    let identity = extract_jwt_identity(oidc_token)?;
    let rng = SystemRandom::new();
    let key_pair = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_ASN1_SIGNING).map_err(|err| {
        RegistryError::Provenance {
            stage: "key",
            detail: format!("generate ephemeral P-256 signing key: {err}"),
        }
    })?;

    let pub_pem = encode_p256_spki_pem(key_pair.public_key().as_ref())?;
    let pop_sig =
        key_pair
            .sign(&rng, identity.as_bytes())
            .map_err(|err| RegistryError::Provenance {
                stage: "key",
                detail: format!("sign Fulcio proof of possession: {err}"),
            })?;
    let pop_b64 = STANDARD.encode(pop_sig.as_ref());

    let payload_bytes = serde_json::to_vec(statement).context("serialize provenance statement")?;
    let pae = dsse_pae(IN_TOTO_PAYLOAD_TYPE, &payload_bytes);
    let dsse_sig = key_pair
        .sign(&rng, &pae)
        .map_err(|err| RegistryError::Provenance {
            stage: "key",
            detail: format!("sign DSSE provenance envelope: {err}"),
        })?;
    let dsse_sig_b64 = STANDARD.encode(dsse_sig.as_ref());
    let payload_b64 = STANDARD.encode(&payload_bytes);

    let fulcio_base = fulcio_url.trim_end_matches('/');
    let rekor_base = rekor_url.trim_end_matches('/');

    let (leaf_pem, rekor_entry) = block(async {
        let fulcio_http = http_client_for_url(fulcio_base, SIGSTORE_TIMEOUT)?;
        let leaf_pem =
            request_fulcio_cert(&fulcio_http, fulcio_base, oidc_token, &pub_pem, &pop_b64).await?;
        let envelope_json = serde_json::to_string(&json!({
            "payloadType": IN_TOTO_PAYLOAD_TYPE,
            "payload": payload_b64,
            "signatures": [{
                "sig": dsse_sig_b64,
            }],
        }))
        .context("serialize DSSE envelope")?;
        let rekor_http = http_client_for_url(rekor_base, SIGSTORE_TIMEOUT)?;
        let rekor_entry =
            submit_rekor_dsse(&rekor_http, rekor_base, &envelope_json, &leaf_pem).await?;
        Ok((leaf_pem, rekor_entry))
    })?;

    let leaf_der_b64 = pem_to_der_b64(&leaf_pem)?;
    let bundle =
        build_sigstore_bundle_v03(&leaf_der_b64, &payload_b64, &dsse_sig_b64, &rekor_entry)?;
    serde_json::to_string(&bundle).context("serialize Sigstore v0.3 bundle")
}

/// Extract the Fulcio proof-of-possession identity (`email` if present, else
/// `sub`) from an unverified OIDC JWT payload.
pub(crate) fn extract_jwt_identity(jwt: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Claims {
        #[serde(default)]
        email: Option<String>,
        #[serde(default)]
        sub: Option<String>,
    }
    let mut parts = jwt.split('.');
    let (_header, Some(payload_b64), Some(_sig), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        bail!("invalid OIDC JWT format (expected 3 dot-separated segments)");
    };
    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .context("base64url-decode OIDC JWT payload")?;
    let claims: Claims =
        serde_json::from_slice(&payload_bytes).context("parse OIDC JWT claims JSON")?;
    claims
        .email
        .filter(|s| !s.is_empty())
        .or_else(|| claims.sub.filter(|s| !s.is_empty()))
        .context("OIDC JWT claims contain neither `email` nor `sub`")
}

/// Encode a 65-byte uncompressed P-256 public key into `SubjectPublicKeyInfo`
/// PEM (`-----BEGIN PUBLIC KEY-----`).
pub(crate) fn encode_p256_spki_pem(uncompressed_point: &[u8]) -> Result<String> {
    ensure!(
        uncompressed_point.len() == 65 && uncompressed_point[0] == 0x04,
        "unexpected P-256 public key length ({} bytes)",
        uncompressed_point.len()
    );
    let mut der = Vec::with_capacity(P256_SPKI_DER_PREFIX.len() + uncompressed_point.len());
    der.extend_from_slice(&P256_SPKI_DER_PREFIX);
    der.extend_from_slice(uncompressed_point);
    Ok(wrap_pem("PUBLIC KEY", &STANDARD.encode(&der)))
}

/// DSSE Pre-Authentication Encoding (`PAE(type, body)`):
/// `DSSEv1 <len(type)> <type> <len(body)> <body>`.
pub(crate) fn dsse_pae(payload_type: &str, payload: &[u8]) -> Vec<u8> {
    let prefix = format!(
        "DSSEv1 {} {payload_type} {} ",
        payload_type.len(),
        payload.len()
    );
    let mut out = Vec::with_capacity(prefix.len() + payload.len());
    out.extend_from_slice(prefix.as_bytes());
    out.extend_from_slice(payload);
    out
}

fn wrap_pem(label: &str, b64: &str) -> String {
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        if let Ok(line) = str::from_utf8(chunk) {
            out.push_str(line);
            out.push('\n');
        }
    }
    let _ = writeln!(out, "-----END {label}-----");
    out
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: [char; 16] = [
        '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'a', 'b', 'c', 'd', 'e', 'f',
    ];
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[usize::from(b >> 4)]);
        out.push(HEX[usize::from(b & 0x0f)]);
    }
    out
}

#[cfg(test)]
mod tests;
