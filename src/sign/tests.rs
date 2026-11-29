use std::fs;
use std::path::{Path, PathBuf};

use indoc::indoc;
use tempfile::TempDir;

use super::{Artifact, Context, Request, Source, create_argv, find_program, run, write_key};
use crate::github::Repo;

/// The SHA-256 of the one-byte files `a` and `b`.
const SHA_A: &str = "ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb";
const SHA_B: &str = "3e23e8160039594a33894f6564e1b1348bbd7a0088d42c4acb73eeaed59c009d";

const KEY_TEXT: &str = "SECRET KEY TEXT";

fn context(packslip: &Path, temp: &Path) -> Context {
    Context {
        key: KEY_TEXT.to_owned(),
        packslip: packslip.to_owned(),
        temp: temp.to_owned(),
        repo: Repo {
            owner: "acme".to_owned(),
            name: "app".to_owned(),
        },
        server: "https://github.com".to_owned(),
        api: "https://api.github.com".to_owned(),
        token: None,
    }
}

fn request<'a>(assets_dir: &'a Path, uploaded: &'a [String]) -> Request<'a> {
    Request {
        manifest: Path::new(".ctl/packslip.toml"),
        tag: "v1.2.0",
        version: "1.2.0",
        commit: "0123456789abcdef0123456789abcdef01234567",
        uploaded,
        assets_dir,
    }
}

#[test]
fn the_argv_signs_with_the_key_and_no_log_entry() {
    let artifacts = [
        Artifact {
            name: "app_1.2.0_linux_x64.tar.gz".to_owned(),
            sha256: SHA_A.to_owned(),
            source: Source::Built,
            path: PathBuf::from("/assets/app_1.2.0_linux_x64.tar.gz"),
        },
        Artifact {
            name: "app_1.2.0_darwin_arm64.tar.gz".to_owned(),
            sha256: SHA_B.to_owned(),
            source: Source::Draft,
            path: PathBuf::from("/work/draft/app_1.2.0_darwin_arm64.tar.gz"),
        },
    ];
    let context = context(Path::new("/bin/packslip"), Path::new("/tmp"));
    let argv = create_argv(
        &request(Path::new("/assets"), &[]),
        &context,
        Path::new("/work/packslip.key"),
        &artifacts,
    )
    .expect("argv");
    let provenance_a = format!(
        "app_1.2.0_linux_x64.tar.gz=https://api.github.com/repos/acme/app/attestations/sha256:{SHA_A}"
    );
    let provenance_b = format!(
        "app_1.2.0_darwin_arm64.tar.gz=https://api.github.com/repos/acme/app/attestations/sha256:{SHA_B}"
    );
    assert_eq!(
        argv,
        [
            "/bin/packslip",
            "create",
            "--manifest",
            ".ctl/packslip.toml",
            "--key",
            "/work/packslip.key",
            "--no-log",
            "--project",
            "github.com/acme/app",
            "--version",
            "1.2.0",
            "--tag",
            "v1.2.0",
            "--commit",
            "0123456789abcdef0123456789abcdef01234567",
            "--source-repo",
            "https://github.com/acme/app",
            "--url-base",
            "https://github.com/acme/app/releases/download/v1.2.0",
            "--notes-url",
            "https://github.com/acme/app/releases/tag/v1.2.0",
            "--out",
            "/assets",
            "--provenance",
            provenance_a.as_str(),
            "--provenance",
            provenance_b.as_str(),
            "--",
            "/assets/app_1.2.0_linux_x64.tar.gz",
            "/work/draft/app_1.2.0_darwin_arm64.tar.gz",
        ]
    );
}

#[test]
fn the_key_file_is_private_and_goes_with_its_directory() {
    let parent = TempDir::new().expect("tmp");
    let work = TempDir::new_in(parent.path()).expect("work");
    let key = write_key(&work, KEY_TEXT).expect("key");
    assert_eq!(fs::read_to_string(&key).expect("read"), "SECRET KEY TEXT\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&key).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{mode:o}");
    }
    drop(work);
    assert!(!key.exists());
    assert_eq!(fs::read_dir(parent.path()).expect("dir").count(), 0);
}

