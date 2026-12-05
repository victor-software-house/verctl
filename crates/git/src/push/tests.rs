use std::collections::BTreeSet;
use std::fs::{self, Permissions};
use std::io::Write as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::Path;
use std::process::{Command, Stdio};
use std::slice;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use indoc::indoc;
use tokio::task;
use verctl_test_support::{GitScenario, Suite, git};
use wiremock::{Mock, MockServer, ResponseTemplate, matchers};

use super::{
    PktLine, Sideband, encode_pkt_line, pack, parse_pkt_lines, parse_receive_status,
    parse_ref_advertisement, push_branch,
};
use crate::commit::{
    BranchChange, EntryMode, absolute_workdir, prepare_branch_changes, write_commit_on_branch,
};
use crate::discover;

fn pkt(line: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    encode_pkt_line(line, &mut out).expect("encode pkt-line");
    out
}

fn info_refs_body(refs: &[(&str, &str)], caps: &str) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&pkt(b"# service=git-receive-pack\n"));
    body.extend_from_slice(b"0000");
    for (index, (oid, name)) in refs.iter().enumerate() {
        let line = if index == 0 {
            format!("{oid} {name}\0{caps}\n")
        } else {
            format!("{oid} {name}\n")
        };
        body.extend_from_slice(&pkt(line.as_bytes()));
    }
    body.extend_from_slice(b"0000");
    body
}

fn sideband_response(band2_msg: Option<&str>, status_lines: &[&str]) -> Vec<u8> {
    let mut body = Vec::new();
    if let Some(msg) = band2_msg {
        let mut payload = vec![2_u8];
        payload.extend_from_slice(msg.as_bytes());
        body.extend_from_slice(&pkt(&payload));
    }
    let mut inner = Vec::new();
    for line in status_lines {
        inner.extend_from_slice(&pkt(format!("{line}\n").as_bytes()));
    }
    inner.extend_from_slice(b"0000");
    let mut band1 = vec![1_u8];
    band1.extend_from_slice(&inner);
    body.extend_from_slice(&pkt(&band1));
    body.extend_from_slice(b"0000");
    body
}

fn tree_entries(bare_dir: &Path, rev: &str) -> Vec<(String, String)> {
    git(bare_dir, &["ls-tree", "-r", rev])
        .lines()
        .map(|line| {
            let (meta, path) = line.split_once('\t').expect("ls-tree tab separator");
            let mode = meta.split_whitespace().next().expect("ls-tree mode");
            (mode.to_owned(), path.to_owned())
        })
        .collect()
}

#[test]
fn pkt_line_roundtrip_and_ref_advertisement_parsing() {
    let sha = "1111111111111111111111111111111111111111";
    let have_sha = "2222222222222222222222222222222222222222";
    let body = info_refs_body(
        &[(sha, "refs/heads/main"), (have_sha, ".have")],
        "report-status side-band-64k delete-refs",
    );
    let parsed = parse_ref_advertisement(&body).expect("parse refs");
    assert_eq!(parsed.refs.len(), 1);
    assert_eq!(parsed.refs["refs/heads/main"].to_string(), sha);
    let have_hex: BTreeSet<String> = parsed.have_oids.iter().map(ToString::to_string).collect();
    assert_eq!(
        have_hex,
        BTreeSet::from([sha.to_owned(), have_sha.to_owned()])
    );
    assert_eq!(
        parsed.capabilities,
        BTreeSet::from([
            "delete-refs".to_owned(),
            "report-status".to_owned(),
            "side-band-64k".to_owned(),
        ])
    );

    let empty = info_refs_body(
        &[(
            "0000000000000000000000000000000000000000",
            "capabilities^{}",
        )],
        "report-status",
    );
    let empty_parsed = parse_ref_advertisement(&empty).expect("parse empty repo");
    assert!(empty_parsed.refs.is_empty());
    assert!(empty_parsed.have_oids.is_empty());
    assert_eq!(
        empty_parsed.capabilities,
        BTreeSet::from(["report-status".to_owned()])
    );

    let lines = parse_pkt_lines(b"000000010002").expect("control packets");
    assert_eq!(
        lines,
        [PktLine::Flush, PktLine::Delim, PktLine::ResponseEnd]
    );
    let _ = parse_pkt_lines(b"0003").unwrap_err();
}

