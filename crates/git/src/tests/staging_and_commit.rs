use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use indoc::indoc;
use tokio::task;
use verctl_core::repo::Repo;
use verctl_test_support::{Suite, TestRepo, git};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

use super::{fixture, tree_names};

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
    let out = crate::commit_branch_and_push(
        repo.path(),
        "verctl/release/main",
        "chore",
        "unused",
        &repo_id,
        &[],
    )
    .unwrap();
    assert_eq!(out, crate::PushOutcome::Empty);
    assert_eq!(repo.git(&["symbolic-ref", "HEAD"]), before);
}

const SIMPLE_CARGO: &str = indoc! {r#"
    [package]
    version = "1.0.0"
"#};

#[test]
fn unexpected_dirty_fails_unless_globbed() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("dirty-glob"));
    repo.file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("secret.env", "TOKEN=leak\n");
    let allowed = [repo.path().join("Cargo.toml")];
    let err = crate::assert_only_allowed(repo.path(), &allowed, &[], crate::IgnoredFiles::Skip)
        .unwrap_err();
    assert!(format!("{err:#}").contains("secret.env"), "{err:#}");
    let staged = crate::assert_only_allowed(
        repo.path(),
        &allowed,
        &["*.env".into()],
        crate::IgnoredFiles::Skip,
    )
    .unwrap();
    assert_eq!(staged.len(), 1);
    assert!(staged[0].ends_with("secret.env"), "{staged:?}");
}

#[test]
fn stage_glob_collects_a_deleted_file() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("deleted-glob"));
    repo.file("Cargo.lock", "old\n")
        .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.remove("Cargo.lock");
    let staged = crate::assert_only_allowed(
        repo.path(),
        &[repo.path().join("Cargo.toml")],
        &["Cargo.lock".into()],
        crate::IgnoredFiles::Skip,
    )
    .unwrap();
    assert_eq!(staged.len(), 1);
    assert!(staged[0].ends_with("Cargo.lock"), "{staged:?}");
    assert!(!repo.root().exists("Cargo.lock"));
}

#[test]
fn stage_glob_collects_files_under_a_tree_not_the_directory() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("tree-glob"));
    repo.file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("src/lib.rs", "fn x() {}\n");
    let staged = crate::assert_only_allowed(
        repo.path(),
        &[repo.path().join("Cargo.toml")],
        &["src/**".into()],
        crate::IgnoredFiles::Skip,
    )
    .unwrap();
    assert_eq!(staged.len(), 1);
    assert!(staged[0].ends_with("src/lib.rs"), "{staged:?}");
    assert!(!staged.iter().any(|path| path.ends_with("src")));
}

#[test]
fn ignored_workdir_paths_are_not_unexpected() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("ignored-workdir"));
    repo.file(".gitignore", "/target\n")
        .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("target/debug/verctl", "bin\n");
    crate::assert_only_allowed(
        repo.path(),
        &[repo.path().join("Cargo.toml")],
        &[],
        crate::IgnoredFiles::Skip,
    )
    .unwrap();
}

#[test]
fn stage_ignored_opt_in_collects_gitignored_files() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("ignored-opt-in"));
    repo.file(".gitignore", "/generated.rs\n")
        .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("generated.rs", "gen\n");
    let allowed = [repo.path().join("Cargo.toml")];
    let off = crate::assert_only_allowed(
        repo.path(),
        &allowed,
        &["generated.rs".into()],
        crate::IgnoredFiles::Skip,
    )
    .unwrap();
    assert!(off.is_empty(), "{off:?}");
    let on = crate::assert_only_allowed(
        repo.path(),
        &allowed,
        &["generated.rs".into()],
        crate::IgnoredFiles::Include,
    )
    .unwrap();
    assert_eq!(on.len(), 1);
    assert!(on[0].ends_with("generated.rs"), "{on:?}");
}

