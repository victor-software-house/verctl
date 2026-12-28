use std::fs::{self, File};

use flate2::{Compression, write::GzEncoder};
use indoc::indoc;
use insta::assert_snapshot;
use serde_json::json;
use tar::{Builder, Header};
use tokio::task::spawn_blocking;
use verctl_core::publisher_spec::{NpmAccess, NpmAuth, NpmPacker, NpmProvenance};
use verctl_registry::{
    Check,
    npm::{GITHUB_TRUST_PUBLISH, inspect_packed_tarball},
};
use verctl_test_support::Suite;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path},
};

use super::*;
use crate::bootstrap;

fn sample_pkg(registry: &str, name: &str) -> NpmPackage {
    NpmPackage {
        upload: Upload::builder()
            .name(name)
            .version("0.1.0")
            .manifest(PathBuf::from("package.json"))
            .argv(Vec::new())
            .check(Check::Npm {
                registry: registry.to_owned(),
                name: name.to_owned(),
            })
            .workspace_deps(Vec::new())
            .build(),
        config_path: PathBuf::from("package.json"),
        label: "bun".to_owned(),
        npm: NpmUpload {
            packer: NpmPacker::Bun,
            registry: registry.to_owned(),
            access: NpmAccess::Public,
            auth: NpmAuth::Auto,
            provenance: NpmProvenance::Auto,
            dist_tag: "latest".to_owned(),
        },
    }
}

#[test]
fn discover_npm_packages_skips_github_packages_and_validates_names() {
    let suite = Suite::new("setup-npm-discover");
    let root = suite.scenario("mixed");
    root.file(
        "public/package.json",
        r#"{"name": "@acme/public", "version": "0.1.0"}"#,
    );
    root.file(
        "private/package.json",
        indoc! {r#"
            {
              "name": "@acme/private",
              "version": "0.1.0",
              "publishConfig": {
                "registry": "https://npm.pkg.github.com"
              }
            }
        "#},
    );
    let config = Config::parse(indoc! {"
        packages:
          - name: pub
            path: public/package.json
          - name: priv
            path: private/package.json
    "})
    .unwrap();
    let found = discover_npm_packages(&config, root.path()).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].upload.name, "@acme/public");

    validate_selected_names(&[], &found, &["@acme/public".to_owned()]).unwrap();
    let err = validate_selected_names(&[], &found, &["@acme/missing".to_owned()]).unwrap_err();
    assert_snapshot!(
        format!("{err:#}"),
        @"no package named @acme/missing goes to crates.io or npm from this repository; its packages are @acme/public"
    );
}

#[tokio::test]
async fn trust_npm_with_handles_dry_run_existing_creation_and_failure() {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fexisting/trust"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "type": "github",
            "claims": {
                "repository": "acme/repo",
                "workflow_ref": { "file": "release.yml" }
            },
            "permissions": [GITHUB_TRUST_PUBLISH]
        }])))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fnew/trust"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/package/@acme%2fnew/trust"))
        .and(header("npm-command", "trust"))
        .respond_with(ResponseTemplate::new(201))
        .mount(&server)
        .await;

    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2frefused/trust"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "error": "bypass_2fa token not allowed"
        })))
        .mount(&server)
        .await;

    let p1 = sample_pkg(&uri, "@acme/existing");
    let p2 = sample_pkg(&uri, "@acme/new");
    let p3 = sample_pkg(&uri, "@acme/refused");
    let repo = Repo {
        owner: "acme".to_owned(),
        name: "repo".to_owned(),
    };

    let dry = trust_npm_with(
        &[&p1, &p2],
        &repo,
        "release.yml",
        Writes::DryRun,
        Some("tok"),
        Duration::ZERO,
        |_, _| Ok(()),
    )
    .expect("dry run");
    assert_eq!(
        dry,
        vec![
            Row::of("@acme/existing", State::WouldAdd),
            Row::of("@acme/new", State::WouldAdd),
        ]
    );

    let applied = spawn_blocking(move || {
        trust_npm_with(
            &[&p1, &p2, &p3],
            &repo,
            "release.yml",
            Writes::Apply,
            Some("tok"),
            Duration::ZERO,
            |_, _| Ok(()),
        )
    })
    .await
    .expect("join")
    .expect("apply");
    assert_eq!(applied[0], Row::of("@acme/existing", State::AlreadySet));
    assert_eq!(applied[1], Row::of("@acme/new", State::Added));
    assert_snapshot!(
        applied[2].failure().expect("refused row failure"),
        @"@acme/refused: npm trust list for @acme/refused failed: 403 Forbidden: bypass_2fa token not allowed"
    );
}