#[test]
fn a_path_without_packslip_names_the_ver_task() {
    let empty = TempDir::new().expect("tmp");
    let error = find_program(empty.path().as_os_str()).expect_err("no packslip");
    let message = format!("{error:#}");
    assert!(message.contains("packslip is not on PATH"), "{message}");
    assert!(message.contains("mise run ver"), "{message}");
}

/// A stand-in for packslip: it records its argv, its environment, and a copy
/// of the key file, then writes the bundle into `--out`.
#[cfg(unix)]
const STUB: &str = indoc! {r#"
    #!/bin/sh
    record="$(dirname "$0")/record"
    mkdir -p "$record"
    printf '%s\n' "$@" > "$record/args"
    env > "$record/env"
    prev=""
    for arg in "$@"; do
      if [ "$prev" = --key ]; then cp "$arg" "$record/key"; fi
      if [ "$prev" = --out ]; then out="$arg"; fi
      prev="$arg"
    done
    printf '{}' > "$out/packslip.sigstore.json"
"#};

#[cfg(unix)]
fn stub(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(dir).expect("bin");
    let path = dir.join("packslip");
    fs::write(&path, STUB).expect("stub");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

#[cfg(unix)]
#[test]
fn a_stub_packslip_signs_the_built_tarballs_and_the_key_is_gone() {
    let root = TempDir::new().expect("tmp");
    let assets = root.path().join("assets");
    let temp = root.path().join("temp");
    fs::create_dir_all(&assets).expect("assets");
    fs::create_dir_all(&temp).expect("temp");
    fs::write(assets.join("b.tar.gz"), "b").expect("b");
    fs::write(assets.join("a.tar.gz"), "a").expect("a");
    fs::write(assets.join("notes.txt"), "not a tarball").expect("notes");
    let bin = root.path().join("bin");
    let packslip = stub(&bin);
    assert_eq!(find_program(bin.as_os_str()).expect("found"), packslip);

    let signed = run(&request(&assets, &[]), &context(&packslip, &temp)).expect("sign");

    let names: Vec<&str> = signed.artifacts.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["a.tar.gz", "b.tar.gz"]);
    assert_eq!(signed.artifacts[0].sha256, SHA_A);
    assert_eq!(signed.artifacts[1].sha256, SHA_B);
    assert!(signed.artifacts.iter().all(|a| a.source == Source::Built));
    assert!(assets.join("packslip.sigstore.json").is_file());

    let record = bin.join("record");
    let args = fs::read_to_string(record.join("args")).expect("args");
    let lines: Vec<&str> = args.lines().collect();
    let key = lines
        .iter()
        .position(|line| *line == "--key")
        .and_then(|at| lines.get(at + 1))
        .expect("--key");
    assert!(lines.contains(&"--no-log"), "{args}");
    assert!(
        lines.contains(
            &format!("a.tar.gz=https://api.github.com/repos/acme/app/attestations/sha256:{SHA_A}")
                .as_str()
        ),
        "{args}"
    );
    assert_eq!(
        fs::read_to_string(record.join("key")).expect("key copy"),
        "SECRET KEY TEXT\n"
    );
    assert!(!Path::new(key).exists(), "{key} outlived the run");
    assert_eq!(fs::read_dir(&temp).expect("temp").count(), 0);
    let env = fs::read_to_string(record.join("env")).expect("env");
    assert!(
        !env.contains(KEY_TEXT),
        "packslip saw the key text in its environment"
    );
}

#[test]
fn a_draft_tarball_without_a_token_fails_before_any_download() {
    let root = TempDir::new().expect("tmp");
    let uploaded = ["app_1.2.0_linux_x64.tar.gz".to_owned()];
    let error = run(
        &request(root.path(), &uploaded),
        &context(Path::new("/bin/packslip"), root.path()),
    )
    .expect_err("no token");
    let message = format!("{error:#}");
    assert!(message.contains("GITHUB_TOKEN"), "{message}");
    assert_eq!(fs::read_dir(root.path()).expect("dir").count(), 0);
}

#[test]
fn nothing_to_sign_fails_before_packslip_runs() {
    let root = TempDir::new().expect("tmp");
    let error = run(
        &request(root.path(), &[]),
        &context(Path::new("/bin/packslip"), root.path()),
    )
    .expect_err("nothing");
    assert!(
        format!("{error:#}").contains("no tarball to sign"),
        "{error:#}"
    );
}