#[test]
fn stage_ignored_recurses_a_gitignored_directory() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("ignored-dir"));
    repo.file(".gitignore", "/dist\n")
        .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("dist/out.js", "ok\n");
    let allowed = [repo.path().join("Cargo.toml")];
    let staged = crate::assert_only_allowed(
        repo.path(),
        &allowed,
        &["dist/**".into()],
        crate::IgnoredFiles::Include,
    )
    .unwrap();
    assert_eq!(staged.len(), 1);
    assert!(staged[0].ends_with("dist/out.js"), "{staged:?}");
}

#[test]
fn stage_ignored_pathspec_does_not_collect_other_ignored_trees() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("ignored-pathspec"));
    repo.file(
        ".gitignore",
        indoc! {"
            /dist
            /target
        "},
    )
    .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("dist/out.js", "ok\n")
        .file("target/debug/verctl", "bin\n")
        .file("target/CACHEDIR.TAG", "tag\n");
    let staged = crate::assert_only_allowed(
        repo.path(),
        &[repo.path().join("Cargo.toml")],
        &["dist/**".into()],
        crate::IgnoredFiles::Include,
    )
    .unwrap();
    assert_eq!(staged.len(), 1, "{staged:?}");
    assert!(staged[0].ends_with("dist/out.js"), "{staged:?}");
    assert!(
        !staged
            .iter()
            .any(|path| path.to_string_lossy().contains("target")),
        "{staged:?}"
    );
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
        crate::IgnoredFiles::Skip,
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

#[test]
fn dotted_relative_paths_stage() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("dotted-rel"));
    repo.file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            version = "1.0.1"
        "#},
    );
    let oid =
        write_commit(repo.path(), &[Path::new("./Cargo.toml").to_path_buf()]).expect("commit");
    let names = tree_names(&repo, &oid);
    assert!(names.iter().any(|name| name == "Cargo.toml"), "{names:?}");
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
        let joined = u32::from(bytes[0]) << 16 | u32::from(bytes[1]) << 8 | u32::from(bytes[2]);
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

/// `version --pr` runs from the repository root and finds it as `.`, and
/// gix then reports `.` as the workdir, which no path strips. The commit
/// resolves the workdir absolute first. The test binary runs in this
/// crate's checkout, which is that root.
#[test]
fn a_workdir_found_from_dot_resolves_paths() {
    let repo = crate::discover(Path::new(".")).unwrap();
    let workdir = crate::absolute_workdir(&repo).unwrap();
    assert!(workdir.is_absolute(), "{}", workdir.display());
    assert_eq!(
        crate::workdir_rel(&workdir, Path::new("./Cargo.toml")).unwrap(),
        Path::new("Cargo.toml")
    );
}

/// A checkout reached through a symlink has a workdir spelled through the
/// link, while the dirty-path check returns canonical paths; both resolve.
#[cfg(unix)]
#[test]
fn a_symlinked_workdir_takes_canonical_paths() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("real"));
    repo.file("Cargo.toml", "version = 1\n");
    repo.commit("init");
    repo.file("Cargo.toml", "version = 2\n");
    let links = suite.scenario("links");
    let link = links.path().join("checkout");
    symlink(repo.path(), &link).unwrap();
    let canonical = repo.path().canonicalize().unwrap().join("Cargo.toml");
    let workdir = crate::absolute_workdir(&crate::discover(&link).unwrap()).unwrap();
    assert_eq!(
        crate::workdir_rel(&workdir, &canonical).unwrap(),
        Path::new("Cargo.toml")
    );
    assert_eq!(
        crate::workdir_rel(&workdir, &link.join("Cargo.toml")).unwrap(),
        Path::new("Cargo.toml")
    );
}

/// Writes the Version PR commit of `paths` the way `commit_branch_and_push`
/// does, and returns its SHA.
fn write_commit(dir: &Path, paths: &[PathBuf]) -> Option<String> {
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
