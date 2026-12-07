use anyhow::Result;
use indoc::{formatdoc, indoc};

use super::super::{Config, ReleaseCheck};
use super::{PACKAGE, load};

#[test]
fn publish_reads_options_or_a_whole_command() {
    let config = load(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publish:
              verify: false
          - name: tool
            path: tool/pyproject.toml
            publish: [uv, publish]
          - name: quiet
            path: quiet/Cargo.toml
            publish: []
    "})
    .unwrap();
    let options = config.packages[0].publish_options().unwrap();
    assert_eq!(options.get("verify"), Some(&serde_json::Value::Bool(false)));
    assert_eq!(config.packages[0].publish_command(), None);
    assert_eq!(
        config.packages[1].publish_command(),
        Some(["uv".to_owned(), "publish".to_owned()].as_slice())
    );
    assert_eq!(config.packages[2].publish_command(), Some([].as_slice()));
}

#[test]
fn publish_of_another_shape_names_all_shapes() {
    let error = load(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publish: 42
    "})
    .unwrap_err();
    assert!(
        format!("{error:#}").contains(
            "a mapping of publisher options, a list that is the whole upload command, or a step name from steps"
        ),
        "{error:#}"
    );
}

/// Each option belongs to the publisher the package resolves to from the
/// file alone, and the load names what to remove.
#[test]
fn options_are_checked_against_the_publisher_at_load() {
    for (yaml, message) in [
        (
            indoc! {"
                packages:
                  - name: web
                    path: package.json
                    publish:
                      verify: false
            "},
            r#"package "web": bun has no publish option "verify"; its options are: access, auth, provenance"#,
        ),
        (
            indoc! {"
                packages:
                  - name: web
                    path: package.json
                    publish:
                      provenance: maybe
            "},
            r#"package "web": publish.provenance is true, false, or "auto""#,
        ),
        (
            indoc! {"
                packages:
                  - name: web
                    path: package.json
                    publish:
                      auth: magic
            "},
            r#"package "web": publish.auth is "auto", "token", or "oidc""#,
        ),
        (
            indoc! {"
                packages:
                  - name: web
                    path: package.json
                    publish:
                      access: internal
            "},
            r#"package "web": publish.access is "public" or "restricted""#,
        ),
        (
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    publish:
                      allow_dirty: true
            "},
            r#"package "demo": cargo has no publish option "allow_dirty"; its options are: verify"#,
        ),
        (
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    publish:
                      verify: no thanks
            "},
            r#"package "demo": publish.verify is true or false"#,
        ),
        (
            indoc! {"
                publishers:
                  cargo:
                    argv: [cargo, publish, --workspace]
                packages:
                  - name: demo
                    path: Cargo.toml
                    publish:
                      verify: false
            "},
            r#"package "demo": publishers.cargo replaces the upload command, which takes no options; remove publish, or the argv"#,
        ),
    ] {
        let error = load(yaml).unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
    }
}

/// Two packages, `core` and `app`, under `top` and with `app` set to
/// `app` (each a line of YAML, or empty).
fn with_owners(top: &str, app: &str) -> Result<Config> {
    load(&formatdoc! {"
        {top}
        packages:
          - name: core
            path: core/Cargo.toml
          - name: app
            path: app/Cargo.toml
            {app}
    "})
}

/// The top-level `owners` applies to every package, and a package's own
/// list replaces it for that package alone. With neither, a package has
/// no owner proof.
#[test]
fn owners_default_to_the_top_level_list() {
    let config = with_owners("owners: [any-victor]", "").unwrap();
    for name in ["core", "app"] {
        let package = config.find(name).unwrap();
        assert_eq!(
            config.owners_of(package),
            Some(["any-victor".to_owned()].as_slice()),
            "{name}"
        );
    }
    let config = with_owners("owners: [any-victor]", "owners: [any-victor, alice]").unwrap();
    assert_eq!(
        config.owners_of(config.find("app").unwrap()),
        Some(["any-victor".to_owned(), "alice".to_owned()].as_slice())
    );
    assert_eq!(
        config.owners_of(config.find("core").unwrap()),
        Some(["any-victor".to_owned()].as_slice())
    );
    let config = with_owners("", "").unwrap();
    assert_eq!(config.owners_of(config.find("app").unwrap()), None);
}

/// An empty list or a login listed twice fails the load and names the
/// field, at the top level and on a package.
#[test]
fn an_empty_or_repeated_owners_list_fails_naming_the_field() {
    for (top, app, expected) in [
        (
            "owners: []",
            "",
            "owners: must list at least one crates.io login",
        ),
        (
            "owners: [any-victor, any-victor]",
            "",
            r#"owners: lists "any-victor" twice"#,
        ),
        (
            "",
            "owners: []",
            "packages[app].owners must list at least one crates.io login",
        ),
        (
            "owners: [any-victor]",
            "owners: [alice, alice]",
            r#"packages[app].owners lists "alice" twice"#,
        ),
    ] {
        let error = format!("{:#}", with_owners(top, app).unwrap_err());
        assert!(error.contains(expected), "{top} {app}: {error}");
    }
}

/// `release_workflow` is `release.yml` when omitted, takes another file
/// name, and refuses a path or a file that is not a workflow, naming the
/// field.
#[test]
fn release_workflow_is_a_workflow_file_name() {
    assert_eq!(load(PACKAGE).unwrap().release_workflow, "release.yml");
    for name in ["self-release.yml", "publish.yaml"] {
        let config = load(&formatdoc! {"
            {PACKAGE}release_workflow: {name}
        "})
        .unwrap();
        assert_eq!(config.release_workflow, name);
    }
    for (name, problem) in [
        (
            ".github/workflows/release.yml",
            "be a file name under .github/workflows/",
        ),
        (
            "release.toml",
            "name a workflow file, ending in .yml or .yaml",
        ),
        (r#""""#, "be a file name under .github/workflows/"),
    ] {
        let error = load(&formatdoc! {"
            {PACKAGE}release_workflow: {name}
        "})
        .unwrap_err();
        let error = format!("{error:#}");
        assert!(
            error.contains(&format!("release_workflow: must {problem}")),
            "{name}: {error}"
        );
    }
}

/// `release_checks` is `[registry, trust]` when omitted, takes `[]` and
/// any one name, and refuses a name listed twice or one release does not
/// run, naming the field.
#[test]
fn release_checks_name_the_checks_release_runs() {
    assert_eq!(
        load(PACKAGE).unwrap().release_checks,
        [ReleaseCheck::Registry, ReleaseCheck::Trust]
    );
    for (list, expected) in [
        ("[]", [].as_slice()),
        ("[registry]", [ReleaseCheck::Registry].as_slice()),
        (
            "[trust, registry]",
            [ReleaseCheck::Trust, ReleaseCheck::Registry].as_slice(),
        ),
    ] {
        let config = load(&formatdoc! {"
            {PACKAGE}release_checks: {list}
        "})
        .unwrap();
        assert_eq!(config.release_checks, expected, "{list}");
    }
    let error = format!(
        "{:#}",
        load(&formatdoc! {"
            {PACKAGE}release_checks: [registry, registry]
        "})
        .unwrap_err()
    );
    assert!(
        error.contains(r#"release_checks: lists "registry" twice"#),
        "{error}"
    );
    let error = format!(
        "{:#}",
        load(&formatdoc! {"
            {PACKAGE}release_checks: [versions]
        "})
        .unwrap_err()
    );
    for name in ["release_checks", "versions", "registry", "trust"] {
        assert!(error.contains(name), "{name}: {error}");
    }
}
