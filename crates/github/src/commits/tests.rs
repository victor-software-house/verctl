use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use indoc::indoc;
use octocrab::Octocrab;
use serde_json::json;
use verctl_core::repo::Repo;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

use super::{BranchCommitRequest, FileAddition, commit_on_branch_with, split_commit_message};

fn repo() -> Repo {
    Repo {
        owner: "acme".into(),
        name: "demo".into(),
    }
}

fn crab(base_uri: &str) -> Octocrab {
    Octocrab::builder()
        .base_uri(base_uri)
        .expect("base uri")
        .personal_token("ghs_test_token".to_owned())
        .build()
        .expect("octocrab")
}

#[test]
fn split_commit_message_separates_headline_and_optional_body() {
    assert_eq!(
        split_commit_message("chore: version"),
        ("chore: version", None)
    );
    assert_eq!(
        split_commit_message(indoc! {"
            chore: version

        "}),
        ("chore: version", None)
    );
    assert_eq!(
        split_commit_message(indoc! {"
            chore: version

            Bump demo to 1.0.1.
        "}),
        ("chore: version", Some("Bump demo to 1.0.1."))
    );
}

#[tokio::test]
async fn new_branch_authors_on_staging_creates_target_and_deletes_staging() {
    let server = MockServer::start().await;
    let base_sha = "1111111111111111111111111111111111111111";
    let new_sha = "2222222222222222222222222222222222222222";

    Mock::given(matchers::method("POST"))
        .and(matchers::path("/repos/acme/demo/git/refs"))
        .and(matchers::body_partial_json(json!({
            "sha": base_sha,
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"ok": true})))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(matchers::method("POST"))
        .and(matchers::path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "createCommitOnBranch": {
                    "commit": { "oid": new_sha }
                }
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(matchers::method("POST"))
        .and(matchers::path("/repos/acme/demo/git/refs"))
        .and(matchers::body_json(json!({
            "ref": "refs/heads/verctl/release/main",
            "sha": new_sha,
        })))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_json(json!({"ref": "refs/heads/verctl/release/main"})),
        )
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(matchers::method("DELETE"))
        .and(matchers::path_regex(
            r"^/repos/acme/demo/git/refs/heads/verctl-staging/verctl/release/main/11111111-",
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let req = BranchCommitRequest {
        branch: "verctl/release/main".into(),
        base_sha: base_sha.into(),
        message: indoc! {"
            chore(release): version packages

            Bump demo.
        "}
        .into(),
        additions: vec![FileAddition {
            path: "Cargo.toml".into(),
            contents: b"version = \"0.1.1\"\n".to_vec(),
        }],
        deletions: vec![".changeset/fix.md".into()],
    };
    let oid = commit_on_branch_with(&crab(&server.uri()), &repo(), &req)
        .await
        .expect("verified commit");
    assert_eq!(oid, new_sha);

    let requests = server.received_requests().await.unwrap();
    let gql = requests
        .iter()
        .find(|entry| entry.url.path() == "/graphql")
        .expect("graphql request");
    let body: serde_json::Value = serde_json::from_slice(&gql.body).unwrap();
    let input = &body["variables"]["input"];
    assert_eq!(input["branch"]["repositoryNameWithOwner"], "acme/demo");
    assert!(
        input["branch"]["branchName"]
            .as_str()
            .expect("branchName")
            .starts_with("verctl-staging/verctl/release/main/11111111-")
    );
    assert_eq!(input["expectedHeadOid"], base_sha);
    assert_eq!(
        input["message"]["headline"],
        "chore(release): version packages"
    );
    assert_eq!(input["message"]["body"], "Bump demo.");
    assert_eq!(
        input["fileChanges"]["additions"][0]["contents"],
        STANDARD.encode(b"version = \"0.1.1\"\n")
    );
    assert_eq!(
        input["fileChanges"]["deletions"][0]["path"],
        ".changeset/fix.md"
    );
}

#[tokio::test]
async fn existing_branch_falls_back_from_422_to_force_swap_and_deletes_staging() {
    let server = MockServer::start().await;
    let base_sha = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let signed_sha = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    Mock::given(matchers::method("POST"))
        .and(matchers::path("/repos/acme/demo/git/refs"))
        .and(matchers::body_partial_json(json!({
            "sha": base_sha,
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"ok": true})))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(matchers::method("POST"))
        .and(matchers::path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "createCommitOnBranch": {
                    "commit": { "oid": signed_sha }
                }
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(matchers::method("POST"))
        .and(matchers::path("/repos/acme/demo/git/refs"))
        .and(matchers::body_json(json!({
            "ref": "refs/heads/verctl/release/main",
            "sha": signed_sha,
        })))
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({
            "message": "Reference already exists",
            "documentation_url": "https://docs.github.com/rest/git/refs#create-a-reference",
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(matchers::method("PATCH"))
        .and(matchers::path(
            "/repos/acme/demo/git/refs/heads/verctl/release/main",
        ))
        .and(matchers::body_json(json!({
            "sha": signed_sha,
            "force": true,
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ok": true})))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(matchers::method("DELETE"))
        .and(matchers::path_regex(
            r"^/repos/acme/demo/git/refs/heads/verctl-staging/verctl/release/main/aaaaaaaa-",
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let req = BranchCommitRequest {
        branch: "verctl/release/main".into(),
        base_sha: base_sha.into(),
        message: "chore(release): version packages".into(),
        additions: vec![FileAddition {
            path: "Cargo.toml".into(),
            contents: b"version = \"0.1.2\"\n".to_vec(),
        }],
        deletions: Vec::new(),
    };
    let oid = commit_on_branch_with(&crab(&server.uri()), &repo(), &req)
        .await
        .expect("updated commit");
    assert_eq!(oid, signed_sha);
}

#[tokio::test]
async fn graphql_error_cleans_up_staging_ref_without_touching_target_branch() {
    let server = MockServer::start().await;
    let base_sha = "1111111111111111111111111111111111111111";

    Mock::given(matchers::method("POST"))
        .and(matchers::path("/repos/acme/demo/git/refs"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"ok": true})))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(matchers::method("POST"))
        .and(matchers::path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": null,
            "errors": [{ "message": "Expected head oid did not match" }]
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(matchers::method("DELETE"))
        .and(matchers::path_regex(
            r"^/repos/acme/demo/git/refs/heads/verctl-staging/verctl/release/main/11111111-",
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let req = BranchCommitRequest {
        branch: "verctl/release/main".into(),
        base_sha: base_sha.into(),
        message: "chore: version".into(),
        additions: Vec::new(),
        deletions: vec![".changeset/a.md".into()],
    };
    let err = commit_on_branch_with(&crab(&server.uri()), &repo(), &req)
        .await
        .unwrap_err();
    assert!(
        format!("{err:#}").contains("Expected head oid did not match"),
        "{err:#}"
    );
}

#[tokio::test]
async fn validation_rejects_empty_branch_base_or_changes() {
    let base_sha = "1111111111111111111111111111111111111111";
    let octo = crab("http://127.0.0.1:1");

    let empty_branch = BranchCommitRequest {
        branch: String::new(),
        base_sha: base_sha.into(),
        message: "chore: version".into(),
        additions: Vec::new(),
        deletions: vec![".changeset/a.md".into()],
    };
    let err = commit_on_branch_with(&octo, &repo(), &empty_branch)
        .await
        .unwrap_err();
    assert_eq!(format!("{err:#}"), "target branch must not be empty");

    let empty_base = BranchCommitRequest {
        branch: "verctl/release/main".into(),
        base_sha: String::new(),
        message: "chore: version".into(),
        additions: Vec::new(),
        deletions: vec![".changeset/a.md".into()],
    };
    let err = commit_on_branch_with(&octo, &repo(), &empty_base)
        .await
        .unwrap_err();
    assert_eq!(format!("{err:#}"), "base_sha must not be empty");

    let empty_changes = BranchCommitRequest {
        branch: "verctl/release/main".into(),
        base_sha: base_sha.into(),
        message: "chore: version".into(),
        additions: Vec::new(),
        deletions: Vec::new(),
    };
    let err = commit_on_branch_with(&octo, &repo(), &empty_changes)
        .await
        .unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        "commit must include at least one addition or deletion"
    );

    let duplicate_paths = BranchCommitRequest {
        branch: "verctl/release/main".into(),
        base_sha: base_sha.into(),
        message: "chore: version".into(),
        additions: vec![
            FileAddition {
                path: "Cargo.toml".into(),
                contents: b"a".to_vec(),
            },
            FileAddition {
                path: "Cargo.toml".into(),
                contents: b"b".to_vec(),
            },
        ],
        deletions: Vec::new(),
    };
    let err = commit_on_branch_with(&octo, &repo(), &duplicate_paths)
        .await
        .unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        "duplicate path in GraphQL fileChanges: Cargo.toml"
    );
}

#[tokio::test]
async fn non_duplicate_422_surfaces_error_and_retries_staging_cleanup() {
    let server = MockServer::start().await;
    let base_sha = "1111111111111111111111111111111111111111";
    let signed_sha = "2222222222222222222222222222222222222222";
    let octo = crab(&server.uri());

    Mock::given(matchers::method("POST"))
        .and(matchers::path("/repos/acme/demo/git/refs"))
        .and(matchers::body_partial_json(json!({ "sha": base_sha })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({"ok": true})))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(matchers::method("POST"))
        .and(matchers::path("/graphql"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "createCommitOnBranch": {
                    "commit": { "oid": signed_sha }
                }
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(matchers::method("POST"))
        .and(matchers::path("/repos/acme/demo/git/refs"))
        .and(matchers::body_json(json!({
            "ref": "refs/heads/verctl/release/main",
            "sha": signed_sha,
        })))
        .respond_with(ResponseTemplate::new(422).set_body_json(json!({
            "message": "Object does not exist",
        })))
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(matchers::method("DELETE"))
        .and(matchers::path_regex(
            r"^/repos/acme/demo/git/refs/heads/verctl-staging/verctl/release/main/11111111-",
        ))
        .respond_with(ResponseTemplate::new(409).set_body_json(json!({"message": "conflict"})))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;

    Mock::given(matchers::method("DELETE"))
        .and(matchers::path_regex(
            r"^/repos/acme/demo/git/refs/heads/verctl-staging/verctl/release/main/11111111-",
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;

    let req = BranchCommitRequest {
        branch: "verctl/release/main".into(),
        base_sha: base_sha.into(),
        message: "chore: version".into(),
        additions: Vec::new(),
        deletions: vec![".changeset/a.md".into()],
    };
    let err = commit_on_branch_with(&octo, &repo(), &req)
        .await
        .unwrap_err();
    assert!(
        format!("{err:#}").contains("create branch refs/heads/verctl/release/main"),
        "{err:#}"
    );
}
