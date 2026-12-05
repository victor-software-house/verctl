//! Fulcio v2 certificate issuance, Rekor v1 DSSE transparency log submission,
//! and Sigstore Bundle v0.3 JSON assembly.

use std::collections::BTreeMap;

use anyhow::{Context, Result, bail, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use reqwest::header::CONTENT_TYPE;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{IN_TOTO_PAYLOAD_TYPE, SIGSTORE_BUNDLE_V03_MEDIA_TYPE};
use crate::protocol::RegistryError;

/// Fulcio v2 `PublicKeyAlgorithm` enum serialized as the exact proto3 JSON
/// variant name (making invalid or empty algorithm strings unrepresentable).
#[derive(Serialize)]
enum FulcioAlgorithm {
    #[serde(rename = "ECDSA")]
    Ecdsa,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FulcioCertRequest<'a> {
    credentials: FulcioCredentials<'a>,
    public_key_request: FulcioPublicKeyRequest<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FulcioCredentials<'a> {
    oidc_identity_token: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FulcioPublicKeyRequest<'a> {
    public_key: FulcioPublicKey<'a>,
    proof_of_possession: &'a str,
}

#[derive(Serialize)]
struct FulcioPublicKey<'a> {
    algorithm: FulcioAlgorithm,
    content: &'a str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FulcioCertResponse {
    #[serde(default)]
    signed_certificate_embedded_sct: Option<FulcioChainWrap>,
    #[serde(default)]
    signed_certificate_detached_sct: Option<FulcioDetachedWrap>,
}

#[derive(Deserialize)]
struct FulcioChainWrap {
    chain: FulcioChain,
}

#[derive(Deserialize)]
struct FulcioDetachedWrap {
    chain: FulcioChain,
}

#[derive(Deserialize)]
struct FulcioChain {
    certificates: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RekorLogEntryWire {
    body: String,
    integrated_time: i64,
    #[serde(rename = "logID")]
    log_id: String,
    log_index: i64,
    #[serde(default)]
    verification: Option<RekorVerificationWire>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RekorVerificationWire {
    #[serde(default)]
    signed_entry_timestamp: Option<String>,
    #[serde(default)]
    inclusion_proof: Option<RekorInclusionProofWire>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RekorInclusionProofWire {
    checkpoint: String,
    hashes: Vec<String>,
    log_index: i64,
    root_hash: String,
    tree_size: u64,
}

pub(super) async fn request_fulcio_cert(
    http: &reqwest::Client,
    fulcio_base: &str,
    oidc_token: &str,
    public_key_pem: &str,
    proof_of_possession_b64: &str,
) -> Result<String> {
    let url = format!("{fulcio_base}/api/v2/signingCert");
    let request = FulcioCertRequest {
        credentials: FulcioCredentials {
            oidc_identity_token: oidc_token,
        },
        public_key_request: FulcioPublicKeyRequest {
            public_key: FulcioPublicKey {
                algorithm: FulcioAlgorithm::Ecdsa,
                content: public_key_pem,
            },
            proof_of_possession: proof_of_possession_b64,
        },
    };
    let body_bytes = serde_json::to_vec(&request).context("serialize Fulcio request")?;
    let response = http
        .post(&url)
        .header(CONTENT_TYPE, "application/json")
        .body(body_bytes)
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(RegistryError::Provenance {
            stage: "fulcio",
            detail: format!("signingCert failed ({status}): {}", body.trim()),
        }
        .into());
    }
    let parsed: FulcioCertResponse =
        serde_json::from_str(&body).context("parse Fulcio v2 signingCert response")?;
    let chain = parsed
        .signed_certificate_embedded_sct
        .map(|w| w.chain.certificates)
        .or_else(|| {
            parsed
                .signed_certificate_detached_sct
                .map(|w| w.chain.certificates)
        })
        .unwrap_or_default();
    chain
        .into_iter()
        .next()
        .context("Fulcio v2 signingCert response contained no leaf certificate")
}

pub(super) async fn submit_rekor_dsse(
    http: &reqwest::Client,
    rekor_base: &str,
    envelope_json: &str,
    leaf_pem: &str,
) -> Result<RekorLogEntryWire> {
    let url = format!("{rekor_base}/api/v1/log/entries");
    let verifier_b64 = STANDARD.encode(leaf_pem.as_bytes());
    let payload = json!({
        "apiVersion": "0.0.1",
        "kind": "dsse",
        "spec": {
            "proposedContent": {
                "envelope": envelope_json,
                "verifiers": [verifier_b64],
            },
        },
    });
    let body_bytes = serde_json::to_vec(&payload).context("serialize Rekor DSSE request")?;
    let response = http
        .post(&url)
        .header(CONTENT_TYPE, "application/json")
        .body(body_bytes)
        .send()
        .await
        .with_context(|| format!("POST {url}"))?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(RegistryError::Provenance {
            stage: "rekor",
            detail: format!("log entry submission failed ({status}): {}", body.trim()),
        }
        .into());
    }
    let map: BTreeMap<String, RekorLogEntryWire> =
        serde_json::from_str(&body).context("parse Rekor v1 log entry response")?;
    map.into_values()
        .next()
        .context("Rekor v1 response map contained no log entry")
}

pub(super) fn pem_to_der_b64(pem: &str) -> Result<String> {
    let b64: String = pem
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with("-----"))
        .collect();
    ensure!(!b64.is_empty(), "Fulcio returned an empty PEM certificate");
    STANDARD
        .decode(&b64)
        .context("decode base64 body of Fulcio PEM certificate")?;
    Ok(b64)
}