fn synthetic_packed(name: &str, version: &str) -> PackedNpmPackage {
    let suite = Suite::new("setup-npm-bootstrap-tar");
    let dir = suite.scenario("tar");
    let tar_path = dir.path().join("pkg.tgz");
    let file = File::create(&tar_path).expect("create tar");
    let enc = GzEncoder::new(file, Compression::default());
    let mut builder = Builder::new(enc);
    let body = serde_json::to_vec(&json!({ "name": name, "version": version })).expect("json");
    let mut header = Header::new_gnu();
    header.set_size(u64::try_from(body.len()).expect("tarball manifest size fits u64"));
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, "package/package.json", body.as_slice())
        .expect("append");
    builder.into_inner().expect("gz").finish().expect("finish");
    inspect_packed_tarball(
        &tar_path,
        name,
        version,
        "public",
        "https://registry.npmjs.org",
        "latest",
    )
    .expect("inspect synthetic tarball")
}

async fn mount_bootstrap_mocks(server: &MockServer, uri: &str) {
    Mock::given(method("GET"))
        .and(path("/@acme%2ffresh"))
        .respond_with(ResponseTemplate::new(404))
        .up_to_n_times(1)
        .mount(server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/@acme%2ffresh"))
        .respond_with(ResponseTemplate::new(201))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/@acme%2ffresh"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "0.1.0": { "dist": { "tarball": format!("{uri}/t/fresh.tgz") } } }
        })))
        .mount(server)
        .await;
    Mock::given(method("HEAD"))
        .and(path("/t/fresh.tgz"))
        .respond_with(ResponseTemplate::new(200))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2ffresh/trust"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/package/@acme%2ffresh/trust"))
        .respond_with(ResponseTemplate::new(201))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/@acme%2fready"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "0.1.0": { "dist": { "tarball": format!("{uri}/t/ready.tgz") } } }
        })))
        .mount(server)
        .await;
    Mock::given(method("HEAD"))
        .and(path("/t/ready.tgz"))
        .respond_with(ResponseTemplate::new(200))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fready/trust"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([{
            "type": "github",
            "claims": { "repository": "acme/repo", "workflow_ref": { "file": "release.yml" } },
            "permissions": [GITHUB_TRUST_PUBLISH]
        }])))
        .mount(server)
        .await;
}

#[tokio::test]
async fn bootstrap_packed_npm_handles_dry_run_fresh_upload_conflict_and_already() {
    let server = MockServer::start().await;
    let uri = server.uri();
    mount_bootstrap_mocks(&server, &uri).await;

    let p1 = sample_pkg(&uri, "@acme/fresh");
    let p2 = sample_pkg(&uri, "@acme/ready");
    let repo = Repo {
        owner: "acme".to_owned(),
        name: "repo".to_owned(),
    };
    let packed1 = synthetic_packed("@acme/fresh", "0.1.0");
    let packed2 = synthetic_packed("@acme/ready", "0.1.0");

    let (dry_pub, dry_trust) = bootstrap_packed_npm()
        .packed_all(&[(&p1, packed1.clone()), (&p2, packed2.clone())])
        .repository(&repo)
        .workflow("release.yml")
        .mode(Writes::DryRun)
        .explicit_token("tok")
        .listing_delays(&[Duration::ZERO])
        .spacing(Duration::ZERO)
        .open_browser(|_, _| Ok(()))
        .call()
        .expect("dry bootstrap");
    assert_eq!(dry_pub[0].note.as_deref(), Some("would bootstrap"));
    assert_eq!(dry_trust[1], Row::of("@acme/ready", State::WouldAdd));

    let (pub_rows, trust_rows) = spawn_blocking(move || {
        bootstrap_packed_npm()
            .packed_all(&[(&p1, packed1), (&p2, packed2)])
            .repository(&repo)
            .workflow("release.yml")
            .mode(Writes::Apply)
            .explicit_token("tok")
            .listing_delays(&[Duration::ZERO])
            .spacing(Duration::ZERO)
            .open_browser(|_, _| Ok(()))
            .call()
    })
    .await
    .expect("join")
    .expect("apply bootstrap");

    assert_eq!(pub_rows[0].note, None);
    assert_eq!(pub_rows[1].note.as_deref(), Some("already"));
    assert_eq!(trust_rows[0], Row::of("@acme/fresh", State::Added));
    assert_eq!(trust_rows[1], Row::of("@acme/ready", State::AlreadySet));
}

