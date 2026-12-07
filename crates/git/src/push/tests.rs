mod changes;
mod signing;
mod smart_http;

use std::collections::BTreeSet;
use std::fs;
use std::fs::Permissions;
use std::io::Write as _;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use indoc::indoc;
use tokio::task;
use verctl_test_support::{GitScenario, Suite, git};
use wiremock::MockServer;

use super::{
    PktLine, encode_pkt_line, pack, parse_pkt_lines, parse_ref_advertisement, push_branch,
};
use crate::commit::{absolute_workdir, write_commit_on_branch};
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

fn unpack_strict(bare_dir: &Path, pack_bytes: &[u8]) {
    let mut unpack = Command::new("git")
        .current_dir(bare_dir)
        .args(["unpack-objects", "--strict"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn git unpack-objects");
    unpack
        .stdin
        .take()
        .expect("pack stdin")
        .write_all(pack_bytes)
        .expect("write pack");
    let output = unpack.wait_with_output().expect("wait unpack-objects");
    assert!(
        output.status.success(),
        "git unpack-objects --strict failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn commit_cargo_change(repo_dir: &Path, message: &str) -> Result<gix::ObjectId> {
    let repo = discover(repo_dir)?;
    let workdir = absolute_workdir(&repo)?;
    let parent = repo.head_commit()?;
    write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        "verctl/release/main",
        message,
        &[repo_dir.join("Cargo.toml")],
    )?
    .context("expected Cargo.toml commit")
}

async fn push_via_blocking(
    repo_path: &Path,
    server: &MockServer,
    new_oid: gix::ObjectId,
    token: &str,
) -> Result<()> {
    let repo_path = repo_path.to_path_buf();
    let url = format!("{}/owner/repo.git", server.uri());
    let token = token.to_owned();
    task::spawn_blocking(move || {
        let repo = discover(&repo_path)?;
        push_branch(&repo, &url, "verctl/release/main", new_oid, &token)
    })
    .await
    .context("join push task")?
}

fn gpgsig_header_lines(raw_commit: &str) -> Vec<&str> {
    raw_commit
        .lines()
        .take_while(|line| !line.is_empty())
        .filter(|line| line.starts_with("gpgsig ") || line.starts_with(' '))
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
    let err = parse_pkt_lines(b"0003").unwrap_err();
    insta::assert_snapshot!(format!("{err:#}"), @"invalid pkt-line length 0003");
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
    let pack_bytes = pack::encode_pack_v2(&objects, repo.object_hash()).unwrap();
    unpack_strict(bare.path(), &pack_bytes);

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

#[test]
fn collect_push_objects_skips_unchanged_subtrees_in_o_changed() {
    let suite = Suite::new("git-pack-o-changed");
    let built = GitScenario::new(suite.scenario("src"))
        .step("base", "init", |repo| {
            repo.file("unchanged/deep/a.txt", "alpha\n");
            repo.file("unchanged/deep/b.txt", "beta\n");
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .build();
    let base_oid = gix::ObjectId::from_hex(built.sha("base").as_bytes()).unwrap();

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
    let new_oid = commit_cargo_change(built.path(), "chore(release): bump version").unwrap();
    let repo = discover(built.path()).unwrap();

    let objects = pack::collect_push_objects(&repo, new_oid, &BTreeSet::from([base_oid])).unwrap();
    let kinds: Vec<u8> = objects.iter().map(|object| object.kind).collect();
    assert_eq!(
        kinds,
        vec![1, 2, 3],
        "only the new commit, root tree, and changed blob should be packed"
    );
    assert_eq!(
        objects[2].bytes, b"version = \"0.1.1\"\n",
        "packed blob must be the updated Cargo.toml"
    );

    let pack_bytes = pack::encode_pack_v2(&objects, repo.object_hash()).unwrap();
    unpack_strict(bare.path(), &pack_bytes);
    assert_eq!(
        tree_entries(bare.path(), &new_oid.to_string()),
        vec![
            ("100644".to_owned(), "Cargo.toml".to_owned()),
            ("100644".to_owned(), "unchanged/deep/a.txt".to_owned()),
            ("100644".to_owned(), "unchanged/deep/b.txt".to_owned()),
        ]
    );
}

#[test]
fn collect_push_objects_diffs_nested_directory_without_repacking_siblings() {
    let suite = Suite::new("git-pack-nested-diff");
    let built = GitScenario::new(suite.scenario("src"))
        .step("base", "init", |repo| {
            repo.file("crates/app/Cargo.toml", "version = \"0.1.0\"\n");
            repo.file("crates/app/src/lib.rs", "pub fn ok() {}\n");
            repo.file("unchanged/deep/a.txt", "alpha\n");
        })
        .build();
    let base_oid = gix::ObjectId::from_hex(built.sha("base").as_bytes()).unwrap();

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

    let nested_manifest = built
        .root()
        .file("crates/app/Cargo.toml", "version = \"0.1.1\"\n");
    let repo = discover(built.path()).unwrap();
    let workdir = absolute_workdir(&repo).unwrap();
    let parent = repo.head_commit().unwrap();
    let new_oid = write_commit_on_branch(
        &repo,
        &workdir,
        &parent,
        "verctl/release/main",
        "chore(release): bump nested manifest",
        &[nested_manifest],
    )
    .unwrap()
    .expect("commit oid");

    let objects = pack::collect_push_objects(&repo, new_oid, &BTreeSet::from([base_oid])).unwrap();
    let kinds: Vec<u8> = objects.iter().map(|object| object.kind).collect();
    assert_eq!(
        kinds,
        vec![1, 2, 2, 2, 3],
        "must pack only commit, root/crates/app trees, and updated manifest blob"
    );

    let pack_bytes = pack::encode_pack_v2(&objects, repo.object_hash()).unwrap();
    unpack_strict(bare.path(), &pack_bytes);
    assert_eq!(
        tree_entries(bare.path(), &new_oid.to_string()),
        vec![
            ("100644".to_owned(), "crates/app/Cargo.toml".to_owned()),
            ("100644".to_owned(), "crates/app/src/lib.rs".to_owned()),
            ("100644".to_owned(), "unchanged/deep/a.txt".to_owned()),
        ]
    );
}

#[test]
fn collect_push_objects_peels_annotated_remote_tag() {
    let suite = Suite::new("git-pack-annotated-tag");
    let built = GitScenario::new(suite.scenario("src"))
        .step("root", "root commit", |repo| {
            repo.file("README.md", "root\n");
            repo.file("Cargo.toml", "version = \"0.1.0\"\n");
        })
        .step("base", "second commit", |repo| {
            repo.file("Cargo.toml", "version = \"0.1.1\"\n");
        })
        .build();

    git(built.path(), &["tag", "-a", "v0.1.0", "-m", "release"]);
    let tag_sha = git(built.path(), &["rev-parse", "v0.1.0"]);
    assert_ne!(
        tag_sha,
        built.sha("base"),
        "annotated tag OID must differ from target commit OID"
    );
    let tag_oid = gix::ObjectId::from_hex(tag_sha.as_bytes()).unwrap();

    built.root().file("Cargo.toml", "version = \"0.1.2\"\n");
    let new_oid = commit_cargo_change(built.path(), "chore(release): version packages").unwrap();
    let repo = discover(built.path()).unwrap();

    let objects = pack::collect_push_objects(&repo, new_oid, &BTreeSet::from([tag_oid])).unwrap();
    let commit_count = objects.iter().filter(|object| object.kind == 1).count();
    assert_eq!(
        commit_count, 1,
        "annotated remote tag must peel to base commit"
    );
    assert_eq!(objects.len(), 3);
}