pub(super) fn build_sigstore_bundle_v03(
    leaf_der_b64: &str,
    payload_b64: &str,
    dsse_sig_b64: &str,
    entry: &RekorLogEntryWire,
) -> Result<Value> {
    let key_id_b64 = STANDARD.encode(decode_hex(&entry.log_id, "Rekor logID")?);
    let mut tlog = Map::new();
    tlog.insert(
        "logIndex".to_owned(),
        Value::String(entry.log_index.to_string()),
    );
    tlog.insert("logId".to_owned(), json!({ "keyId": key_id_b64 }));
    tlog.insert(
        "kindVersion".to_owned(),
        json!({ "kind": "dsse", "version": "0.0.1" }),
    );
    tlog.insert(
        "integratedTime".to_owned(),
        Value::String(entry.integrated_time.to_string()),
    );
    if let Some(ver) = &entry.verification {
        if let Some(set) = &ver.signed_entry_timestamp {
            tlog.insert(
                "inclusionPromise".to_owned(),
                json!({ "signedEntryTimestamp": set }),
            );
        }
        if let Some(proof) = &ver.inclusion_proof {
            let root_hash_b64 = STANDARD.encode(decode_hex(&proof.root_hash, "Rekor rootHash")?);
            let mut hashes_b64 = Vec::with_capacity(proof.hashes.len());
            for hash_hex in &proof.hashes {
                hashes_b64.push(STANDARD.encode(decode_hex(hash_hex, "Rekor proof hash")?));
            }
            tlog.insert(
                "inclusionProof".to_owned(),
                json!({
                    "logIndex": proof.log_index.to_string(),
                    "rootHash": root_hash_b64,
                    "treeSize": proof.tree_size.to_string(),
                    "hashes": hashes_b64,
                    "checkpoint": {
                        "envelope": proof.checkpoint,
                    },
                }),
            );
        }
    }
    tlog.insert(
        "canonicalizedBody".to_owned(),
        Value::String(entry.body.clone()),
    );

    Ok(json!({
        "mediaType": SIGSTORE_BUNDLE_V03_MEDIA_TYPE,
        "verificationMaterial": {
            "certificate": {
                "rawBytes": leaf_der_b64,
            },
            "tlogEntries": [Value::Object(tlog)],
        },
        "dsseEnvelope": {
            "payloadType": IN_TOTO_PAYLOAD_TYPE,
            "payload": payload_b64,
            "signatures": [{
                "sig": dsse_sig_b64,
            }],
        },
    }))
}

fn decode_hex(hex: &str, label: &str) -> Result<Vec<u8>> {
    let (pairs, rem) = hex.as_bytes().as_chunks::<2>();
    ensure!(rem.is_empty(), "{label} has odd hex length");
    let mut out = Vec::with_capacity(pairs.len());
    for &[hi_byte, lo_byte] in pairs {
        let hi = hex_nibble(hi_byte).with_context(|| format!("invalid hex in {label}"))?;
        let lo = hex_nibble(lo_byte).with_context(|| format!("invalid hex in {label}"))?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => bail!("invalid hex byte 0x{byte:02x}"),
    }
}