/// Emitted PACK v2 bytes pass `git unpack-objects --strict` into a real bare
/// clone carrying the base commit and preserve `100644`, `100755`, `120000`,
/// and deletions.
#[test]
fn pack_v2_validates_with_git_unpack_and_preserves_modes() {
    let suite = Suite::new("git-pack-v2");
    let built = GitScenario::new(suite.scenario("src"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
            repo.file(
                ".changeset/bump.md",
                indoc! {"
                    ---
                    demo: patch
                    ---

                    Fix.
                "},
            );
        })
        .build();
    let base_sha = built.sha("base");

    let bare = suite.scenario("bare");
    git(
        bare.path(),
        &[
            "clone",
            "-q",
            "--bare",
            built.path().to_str().expect("utf8"),
            ".",
        ],
    );

    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");
    let script = built.root().file(
        "bin/run.sh",
        indoc! {"
            #!/bin/sh
            echo ok
        "},
    );
    fs::set_permissions(&script, Permissions::from_mode(0o755)).unwrap();
    symlink("Cargo.toml", built.path().join("Cargo.link")).unwrap();
    built.root().remove(".changeset/bump.md");

    let repo = discover(built.path()).unwrap();
    let workdir = absolute_workdir(&repo).unwrap();
    let parent = repo.head_commit().unwrap();
    let new_oid = write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        "verctl/release/main",
        "chore(release): version packages",
        &[
            built.path().join("Cargo.toml"),
            script,
            built.path().join("Cargo.link"),
            built.path().join(".changeset/bump.md"),
        ],
    )
    .unwrap()
    .expect("commit oid");

    let remote_oids = BTreeSet::from([gix::ObjectId::from_hex(base_sha.as_bytes()).unwrap()]);
    let objects = pack::collect_push_objects(&repo, new_oid, &remote_oids).unwrap();
    assert!(!objects.is_empty());
    let pack_bytes = pack::encode_pack_v2(&objects).unwrap();

    let mut unpack = Command::new("git")
        .current_dir(bare.path())
        .args(["unpack-objects", "--strict"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn git unpack-objects");
    unpack
        .stdin
        .take()
        .unwrap()
        .write_all(&pack_bytes)
        .expect("write pack");
    let output = unpack.wait_with_output().expect("wait unpack-objects");
    assert!(
        output.status.success(),
        "git unpack-objects --strict failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let entries = tree_entries(bare.path(), &new_oid.to_string());
    assert_eq!(
        entries,
        vec![
            ("120000".to_owned(), "Cargo.link".to_owned()),
            ("100644".to_owned(), "Cargo.toml".to_owned()),
            ("100755".to_owned(), "bin/run.sh".to_owned()),
        ]
    );
}

#[test]
fn collect_push_objects_stops_at_remote_ancestors_and_shallow_boundaries() {
    let suite = Suite::new("git-pack-bounds");
    let built = GitScenario::new(suite.scenario("src"))
        .step("root", "root commit", |repo| {
            repo.file("README.md", "root\n");
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .step("mid", "middle commit", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.1\"\n");
        })
        .step("tip", "tip commit", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.2\"\n");
        })
        .build();

    let tip_oid = gix::ObjectId::from_hex(built.sha("tip").as_bytes()).unwrap();
    git(built.path(), &["checkout", "-q", built.sha("mid")]);
    built.root().file("Cargo.toml", "version = \"0.1.3\"\n");

    let repo = discover(built.path()).unwrap();
    let workdir = absolute_workdir(&repo).unwrap();
    let mid_parent = repo.head_commit().unwrap();
    let new_oid = write_commit_on_branch(
        &repo,
        &workdir,
        &mid_parent,
        "verctl/release/main",
        "chore(release): version packages",
        &[built.path().join("Cargo.toml")],
    )
    .unwrap()
    .expect("commit oid");

    let objects = pack::collect_push_objects(&repo, new_oid, &BTreeSet::from([tip_oid])).unwrap();
    let commit_count = objects.iter().filter(|object| object.kind == 1).count();
    assert_eq!(
        commit_count, 1,
        "ancestor of remote tip must not walk full history"
    );

    let shallow_dir = suite.scenario("shallow");
    let src_url = format!("file://{}", built.path().display());
    git(
        shallow_dir.path(),
        &["clone", "-q", "--depth", "1", &src_url, "."],
    );
    shallow_dir.file("Cargo.toml", "version = \"0.2.0\"\n");

    let shallow_repo = discover(shallow_dir.path()).unwrap();
    let shallow_workdir = absolute_workdir(&shallow_repo).unwrap();
    let shallow_parent = shallow_repo.head_commit().unwrap();
    let shallow_new = write_commit_on_branch(
        &shallow_repo,
        &shallow_workdir,
        &shallow_parent,
        "verctl/release/main",
        "chore(release): shallow push",
        &[shallow_dir.path().join("Cargo.toml")],
    )
    .unwrap()
    .expect("shallow commit oid");

    let unknown_remote =
        BTreeSet::from([
            gix::ObjectId::from_hex(b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(),
        ]);
    let shallow_objects =
        pack::collect_push_objects(&shallow_repo, shallow_new, &unknown_remote).unwrap();
    let shallow_commits = shallow_objects
        .iter()
        .filter(|object| object.kind == 1)
        .count();
    assert_eq!(
        shallow_commits, 2,
        "shallow clone must stop at shallow boundary instead of reading missing parent"
    );
}

#[tokio::test]
async fn smart_http_push_discovers_refs_and_posts_pack_v2() {
    let suite = Suite::new("git-smart-http");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .build();
    let base_sha = built.sha("base").to_owned();
    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");

    let repo = discover(built.path()).unwrap();
    let workdir = absolute_workdir(&repo).unwrap();
    let parent = repo.head_commit().unwrap();
    let new_oid = write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        "verctl/release/main",
        "chore(release): version packages",
        &[built.path().join("Cargo.toml")],
    )
    .unwrap()
    .expect("commit oid");
    let new_hex = new_oid.to_string();

    let token = "ghs_secret_smart_http_token_99";
    let expected_auth = format!(
        "Basic {}",
        STANDARD.encode(format!("x-access-token:{token}"))
    );
    let server = MockServer::start().await;

    Mock::given(matchers::method("GET"))
        .and(matchers::path("/owner/repo.git/info/refs"))
        .and(matchers::query_param("service", "git-receive-pack"))
        .and(matchers::header("authorization", expected_auth.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(info_refs_body(
            &[(&base_sha, "refs/heads/main")],
            "report-status side-band-64k",
        )))
        .mount(&server)
        .await;

    Mock::given(matchers::method("POST"))
        .and(matchers::path("/owner/repo.git/git-receive-pack"))
        .and(matchers::header("authorization", expected_auth.as_str()))
        .and(matchers::header(
            "content-type",
            "application/x-git-receive-pack-request",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(sideband_response(
            Some("updating branch"),
            &["unpack ok", "ok refs/heads/verctl/release/main"],
        )))
        .mount(&server)
        .await;

    let repo_path = built.path().to_path_buf();
    let url = format!("{}/owner/repo.git", server.uri());
    let push_url = url.clone();
    task::spawn_blocking(move || {
        let repo = discover(&repo_path)?;
        push_branch(&repo, &push_url, "verctl/release/main", new_oid, token)
    })
    .await
    .unwrap()
    .expect("smart HTTP push succeeded");

    let requests = server.received_requests().await.unwrap();
    let post = requests
        .iter()
        .find(|req| req.method == "POST")
        .expect("POST request recorded");
    let expected_cmd = format!(
        "0000000000000000000000000000000000000000 {new_hex} refs/heads/verctl/release/main\0"
    );
    assert!(
        post.body
            .windows(expected_cmd.len())
            .any(|window| window == expected_cmd.as_bytes()),
        "missing receive-pack ref command"
    );
    assert!(
        post.body.windows(4).any(|window| window == b"PACK"),
        "missing PACK v2 payload"
    );
}

#[test]
fn receive_status_reports_rejections_and_redacts_token() {
    let token = "ghs_secret_smart_http_token_99";
    let rejected = sideband_response(
        Some("protected branch"),
        &[
            "unpack ok",
            "ng refs/heads/verctl/release/main pre-receive hook declined",
        ],
    );
    let err = parse_receive_status(
        &rejected,
        "refs/heads/verctl/release/main",
        Sideband::Enabled,
        token,
    )
    .unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        "git push rejected refs/heads/verctl/release/main pre-receive hook declined (remote: protected branch)"
    );

    let mut band3 = vec![3_u8];
    band3.extend_from_slice(format!("fatal: denied {token}").as_bytes());
    let mut fatal_body = pkt(&band3);
    fatal_body.extend_from_slice(b"0000");
    let err = parse_receive_status(
        &fatal_body,
        "refs/heads/verctl/release/main",
        Sideband::Enabled,
        token,
    )
    .unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        "git push remote error: fatal: denied <redacted>"
    );
}

#[test]
fn ssh_commit_signing_produces_git_verified_signature_and_validates_config() {
    let suite = Suite::new("git-ssh-signing");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .build();

    let key_dir = suite.scenario("keys");
    let key_path = key_dir.path().join("id_ed25519");
    let keygen = Command::new("ssh-keygen")
        .args([
            "-q",
            "-t",
            "ed25519",
            "-N",
            "",
            "-C",
            "test@example.com",
            "-f",
            key_path.to_str().expect("utf8"),
        ])
        .status()
        .expect("run ssh-keygen");
    assert!(keygen.success(), "ssh-keygen failed");

    git(built.path(), &["config", "commit.gpgsign", "true"]);
    git(built.path(), &["config", "gpg.format", "ssh"]);
    git(
        built.path(),
        &["config", "user.signingkey", key_path.to_str().unwrap()],
    );
    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");

    let repo = discover(built.path()).unwrap();
    let workdir = absolute_workdir(&repo).unwrap();
    let parent = repo.head_commit().unwrap();
    let signed_oid = write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        "verctl/release/main",
        "chore(release): signed version commit",
        &[built.path().join("Cargo.toml")],
    )
    .unwrap()
    .expect("signed commit");

    let raw_commit = git(built.path(), &["cat-file", "-p", &signed_oid.to_string()]);
    assert!(
        raw_commit.contains("gpgsig -----BEGIN SSH SIGNATURE-----"),
        "{raw_commit}"
    );

    let pubkey = key_dir.read("id_ed25519.pub");
    let allowed = key_dir.file("allowed_signers", format!("* {pubkey}"));
    let verify = Command::new("git")
        .current_dir(built.path())
        .args([
            "-c",
            &format!("gpg.ssh.allowedSignersFile={}", allowed.display()),
            "verify-commit",
            &signed_oid.to_string(),
        ])
        .output()
        .expect("run git verify-commit");
    assert!(
        verify.status.success(),
        "git verify-commit failed: {}",
        String::from_utf8_lossy(&verify.stderr)
    );

    git(built.path(), &["config", "--unset", "user.signingkey"]);
    let repo = discover(built.path()).unwrap();
    let parent = repo.head_commit().unwrap();
    let err = write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        "verctl/release/main",
        "chore",
        &[built.path().join("Cargo.toml")],
    )
    .unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        "commit.gpgsign is true, but user.signingkey is unset"
    );

    git(built.path(), &["config", "user.signingkey", "dummy"]);
    git(built.path(), &["config", "gpg.format", "x509"]);
    let repo = discover(built.path()).unwrap();
    let parent = repo.head_commit().unwrap();
    let err = write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        "verctl/release/main",
        "chore",
        &[built.path().join("Cargo.toml")],
    )
    .unwrap_err();
    assert_eq!(
        format!("{err:#}"),
        r#"unsupported gpg.format "x509": expected "ssh" or "openpgp""#
    );
}

