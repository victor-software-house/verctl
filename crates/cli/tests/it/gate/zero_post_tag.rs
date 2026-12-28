use indoc::{formatdoc, indoc};
use rstest::rstest;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{check, crates_io, mount_absent_crate, not_found, pull_request, runs};
use crate::common::{self, Root, Suite, cargo_manifest, printed};

enum TagRelease {
    Published,
    Missing,
}

async fn mount_tag_release(server: &MockServer, tag: &str, head: &str, state: TagRelease) {
    match state {
        TagRelease::Published => {
            Mock::given(method("GET"))
                .and(path(format!("/repos/acme/demo/git/ref/tags/{tag}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "ref": format!("refs/tags/{tag}"),
                    "node_id": "R",
                    "url": format!("https://api.github.com/repos/acme/demo/git/refs/tags/{tag}"),
                    "object": {
                        "type": "commit",
                        "sha": head,
                        "url": format!("https://api.github.com/repos/acme/demo/git/commits/{head}"),
                    },
                })))
                .mount(server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("/repos/acme/demo/releases/tags/{tag}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "id": 1,
                    "html_url": format!("https://github.com/acme/demo/releases/tag/{tag}"),
                    "tag_name": tag,
                    "draft": false,
                    "immutable": false,
                    "assets": [],
                })))
                .mount(server)
                .await;
            for route in [
                "/repos/acme/demo/git/ref/tags/v0.0.1",
                "/repos/acme/demo/releases/tags/v0.0.1",
            ] {
                Mock::given(method("GET"))
                    .and(path(route))
                    .respond_with(not_found())
                    .mount(server)
                    .await;
            }
            Mock::given(method("GET"))
                .and(path("/repos/acme/demo/releases"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
                .mount(server)
                .await;
        }
        TagRelease::Missing => {
            for route in [
                format!("/repos/acme/demo/git/ref/tags/{tag}"),
                format!("/repos/acme/demo/releases/tags/{tag}"),
            ] {
                Mock::given(method("GET"))
                    .and(path(route))
                    .respond_with(not_found())
                    .mount(server)
                    .await;
            }
            Mock::given(method("GET"))
                .and(path("/repos/acme/demo/releases"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
                .mount(server)
                .await;
        }
    }
}

fn zero_post_tag_repo<'suite>(suite: &'suite Suite, name: &str) -> (Root<'suite>, String, String) {
    let dir = suite.scenario(name);
    let _ = common::write_config(
        &dir,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    dir.file("Cargo.toml", cargo_manifest("demo", "0.0.0"));
    common::on_default_branch(&dir);
    let tagged = common::git(dir.path(), &["rev-parse", "HEAD"]);
    dir.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            resolver = "3"
            members = ["demo", "demo-cli"]

            [workspace.package]
            version = "0.0.0"
            edition = "2024"
        "#},
    );
    dir.file("demo/Cargo.toml", cargo_manifest("demo", "0.0.0"));
    dir.file("demo-cli/Cargo.toml", cargo_manifest("demo-cli", "0.0.0"));
    common::git(dir.path(), &["add", "-A"]);
    common::git(dir.path(), &["commit", "-q", "-m", "feat: add demo-cli"]);
    let tip = common::git(dir.path(), &["rev-parse", "HEAD"]);
    common::git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/main", &tip],
    );
    (dir, tagged, tip)
}

#[tokio::test]
async fn zero_bootstrapped_post_tag_member_passes_on_normal_and_version_prs() {
    let suite = Suite::new("gate-zero-post-tag");
    let (repo, tagged, tip) = zero_post_tag_repo(&suite, "repo");
    let github = MockServer::start().await;
    mount_tag_release(&github, "v0.0.0", &tagged, TagRelease::Published).await;
    runs(&github, &tip, &[], None).await;
    let (index, api) = crates_io(&["0.0.0"], &["any-victor"]).await;
    mount_absent_crate(&index, &api, "/de/mo/demo-cli", "demo-cli").await;
    let registry = (index, api);

    let normal_pr = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[]),
        &["--format", "json"],
    );
    assert!(normal_pr.status.success(), "{normal_pr:?}");
    let parsed: Value = serde_json::from_slice(&normal_pr.stdout).expect("JSON report");
    assert_eq!(parsed["checks"][0]["crates"][1]["state"], "new");
    assert_eq!(
        parsed["checks"][0]["crates"][1]["origin"],
        "post-tag-member"
    );

    repo.file("demo/Cargo.toml", cargo_manifest("demo", "0.0.1"));
    repo.file("demo-cli/Cargo.toml", cargo_manifest("demo-cli", "0.0.1"));
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            resolver = "3"
            members = ["demo", "demo-cli"]

            [workspace.package]
            version = "0.0.1"
            edition = "2024"
        "#},
    );
    common::git(repo.path(), &["add", "-A"]);
    common::git(repo.path(), &["commit", "-q", "-m", "chore: version"]);
    let version_pr = check(
        &suite,
        &repo,
        &github,
        &registry,
        &pull_request(&[]),
        &["--format", "json"],
    );
    assert!(version_pr.status.success(), "{version_pr:?}");
    let parsed_ver: Value = serde_json::from_slice(&version_pr.stdout).expect("JSON report");
    assert_eq!(parsed_ver["checks"][0]["crates"][1]["state"], "new");
    assert_eq!(
        parsed_ver["checks"][0]["crates"][1]["origin"],
        "post-tag-member"
    );
}

