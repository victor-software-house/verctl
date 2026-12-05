use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use indoc::indoc;
use serde_json::json;
use tempfile::TempDir;
use tokio::runtime::Builder;
use verctl_core::config::{ArtifactTable, Attest};
use verctl_github::Repo;
use verctl_test_support::{Root, SnapshotScope, Suite};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::{
    Artifact, Context, Declared, OidcRequest, Request, Source, create_argv, ensure_recorded,
    find_program, release_toml_text, run, signer_identity, verify_argv, write_key,
};

/// The SHA-256 of the one-byte files `a` and `b`.
const SHA_A: &str = "ca978112ca1bbdcafac231b39a23dc4da786eff8147c4e72b9807785afee48bb";
const SHA_B: &str = "3e23e8160039594a33894f6564e1b1348bbd7a0088d42c4acb73eeaed59c009d";

const KEY_TEXT: &str = "SECRET KEY TEXT";

const PUBKEY: &str = "PUBLIC KEY LINE";

/// The workflow that signs, as the OIDC token's claim names it.
const WORKFLOW_REF: &str = "acme/app/.github/workflows/release.yml@refs/tags/v1.2.0";

/// The certificate identity of [`WORKFLOW_REF`].
const IDENTITY: &str = "https://github.com/acme/app/.github/workflows/release.yml@refs/tags/v1.2.0";

/// The bearer token the runner gives the job for its OIDC token request.
const REQUEST_TOKEN: &str = "REQUEST BEARER";

/// A JWT whose payload carries `claims`, with a signature nobody checks.
fn jwt(claims: &serde_json::Value) -> String {
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    format!("e30.{payload}.c2ln")
}

/// A mock of the runner's OIDC token endpoint, which answers
/// `audience=sigstore` with a token for [`WORKFLOW_REF`].
///
/// wiremock serves from a thread of its own, so the server outlives the
/// runtime that started it and the blocking `run` can call it.
fn token_endpoint() -> &'static MockServer {
    static SERVER: OnceLock<MockServer> = OnceLock::new();
    SERVER.get_or_init(|| {
        Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
            .block_on(async {
                let server = MockServer::start().await;
                Mock::given(method("GET"))
                    .and(path("/oidc"))
                    .and(query_param("api-version", "2.0"))
                    .and(query_param("audience", "sigstore"))
                    .and(header("authorization", format!("Bearer {REQUEST_TOKEN}")))
                    .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                        "value": jwt(&json!({ "job_workflow_ref": WORKFLOW_REF })),
                    })))
                    .mount(&server)
                    .await;
                server
            })
    })
}

/// A server whose token endpoint answers every request with `status` and
/// `body`, and the request that reaches it.
fn answering(status: u16, body: serde_json::Value) -> (MockServer, OidcRequest) {
    let server = Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(async {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .respond_with(ResponseTemplate::new(status).set_body_json(body))
                .mount(&server)
                .await;
            server
        });
    let request = OidcRequest {
        url: format!("{}/oidc", server.uri()),
        token: REQUEST_TOKEN.to_owned(),
    };
    (server, request)
}

/// The request a keyless run makes against [`token_endpoint`].
fn oidc() -> OidcRequest {
    OidcRequest {
        url: format!("{}/oidc?api-version=2.0", token_endpoint().uri()),
        token: REQUEST_TOKEN.to_owned(),
    }
}

fn context(packslip: &Path, temp: &Path, key: Option<&str>) -> Context {
    Context {
        key: key.map(str::to_owned),
        pubkey: key.map(|_| PUBKEY.to_owned()),
        packslip: packslip.to_owned(),
        temp: temp.to_owned(),
        repo: Repo {
            owner: "acme".to_owned(),
            name: "app".to_owned(),
        },
        server: "https://github.com".to_owned(),
        api: "https://api.github.com".to_owned(),
        token: None,
        oidc: key.is_none().then(oidc),
    }
}

/// A table as the load parses it from the target's YAML.
fn table(value: serde_json::Value) -> ArtifactTable {
    serde_json::from_value(value).expect("table")
}

