use indoc::indoc;

use super::super::Config;
use super::{PACKAGE, load};

#[test]
fn trusted_publishing_only_defaults_true_and_supports_overrides() {
    let default_cfg = load(PACKAGE).unwrap();
    assert!(default_cfg.trusted_publishing_only);
    assert!(default_cfg.trusted_publishing_only_of(&default_cfg.packages[0]));

    let overridden = load(indoc! {"
        trusted_publishing_only: false
        packages:
          - name: inherited
            path: a/Cargo.toml
          - name: strict
            path: b/Cargo.toml
            trusted_publishing_only: true
    "})
    .unwrap();
    assert!(!overridden.trusted_publishing_only);
    assert!(!overridden.trusted_publishing_only_of(&overridden.packages[0]));
    assert!(overridden.trusted_publishing_only_of(&overridden.packages[1]));
}

#[test]
fn steps_and_attach_points_parse_and_resolve() {
    let cfg = load(indoc! {"
        steps:
          version-file:
            task: version:write-file
            writes: [src/version.rs]
          smoke:
            run: [bun, run, smoke]
          announce:
            task: release:announce
            check: [bun, run, announce:sent]
        at:
          version: [version-file]
          verify: [smoke]
          released: [announce]
        packages:
          - name: demo
            path: Cargo.toml
    "})
    .unwrap();
    assert_eq!(
        cfg.steps["version-file"].argv(),
        vec!["mise", "run", "--raw", "version:write-file"]
    );
    assert_eq!(cfg.steps["smoke"].argv(), vec!["bun", "run", "smoke"]);
    assert_eq!(cfg.at.released, vec!["announce"]);
}

#[test]
fn ecosystems_and_publish_step_override_parse() {
    let cfg = load(indoc! {"
        steps:
          demo-publish: { task: release:demo }
          uv-lock: { run: [uv, lock], writes: [uv.lock] }
          pypi-publish: { run: [uv, publish] }
        ecosystems:
          uv-python:
            lockfile: uv-lock
            publish: pypi-publish
        packages:
          - name: demo
            path: Cargo.toml
            publish: demo-publish
          - name: pytool
            path: pyproject.toml
            ecosystem: uv-python
    "})
    .unwrap();
    assert_eq!(cfg.packages[0].publish_step(), Some("demo-publish"));
    assert_eq!(cfg.packages[1].lockfile_step(&cfg), Some("uv-lock"));
    assert_eq!(
        cfg.packages[1].effective_publish_step(&cfg),
        Some("pypi-publish")
    );
}

#[test]
fn explicit_publisher_overrides_ecosystem_publish_step() {
    let cfg = load(indoc! {"
        steps:
          eco-publish: { run: [echo, eco] }
        ecosystems:
          custom:
            publish: eco-publish
        packages:
          - name: demo
            path: Cargo.toml
            ecosystem: custom
            publisher: cargo
    "})
    .unwrap();
    assert_eq!(cfg.packages[0].effective_publish_step(&cfg), None);
}

#[test]
fn release_only_ecosystem_rejects_publish_options() {
    let error = format!(
        "{:#}",
        load(indoc! {"
            steps:
              uv-lock: { run: [uv, lock], writes: [uv.lock] }
            ecosystems:
              lock-only:
                lockfile: uv-lock
            packages:
              - name: demo
                path: VERSION
                ecosystem: lock-only
                publish:
                  verify: false
        "})
        .expect_err("release-only ecosystem must reject publish options")
    );
    assert!(error.contains("publish"), "{error}");
}

#[test]
fn invalid_steps_at_and_ecosystems_are_refused() {
    for (snippet, expected) in [
        (
            indoc! {"
                steps:
                  both:
                    task: a
                    run: [b]
                at:
                  verify: [both]
            "},
            "set either task or run, not both",
        ),
        (
            indoc! {"
                steps:
                  neither: {}
                at:
                  verify: [neither]
            "},
            "must set either task or run",
        ),
        (
            indoc! {"
                steps:
                  unused:
                    run: [true]
            "},
            "nothing references it",
        ),
        (
            indoc! {"
                steps:
                  announce:
                    run: [echo, hi]
                at:
                  released: [announce]
            "},
            "declares no check",
        ),
        (
            indoc! {"
                steps:
                  dirty:
                    run: [true]
                    writes: [out.txt]
                at:
                  verify: [dirty]
            "},
            "verify steps may change nothing",
        ),
        (
            indoc! {"
                at:
                  version: [missing]
            "},
            "not declared under steps",
        ),
        (
            indoc! {"
                steps:
                  ok:
                    run: [true]
                at:
                  verify: [ok, ok]
            "},
            "twice",
        ),
        (
            indoc! {"
                steps:
                  ok:
                    run: [true]
                ecosystems:
                  cargo:
                    publish: ok
            "},
            "built-in ecosystem",
        ),
        (
            indoc! {"
                steps:
                  ok:
                    run: [true]
                ecosystems:
                  unused-eco:
                    publish: ok
            "},
            "no package selects it",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}

#[test]
fn npm_publish_options_cover_restricted_token_and_provenance_modes() {
    use crate::publisher_spec::{NpmAccess, NpmAuth, NpmPacker, NpmProvenance, NpmPublish};

    assert_eq!(NpmPacker::from_name("cargo"), None);
    assert_eq!(NpmAccess::Restricted.as_str(), "restricted");

    let cfg = Config::parse(indoc! {"
        packages:
          - name: web
            path: package.json
            publish:
              access: restricted
              auth: token
              provenance: false
    "})
    .expect("valid restricted token config");
    let opts = NpmPublish::read("web", "bun", cfg.packages[0].publish_options()).expect("read");
    assert_eq!(opts.access, Some(NpmAccess::Restricted));
    assert_eq!(opts.auth, NpmAuth::Token);
    assert_eq!(opts.provenance, NpmProvenance::Never);
    assert_eq!(
        opts.note().as_deref(),
        Some("access restricted, auth token, no provenance")
    );

    let auto_cfg = Config::parse(indoc! {"
        packages:
          - name: web
            path: package.json
            publish:
              auth: auto
              provenance: auto
    "})
    .expect("valid auto config");
    let auto_opts =
        NpmPublish::read("web", "bun", auto_cfg.packages[0].publish_options()).expect("auto");
    assert_eq!(auto_opts.note(), None);
}
