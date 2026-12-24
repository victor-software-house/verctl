use std::collections::BTreeMap;

use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1, UnparsedPublicKey};
use indoc::{formatdoc, indoc};
use rstest::rstest;
use serde_json::json;
use tokio::task::spawn_blocking;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

#[test]
fn provenance_statement_and_helpers_match_sigstore_spec() {
    assert_eq!(npm_purl("@acme/web", "1.2.3"), "pkg:npm/%40acme/web@1.2.3");
    assert_eq!(npm_purl("plain", "0.1.0"), "pkg:npm/plain@0.1.0");

    let env_map = BTreeMap::from([
        ("GITHUB_REPOSITORY", "acme/web"),
        ("GITHUB_REPOSITORY_ID", "100"),
        ("GITHUB_REPOSITORY_OWNER_ID", "42"),
        ("GITHUB_SHA", "deadbeef"),
        ("GITHUB_REF", "refs/heads/main"),
        (
            "GITHUB_WORKFLOW_REF",
            "acme/web/.github/workflows/release.yml@refs/heads/main",
        ),
        ("GITHUB_RUN_ID", "999"),
        ("GITHUB_EVENT_NAME", "push"),
    ]);
    let ctx = GithubProvenanceContext::from_lookup(|k| env_map.get(k).map(|v| (*v).to_owned()))
        .expect("build context");
    assert_eq!(ctx.workflow_path, ".github/workflows/release.yml");
    assert_eq!(ctx.run_attempt, "1");
    assert_eq!(ctx.server_url, "https://github.com");
    assert_eq!(ctx.runner_environment, "github-hosted");

    let stmt = build_github_slsa_statement("@acme/web", "1.2.3", b"tarball-bytes", &ctx);
    assert_eq!(stmt["_type"], "https://in-toto.io/Statement/v1");
    assert_eq!(stmt["predicateType"], "https://slsa.dev/provenance/v1");
    assert_eq!(stmt["subject"][0]["name"], "pkg:npm/%40acme/web@1.2.3");
    assert_eq!(
        stmt["subject"][0]["digest"]["sha512"]
            .as_str()
            .expect("sha512 hex")
            .len(),
        128
    );
    assert_eq!(
        stmt["predicate"]["buildDefinition"]["externalParameters"]["workflow"]["path"],
        ".github/workflows/release.yml"
    );
    assert_eq!(
        stmt["predicate"]["runDetails"]["metadata"]["invocationId"],
        "https://github.com/acme/web/actions/runs/999/attempts/1"
    );

    let pae = dsse_pae("application/vnd.in-toto+json", b"{}");
    assert_eq!(pae, b"DSSEv1 28 application/vnd.in-toto+json 2 {}");

    let mut fake_point = [0x11_u8; 65];
    fake_point[0] = 0x04;
    let pem = encode_p256_spki_pem(&fake_point).expect("spki pem");
    assert!(pem.starts_with("-----BEGIN PUBLIC KEY-----\n"));
    assert!(pem.ends_with("-----END PUBLIC KEY-----\n"));
    let der_b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    assert_eq!(STANDARD.decode(der_b64).expect("decode der").len(), 91);

    let sub_payload = URL_SAFE_NO_PAD.encode(r#"{"sub":"repo:acme/web:ref:refs/heads/main"}"#);
    assert_eq!(
        extract_jwt_identity(&format!("hdr.{sub_payload}.sig")).expect("sub"),
        "repo:acme/web:ref:refs/heads/main"
    );
    let email_payload = URL_SAFE_NO_PAD.encode(r#"{"email":"ci@example.com","sub":"ignored"}"#);
    assert_eq!(
        extract_jwt_identity(&format!("hdr.{email_payload}.sig")).expect("email"),
        "ci@example.com"
    );
    let bad_jwt = extract_jwt_identity("not-a-jwt").expect_err("reject malformed jwt");
    insta::assert_snapshot!(
        format!("{bad_jwt:#}"),
        @"invalid OIDC JWT format (expected 3 dot-separated segments)"
    );
}

async fn mount_sigstore_mocks(server: &MockServer, leaf_pem: String) {
    Mock::given(method("POST"))
        .and(path("/api/v2/signingCert"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "signedCertificateEmbeddedSct": {
                "chain": {
                    "certificates": [leaf_pem]
                }
            }
        })))
        .mount(server)
        .await;

    let log_id_hex = "c0d23d6ad406973f9559f3ba2d1ca01f84147d8ffc5b8445c224f98b9591801d";
    let root_hash_hex = "aabbccddeeff00112233445566778899aabbccddeeff00112233445566778899";
    let leaf_hash_hex = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    let checkpoint = indoc! {"
        rekor.sigstore.dev - 1
        100
        root

        -- sig
    "};
    Mock::given(method("POST"))
        .and(path("/api/v1/log/entries"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "entry-uuid-1": {
                "body": STANDARD.encode(b"canonical-dsse-body"),
                "integratedTime": 1_733_400_000_i64,
                "logID": log_id_hex,
                "logIndex": 42_i64,
                "verification": {
                    "signedEntryTimestamp": STANDARD.encode(b"set-bytes"),
                    "inclusionProof": {
                        "checkpoint": checkpoint,
                        "hashes": [leaf_hash_hex],
                        "logIndex": 42_i64,
                        "rootHash": root_hash_hex,
                        "treeSize": 100_u64
                    }
                }
            }
        })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn mock_sigstore_provenance_signs_verifiable_bundle_v03() {
    let server = MockServer::start().await;
    let uri = server.uri();

    let leaf_der = b"synthetic-x509-leaf-cert-der";
    let leaf_b64 = STANDARD.encode(leaf_der);
    let leaf_pem = formatdoc! {"
        -----BEGIN CERTIFICATE-----
        {leaf_b64}
        -----END CERTIFICATE-----
    "};
    mount_sigstore_mocks(&server, leaf_pem).await;

    let ctx = GithubProvenanceContext {
        repository: "acme/web".to_owned(),
        repository_id: "1".to_owned(),
        repository_owner_id: "2".to_owned(),
        sha: "0123456789abcdef".to_owned(),
        git_ref: "refs/heads/main".to_owned(),
        workflow_path: ".github/workflows/release.yml".to_owned(),
        run_id: "55".to_owned(),
        run_attempt: "1".to_owned(),
        event_name: "push".to_owned(),
        server_url: "https://github.com".to_owned(),
        runner_environment: "github-hosted".to_owned(),
    };
    let statement = build_github_slsa_statement("@acme/web", "1.0.0", b"tgz", &ctx);
    let jwt = format!(
        "hdr.{}.sig",
        URL_SAFE_NO_PAD.encode(r#"{"sub":"repo:acme/web:ref:refs/heads/main"}"#)
    );
    let fulcio = uri.clone();
    let rekor = uri.clone();
    let stmt_clone = statement.clone();
    let bundle_json =
        spawn_blocking(move || sign_npm_provenance(&stmt_clone, &jwt, &fulcio, &rekor))
            .await
            .expect("join sign")
            .expect("sign provenance");

    let bundle: Value = serde_json::from_str(&bundle_json).expect("bundle json");
    assert_eq!(bundle["mediaType"], SIGSTORE_BUNDLE_V03_MEDIA_TYPE);
    assert_eq!(
        bundle["verificationMaterial"]["certificate"]["rawBytes"],
        STANDARD.encode(leaf_der)
    );
    assert_eq!(
        bundle["verificationMaterial"]["tlogEntries"][0]["logIndex"],
        "42"
    );
    assert_eq!(
        bundle["verificationMaterial"]["tlogEntries"][0]["integratedTime"],
        "1733400000"
    );
    assert_eq!(
        bundle["verificationMaterial"]["tlogEntries"][0]["kindVersion"]["kind"],
        "dsse"
    );
    assert_eq!(bundle["dsseEnvelope"]["payloadType"], IN_TOTO_PAYLOAD_TYPE);

    // Verify Fulcio received explicit algorithm "ECDSA" and cryptographically
    // verify the DSSE signature with aws-lc-rs against that public key.
    let requests = server.received_requests().await.expect("requests");
    let fulcio_req: Value = serde_json::from_slice(&requests[0].body).expect("fulcio req");
    assert_eq!(
        fulcio_req["publicKeyRequest"]["publicKey"]["algorithm"],
        "ECDSA"
    );
    let pub_pem = fulcio_req["publicKeyRequest"]["publicKey"]["content"]
        .as_str()
        .expect("pub pem");
    let pub_der = STANDARD
        .decode(
            pub_pem
                .lines()
                .filter(|l| !l.starts_with("-----"))
                .collect::<String>(),
        )
        .expect("pub der");
    let raw_point = &pub_der[26..];
    let payload_bytes = STANDARD
        .decode(bundle["dsseEnvelope"]["payload"].as_str().expect("payload"))
        .expect("decode payload");
    let sig_bytes = STANDARD
        .decode(
            bundle["dsseEnvelope"]["signatures"][0]["sig"]
                .as_str()
                .expect("sig"),
        )
        .expect("decode sig");
    let pae = dsse_pae(IN_TOTO_PAYLOAD_TYPE, &payload_bytes);
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, raw_point)
        .verify(&pae, &sig_bytes)
        .expect("DSSE P-256 signature must cryptographically verify");
}

#[derive(Clone, Copy)]
enum ProvenanceValidationCase {
    EmptyJwtClaims,
    ShortPublicKey,
    MissingRepositoryEnv,
    MalformedWorkflowRef,
}

#[rstest]
#[case::empty_jwt_claims(
    ProvenanceValidationCase::EmptyJwtClaims,
    "OIDC JWT claims contain neither `email` nor `sub`"
)]
#[case::short_public_key(
    ProvenanceValidationCase::ShortPublicKey,
    "unexpected P-256 public key length (10 bytes)"
)]
#[case::missing_repository_env(
    ProvenanceValidationCase::MissingRepositoryEnv,
    "missing GITHUB_REPOSITORY required for npm provenance attestation"
)]
#[case::malformed_workflow_ref(
    ProvenanceValidationCase::MalformedWorkflowRef,
    r#"cannot extract workflow path from GITHUB_WORKFLOW_REF="no-slash""#
)]
fn provenance_validation_rejects_invalid_inputs(
    #[case] case: ProvenanceValidationCase,
    #[case] expected: &str,
) {
    let err = match case {
        ProvenanceValidationCase::EmptyJwtClaims => {
            let empty_jwt = format!("h.{}.s", URL_SAFE_NO_PAD.encode("{}"));
            extract_jwt_identity(&empty_jwt).unwrap_err()
        }
        ProvenanceValidationCase::ShortPublicKey => {
            encode_p256_spki_pem(&[0x04_u8; 10]).unwrap_err()
        }
        ProvenanceValidationCase::MissingRepositoryEnv => {
            GithubProvenanceContext::from_lookup(|_| None).unwrap_err()
        }
        ProvenanceValidationCase::MalformedWorkflowRef => {
            let bad_wf = BTreeMap::from([
                ("GITHUB_REPOSITORY", "acme/web"),
                ("GITHUB_REPOSITORY_ID", "1"),
                ("GITHUB_REPOSITORY_OWNER_ID", "2"),
                ("GITHUB_SHA", "abc"),
                ("GITHUB_REF", "refs/heads/main"),
                ("GITHUB_WORKFLOW_REF", "no-slash"),
                ("GITHUB_RUN_ID", "3"),
                ("GITHUB_EVENT_NAME", "push"),
            ]);
            GithubProvenanceContext::from_lookup(|k| bad_wf.get(k).map(|v| (*v).to_owned()))
                .unwrap_err()
        }
    };
    assert_eq!(format!("{err:#}"), expected);
}

