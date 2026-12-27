use rstest::{fixture, rstest};
use serde_json::{Value, json};
use tokio::task;
use wiremock::matchers::{body_json, header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{
    PublishAccess, TrustpubOnlyOutcome, crates_io_set_trustpub_only, crates_io_trustpub_only,
};

#[fixture]
async fn mock_server() -> MockServer {
    MockServer::start().await
}

fn slim_crate_payload(name: &str, access: PublishAccess) -> Value {
    let trustpub_only = matches!(access, PublishAccess::TrustedOnly);
    json!({
        "crate": {
            "id": name,
            "name": name,
            "trustpub_only": trustpub_only,
            "versions": null,
            "keywords": null,
            "categories": null,
        },
        "versions": null,
        "keywords": null,
        "categories": null,
    })
}

#[rstest]
#[case::trusted_only("demo", Some(PublishAccess::TrustedOnly))]
#[case::allow_tokens("tokens", Some(PublishAccess::AllowTokens))]
#[case::missing_crate("absent", None)]
#[tokio::test]
#[awt]
async fn get_trustpub_only_reads_flag_and_handles_missing_crate(
    #[future] mock_server: MockServer,
    #[case] crate_name: &'static str,
    #[case] expected: Option<PublishAccess>,
) {
    let response = expected.map_or_else(
        || ResponseTemplate::new(404),
        |access| ResponseTemplate::new(200).set_body_json(slim_crate_payload(crate_name, access)),
    );
    Mock::given(method("GET"))
        .and(path(format!("/api/v1/crates/{crate_name}")))
        .and(query_param("include", ""))
        .respond_with(response)
        .mount(&mock_server)
        .await;

    let base = format!("{}/api/v1", mock_server.uri());
    let actual = task::spawn_blocking(move || crates_io_trustpub_only(&base, crate_name))
        .await
        .expect("join blocking trustpub_only lookup")
        .expect("crates_io_trustpub_only result");
    assert_eq!(actual, expected);
}

#[rstest]
#[case::updated(
    "demo",
    200,
    json!({ "crate": { "id": "demo", "name": "demo", "trustpub_only": true } }),
    TrustpubOnlyOutcome::Updated
)]
#[case::refused(
    "forbidden",
    403,
    json!({ "errors": [{ "detail": "only owners have permission to modify crate settings" }] }),
    TrustpubOnlyOutcome::Refused {
        detail: "only owners have permission to modify crate settings".to_owned(),
    }
)]
#[tokio::test]
#[awt]
async fn patch_trustpub_only_updates_and_surfaces_refusal(
    #[future] mock_server: MockServer,
    #[case] crate_name: &'static str,
    #[case] status: u16,
    #[case] body: Value,
    #[case] expected: TrustpubOnlyOutcome,
) {
    Mock::given(method("PATCH"))
        .and(path(format!("/api/v1/crates/{crate_name}")))
        .and(header("authorization", "cio-owner"))
        .and(body_json(json!({ "crate": { "trustpub_only": true } })))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(&mock_server)
        .await;

    let base = format!("{}/api/v1", mock_server.uri());
    let actual = task::spawn_blocking(move || {
        crates_io_set_trustpub_only(&base, crate_name, "cio-owner", PublishAccess::TrustedOnly)
    })
    .await
    .expect("join blocking set_trustpub_only")
    .expect("crates_io_set_trustpub_only result");
    assert_eq!(actual, expected);
}
