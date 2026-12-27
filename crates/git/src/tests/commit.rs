use std::path::{Path, PathBuf};

use indoc::indoc;
use tokio::task;
use verctl_core::repo::Repo;
use verctl_test_support::{Suite, TestRepo};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

use super::staging::SIMPLE_CARGO;
use super::{fixture, tree_names};
use crate::IgnoredFiles;

#[test]
fn empty_paths_do_not_switch_head() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("empty-paths"));
    repo.commit("init");
    let before = repo.git(&["symbolic-ref", "HEAD"]);
    let repo_id = Repo {
        owner: "victor-software-house".into(),
        name: "verctl".into(),
    };
    let out = crate::commit_branch_and_push()
        .root(repo.path())
        .branch("verctl/release/main")
        .message("chore")
        .token("unused")
        .github(&repo_id)
        .paths(&[])
        .call()
        .unwrap();
    assert_eq!(out, crate::PushOutcome::Empty);
    assert_eq!(repo.git(&["symbolic-ref", "HEAD"]), before);
}

#[test]
fn write_commit_on_branch_removes_a_deleted_staged_path() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("deleted-staged"));
    repo.file("Cargo.lock", "old\n")
        .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.remove("Cargo.lock");
    let staged = crate::assert_only_allowed(
        repo.path(),
        &[repo.path().join("Cargo.toml")],
        &["Cargo.lock".into()],
        IgnoredFiles::Skip,
    )
    .unwrap();
    let oid = write_commit(repo.path(), &staged).expect("deletion should commit");
    let names = tree_names(&repo, &oid);
    assert!(!names.iter().any(|name| name == "Cargo.lock"), "{names:?}");
    assert!(names.iter().any(|name| name == "Cargo.toml"), "{names:?}");
}

#[test]
fn commit_only_lists_given_paths() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("only-given"));
    repo.file("Cargo.toml", SIMPLE_CARGO);
    let parent = repo.commit("init");
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            version = "1.0.1"
        "#},
    )
    .file("secret.env", "TOKEN=leak\n");
    let oid = write_commit(repo.path(), &[repo.path().join("Cargo.toml")]).expect("commit");
    let names = tree_names(&repo, &oid);
    assert!(names.iter().any(|name| name == "Cargo.toml"), "{names:?}");
    assert!(!names.iter().any(|name| name == "secret.env"), "{names:?}");
    assert_eq!(repo.head(), parent);
}

/// The push's credential helper hands the server `x-access-token` and the
/// token, and a rejected push reports an error without the token.
#[tokio::test]
async fn push_keeps_the_token_out_of_the_error() {
    let server = MockServer::start().await;
    Mock::given(matchers::any())
        .respond_with(
            ResponseTemplate::new(401).insert_header("WWW-Authenticate", r#"Basic realm="git""#),
        )
        .mount(&server)
        .await;
    let suite = Suite::new("git-push");
    let (repo, _) = fixture(&suite, "redacted");
    repo.branch("verctl/release/main");
    let git_dir = repo.path().join(".git");
    let url = format!("{}/owner/repo.git", server.uri());
    let token = "verctl-push-token-5f3a9c";
    let error =
        task::spawn_blocking(move || crate::push(&git_dir, &url, "verctl/release/main", token))
            .await
            .unwrap()
            .unwrap_err();
    let message = format!("{error:#}");
    assert!(!message.contains(token), "{message}");
    let expected = format!("Basic {}", base64(&format!("x-access-token:{token}")));
    let requests = server.received_requests().await.unwrap();
    assert!(
        requests.iter().any(|request| {
            request
                .headers
                .get("authorization")
                .is_some_and(|value| value.as_bytes() == expected.as_bytes())
        }),
        "no request carried the token as Basic credentials"
    );
}

/// Standard base64 with padding, enough to spell an HTTP Basic header.
fn base64(text: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in text.as_bytes().chunks(3) {
        let bytes = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let joined = (u32::from(bytes[0]) << 16) | (u32::from(bytes[1]) << 8) | u32::from(bytes[2]);
        for index in 0..4 {
            if index <= chunk.len() {
                let sextet = (joined >> (18 - 6 * index)) & 0x3f;
                out.push(char::from(ALPHABET[usize::try_from(sextet).unwrap()]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A file under a `text` attribute is stored with line feed (LF) endings,
/// as `git add` stores it, whatever the working tree contains.
#[test]
fn the_commit_applies_clean_filters() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("clean-filters"));
    repo.file(".gitattributes", "*.md text\n")
        .file("CHANGELOG.md", "old\n");
    repo.commit("init");
    repo.file("CHANGELOG.md", "a\r\nb\r\n");
    let oid = write_commit(repo.path(), &[repo.path().join("CHANGELOG.md")]).expect("commit");
    let blob = format!("{oid}:CHANGELOG.md");
    assert_eq!(
        repo.git(&["cat-file", "-p", &blob]),
        indoc! {"
            a
            b"}
    );
}

/// A configured `user.name` and `user.email` sign the Version PR commit
/// and its reflog entry; the fallback identity fills in only when git
/// config names none.
#[test]
fn a_configured_identity_wins_over_the_fallback() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("configured-identity"));
    repo.git(&["config", "user.name", "Configured Name"]);
    repo.git(&["config", "user.email", "configured@example.com"]);
    repo.file("Cargo.toml", "version = 1\n");
    repo.commit("init");
    repo.file("Cargo.toml", "version = 2\n");
    let oid = write_commit(repo.path(), &[repo.path().join("Cargo.toml")]).expect("commit");
    let configured = "Configured Name <configured@example.com>";
    assert_eq!(
        repo.git(&["log", "-1", "--format=%an <%ae>|%cn <%ce>", &oid]),
        format!("{configured}|{configured}")
    );
    assert_eq!(
        repo.git(&[
            "log",
            "-g",
            "-1",
            "--format=%gn <%ge>",
            "refs/heads/verctl/release/main",
        ]),
        configured
    );
}

/// Writes the Version PR commit of `paths` the way `commit_branch_and_push`
/// does, and returns its SHA.
pub(super) fn write_commit(dir: &Path, paths: &[PathBuf]) -> Option<String> {
    let repo = crate::discover(dir).unwrap();
    let workdir = crate::absolute_workdir(&repo).unwrap();
    let parent = repo.head_commit().unwrap();
    crate::write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        "verctl/release/main",
        "chore",
        paths,
    )
    .unwrap()
    .map(|id| id.to_string())
}
