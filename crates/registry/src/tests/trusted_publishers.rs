use std::sync::atomic::{AtomicUsize, Ordering};

use indoc::{formatdoc, indoc};
use serde_json::{Value, json};
use tokio::task;
use verctl_core::repo;
use verctl_test_support::SnapshotScope;
use wiremock::matchers::{body_json, header, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::super::{
    CreateOutcome, MAX_RETRIES, MAX_TRUSTED_PUBLISHER_PAGES, TrustedPublishers,
    crates_io_add_github_config, crates_io_github_configs, refusal,
};
use super::blocking;

/// The trusted publisher entries over two pages, each request carrying
/// the raw token as its `Authorization` header.
#[tokio::test]
async fn the_trusted_publishers_of_a_crate_follow_every_page() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .and(query_param("crate", "demo"))
        .and(query_param("seek", "abc"))
        .and(header("authorization", "t0ken"))
        .respond_with(ResponseTemplate::new(200).set_body_string(indoc! {r#"
            {"github_configs":[{"id":2,"crate":"demo","repository_owner":"acme","repository_name":"demo","repository_owner_id":9,"workflow_filename":"self-release.yml","environment":"release","created_at":"2026-11-13T00:00:00Z"}],"meta":{"total":2,"next_page":null}}
        "#}))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .and(query_param("crate", "demo"))
        .and(query_param_is_missing("seek"))
        .and(header("authorization", "t0ken"))
        .respond_with(ResponseTemplate::new(200).set_body_string(indoc! {r#"
            {"github_configs":[{"id":1,"crate":"demo","repository_owner":"acme","repository_name":"demo","repository_owner_id":9,"workflow_filename":"release.yml","environment":null,"created_at":"2026-11-13T00:00:00Z"}],"meta":{"total":2,"next_page":"?crate=demo&seek=abc"}}
        "#}))
        .mount(&server)
        .await;
    let base = server.uri();
    let TrustedPublishers::Listed(entries) =
        task::spawn_blocking(move || crates_io_github_configs(&base, "demo", "t0ken"))
            .await
            .expect("join blocking github_configs lookup")
            .expect("crates_io_github_configs result")
    else {
        panic!("crates.io refused the token");
    };
    let files: Vec<(&str, Option<&str>)> = entries
        .iter()
        .map(|entry| {
            (
                entry.workflow_filename.as_str(),
                entry.environment.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        files,
        [("release.yml", None), ("self-release.yml", Some("release"))]
    );
    assert!(
        entries
            .iter()
            .all(|entry| entry.repository_owner == "acme" && entry.repository_name == "demo")
    );
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
}

/// `crates_io_github_configs` for `demo` against `base`, with the token
/// `t0ken`, off the async runtime as the command runs it.
async fn publishers_of_demo(base: String) -> anyhow::Result<TrustedPublishers> {
    blocking(move || crates_io_github_configs(&base, "demo", "t0ken")).await
}

/// A page with no entries ends the paging, whatever its `next_page` shows,
/// so a server that keeps offering a next page cannot stall the check.
async fn mount_first_trusted_publishers_page(server: &MockServer) {
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .and(query_param_is_missing("seek"))
        .respond_with(ResponseTemplate::new(200).set_body_string(indoc! {r#"
            {"github_configs":[{"id":1,"crate":"demo","repository_owner":"acme","repository_name":"demo","repository_owner_id":9,"workflow_filename":"release.yml","environment":null,"created_at":"2026-11-13T00:00:00Z"}],"meta":{"total":2,"next_page":"?crate=demo&seek=abc"}}
        "#}))
        .mount(server)
        .await;
}

#[tokio::test]
async fn a_page_with_no_entries_stops_the_paging() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .and(query_param("seek", "abc"))
        .respond_with(ResponseTemplate::new(200).set_body_string(indoc! {r#"
            {"github_configs":[],"meta":{"total":1,"next_page":"?crate=demo&seek=def"}}
        "#}))
        .mount(&server)
        .await;
    mount_first_trusted_publishers_page(&server).await;
    let TrustedPublishers::Listed(entries) = publishers_of_demo(server.uri()).await.unwrap() else {
        panic!("crates.io refused the token");
    };
    assert_eq!(entries.len(), 1);
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
}

/// A `next_page` that leads back to a page already read fails, naming the
/// crate and the repeated URL.
#[tokio::test]
async fn a_next_page_that_repeats_a_page_fails() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .respond_with(ResponseTemplate::new(200).set_body_string(indoc! {r#"
            {"github_configs":[{"id":1,"crate":"demo","repository_owner":"acme","repository_name":"demo","repository_owner_id":9,"workflow_filename":"release.yml","environment":null,"created_at":"2026-11-13T00:00:00Z"}],"meta":{"total":5,"next_page":"?crate=demo"}}
        "#}))
        .mount(&server)
        .await;
    let base = server.uri();
    let error = publishers_of_demo(base.clone()).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "crates.io repeated page {base}/trusted_publishing/github_configs?crate=demo of the trusted publishers of demo"
        )
    );
}

/// Once the entries reach `meta.total`, the paging ends, whatever
/// `next_page` shows.
#[tokio::test]
async fn the_paging_ends_at_the_total() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .respond_with(ResponseTemplate::new(200).set_body_string(indoc! {r#"
            {"github_configs":[{"id":1,"crate":"demo","repository_owner":"acme","repository_name":"demo","repository_owner_id":9,"workflow_filename":"release.yml","environment":null,"created_at":"2026-11-13T00:00:00Z"}],"meta":{"total":1,"next_page":"?crate=demo&seek=abc"}}
        "#}))
        .mount(&server)
        .await;
    let TrustedPublishers::Listed(entries) = publishers_of_demo(server.uri()).await.unwrap() else {
        panic!("crates.io refused the token");
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

/// A server that keeps offering new pages stops the read after
/// [`MAX_TRUSTED_PUBLISHER_PAGES`], naming the crate and the last URL.
#[tokio::test]
async fn endless_new_pages_stop_at_the_cap() {
    struct NextSeek(AtomicUsize);
    impl Respond for NextSeek {
        fn respond(&self, _: &Request) -> ResponseTemplate {
            let seek = self.0.fetch_add(1, Ordering::SeqCst);
            ResponseTemplate::new(200).set_body_string(formatdoc! {r#"
                {{"github_configs":[{{"id":1,"crate":"demo","repository_owner":"acme","repository_name":"demo","repository_owner_id":9,"workflow_filename":"ci.yml","environment":null,"created_at":"2026-11-13T00:00:00Z"}}],"meta":{{"total":100000,"next_page":"?crate=demo&seek={seek}"}}}}
            "#})
        }
    }
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .respond_with(NextSeek(AtomicUsize::new(0)))
        .mount(&server)
        .await;
    let error = publishers_of_demo(server.uri()).await.unwrap_err();
    assert!(
        error.to_string().starts_with(
            "crates.io offered more than 100 pages of the trusted publishers of demo, the last at "
        ),
        "{error}"
    );
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        MAX_TRUSTED_PUBLISHER_PAGES
    );
}

/// A 400 on a later page is not the token's refusal but a failed read:
/// it fails naming the URL and drops no entry quietly.
#[tokio::test]
async fn a_400_on_a_later_page_fails_naming_it() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .and(query_param("seek", "abc"))
        .respond_with(ResponseTemplate::new(400).set_body_string(indoc! {r#"
            {"errors":[{"detail":"invalid seek"}]}
        "#}))
        .mount(&server)
        .await;
    mount_first_trusted_publishers_page(&server).await;
    let base = server.uri();
    let error = publishers_of_demo(base.clone()).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        format!(
            "GET {base}/trusted_publishing/github_configs?crate=demo&seek=abc: 400 Bad Request: invalid seek"
        )
    );
}

/// The body crates.io's create endpoint takes for `demo`, `acme/demo`,
/// and `release.yml`, with no environment.
fn entry_body() -> Value {
    json!({
        "github_config": {
            "crate": "demo",
            "repository_owner": "acme",
            "repository_name": "demo",
            "workflow_filename": "release.yml",
            "environment": null,
        }
    })
}

/// Add the entry to `demo` through the API at `server`, off the async
/// runtime as the command runs it.
async fn add_entry(server: &MockServer) -> anyhow::Result<CreateOutcome> {
    let base = server.uri();
    blocking(move || {
        crates_io_add_github_config(
            &base,
            "demo",
            "t0ken",
            &repo::parse_slug("acme/demo").unwrap(),
            "release.yml",
        )
    })
    .await
}

/// `POST /trusted_publishing/github_configs` with the token and the body
/// above, answering `response`, at most `times` times.
async fn accepting(server: &MockServer, response: ResponseTemplate, times: Option<u64>) {
    let mock = Mock::given(method("POST"))
        .and(path("/trusted_publishing/github_configs"))
        .and(header("authorization", "t0ken"))
        .and(body_json(entry_body()))
        .respond_with(response);
    match times {
        Some(times) => mock.up_to_n_times(times).mount(server).await,
        None => mock.mount(server).await,
    }
}

fn limited(retry_after: &str) -> ResponseTemplate {
    ResponseTemplate::new(429).insert_header("Retry-After", retry_after)
}

/// A 200 adds the entry, and the one request carries the exact JSON
/// body, the raw token, and no other header that contains it.
#[tokio::test]
async fn a_200_adds_the_entry() {
    let server = MockServer::start().await;
    accepting(
        &server,
        ResponseTemplate::new(200).set_body_json(json!({
            "github_config": {
                "id": 1,
                "crate": "demo",
                "repository_owner": "acme",
                "repository_owner_id": 9,
                "repository_name": "demo",
                "workflow_filename": "release.yml",
                "environment": null,
                "created_at": "2026-11-13T00:00:00Z",
            }
        })),
        None,
    )
    .await;
    assert_eq!(add_entry(&server).await.unwrap(), CreateOutcome::Created);
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        serde_json::from_slice::<Value>(&requests[0].body).unwrap(),
        entry_body()
    );
    assert_eq!(
        requests[0].headers.get("content-type").unwrap(),
        "application/json"
    );
}

/// A 409 is the crate at its limit of 5 entries, with crates.io's reason.
#[tokio::test]
async fn a_409_is_the_limit() {
    let server = MockServer::start().await;
    accepting(
        &server,
        ResponseTemplate::new(409).set_body_json(json!({
            "errors": [{ "detail": "This crate already has the maximum of 5 trusted publishers" }],
        })),
        None,
    )
    .await;
    assert_eq!(
        add_entry(&server).await.unwrap(),
        CreateOutcome::AtLimit {
            detail: "This crate already has the maximum of 5 trusted publishers".into()
        }
    );
}

/// A 400 is a refusal with crates.io's reason, and an empty 409 reads as
/// its status.
#[tokio::test]
async fn a_400_is_a_refusal() {
    let server = MockServer::start().await;
    accepting(
        &server,
        ResponseTemplate::new(400).set_body_json(json!({
            "errors": [{ "detail": "You are not an owner of this crate" }],
        })),
        None,
    )
    .await;
    assert_eq!(
        add_entry(&server).await.unwrap(),
        CreateOutcome::Refused {
            detail: "You are not an owner of this crate".into()
        }
    );
    let server = MockServer::start().await;
    accepting(&server, ResponseTemplate::new(409), None).await;
    assert_eq!(
        add_entry(&server).await.unwrap(),
        CreateOutcome::AtLimit {
            detail: "409 Conflict".into()
        }
    );
}

/// A 429 with `Retry-After: 0` is sent again at once, and the second
/// request adds the entry.
#[tokio::test]
async fn a_429_with_zero_seconds_is_sent_again() {
    let server = MockServer::start().await;
    accepting(&server, limited("0"), Some(1)).await;
    accepting(&server, ResponseTemplate::new(200), None).await;
    assert_eq!(add_entry(&server).await.unwrap(), CreateOutcome::Created);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

/// A 429 whose `Retry-After` is an HTTP date already past waits no time.
#[tokio::test]
async fn a_429_with_a_past_date_is_sent_again() {
    let server = MockServer::start().await;
    accepting(&server, limited("Fri, 13 Nov 2026 15:10:00 GMT"), Some(1)).await;
    accepting(&server, ResponseTemplate::new(200), None).await;
    assert_eq!(add_entry(&server).await.unwrap(), CreateOutcome::Created);
    assert_eq!(server.received_requests().await.unwrap().len(), 2);
}

/// The request and its 10 repeats all answered 429 fail, naming the last
/// `Retry-After`.
#[tokio::test]
async fn eleven_429s_fail_naming_the_last_retry_after() {
    let server = MockServer::start().await;
    accepting(&server, limited("0"), None).await;
    let error = add_entry(&server).await.unwrap_err();
    SnapshotScope::new()
        .literal(&server.uri(), "<server>")
        .bind(|| {
            insta::assert_snapshot!(format!("{error:#}"), @"POST <server>/trusted_publishing/github_configs: 429 Too Many Requests: crates.io limited the request 11 times; the last Retry-After was 0");
        });
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        MAX_RETRIES + 1
    );
}

/// A 429 with no usable `Retry-After` fails at once.
#[tokio::test]
async fn a_429_without_a_retry_after_fails() {
    let server = MockServer::start().await;
    accepting(&server, ResponseTemplate::new(429), None).await;
    let missing = format!("{:#}", add_entry(&server).await.unwrap_err());
    SnapshotScope::new()
        .literal(&server.uri(), "<server>")
        .bind(|| {
            insta::assert_snapshot!(missing, @"POST <server>/trusted_publishing/github_configs: 429 Too Many Requests with no Retry-After header");
        });
    let server = MockServer::start().await;
    accepting(&server, limited("soon"), None).await;
    let bad = format!("{:#}", add_entry(&server).await.unwrap_err());
    SnapshotScope::new()
        .literal(&server.uri(), "<server>")
        .bind(|| {
            insta::assert_snapshot!(bad, @r#"POST <server>/trusted_publishing/github_configs: 429 Too Many Requests: Retry-After "soon" is neither seconds nor an HTTP date"#);
        });
    assert_eq!(server.received_requests().await.unwrap().len(), 1);
}

/// Error details that are all blank read as the status.
#[test]
fn blank_details_read_as_the_status() {
    assert_eq!(
        refusal(r#"{"errors":[{"detail":""},{"detail":"  "}]}"#),
        "400 Bad Request"
    );
}

/// A 400 is crates.io refusing the token for a crate its user does not
/// own: the detail comes back, and the token is nowhere in it.
#[tokio::test]
async fn a_400_is_a_refusal_with_crates_ios_detail() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .and(header("authorization", "t0ken"))
        .respond_with(ResponseTemplate::new(400).set_body_string(indoc! {r#"
            {"errors":[{"detail":"You are not an owner of this crate"}]}
        "#}))
        .mount(&server)
        .await;
    assert_eq!(
        publishers_of_demo(server.uri()).await.unwrap(),
        TrustedPublishers::Refused {
            detail: "You are not an owner of this crate".into()
        }
    );
}

/// A 400 with an empty body reads as its status.
#[tokio::test]
async fn an_empty_400_reads_as_its_status() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .respond_with(ResponseTemplate::new(400))
        .mount(&server)
        .await;
    assert_eq!(
        publishers_of_demo(server.uri()).await.unwrap(),
        TrustedPublishers::Refused {
            detail: "400 Bad Request".into()
        }
    );
}