#[tokio::test]
async fn bootstrap_and_trust_cover_empty_conflict_and_web_login_paths() {
    let server = MockServer::start().await;
    let uri = server.uri();

    Mock::given(method("POST"))
        .and(path("/-/v1/login"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "loginUrl": format!("{uri}/login"),
            "doneUrl": format!("{uri}/done"),
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/done"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "token": "web_tok" })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/@acme%2fdup"))
        .respond_with(ResponseTemplate::new(404))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/@acme%2fdup"))
        .respond_with(ResponseTemplate::new(409))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/@acme%2fdup"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "0.1.0": { "dist": { "tarball": format!("{uri}/t/dup.tgz") } } }
        })))
        .mount(&server)
        .await;
    Mock::given(method("HEAD"))
        .and(path("/t/dup.tgz"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/-/package/@acme%2fdup/trust"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/-/package/@acme%2fdup/trust"))
        .respond_with(ResponseTemplate::new(201))
        .mount(&server)
        .await;

    let repo = Repo {
        owner: "acme".to_owned(),
        name: "repo".to_owned(),
    };
    assert_eq!(
        trust_npm_with(
            &[],
            &repo,
            "release.yml",
            Writes::Apply,
            None,
            Duration::ZERO,
            |_, _| Ok(())
        )
        .unwrap(),
        Vec::new()
    );
    let (ep, et) = bootstrap_packed_npm()
        .packed_all(&[])
        .repository(&repo)
        .workflow("release.yml")
        .mode(Writes::Apply)
        .listing_delays(&[])
        .spacing(Duration::ZERO)
        .open_browser(|_, _| Ok(()))
        .call()
        .unwrap();
    assert_eq!(ep, Vec::new());
    assert_eq!(et, Vec::new());

    let p = sample_pkg(&uri, "@acme/dup");
    let packed = synthetic_packed("@acme/dup", "0.1.0");
    let (pub_rows, trust_rows) = spawn_blocking(move || {
        bootstrap_packed_npm()
            .packed_all(&[(&p, packed)])
            .repository(&repo)
            .workflow("release.yml")
            .mode(Writes::Apply)
            .listing_delays(&[Duration::ZERO])
            .spacing(Duration::ZERO)
            .open_browser(|_, _| Ok(()))
            .call()
    })
    .await
    .expect("join")
    .expect("409 conflict bootstrap via web login");
    assert_eq!(pub_rows[0].note.as_deref(), Some("already"));
    assert_eq!(trust_rows[0], Row::of("@acme/dup", State::Added));
}

