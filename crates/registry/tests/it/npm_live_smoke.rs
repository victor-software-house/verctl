//! ToS-clean live npm and Sigstore Staging smoke check.
//!
//! Never publishes dummy packages to `registry.npmjs.org`. Instead it verifies:
//! 1. Read-only `GET` packument and `HEAD` tarball probes against `https://registry.npmjs.org`
//!    (`semver@7.7.1`).
//! 2. Keyless Sigstore v0.3 provenance signing against official Sigstore
//!    Staging (`https://fulcio.sigstage.dev` and `https://rekor.sigstage.dev`)
//!    when GitHub Actions OIDC env vars are present, verifying the returned
//!    Sigstore Bundle v0.3 JSON structure.

use std::env;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::runtime::Builder;
use verctl_core::lookup;
use verctl_registry::npm::{
    GithubProvenanceContext, NPM_REGISTRY, SIGSTORE_BUNDLE_V03_MEDIA_TYPE, SIGSTORE_OIDC_AUDIENCE,
    build_github_slsa_statement, npm_packument_lists, npm_version_ready, sign_npm_provenance,
};
use verctl_registry::{ContractReport, ContractStatus};

const FULCIO_STAGING_URL: &str = "https://fulcio.sigstage.dev";
const REKOR_STAGING_URL: &str = "https://rekor.sigstage.dev";
const READ_ONLY_PACKAGE: &str = "semver";
const READ_ONLY_VERSION: &str = "7.7.1";

#[derive(Deserialize)]
struct OidcReply {
    #[serde(rename = "value")]
    jwt: String,
}

fn verify_sigstore_bundle_structure(bundle_json: &str) -> Result<()> {
    let parsed: Value = serde_json::from_str(bundle_json).context("parse Sigstore bundle JSON")?;
    ensure!(
        parsed["mediaType"].as_str() == Some(SIGSTORE_BUNDLE_V03_MEDIA_TYPE),
        "unexpected Sigstore mediaType: {}",
        parsed["mediaType"]
    );
    let cert_b64 = parsed["verificationMaterial"]["certificate"]["rawBytes"]
        .as_str()
        .context("missing verificationMaterial.certificate.rawBytes")?;
    ensure!(
        !STANDARD
            .decode(cert_b64)
            .context("decode leaf cert")?
            .is_empty(),
        "empty leaf certificate bytes"
    );
    let sig_b64 = parsed["dsseEnvelope"]["signatures"][0]["sig"]
        .as_str()
        .context("missing dsseEnvelope.signatures[0].sig")?;
    ensure!(
        !STANDARD
            .decode(sig_b64)
            .context("decode DSSE sig")?
            .is_empty(),
        "empty DSSE signature"
    );
    let tlog_entries = parsed["verificationMaterial"]["tlogEntries"]
        .as_array()
        .context("missing verificationMaterial.tlogEntries")?;
    ensure!(
        !tlog_entries.is_empty(),
        "Sigstore bundle contains no Rekor transparency log entry"
    );
    Ok(())
}

fn fetch_actions_oidc_jwt(url: &str, token: &str, audience: &str) -> Result<String> {
    let sep = if url.contains('?') { '&' } else { '?' };
    let full = format!("{url}{sep}audience={audience}");
    let body = Builder::new_current_thread()
        .enable_all()
        .build()
        .context("build tokio runtime")?
        .block_on(async {
            let client = Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .context("HTTP client")?;
            let resp = client
                .get(&full)
                .bearer_auth(token)
                .send()
                .await
                .map_err(|err| lookup::unavailable(anyhow!("GET OIDC token: {err}")))?;
            let status = resp.status();
            let text = resp.text().await.unwrap_or_default();
            if status.is_server_error() || status.as_u16() == 429 || status.as_u16() == 408 {
                return Err(lookup::unavailable(anyhow!(
                    "OIDC token endpoint returned {status}"
                )));
            }
            if !status.is_success() {
                bail!("OIDC token endpoint returned {status}: {}", text.trim());
            }
            Ok(text)
        })?;
    let reply: OidcReply = serde_json::from_str(&body).context("parse OIDC token JSON")?;
    ensure!(!reply.jwt.is_empty(), "empty OIDC JWT value");
    Ok(reply.jwt)
}

fn run_live_smoke() -> Result<()> {
    ensure!(
        npm_packument_lists(NPM_REGISTRY, READ_ONLY_PACKAGE, READ_ONLY_VERSION, None)?,
        "registry.npmjs.org packument did not list {READ_ONLY_PACKAGE}@{READ_ONLY_VERSION}"
    );
    ensure!(
        npm_version_ready(NPM_REGISTRY, READ_ONLY_PACKAGE, READ_ONLY_VERSION, None)?,
        "registry.npmjs.org HEAD tarball probe failed for {READ_ONLY_PACKAGE}@{READ_ONLY_VERSION}"
    );

    if let (Ok(req_url), Ok(req_token)) = (
        env::var("ACTIONS_ID_TOKEN_REQUEST_URL"),
        env::var("ACTIONS_ID_TOKEN_REQUEST_TOKEN"),
    ) && !req_url.is_empty()
        && !req_token.is_empty()
    {
        let jwt = fetch_actions_oidc_jwt(&req_url, &req_token, SIGSTORE_OIDC_AUDIENCE)?;
        let ctx = GithubProvenanceContext::from_env()?;
        let statement = build_github_slsa_statement(
            "@verctl-smoke/sigstage-dryrun",
            "0.0.0-smoke.1",
            b"verctl sigstore staging smoke payload\n",
            &ctx,
        );
        let bundle_json =
            sign_npm_provenance(&statement, &jwt, FULCIO_STAGING_URL, REKOR_STAGING_URL)?;
        verify_sigstore_bundle_structure(&bundle_json)?;
    }
    Ok(())
}

#[test]
fn sigstore_bundle_validator_accepts_v03_and_rejects_missing_tlog() {
    let valid = json!({
        "mediaType": SIGSTORE_BUNDLE_V03_MEDIA_TYPE,
        "verificationMaterial": {
            "certificate": { "rawBytes": STANDARD.encode(b"der-cert") },
            "tlogEntries": [{ "logIndex": "1" }]
        },
        "dsseEnvelope": {
            "signatures": [{ "sig": STANDARD.encode(b"sig-bytes") }]
        }
    })
    .to_string();
    verify_sigstore_bundle_structure(&valid).expect("valid v0.3 bundle");

    let missing_tlog = json!({
        "mediaType": SIGSTORE_BUNDLE_V03_MEDIA_TYPE,
        "verificationMaterial": {
            "certificate": { "rawBytes": STANDARD.encode(b"der-cert") },
            "tlogEntries": []
        },
        "dsseEnvelope": {
            "signatures": [{ "sig": STANDARD.encode(b"sig-bytes") }]
        }
    })
    .to_string();
    let err = verify_sigstore_bundle_structure(&missing_tlog).unwrap_err();
    insta::assert_snapshot!(
        format!("{err:#}"),
        @"Sigstore bundle contains no Rekor transparency log entry"
    );
}

#[test]
#[ignore = "contacts live registry.npmjs.org (read-only) and Sigstore Staging; run in scheduled workflow"]
fn live_npm_and_sigstore_staging_smoke() {
    let report = ContractReport::from_result("npm-smoke", run_live_smoke());
    report
        .write_if_env_configured()
        .expect("write smoke report");
    if let ContractStatus::Drift { detail } = report.status {
        panic!("npm / Sigstore Staging live smoke failed: {detail}");
    }
}