#[tokio::test]
async fn untagged_zero_workspace_keeps_missing_member_failing() {
    let suite = Suite::new("gate-untagged-zero-member");
    let (repo, tagged, tip) = zero_post_tag_repo(&suite, "repo");
    let github = MockServer::start().await;
    mount_tag_release(&github, "v0.0.0", &tagged, TagRelease::Missing).await;
    runs(&github, &tip, &[], None).await;
    let (index, api) = crates_io(&["0.0.0"], &["any-victor"]).await;
    mount_absent_crate(&index, &api, "/de/mo/demo-cli", "demo-cli").await;
    let registry = (index, api);

    repo.file("demo/Cargo.toml", cargo_manifest("demo", "0.0.1"));
    repo.file("demo-cli/Cargo.toml", cargo_manifest("demo-cli", "0.0.1"));
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [workspace]
            resolver = "3"
            members = ["demo", "demo-cli"]

            [workspace.package]
            version = "0.0.1"
            edition = "2024"
        "#},
    );
    common::git(repo.path(), &["add", "-A"]);
    common::git(repo.path(), &["commit", "-q", "-m", "chore: version"]);
    let output = check(&suite, &repo, &github, &registry, &pull_request(&[]), &[]);
    assert!(!output.status.success(), "{output:?}");
    let said = printed(&output);
    assert!(
        said.contains("demo-cli: missing from crates.io, though the default branch has it"),
        "{said}"
    );
}

#[derive(Clone, Copy)]
enum Layout {
    SingleCrate,
    Workspace,
}

fn write_cargo_layout(dir: &Root<'_>, layout: Layout, version: &str) {
    match layout {
        Layout::SingleCrate => {
            dir.file("Cargo.toml", cargo_manifest("demo", version));
        }
        Layout::Workspace => {
            dir.file(
                "Cargo.toml",
                formatdoc! {r#"
                    [workspace]
                    resolver = "3"
                    members = ["demo", "demo-cli"]

                    [workspace.package]
                    version = "{version}"
                    edition = "2024"
                "#},
            );
            dir.file("demo/Cargo.toml", cargo_manifest("demo", version));
            dir.file("demo-cli/Cargo.toml", cargo_manifest("demo-cli", version));
        }
    }
}

#[rstest]
#[case::single_crate(Layout::SingleCrate)]
#[case::workspace(Layout::Workspace)]
#[tokio::test]
async fn switching_from_publisher_none_passes_normal_and_version_prs(#[case] layout: Layout) {
    let suite = Suite::new("gate-publisher-none-transition");
    let dir = suite.scenario("repo");
    let _ = common::write_config(
        &dir,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
        "},
    );
    write_cargo_layout(&dir, layout, "0.0.4");
    common::on_default_branch(&dir);
    let tagged = common::git(dir.path(), &["rev-parse", "HEAD"]);

    let _ = common::write_config(
        &dir,
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    common::git(dir.path(), &["add", "-A"]);
    common::git(
        dir.path(),
        &["commit", "-q", "-m", "feat: enable crates.io"],
    );
    let tip = common::git(dir.path(), &["rev-parse", "HEAD"]);
    common::git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/main", &tip],
    );

    let github = MockServer::start().await;
    mount_tag_release(&github, "v0.0.4", &tagged, TagRelease::Published).await;
    for route in [
        "/repos/acme/demo/git/ref/tags/v0.1.0",
        "/repos/acme/demo/releases/tags/v0.1.0",
    ] {
        Mock::given(method("GET"))
            .and(path(route))
            .respond_with(not_found())
            .mount(&github)
            .await;
    }
    runs(&github, &tip, &[], None).await;
    let index = MockServer::start().await;
    let api = MockServer::start().await;
    mount_absent_crate(&index, &api, "/de/mo/demo", "demo").await;
    if matches!(layout, Layout::Workspace) {
        mount_absent_crate(&index, &api, "/de/mo/demo-cli", "demo-cli").await;
    }
    let registry = (index, api);

    let expected_len = match layout {
        Layout::SingleCrate => 1,
        Layout::Workspace => 2,
    };
    let normal_pr = check(
        &suite,
        &dir,
        &github,
        &registry,
        &pull_request(&[]),
        &["--format", "json"],
    );
    assert!(normal_pr.status.success(), "{normal_pr:?}");
    let parsed: Value = serde_json::from_slice(&normal_pr.stdout).expect("JSON report");
    let crates = parsed["checks"][0]["crates"].as_array().unwrap();
    assert_eq!(crates.len(), expected_len, "{parsed}");
    assert!(
        crates
            .iter()
            .all(|row| row["state"] == "new" && row["origin"] == "post-tag-member"),
        "{parsed}"
    );

    write_cargo_layout(&dir, layout, "0.1.0");
    common::git(dir.path(), &["add", "-A"]);
    common::git(dir.path(), &["commit", "-q", "-m", "chore: version 0.1.0"]);
    let version_pr = check(
        &suite,
        &dir,
        &github,
        &registry,
        &pull_request(&[]),
        &["--format", "json"],
    );
    assert!(version_pr.status.success(), "{version_pr:?}");
    let parsed_ver: Value = serde_json::from_slice(&version_pr.stdout).expect("JSON report");
    let ver_crates = parsed_ver["checks"][0]["crates"].as_array().unwrap();
    assert_eq!(ver_crates.len(), expected_len, "{parsed_ver}");
    assert!(
        ver_crates
            .iter()
            .all(|row| row["state"] == "new" && row["origin"] == "post-tag-member"),
        "{parsed_ver}"
    );
}
