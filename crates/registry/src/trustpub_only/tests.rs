use serde_json::json;
use tokio::task;
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{
    PublishAccess, TrustpubOnlyOutcome, crates_io_set_trustpub_only, crates_io_trustpub_only,
};

#[tokio::test]
async fn get_trustpub_only_reads_flag_and_handles_missing_crate() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/crates/demo"))
        .and(query_param("include", ""))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "crate": {
                "id": "demo",
                "name": "demo",
                "trustpub_only": true,
                "versions": null,
                "keywords": null,
                "categories": null,
            },
            "versions": null,
            "keywords": null,
            "categories": null,
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/crates/tokens"))
        .and(query_param("include", ""))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "crate": {
                "id": "tokens",
                "name": "tokens",
                "trustpub_only": false,
                "versions": null,
                "keywords": null,
                "categories": null,
            },
            "versions": null,
            "keywords": null,
            "categories": null,
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/crates/absent"))
        .and(query_param("include", ""))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let base = format!("{}/api/v1", server.uri());
    let enabled = task::spawn_blocking({
        let base = base.clone();
        move || crates_io_trustpub_only(&base, "demo")
    })
    .await
    .expect("join blocking trustpub_only lookup")
    .expect("crates_io_trustpub_only result");
    assert_eq!(enabled, Some(PublishAccess::TrustedOnly));

    let allow_tokens = task::spawn_blocking({
        let base = base.clone();
        move || crates_io_trustpub_only(&base, "tokens")
    })
    .await
    .expect("join blocking allow_tokens lookup")
    .expect("crates_io_trustpub_only allow_tokens result");
    assert_eq!(allow_tokens, Some(PublishAccess::AllowTokens));

    let absent = task::spawn_blocking(move || crates_io_trustpub_only(&base, "absent"))
        .await
        .expect("join blocking absent trustpub_only lookup")
        .expect("crates_io_trustpub_only absent result");
    assert_eq!(absent, None);
}

#[tokio::test]
async fn patch_trustpub_only_updates_and_surfaces_refusal() {
    let server = MockServer::start().await;
    Mock::given(method("PATCH"))
        .and(path("/api/v1/crates/demo"))
        .and(header("authorization", "cio-owner"))
        .and(body_json(json!({ "crate": { "trustpub_only": true } })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "crate": { "id": "demo", "name": "demo", "trustpub_only": true }
        })))
        .mount(&server)
        .await;
    Mock::given(method("PATCH"))
        .and(path("/api/v1/crates/forbidden"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "errors": [{ "detail": "only owners have permission to modify crate settings" }]
        })))
        .mount(&server)
        .await;

    let base = format!("{}/api/v1", server.uri());
    let updated = task::spawn_blocking({
        let base = base.clone();
        move || crates_io_set_trustpub_only(&base, "demo", "cio-owner", PublishAccess::TrustedOnly)
    })
    .await
    .expect("join blocking set_trustpub_only")
    .expect("crates_io_set_trustpub_only updated result");
    assert_eq!(updated, TrustpubOnlyOutcome::Updated);

    let refused = task::spawn_blocking(move || {
        crates_io_set_trustpub_only(&base, "forbidden", "cio-owner", PublishAccess::TrustedOnly)
    })
    .await
    .expect("join blocking refused set_trustpub_only")
    .expect("crates_io_set_trustpub_only refused result");
    assert_eq!(
        refused,
        TrustpubOnlyOutcome::Refused {
            detail: "only owners have permission to modify crate settings".to_owned(),
        }
    );
}