#[tokio::test]
async fn provenance_error_paths_cover_fulcio_and_rekor_failures() {
    let server = MockServer::start().await;
    let uri = server.uri();
    Mock::given(method("POST"))
        .and(path("/api/v2/signingCert"))
        .respond_with(ResponseTemplate::new(500).set_body_string("fulcio down"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let leaf_b64 = STANDARD.encode(b"leaf");
    let leaf_pem = formatdoc! {"
        -----BEGIN CERTIFICATE-----
        {leaf_b64}
        -----END CERTIFICATE-----
    "};
    Mock::given(method("POST"))
        .and(path("/api/v2/signingCert"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "signedCertificateDetachedSct": { "chain": { "certificates": [leaf_pem] } }
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v1/log/entries"))
        .respond_with(ResponseTemplate::new(500).set_body_string("rekor down"))
        .mount(&server)
        .await;

    let jwt = format!(
        "h.{}.s",
        URL_SAFE_NO_PAD.encode(r#"{"sub":"repo:acme/web"}"#)
    );
    let stmt = json!({"_type": "https://in-toto.io/Statement/v1"});
    spawn_blocking(move || {
        let fulcio_err = sign_npm_provenance(&stmt, &jwt, &uri, &uri).unwrap_err();
        insta::assert_snapshot!(
            format!("{fulcio_err:#}"),
            @"sigstore provenance (fulcio): signingCert failed (500 Internal Server Error): fulcio down"
        );
        let rekor_err = sign_npm_provenance(&stmt, &jwt, &uri, &uri).unwrap_err();
        insta::assert_snapshot!(
            format!("{rekor_err:#}"),
            @"sigstore provenance (rekor): log entry submission failed (500 Internal Server Error): rekor down"
        );
    })
    .await
    .unwrap();
}