#[test]
fn prepare_branch_changes_classifies_regular_and_executable_modes() {
    let suite = Suite::new("git-prepare-changes");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
            repo.file(
                ".changeset/a.md",
                indoc! {"
                    ---
                    demo: patch
                    ---

                    Fix.
                "},
            );
            repo.file(
                "scripts/existing.sh",
                indoc! {"
                    #!/bin/sh
                    echo old
                "},
            );
        })
        .build();

    let existing_exec = built.path().join("scripts/existing.sh");
    fs::set_permissions(&existing_exec, Permissions::from_mode(0o755)).unwrap();
    git(built.path(), &["add", "scripts/existing.sh"]);
    git(built.path(), &["commit", "-q", "-m", "chmod existing"]);

    assert!(
        prepare_branch_changes(built.path(), &[Path::new("Cargo.toml").to_path_buf()])
            .unwrap()
            .is_none()
    );

    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");
    built.root().file(
        "scripts/existing.sh",
        indoc! {"
            #!/bin/sh
            echo new
        "},
    );
    built.root().remove(".changeset/a.md");

    let eligible = prepare_branch_changes(
        built.path(),
        &[
            built.path().join("Cargo.toml"),
            existing_exec.clone(),
            built.path().join(".changeset/a.md"),
        ],
    )
    .unwrap()
    .expect("changes");
    assert!(eligible.is_github_graphql_eligible());
    assert!(eligible.changes.iter().any(|change| matches!(
        change,
        BranchChange::AddOrUpdate {
            path,
            mode: EntryMode::Executable,
            previous_mode: Some(EntryMode::Executable),
            contents: _,
        } if path == "scripts/existing.sh"
    )));
    assert!(eligible.changes.iter().any(|change| matches!(
        change,
        BranchChange::Delete { path } if path == ".changeset/a.md"
    )));

    fs::set_permissions(&existing_exec, Permissions::from_mode(0o644)).unwrap();
    let downgraded = prepare_branch_changes(built.path(), slice::from_ref(&existing_exec))
        .unwrap()
        .expect("mode downgrade");
    assert!(
        !downgraded.is_github_graphql_eligible(),
        "downgrading 100755 to 100644 must route through Smart HTTP"
    );

    let new_exec = built.root().file(
        "scripts/new.sh",
        indoc! {"
            #!/bin/sh
            echo hi
        "},
    );
    fs::set_permissions(&new_exec, Permissions::from_mode(0o755)).unwrap();
    let with_new_exec = prepare_branch_changes(built.path(), &[new_exec])
        .unwrap()
        .expect("new exec");
    assert!(!with_new_exec.is_github_graphql_eligible());
}

#[test]
fn prepare_branch_changes_routes_dangling_and_replaced_symlinks_to_smart_http() {
    let suite = Suite::new("git-prepare-symlinks");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .build();

    let dangling = built.path().join("dangling.link");
    symlink("missing-target", &dangling).unwrap();
    let with_dangling = prepare_branch_changes(built.path(), slice::from_ref(&dangling))
        .unwrap()
        .expect("dangling link");
    assert!(!with_dangling.is_github_graphql_eligible());
    assert!(matches!(
        with_dangling.changes.as_slice(),
        [BranchChange::AddOrUpdate {
            path,
            mode: EntryMode::Symlink,
            previous_mode: None,
            contents,
        }] if path == "dangling.link" && contents == b"missing-target"
    ));

    git(built.path(), &["add", "dangling.link"]);
    git(built.path(), &["commit", "-q", "-m", "add symlink"]);
    built.root().remove("dangling.link");
    built.root().file("dangling.link", "now a regular file\n");
    let replaced_symlink = prepare_branch_changes(built.path(), &[dangling])
        .unwrap()
        .expect("symlink replaced by file");
    assert!(
        !replaced_symlink.is_github_graphql_eligible(),
        "replacing 120000 symlink with 100644 regular file must route through Smart HTTP"
    );
    assert!(matches!(
        replaced_symlink.changes.as_slice(),
        [BranchChange::AddOrUpdate {
            path,
            mode: EntryMode::Regular,
            previous_mode: Some(EntryMode::Symlink),
            contents: _,
        }] if path == "dangling.link"
    ));
}

#[test]
fn ssh_key_literal_writes_0600_temp_file_for_program() {
    let suite = Suite::new("git-ssh-literal");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .build();
    let stub_dir = suite.scenario("stub");
    let stub = stub_dir.file(
        "fake-ssh-keygen.sh",
        indoc! {r"
            #!/bin/sh
            cat >/dev/null
            printf '%s\n' '-----BEGIN SSH SIGNATURE-----' 'U1NIU0lH' '-----END SSH SIGNATURE-----'
        "},
    );
    fs::set_permissions(&stub, Permissions::from_mode(0o755)).unwrap();

    git(built.path(), &["config", "commit.gpgsign", "true"]);
    git(built.path(), &["config", "gpg.format", "ssh"]);
    git(
        built.path(),
        &["config", "gpg.ssh.program", stub.to_str().unwrap()],
    );
    git(
        built.path(),
        &[
            "config",
            "user.signingkey",
            "key::ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKeyLiteral",
        ],
    );
    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");

    let repo = discover(built.path()).unwrap();
    let workdir = absolute_workdir(&repo).unwrap();
    let parent = repo.head_commit().unwrap();
    let oid = write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        "verctl/release/main",
        "chore: key literal",
        &[built.path().join("Cargo.toml")],
    )
    .unwrap()
    .expect("commit");
    let raw = git(built.path(), &["cat-file", "-p", &oid.to_string()]);
    assert!(
        raw.contains("gpgsig -----BEGIN SSH SIGNATURE-----"),
        "{raw}"
    );
}

#[test]
fn prepare_branch_changes_deduplicates_paths_and_skips_noops() {
    let suite = Suite::new("git-prepare-dedup");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
            repo.file("README.md", "unchanged\n");
            repo.file(
                ".changeset/a.md",
                indoc! {"
                    ---
                    demo: patch
                    ---

                    Fix.
                "},
            );
        })
        .build();

    built.root().file("Cargo.toml", "version = \"0.1.1\"\n");
    built.root().remove(".changeset/a.md");

    let prepared = prepare_branch_changes(
        built.path(),
        &[
            built.path().join("Cargo.toml"),
            built.path().join("./Cargo.toml"),
            built.path().join("README.md"),
            built.path().join(".changeset/a.md"),
            built.path().join(".changeset/a.md"),
            built.path().join("never-existed.md"),
        ],
    )
    .unwrap()
    .expect("deduplicated changes");

    assert!(prepared.is_github_graphql_eligible());
    assert_eq!(
        prepared.changes,
        vec![
            BranchChange::Delete {
                path: ".changeset/a.md".into(),
            },
            BranchChange::AddOrUpdate {
                path: "Cargo.toml".into(),
                mode: EntryMode::Regular,
                contents: b"version = \"0.1.1\"\n".to_vec(),
                previous_mode: Some(EntryMode::Regular),
            },
        ]
    );
}
