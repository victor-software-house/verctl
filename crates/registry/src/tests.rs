use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use indoc::{formatdoc, indoc};
use serde_json::{Value, json};
use tokio::task;
use verctl_core::{lookup, repo};
use verctl_test_support::{Root, Suite};
use wiremock::matchers::{body_json, header, method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::{
    CRATES_IO_INDEX, CargoEnv, CargoTarget, Check, CreateOutcome, MAX_RETRIES,
    MAX_TRUSTED_PUBLISHER_PAGES, TrustedPublishers, TrustedUpload, cargo_target,
    crates_io_add_github_config, crates_io_baseline, crates_io_github_configs, crates_io_lists,
    crates_io_newest_trust, crates_io_user_owners, index_path, refusal, wait_listed,
};

#[test]
fn index_paths_follow_the_cargo_layout() {
    assert_eq!(index_path("a"), "1/a");
    assert_eq!(index_path("ab"), "2/ab");
    assert_eq!(index_path("abc"), "3/a/abc");
    assert_eq!(index_path("serde"), "se/rd/serde");
    assert_eq!(index_path("Inflector"), "in/fl/inflector");
}

async fn lists(body: Option<&str>, name: &str, version: &str) -> bool {
    let response = body.map_or_else(
        || ResponseTemplate::new(404),
        |body| ResponseTemplate::new(200).set_body_string(body),
    );
    index_answers(response, name, version).await.unwrap()
}

/// What `crates_io_lists` makes of an index that answers `response` for
/// `name`.
async fn index_answers(
    response: ResponseTemplate,
    name: &str,
    version: &str,
) -> anyhow::Result<bool> {
    let server = MockServer::start().await;
    let file = format!("/{}", index_path(name));
    Mock::given(method("GET"))
        .and(path(file))
        .respond_with(response)
        .mount(&server)
        .await;
    let base = server.uri();
    let name = name.to_owned();
    let version = version.to_owned();
    task::spawn_blocking(move || crates_io_lists(&base, &name, &version))
        .await
        .unwrap()
}

/// A rate limit or a 5xx is no answer, so `status` reports the check as
/// not run. A plain 403 is a refusal and stays an error.
#[tokio::test]
async fn an_index_that_cannot_answer_now_is_a_lookup_that_cannot_run() {
    for response in [
        ResponseTemplate::new(429),
        ResponseTemplate::new(403).insert_header("x-ratelimit-remaining", "0"),
        ResponseTemplate::new(503),
    ] {
        let error = index_answers(response, "demo", "0.4.5").await.unwrap_err();
        assert!(lookup::is_unavailable(&error), "{error:#}");
    }
    let error = index_answers(ResponseTemplate::new(403), "demo", "0.4.5")
        .await
        .unwrap_err();
    assert!(!lookup::is_unavailable(&error), "{error:#}");
}

const DEMO: &str = indoc! {r#"
    {"name":"demo","vers":"0.4.5","deps":[],"cksum":"00","features":{},"yanked":false}
    {"name":"demo","vers":"0.4.6+build.1","deps":[],"cksum":"00","features":{},"yanked":false}
"#};

#[tokio::test]
async fn a_listed_version_is_published() {
    assert!(lists(Some(DEMO), "demo", "0.4.5").await);
}

#[tokio::test]
async fn build_metadata_does_not_hide_a_version() {
    assert!(lists(Some(DEMO), "demo", "0.4.6").await);
}

#[tokio::test]
async fn a_workspace_member_missing_from_the_index_is_not_published() {
    assert!(!lists(Some(DEMO), "demo", "0.4.7").await);
    assert!(!lists(None, "demo", "0.4.5").await);
}

#[tokio::test]
async fn a_crate_name_with_capitals_reads_the_lowercased_file() {
    assert!(lists(Some(DEMO), "Demo", "0.4.5").await);
}

async fn baseline(body: Option<&str>, current: &str) -> Option<String> {
    let server = MockServer::start().await;
    let response = body.map_or_else(
        || ResponseTemplate::new(404),
        |body| ResponseTemplate::new(200).set_body_string(body),
    );
    Mock::given(method("GET"))
        .and(path(format!("/{}", index_path("demo"))))
        .respond_with(response)
        .mount(&server)
        .await;
    let base = server.uri();
    let current = semver::Version::parse(current).unwrap();
    task::spawn_blocking(move || crates_io_baseline(&base, "demo", &current))
        .await
        .expect("join blocking baseline lookup")
        .expect("crates_io_baseline result")
        .map(|version| version.to_string())
}

const RELEASES: &str = indoc! {r#"
    {"name":"demo","vers":"0.4.4","deps":[],"cksum":"00","features":{},"yanked":false}
    {"name":"demo","vers":"0.4.5","deps":[],"cksum":"00","features":{},"yanked":true}
    {"name":"demo","vers":"0.4.6-rc.1","deps":[],"cksum":"00","features":{},"yanked":false}
    {"name":"demo","vers":"0.5.0","deps":[],"cksum":"00","features":{},"yanked":false}
"#};

#[tokio::test]
async fn the_baseline_is_the_newest_stable_release_up_to_the_current_version() {
    assert_eq!(
        baseline(Some(RELEASES), "0.4.6").await.as_deref(),
        Some("0.4.4")
    );
    assert_eq!(
        baseline(Some(RELEASES), "0.5.0").await.as_deref(),
        Some("0.5.0")
    );
}

#[tokio::test]
async fn an_unpublished_crate_has_no_baseline() {
    assert_eq!(baseline(None, "0.0.1").await, None);
    assert_eq!(baseline(Some(RELEASES), "0.4.3").await, None);
}

/// What `crates_io_user_owners` makes of an API that answers `response`
/// for `demo`'s owners.
async fn owners(response: ResponseTemplate) -> Option<Vec<String>> {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/crates/demo/owners"))
        .respond_with(response)
        .mount(&server)
        .await;
    let base = server.uri();
    task::spawn_blocking(move || crates_io_user_owners(&base, "demo"))
        .await
        .expect("join blocking owners lookup")
        .expect("crates_io_user_owners result")
}

const OWNERS: &str = indoc! {r#"
    {"users":[
      {"id":1,"login":"any-victor","kind":"user","url":"https://github.com/any-victor","name":"Victor"},
      {"id":2,"login":"github:victor-software-house:owners","kind":"team","url":"https://github.com/orgs/victor-software-house/teams/owners","name":"owners"},
      {"id":3,"login":"other","kind":"user","url":"https://github.com/other","name":null}
    ]}
"#};

#[tokio::test]
async fn the_owners_of_a_crate_are_its_user_logins() {
    assert_eq!(
        owners(ResponseTemplate::new(200).set_body_string(OWNERS)).await,
        Some(vec!["any-victor".to_owned(), "other".to_owned()])
    );
}

/// A 404 is a crate crates.io does not know, which `check registry` reads
/// apart from a crate with no user owner.
#[tokio::test]
async fn a_crate_crates_io_does_not_know_has_no_owners() {
    assert_eq!(owners(ResponseTemplate::new(404)).await, None);
}

/// What `crates_io_newest_trust` makes of a versions answer of `body`.
async fn newest_trust(body: &str) -> TrustedUpload {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/crates/demo/versions"))
        .and(query_param("per_page", "1"))
        .and(query_param("sort", "date"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    let base = server.uri();
    task::spawn_blocking(move || crates_io_newest_trust(&base, "demo"))
        .await
        .expect("join blocking trust lookup")
        .expect("crates_io_newest_trust result")
}

/// The newest version's `trustpub_data` names its provider: a GitHub
/// repository, a GitLab project, or `null` for a token upload.
#[tokio::test]
async fn the_newest_version_shows_how_it_was_published() {
    assert_eq!(
        newest_trust(indoc! {r#"
            {"versions":[{"num":"0.7.5","trustpub_data":{"provider":"github","repository":"victor-software-house/ctl-core","run_id":"43479037333","sha":"2af7"}}],"meta":{"total":12,"next_page":null}}
        "#})
        .await,
        TrustedUpload::GitHub {
            repository: "victor-software-house/ctl-core".into()
        }
    );
    assert_eq!(
        newest_trust(indoc! {r#"
            {"versions":[{"num":"1.0.0","trustpub_data":{"provider":"gitlab","project_path":"group/demo","job_id":"7","sha":"abc"}}],"meta":{"total":1,"next_page":null}}
        "#})
        .await,
        TrustedUpload::GitLab {
            project_path: "group/demo".into()
        }
    );
    assert_eq!(
        newest_trust(indoc! {r#"
            {"versions":[{"num":"0.1.0","trustpub_data":null}],"meta":{"total":1,"next_page":null}}
        "#})
        .await,
        TrustedUpload::Untrusted
    );
}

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
    task::spawn_blocking(move || crates_io_github_configs(&base, "demo", "t0ken"))
        .await
        .unwrap()
}

/// A page with no entries ends the paging, whatever its `next_page` shows,
/// so a server that keeps offering a next page cannot stall the check.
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
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .and(query_param_is_missing("seek"))
        .respond_with(ResponseTemplate::new(200).set_body_string(indoc! {r#"
            {"github_configs":[{"id":1,"crate":"demo","repository_owner":"acme","repository_name":"demo","repository_owner_id":9,"workflow_filename":"release.yml","environment":null,"created_at":"2026-11-13T00:00:00Z"}],"meta":{"total":2,"next_page":"?crate=demo&seek=abc"}}
        "#}))
        .mount(&server)
        .await;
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
    Mock::given(method("GET"))
        .and(path("/trusted_publishing/github_configs"))
        .and(query_param_is_missing("seek"))
        .respond_with(ResponseTemplate::new(200).set_body_string(indoc! {r#"
            {"github_configs":[{"id":1,"crate":"demo","repository_owner":"acme","repository_name":"demo","repository_owner_id":9,"workflow_filename":"release.yml","environment":null,"created_at":"2026-11-13T00:00:00Z"}],"meta":{"total":2,"next_page":"?crate=demo&seek=abc"}}
        "#}))
        .mount(&server)
        .await;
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
    task::spawn_blocking(move || {
        crates_io_add_github_config(
            &base,
            "demo",
            "t0ken",
            &repo::parse_slug("acme/demo").unwrap(),
            "release.yml",
        )
    })
    .await
    .unwrap()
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
    insta::assert_snapshot!(format!("{error:#}").replace(&server.uri(), "<server>"), @"POST <server>/trusted_publishing/github_configs: 429 Too Many Requests: crates.io limited the request 11 times; the last Retry-After was 0");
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
    let missing =
        format!("{:#}", add_entry(&server).await.unwrap_err()).replace(&server.uri(), "<server>");
    insta::assert_snapshot!(missing, @"POST <server>/trusted_publishing/github_configs: 429 Too Many Requests with no Retry-After header");
    let server = MockServer::start().await;
    accepting(&server, limited("soon"), None).await;
    let bad =
        format!("{:#}", add_entry(&server).await.unwrap_err()).replace(&server.uri(), "<server>");
    insta::assert_snapshot!(bad, @r#"POST <server>/trusted_publishing/github_configs: 429 Too Many Requests: Retry-After "soon" is neither seconds nor an HTTP date"#);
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

#[tokio::test]
async fn an_owners_api_that_cannot_answer_now_is_a_lookup_that_cannot_run() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/crates/demo/owners"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    let base = server.uri();
    let error = task::spawn_blocking(move || crates_io_user_owners(&base, "demo"))
        .await
        .unwrap()
        .unwrap_err();
    assert!(lookup::is_unavailable(&error), "{error:#}");
}

fn crate_dir<'suite>(suite: &'suite Suite, name: &str, manifest: &str) -> Root<'suite> {
    let dir = suite.scenario(name);
    dir.file("Cargo.toml", manifest);
    dir
}

const PLAIN: &str = indoc! {r#"
    [package]
    name = "demo"
    version = "0.4.6"
"#};

fn target(dir: &Root<'_>, registry: Option<&str>, env: &CargoEnv) -> CargoTarget {
    cargo_target(registry, &dir.path().join("Cargo.toml"), dir.path(), env).unwrap()
}

fn no_home() -> CargoEnv {
    CargoEnv::default()
}

#[test]
fn a_plain_crate_publishes_to_crates_io() {
    let suite = Suite::new("registry-target");
    let dir = crate_dir(&suite, "plain", PLAIN);
    assert_eq!(target(&dir, None, &no_home()), CargoTarget::CratesIo);
    assert_eq!(
        target(&dir, Some("crates-io"), &no_home()),
        CargoTarget::CratesIo
    );
    assert_eq!(target(&dir, Some(""), &no_home()), CargoTarget::CratesIo);
}

#[test]
fn a_package_registry_names_another_target() {
    let suite = Suite::new("registry-target");
    let dir = crate_dir(&suite, "other", PLAIN);
    assert_eq!(
        target(&dir, Some("my-registry"), &no_home()),
        CargoTarget::Other
    );
}

#[test]
fn a_manifest_that_publishes_elsewhere() {
    let suite = Suite::new("registry-target");
    let dir = crate_dir(
        &suite,
        "list",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.4.6"
            publish = ["my-registry"]
        "#},
    );
    assert_eq!(target(&dir, None, &no_home()), CargoTarget::Other);
    let closed = crate_dir(
        &suite,
        "false",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.4.6"
            publish = false
        "#},
    );
    assert_eq!(target(&closed, None, &no_home()), CargoTarget::Other);
    let inherited = crate_dir(
        &suite,
        "workspace",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.4.6"
            publish.workspace = true
        "#},
    );
    assert_eq!(target(&inherited, None, &no_home()), CargoTarget::Unknown);
}

const OTHER_DEFAULT: &str = indoc! {r#"
    [registry]
    default = "my-registry"
"#};

#[test]
fn a_parent_directory_config_names_another_default() {
    let suite = Suite::new("registry-target");
    let parent = suite.scenario("parent");
    parent.file(".cargo/config.toml", OTHER_DEFAULT);
    parent.file("repo/Cargo.toml", PLAIN);
    let repo = parent.path().join("repo");
    let found = cargo_target(None, &repo.join("Cargo.toml"), &repo, &no_home()).unwrap();
    assert_eq!(found, CargoTarget::Other);
}

#[test]
fn a_runner_whose_cargo_home_names_another_default() {
    let suite = Suite::new("registry-target");
    let dir = crate_dir(&suite, "plain", PLAIN);
    let home = suite.scenario("cargo-home");
    home.file("config.toml", OTHER_DEFAULT);
    let env = CargoEnv {
        registry_default: None,
        cargo_home: Some(home.path().to_path_buf()),
    };
    assert_eq!(target(&dir, None, &env), CargoTarget::Other);
}

#[test]
fn the_nearest_config_wins_over_cargo_home() {
    let suite = Suite::new("registry-target");
    let dir = crate_dir(&suite, "nearest", PLAIN);
    dir.file(
        ".cargo/config.toml",
        indoc! {r#"
            [registry]
            default = "crates-io"
        "#},
    );
    let home = suite.scenario("cargo-home");
    home.file("config.toml", OTHER_DEFAULT);
    let env = CargoEnv {
        registry_default: None,
        cargo_home: Some(home.path().to_path_buf()),
    };
    assert_eq!(target(&dir, None, &env), CargoTarget::CratesIo);
}

#[test]
fn the_environment_wins_over_every_file() {
    let suite = Suite::new("registry-target");
    let dir = crate_dir(&suite, "env", PLAIN);
    let env = CargoEnv {
        registry_default: Some("my-registry".into()),
        cargo_home: None,
    };
    assert_eq!(target(&dir, None, &env), CargoTarget::Other);
}

#[test]
fn the_extensionless_config_wins_when_both_exist() {
    let suite = Suite::new("registry-target");
    let dir = crate_dir(&suite, "extensionless", PLAIN);
    dir.file(".cargo/config", OTHER_DEFAULT);
    dir.file(
        ".cargo/config.toml",
        indoc! {r#"
            [registry]
            default = "crates-io"
        "#},
    );
    assert_eq!(target(&dir, None, &no_home()), CargoTarget::Other);
}

#[test]
fn an_include_or_a_broken_config_is_unknown() {
    let suite = Suite::new("registry-target");
    let dir = crate_dir(&suite, "include", PLAIN);
    dir.file(
        ".cargo/config.toml",
        indoc! {r#"
            include = ["shared.toml"]
        "#},
    );
    assert_eq!(target(&dir, None, &no_home()), CargoTarget::Unknown);
    let broken = crate_dir(&suite, "broken", PLAIN);
    broken.file(".cargo/config.toml", "[registry\n");
    assert_eq!(target(&broken, None, &no_home()), CargoTarget::Unknown);
}

#[test]
fn a_check_that_keeps_failing_is_reported_after_the_last_round() {
    let suite = Suite::new("registry-wait");
    let dir = suite.scenario("failing");
    let check = Check::Query {
        argv: vec!["verctl-test-no-such-query".to_owned()],
        dir: dir.path().to_path_buf(),
    };
    let error = wait_listed(
        &check,
        CRATES_IO_INDEX,
        "demo",
        "1.0.0",
        &[],
        &[Duration::ZERO, Duration::ZERO],
    )
    .unwrap_err();
    assert!(
        format!("{error:#}").starts_with("demo: the registry check failed after the publish"),
        "{error:#}"
    );
}

#[test]
fn a_version_still_unlisted_after_the_last_round_fails() {
    let suite = Suite::new("registry-wait");
    let dir = suite.scenario("unlisted");
    let check = Check::Query {
        argv: vec!["false".to_owned()],
        dir: dir.path().to_path_buf(),
    };
    let error = wait_listed(
        &check,
        CRATES_IO_INDEX,
        "demo",
        "1.0.0",
        &[],
        &[Duration::ZERO],
    )
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "demo: the publisher exited zero, but the registry does not list 1.0.0"
    );
}
