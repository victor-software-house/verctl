use std::fs;
use std::path::{Path, PathBuf};

use indoc::indoc;
use serde_json::json;
use tempfile::TempDir;

use super::{
    Artifact, Context, Declared, Request, Source, create_argv, find_program, release_toml_text,
    run, write_key,
};
use crate::config::Attest;
use crate::github::Repo;

/// The SHA-256 of the one-byte files `a` and `b`.
const SHA_A: &str = "ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb";
const SHA_B: &str = "3e23e8160039594a33894f6564e1b1348bbd7a0088d42c4acb73eeaed59c009d";

const KEY_TEXT: &str = "SECRET KEY TEXT";

fn context(packslip: &Path, temp: &Path, key: Option<&str>) -> Context {
    Context {
        key: key.map(str::to_owned),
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

fn declared(name: &str) -> Declared {
    Declared {
        name: name.to_owned(),
        table: None,
    }
}

fn request<'a>(assets_dir: &'a Path, tarballs: &'a [Declared]) -> Request<'a> {
    Request {
        manifest: None,
        bin: "app",
        tarballs,
        tag: "v1.2.0",
        version: "1.2.0",
        commit: "0123456789abcdef0123456789abcdef01234567",
        attest: Attest::True,
        assets_dir,
    }
}

fn artifact(
    name: &str,
    sha256: &str,
    source: Source,
    table: Option<serde_json::Value>,
) -> Artifact {
    Artifact {
        name: name.to_owned(),
        sha256: sha256.to_owned(),
        source,
        path: PathBuf::from("/assets").join(name),
        table: table.and_then(|table| table.as_object().cloned()),
    }
}

fn two_artifacts() -> [Artifact; 2] {
    [
        artifact("app_1.2.0_linux_x64.tar.gz", SHA_A, Source::Built, None),
        artifact(
            "app_1.2.0_macos_arm64.tar.gz",
            SHA_B,
            Source::Draft,
            Some(json!({ "requires": { "os_min": "11.0" } })),
        ),
    ]
}

fn argv(key: Option<&Path>, attest: Attest) -> Vec<String> {
    let tarballs = [];
    let mut request = request(Path::new("/assets"), &tarballs);
    request.attest = attest;
    create_argv(
        &request,
        &context(Path::new("/bin/packslip"), Path::new("/tmp"), None),
        key,
        Path::new("/work/release.toml"),
        &two_artifacts(),
    )
    .expect("argv")
}

#[test]
fn a_keyless_argv_signs_with_the_job_identity() {
    let provenance_a = format!(
        "app_1.2.0_linux_x64.tar.gz=https://api.github.com/repos/acme/app/attestations/sha256:{SHA_A}"
    );
    let provenance_b = format!(
        "app_1.2.0_macos_arm64.tar.gz=https://api.github.com/repos/acme/app/attestations/sha256:{SHA_B}"
    );
    assert_eq!(
        argv(None, Attest::True),
        [
            "/bin/packslip",
            "create",
            "--manifest",
            "/work/release.toml",
            "--sign",
            "oidc",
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
        ]
    );
}

#[test]
fn a_key_argv_signs_with_the_key_and_no_log_entry() {
    let argv = argv(Some(Path::new("/work/packslip.key")), Attest::Link);
    assert_eq!(
        argv[..8],
        [
            "/bin/packslip",
            "create",
            "--manifest",
            "/work/release.toml",
            "--key",
            "/work/packslip.key",
            "--no-log",
            "--project",
        ]
    );
    assert!(!argv.contains(&"--sign".to_owned()), "{argv:?}");
    assert_eq!(
        argv.iter().filter(|word| *word == "--provenance").count(),
        2
    );
}

#[test]
fn attest_false_links_no_attestation() {
    let argv = argv(None, Attest::False);
    assert!(!argv.contains(&"--provenance".to_owned()), "{argv:?}");
    assert_eq!(argv.last().map(String::as_str), Some("/assets"));
}

#[test]
fn the_release_toml_adds_each_tarball_to_the_manifest() {
    let root = TempDir::new().expect("tmp");
    let manifest = root.path().join("packslip.toml");
    fs::write(
        &manifest,
        indoc! {r#"
            bin = ["app"]

            [[resource]]
            kind = "skill"
            name = "app"
            repo = "skills/app"
        "#},
    )
    .expect("manifest");
    let mut request = request(Path::new("/assets"), &[]);
    request.manifest = Some(&manifest);
    assert_eq!(
        release_toml_text(&request, &two_artifacts()).expect("release.toml"),
        indoc! {r#"
            bin = ["app"]

            [[resource]]
            kind = "skill"
            name = "app"
            repo = "skills/app"

            [[artifact]]
            path = "/assets/app_1.2.0_linux_x64.tar.gz"

            [[artifact]]
            path = "/assets/app_1.2.0_macos_arm64.tar.gz"
            requires = { os_min = "11.0" }
        "#}
    );
}

#[test]
fn without_a_manifest_the_release_toml_lists_the_bin_and_no_resource() {
    assert_eq!(
        release_toml_text(&request(Path::new("/assets"), &[]), &two_artifacts())
            .expect("release.toml"),
        indoc! {r#"
            bin = ["app"]

            [[artifact]]
            path = "/assets/app_1.2.0_linux_x64.tar.gz"

            [[artifact]]
            path = "/assets/app_1.2.0_macos_arm64.tar.gz"
            requires = { os_min = "11.0" }
        "#}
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

/// A stand-in for packslip: it records its argv, its environment, and copies
/// of the key file and the release.toml, then writes the bundle into `--out`.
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
      if [ "$prev" = --manifest ]; then cp "$arg" "$record/release.toml"; fi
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

/// The directories a stub run needs: the built tarballs `a` and `b`, the
/// stub, and an empty temporary directory.
#[cfg(unix)]
fn stubbed() -> (TempDir, PathBuf, PathBuf, PathBuf) {
    let root = TempDir::new().expect("tmp");
    let assets = root.path().join("assets");
    let temp = root.path().join("temp");
    fs::create_dir_all(&assets).expect("assets");
    fs::create_dir_all(&temp).expect("temp");
    fs::write(assets.join("b.tar.gz"), "b").expect("b");
    fs::write(assets.join("a.tar.gz"), "a").expect("a");
    fs::write(assets.join("notes.txt"), "not a tarball").expect("notes");
    let packslip = stub(&root.path().join("bin"));
    (root, assets, temp, packslip)
}

#[cfg(unix)]
#[test]
fn a_stub_packslip_signs_with_the_key_and_the_key_is_gone() {
    let (root, assets, temp, packslip) = stubbed();
    let tarballs = [declared("a.tar.gz"), declared("b.tar.gz")];

    let signed = run(
        &request(&assets, &tarballs),
        &context(&packslip, &temp, Some(KEY_TEXT)),
    )
    .expect("sign");

    let names: Vec<&str> = signed.artifacts.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["a.tar.gz", "b.tar.gz"]);
    assert_eq!(signed.artifacts[0].sha256, SHA_A);
    assert_eq!(signed.artifacts[1].sha256, SHA_B);
    assert!(signed.artifacts.iter().all(|a| a.source == Source::Built));
    assert!(assets.join("packslip.sigstore.json").is_file());

    let record = root.path().join("bin/record");
    let args = fs::read_to_string(record.join("args")).expect("args");
    let lines: Vec<&str> = args.lines().collect();
    let key = lines
        .iter()
        .position(|line| *line == "--key")
        .and_then(|at| lines.get(at + 1))
        .expect("--key");
    assert!(lines.contains(&"--no-log"), "{args}");
    assert!(!lines.contains(&"--sign"), "{args}");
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
    let release_toml = fs::read_to_string(record.join("release.toml")).expect("release.toml");
    assert!(
        release_toml.contains(&format!("path = \"{}/a.tar.gz\"", assets.display())),
        "{release_toml}"
    );
    assert!(!Path::new(key).exists(), "{key} outlived the run");
    assert_eq!(fs::read_dir(&temp).expect("temp").count(), 0);
    let env = fs::read_to_string(record.join("env")).expect("env");
    assert!(
        !env.contains(KEY_TEXT),
        "packslip saw the key text in its environment"
    );
}

#[cfg(unix)]
#[test]
fn a_stub_packslip_signs_keyless_and_leaves_no_key() {
    let (root, assets, temp, packslip) = stubbed();
    let tarballs = [declared("a.tar.gz"), declared("b.tar.gz")];

    run(
        &request(&assets, &tarballs),
        &context(&packslip, &temp, None),
    )
    .expect("sign");

    let record = root.path().join("bin/record");
    let args = fs::read_to_string(record.join("args")).expect("args");
    let lines: Vec<&str> = args.lines().collect();
    let sign = lines
        .iter()
        .position(|line| *line == "--sign")
        .and_then(|at| lines.get(at + 1));
    assert_eq!(sign, Some(&"oidc"), "{args}");
    assert!(!lines.contains(&"--key"), "{args}");
    assert!(!lines.contains(&"--no-log"), "{args}");
    assert!(!record.join("key").exists());
    assert_eq!(fs::read_dir(&temp).expect("temp").count(), 0);
}

#[test]
fn a_tarball_the_directory_lacks_needs_a_token_before_any_download() {
    let root = TempDir::new().expect("tmp");
    let tarballs = [declared("app_1.2.0_linux_x64.tar.gz")];
    let error = run(
        &request(root.path(), &tarballs),
        &context(Path::new("/bin/packslip"), root.path(), None),
    )
    .expect_err("no token");
    let message = format!("{error:#}");
    assert!(message.contains("GITHUB_TOKEN"), "{message}");
    assert!(message.contains("app_1.2.0_linux_x64.tar.gz"), "{message}");
    assert_eq!(fs::read_dir(root.path()).expect("dir").count(), 0);
}