fn declared(name: &str) -> Declared {
    Declared {
        id: name.trim_end_matches(".tar.gz").to_owned(),
        name: name.to_owned(),
        table: ArtifactTable::default(),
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
    entries: Option<serde_json::Value>,
) -> Artifact {
    Artifact {
        name: name.to_owned(),
        sha256: sha256.to_owned(),
        source,
        path: PathBuf::from("/assets").join(name),
        table: entries.map_or_else(ArtifactTable::default, table),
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
    let suite = Suite::new("packslip-release-toml");
    let root = suite.scenario("manifest");
    let manifest = root.file(
        "packslip.toml",
        indoc! {r#"
            bin = ["app"]

            [[resource]]
            kind = "skill"
            name = "app"
            repo = "skills/app"
        "#},
    );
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
    let suite = Suite::new("packslip-key-file");
    let parent = suite.scenario("parent");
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
fn a_keyless_verify_requires_the_job_issuer_and_the_signing_workflow() {
    let context = context(Path::new("/bin/packslip"), Path::new("/tmp"), None);
    assert_eq!(
        verify_argv(
            &context,
            Path::new("/assets/packslip.sigstore.json"),
            Some(IDENTITY)
        )
        .expect("argv"),
        [
            "/bin/packslip",
            "verify",
            "--json",
            "--issuer",
            "https://token.actions.githubusercontent.com",
            "--identity",
            IDENTITY,
            "/assets/packslip.sigstore.json",
        ]
    );
}

#[test]
fn a_key_verify_requires_the_public_key_and_accepts_no_log_entry() {
    let context = context(
        Path::new("/bin/packslip"),
        Path::new("/tmp"),
        Some(KEY_TEXT),
    );
    assert_eq!(
        verify_argv(&context, Path::new("/assets/packslip.sigstore.json"), None).expect("argv"),
        [
            "/bin/packslip",
            "verify",
            "--json",
            "--pubkey",
            PUBKEY,
            "--allow-unlogged",
            "/assets/packslip.sigstore.json",
        ]
    );
}

#[test]
fn the_signing_identity_is_the_job_workflow_ref_of_the_oidc_token() {
    assert_eq!(
        signer_identity(&oidc(), "https://github.com").expect("identity"),
        IDENTITY
    );
}

#[test]
fn an_oidc_token_without_the_claim_fails_and_is_never_shown() {
    let cases = [
        ("not_a_jwt", 200, json!({ "value": "TOKEN-WITHOUT-DOTS" })),
        ("bad_base64", 200, json!({ "value": "e30.!!SECRET!!.c2ln" })),
        (
            "no_claim",
            200,
            json!({ "value": jwt(&json!({ "sub": "SECRET-SUBJECT" })) }),
        ),
        ("no_value", 200, json!({ "token": "x" })),
        ("http_403", 403, json!({ "message": "SECRET-BODY" })),
    ];
    let mut lines = Vec::new();
    let mut scope = SnapshotScope::new().omit_expression();
    for (label, status, body) in cases {
        let (server, request) = answering(status, body);
        scope = scope.literal(&server.uri(), "<server>");
        let error = signer_identity(&request, "https://github.com").expect_err("no claim");
        lines.push(format!("{label}: {error:#}"));
    }
    scope.bind(|| {
        insta::assert_snapshot!(lines.join("\n"), @"
        not_a_jwt: the OIDC token of ACTIONS_ID_TOKEN_REQUEST_URL is not a JWT
        bad_base64: the OIDC token of ACTIONS_ID_TOKEN_REQUEST_URL is not base64url
        no_claim: the OIDC token of ACTIONS_ID_TOKEN_REQUEST_URL has no job_workflow_ref claim
        no_value: the answer of ACTIONS_ID_TOKEN_REQUEST_URL has no OIDC token
        http_403: request the OIDC token from ACTIONS_ID_TOKEN_REQUEST_URL: HTTP status client error (403 Forbidden)
        ");
    });
}

fn macos_requiring_os_min() -> Declared {
    Declared {
        id: "darwin-arm64".to_owned(),
        name: "app_1.2.0_macos_arm64.tar.gz".to_owned(),
        table: table(json!({ "requires": { "os_min": "11.0" } })),
    }
}

#[test]
fn a_statement_that_records_each_requires_key_passes() {
    let report = json!({
        "artifacts": [
            { "name": "app_1.2.0_linux_x64.tar.gz" },
            {
                "name": "app_1.2.0_macos_arm64.tar.gz",
                "requires": { "os_min": "11.0", "libs": [] }
            },
        ]
    })
    .to_string();
    ensure_recorded(
        &[
            declared("app_1.2.0_linux_x64.tar.gz"),
            macos_requiring_os_min(),
        ],
        &report,
    )
    .expect("recorded");
}

#[test]
fn a_dropped_requires_key_fails_naming_the_target_and_the_key() {
    let report = json!({
        "artifacts": [{ "name": "app_1.2.0_macos_arm64.tar.gz", "requires": { "libs": [] } }]
    })
    .to_string();
    let error = ensure_recorded(&[macos_requiring_os_min()], &report).expect_err("dropped");
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"target darwin-arm64: the signed statement records no requires.os_min for app_1.2.0_macos_arm64.tar.gz, so packslip dropped the key it sets in assets.darwin-arm64.packslip: check its spelling"
    );
}

#[test]
fn a_target_the_statement_lacks_fails_by_name() {
    let report = json!({ "artifacts": [] }).to_string();
    let error = ensure_recorded(&[macos_requiring_os_min()], &report).expect_err("absent");
    insta::assert_snapshot!(format!("{error:#}"), @"the signed statement lists no app_1.2.0_macos_arm64.tar.gz, of target darwin-arm64");
}

#[cfg(unix)]
#[test]
fn a_run_fails_after_signing_when_the_statement_drops_a_requires_key() {
    let suite = Suite::new("packslip-dropped-requires");
    let (root, assets, temp, packslip) = stubbed(&suite);
    let mut tarball = declared("a.tar.gz");
    tarball.table = table(json!({ "requires": { "os_min": "11.0" } }));
    let tarballs = [tarball, declared("b.tar.gz")];

    let error = run(
        &request(&assets, &tarballs),
        &context(&packslip, &temp, None),
    )
    .expect_err("dropped key");

    insta::assert_snapshot!(format!("{error:#}"), @"target a: the signed statement records no requires.os_min for a.tar.gz, so packslip dropped the key it sets in assets.a.packslip: check its spelling");
    assert!(assets.join("packslip.sigstore.json").is_file());

    root.file("bin/report.json", report(&json!({ "os_min": "11.0" })));
    run(
        &request(&assets, &tarballs),
        &context(&packslip, &temp, None),
    )
    .expect("recorded");
}

#[test]
fn a_manifest_that_sets_an_artifact_is_refused() {
    let suite = Suite::new("packslip-manifest-artifact");
    let root = suite.scenario("manifest");
    let manifest = root.file(
        "packslip.toml",
        indoc! {r#"
            bin = ["app"]

            [[artifact]]
            path = "dist/app.tar.gz"
        "#},
    );
    let mut request = request(Path::new("/assets"), &[]);
    request.manifest = Some(&manifest);
    let error = release_toml_text(&request, &two_artifacts()).expect_err("artifact");
    let _guard = SnapshotScope::new()
        .path(&manifest, "<manifest>")
        .bind_to_scope();
    insta::assert_snapshot!(format!("{error:#}"), @"packslip.manifest: <manifest> sets `artifact`, whose paths change every version: set a target's table under `assets.<id>.packslip` instead");
}

#[test]
fn a_path_without_packslip_names_the_ver_task() {
    let suite = Suite::new("packslip-missing-program");
    let empty = suite.scenario("empty");
    let error = find_program(empty.path().as_os_str()).expect_err("no packslip");
    insta::assert_snapshot!(format!("{error:#}"), @"packslip is not on PATH: run `release packslip` through `mise run ver`, whose task installs it, or install packslip");
}

/// A stand-in for packslip. `verify` records its argv and prints the
/// `report.json` beside it. Any other verb records its argv, its environment,
/// and copies of the key file and the release.toml, then writes the bundle
/// into `--out`.
#[cfg(unix)]
const STUB: &str = indoc! {r#"
    #!/bin/sh
    record="$(dirname "$0")/record"
    mkdir -p "$record"
    if [ "$1" = verify ]; then
      printf '%s\n' "$@" > "$record/verify-args"
      cat "$(dirname "$0")/report.json"
      exit 0
    fi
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
fn stub(root: &Root<'_>) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = root.file("bin/packslip", STUB);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

/// The report the stub prints for the tarballs `a` and `b`, which record
/// `requires` as given.
#[cfg(unix)]
fn report(requires: &serde_json::Value) -> String {
    json!({
        "artifacts": [
            { "name": "a.tar.gz", "requires": requires },
            { "name": "b.tar.gz" },
        ]
    })
    .to_string()
}

/// The directories a stub run needs: the built tarballs `a` and `b`, the
/// stub, and an empty temporary directory. The stub's report records nothing.
#[cfg(unix)]
fn stubbed(suite: &Suite) -> (Root<'_>, PathBuf, PathBuf, PathBuf) {
    let root = suite.scenario("stubbed");
    let assets = root.dir("assets");
    let temp = root.dir("temp");
    root.file("assets/b.tar.gz", "b");
    root.file("assets/a.tar.gz", "a");
    root.file("assets/notes.txt", "not a tarball");
    let packslip = stub(&root);
    root.file("bin/report.json", report(&json!({})));
    (root, assets, temp, packslip)
}

#[cfg(unix)]
fn redact_arg<'a>(lines: &mut [&'a str], flag: &str, placeholder: &'a str) -> String {
    let pos = lines.iter().position(|line| *line == flag).expect(flag);
    let original = lines[pos + 1].to_owned();
    lines[pos + 1] = placeholder;
    original
}

#[cfg(unix)]
#[test]
fn a_stub_packslip_signs_with_the_key_and_the_key_is_gone() {
    let suite = Suite::new("packslip-stub-key");
    let (root, assets, temp, packslip) = stubbed(&suite);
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
    let mut lines: Vec<&str> = args.lines().collect();
    let _ = redact_arg(&mut lines, "--manifest", "<manifest>");
    let key_path = redact_arg(&mut lines, "--key", "<key>");
    let assets_text = assets.display().to_string();
    let prov_a =
        format!("a.tar.gz=https://api.github.com/repos/acme/app/attestations/sha256:{SHA_A}");
    let prov_b =
        format!("b.tar.gz=https://api.github.com/repos/acme/app/attestations/sha256:{SHA_B}");
    assert_eq!(
        lines,
        [
            "create",
            "--manifest",
            "<manifest>",
            "--key",
            "<key>",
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
            assets_text.as_str(),
            "--provenance",
            prov_a.as_str(),
            "--provenance",
            prov_b.as_str(),
        ]
    );
    assert_eq!(
        fs::read_to_string(record.join("key")).expect("key copy"),
        "SECRET KEY TEXT\n"
    );
    let release_toml = fs::read_to_string(record.join("release.toml")).expect("release.toml");
    assert_eq!(
        release_toml.replace(&assets_text, "<assets>"),
        indoc! {r#"
            bin = ["app"]

            [[artifact]]
            path = "<assets>/a.tar.gz"

            [[artifact]]
            path = "<assets>/b.tar.gz"
        "#}
    );
    assert!(
        !Path::new(&key_path).exists(),
        "{key_path} outlived the run"
    );
    let verify = fs::read_to_string(record.join("verify-args")).expect("verify args");
    let verify: Vec<&str> = verify.lines().collect();
    let bundle = assets.join("packslip.sigstore.json").display().to_string();
    assert_eq!(
        verify,
        [
            "verify",
            "--json",
            "--pubkey",
            PUBKEY,
            "--allow-unlogged",
            bundle.as_str(),
        ]
    );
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
    let suite = Suite::new("packslip-stub-keyless");
    let (root, assets, temp, packslip) = stubbed(&suite);
    let tarballs = [declared("a.tar.gz"), declared("b.tar.gz")];

    run(
        &request(&assets, &tarballs),
        &context(&packslip, &temp, None),
    )
    .expect("sign");

    let record = root.path().join("bin/record");
    let args = fs::read_to_string(record.join("args")).expect("args");
    let mut lines: Vec<&str> = args.lines().collect();
    let manifest_pos = lines
        .iter()
        .position(|line| *line == "--manifest")
        .expect("--manifest");
    lines[manifest_pos + 1] = "<manifest>";
    let assets_text = assets.display().to_string();
    let prov_a =
        format!("a.tar.gz=https://api.github.com/repos/acme/app/attestations/sha256:{SHA_A}");
    let prov_b =
        format!("b.tar.gz=https://api.github.com/repos/acme/app/attestations/sha256:{SHA_B}");
    assert_eq!(
        lines,
        [
            "create",
            "--manifest",
            "<manifest>",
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
            assets_text.as_str(),
            "--provenance",
            prov_a.as_str(),
            "--provenance",
            prov_b.as_str(),
        ]
    );
    assert!(!record.join("key").exists());
    let verify = fs::read_to_string(record.join("verify-args")).expect("verify args");
    let verify: Vec<&str> = verify.lines().collect();
    let bundle = assets.join("packslip.sigstore.json").display().to_string();
    assert_eq!(
        verify,
        [
            "verify",
            "--json",
            "--issuer",
            "https://token.actions.githubusercontent.com",
            "--identity",
            IDENTITY,
            bundle.as_str(),
        ]
    );
    assert_eq!(fs::read_dir(&temp).expect("temp").count(), 0);
}

#[test]
fn a_tarball_the_directory_lacks_needs_a_token_before_any_download() {
    let suite = Suite::new("packslip-missing-token");
    let root = suite.scenario("empty");
    let tarballs = [declared("app_1.2.0_linux_x64.tar.gz")];
    let error = run(
        &request(root.path(), &tarballs),
        &context(Path::new("/bin/packslip"), root.path(), None),
    )
    .expect_err("no token");
    let _guard = SnapshotScope::new()
        .path(root.path(), "<root>")
        .bind_to_scope();
    insta::assert_snapshot!(format!("{error:#}"), @"app_1.2.0_linux_x64.tar.gz are not in <root>, so the draft v1.2.0 may contain them, and reading it needs GITHUB_TOKEN or GH_TOKEN");
    assert_eq!(fs::read_dir(root.path()).expect("dir").count(), 0);
}

#[cfg(unix)]
#[test]
fn signs_mixed_pkg_zip_and_tar_gz_assets_cleanly() {
    let suite = Suite::new("packslip-mixed-assets");
    let root = suite.scenario("mixed");
    let assets = root.dir("assets");
    let temp = root.dir("temp");
    root.file("assets/App.pkg", "pkg");
    root.file("assets/app_1.2.0_macos_arm64.zip", "zip");
    root.file("assets/app_1.2.0_linux_x64.tar.gz", "tgz");
    let packslip = stub(&root);
    root.file(
        "bin/report.json",
        json!({
            "artifacts": [
                { "name": "App.pkg" },
                { "name": "app_1.2.0_macos_arm64.zip" },
                { "name": "app_1.2.0_linux_x64.tar.gz" },
            ]
        })
        .to_string(),
    );

    let items = [
        Declared {
            id: "macos-pkg".to_owned(),
            name: "App.pkg".to_owned(),
            table: ArtifactTable::default(),
        },
        Declared {
            id: "darwin-arm64".to_owned(),
            name: "app_1.2.0_macos_arm64.zip".to_owned(),
            table: ArtifactTable::default(),
        },
        declared("app_1.2.0_linux_x64.tar.gz"),
    ];
    let signed = run(
        &request(&assets, &items),
        &context(&packslip, &temp, Some(KEY_TEXT)),
    )
    .expect("sign mixed formats");

    let names: Vec<&str> = signed.artifacts.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "App.pkg",
            "app_1.2.0_macos_arm64.zip",
            "app_1.2.0_linux_x64.tar.gz"
        ]
    );
    assert!(assets.join("packslip.sigstore.json").is_file());
    let release_toml =
        fs::read_to_string(root.path().join("bin/record/release.toml")).expect("release.toml");
    assert_eq!(
        release_toml.replace(&assets.display().to_string(), "<assets>"),
        indoc! {r#"
            bin = ["app"]

            [[artifact]]
            path = "<assets>/App.pkg"

            [[artifact]]
            path = "<assets>/app_1.2.0_macos_arm64.zip"

            [[artifact]]
            path = "<assets>/app_1.2.0_linux_x64.tar.gz"
        "#}
    );
}
