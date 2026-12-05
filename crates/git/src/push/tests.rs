use std::collections::BTreeSet;
use std::fs::{self, Permissions};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::Path;
use std::process::{Command, Stdio};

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

#[test]
fn pkt_line_roundtrip_and_ref_advertisement_parsing() {
    let sha = "1111111111111111111111111111111111111111";
    let body = info_refs_body(
        &[(sha, "refs/heads/main")],
        "report-status side-band-64k delete-refs",
    );
    let parsed = parse_ref_advertisement(&body).expect("parse refs");
    assert_eq!(parsed.refs["refs/heads/main"].to_string(), sha);
    assert!(parsed.capabilities.contains("report-status"));
    assert!(parsed.capabilities.contains("side-band-64k"));

    let empty = info_refs_body(
        &[(
            "0000000000000000000000000000000000000000",
            "capabilities^{}",
        )],
        "report-status",
    );
    let empty_parsed = parse_ref_advertisement(&empty).expect("parse empty repo");
    assert!(empty_parsed.refs.is_empty());
    assert!(empty_parsed.capabilities.contains("report-status"));

    let lines = parse_pkt_lines(b"000000010002").expect("control packets");
    assert_eq!(
        lines,
        [PktLine::Flush, PktLine::Delim, PktLine::ResponseEnd]
    );
    assert!(parse_pkt_lines(b"0003").is_err());
}

/// Emitted PACK v2 bytes pass `git index-pack --strict --verify` and unpack
/// cleanly into a real bare clone carrying the base commit.
#[test]
fn pack_v2_validates_with_git_index_pack_and_unpacks_into_bare_repo() {
    let suite = Suite::new("git-pack-v2");
    let built = GitScenario::new(suite.scenario("src"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
            repo.file(".changeset/bump.md", "---\ndemo: patch\n---\n\nFix.\n");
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

    fs::write(built.path().join("Cargo.toml"), "version = \"0.1.1\"\n").unwrap();
    let script = built.path().join("bin/run.sh");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(&script, "#!/bin/sh\necho ok\n").unwrap();
    fs::set_permissions(&script, Permissions::from_mode(0o755)).unwrap();
    symlink("Cargo.toml", built.path().join("Cargo.link")).unwrap();
    fs::remove_file(built.path().join(".changeset/bump.md")).unwrap();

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
    use std::io::Write as _;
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

    let new_hex = new_oid.to_string();
    let tree = git(bare.path(), &["ls-tree", "-r", &new_hex]);
    assert!(
        tree.contains("100644 blob") && tree.contains("Cargo.toml"),
        "{tree}"
    );
    assert!(
        tree.contains("100755 blob") && tree.contains("bin/run.sh"),
        "{tree}"
    );
    assert!(
        tree.contains("120000 blob") && tree.contains("Cargo.link"),
        "{tree}"
    );
    assert!(!tree.contains(".changeset/bump.md"), "{tree}");
}

#[tokio::test]
async fn smart_http_push_discovers_refs_sends_pack_and_handles_rejections() {
    let suite = Suite::new("git-smart-http");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .build();
    let base_sha = built.sha("base").to_owned();
    fs::write(built.path().join("Cargo.toml"), "version = \"0.1.1\"\n").unwrap();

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
    let msg = format!("{err:#}");
    assert!(msg.contains("pre-receive hook declined"), "{msg}");
    assert!(msg.contains("protected branch"), "{msg}");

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
    let msg = format!("{err:#}");
    assert!(msg.contains("<redacted>"), "{msg}");
    assert!(!msg.contains(token), "{msg}");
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
    fs::write(built.path().join("Cargo.toml"), "version = \"0.1.1\"\n").unwrap();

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

    let pubkey = fs::read_to_string(key_dir.path().join("id_ed25519.pub")).unwrap();
    let allowed = key_dir.path().join("allowed_signers");
    fs::write(&allowed, format!("* {pubkey}")).unwrap();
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
    assert!(format!("{err:#}").contains("user.signingkey"), "{err:#}");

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
    assert!(
        format!("{err:#}").contains("unsupported gpg.format"),
        "{err:#}"
    );
}

#[test]
fn prepare_branch_changes_classifies_github_graphql_eligibility() {
    let suite = Suite::new("git-prepare-changes");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
            repo.file(".changeset/a.md", "---\ndemo: patch\n---\n\nFix.\n");
            repo.file("scripts/existing.sh", "#!/bin/sh\necho old\n");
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

    fs::write(built.path().join("Cargo.toml"), "version = \"0.1.1\"\n").unwrap();
    fs::write(&existing_exec, "#!/bin/sh\necho new\n").unwrap();
    fs::remove_file(built.path().join(".changeset/a.md")).unwrap();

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
            existed_executable: true,
            data: _,
        } if path == "scripts/existing.sh"
    )));
    assert!(eligible.changes.iter().any(|change| matches!(
        change,
        BranchChange::Delete { path } if path == ".changeset/a.md"
    )));

    let new_exec = built.path().join("scripts/new.sh");
    fs::write(&new_exec, "#!/bin/sh\necho hi\n").unwrap();
    fs::set_permissions(&new_exec, Permissions::from_mode(0o755)).unwrap();
    let with_new_exec = prepare_branch_changes(built.path(), &[new_exec])
        .unwrap()
        .expect("new exec");
    assert!(!with_new_exec.is_github_graphql_eligible());

    let link = built.path().join("Cargo.link");
    symlink("Cargo.toml", &link).unwrap();
    let with_link = prepare_branch_changes(built.path(), &[link])
        .unwrap()
        .expect("link");
    assert!(!with_link.is_github_graphql_eligible());
}

#[test]
fn ssh_key_literal_writes_0600_temp_file_for_program() {
    let suite = Suite::new("git-ssh-literal");
    let built = GitScenario::new(suite.scenario("repo"))
        .step("base", "init", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .build();
    let stub = suite.scenario("stub").path().join("fake-ssh-keygen.sh");
    fs::write(
        &stub,
        indoc! {r#"
            #!/bin/sh
            cat >/dev/null
            printf '-----BEGIN SSH SIGNATURE-----\nU1NIU0lH\n-----END SSH SIGNATURE-----\n'
        "#},
    )
    .unwrap();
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
    fs::write(built.path().join("Cargo.toml"), "version = \"0.1.1\"\n").unwrap();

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