#[test]
fn trust_run_at_handles_npm_only_repo_dry_run_without_crates_io_token() {
    use verctl_registry::CratesIo;
    use verctl_test_support::GitScenario;

    use crate::setup::trust::{self, Request as TrustRequest};

    let suite = Suite::new("setup-npm-trust-run-at");
    let built = GitScenario::new(suite.scenario("npm-only"))
        .step("base", "init", |repo| {
            repo.file(
                ".config/ver.toml",
                indoc! {r#"
                    [[packages]]
                    name = "web"
                    path = "package.json"
                "#},
            );
            repo.file(
                "package.json",
                r#"{"name": "@acme/web", "version": "0.1.0"}"#,
            );
        })
        .build();
    built
        .repo()
        .git(&["remote", "add", "origin", "https://github.com/acme/web.git"]);
    for branch in verctl_git::comparison_branches() {
        built.repo().git(&[
            "update-ref",
            &format!("refs/remotes/origin/{branch}"),
            "HEAD",
        ]);
    }
    built
        .repo()
        .git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    built.repo().git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);

    let root = built.path();
    let cfg_path = root.join(".config/ver.toml");
    let config = Config::load(&cfg_path).expect("config");
    let req = TrustRequest::new(&[], Writes::DryRun, CratesIo::PUBLIC);
    let rows = trust::run_at(&config, &cfg_path, root, &req)
        .expect("npm-only dry-run needs no VERCTL_OWNER_TOKEN");
    assert_eq!(rows, vec![Row::of("@acme/web", State::WouldAdd)]);

    let bad_names = vec!["@acme/nope".to_owned()];
    let bad_req = TrustRequest::new(&bad_names, Writes::DryRun, CratesIo::PUBLIC);
    let err = trust::run_at(&config, &cfg_path, root, &bad_req).expect_err("unknown package");
    assert_snapshot!(
        format!("{err:#}"),
        @"no package named @acme/nope goes to crates.io or npm from this repository; its packages are @acme/web"
    );
}

#[test]
fn run_npm_before_hook_skips_dry_run_and_executes_on_apply() {
    let suite = Suite::new("setup-npm-before-hook");
    let root = suite.scenario("hook");
    let marker = root.path().join("packages.json");
    let cfg_path = root.file(
        ".config/ver.toml",
        format!(
            indoc! {r#"
                [publish]
                before = ["sh", "-c", 'printf "%s" "$VERCTL_PUBLISH_PACKAGES" > {}']

                [[packages]]
                name = "@acme/web"
                path = "package.json"
            "#},
            marker.display()
        ),
    );
    let config = Config::load(&cfg_path).expect("config");
    let mut pkg = sample_pkg("https://registry.npmjs.org", "@acme/web");
    pkg.upload.manifest = root.path().join("package.json");
    let selected = [&pkg];

    bootstrap::run_npm_before_hook(&config, root.path(), &selected, Writes::DryRun)
        .expect("dry-run skips hook");
    assert!(!marker.exists(), "dry-run must not execute publish.before");

    bootstrap::run_npm_before_hook(&config, root.path(), &selected, Writes::Apply)
        .expect("apply runs hook");
    let raw = fs::read_to_string(&marker).expect("read marker");
    let parsed: serde_json::Value = serde_json::from_str(&raw).expect("parse payload");
    assert_eq!(
        parsed,
        json!([{
            "name": "@acme/web",
            "version": "0.1.0",
            "path": "package.json",
            "publisher": "bun",
        }])
    );
}

#[test]
fn bootstrap_npm_handles_empty_slice_and_surfaces_pack_errors() {
    let repo = Repo {
        owner: "acme".to_owned(),
        name: "repo".to_owned(),
    };
    let (pub_rows, trust_rows) =
        bootstrap_npm(&[], &repo, "release.yml", Writes::DryRun, None).expect("empty bootstrap");
    assert_eq!(pub_rows, Vec::new());
    assert_eq!(trust_rows, Vec::new());

    let suite = Suite::new("setup-npm-bootstrap-pack-err");
    let dir = suite.scenario("missing");
    let mut pkg = sample_pkg("https://registry.npmjs.org", "@acme/web");
    pkg.upload.manifest = dir.path().join("missing/package.json");
    let err = bootstrap_npm(&[&pkg], &repo, "release.yml", Writes::DryRun, None)
        .expect_err("missing manifest must fail packing");
    assert!(
        format!("{err:#}").contains("@acme/web@0.1.0"),
        "expected package coordinate in error, got: {err:#}"
    );
}
