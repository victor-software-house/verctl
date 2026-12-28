use anyhow::Result;
use indoc::{formatdoc, indoc};
use rstest::rstest;

use super::{PACKAGE, load};
use crate::config::{Config, ReleaseCheck};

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
#[rstest]
#[case::bun_unknown_option(
    indoc! {"
        packages:
          - name: web
            path: package.json
            publish:
              verify: false
    "},
    r#"package "web": bun has no publish option "verify"; its options are: access, auth, provenance"#,
)]
#[case::bun_invalid_provenance(
    indoc! {"
        packages:
          - name: web
            path: package.json
            publish:
              provenance: maybe
    "},
    r#"package "web": publish.provenance is true, false, or "auto""#,
)]
#[case::bun_invalid_auth(
    indoc! {"
        packages:
          - name: web
            path: package.json
            publish:
              auth: magic
    "},
    r#"package "web": publish.auth is "auto", "token", or "oidc""#,
)]
#[case::bun_invalid_access(
    indoc! {"
        packages:
          - name: web
            path: package.json
            publish:
              access: internal
    "},
    r#"package "web": publish.access is "public" or "restricted""#,
)]
#[case::cargo_unknown_option(
    indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publish:
              allow_dirty: true
    "},
    r#"package "demo": cargo has no publish option "allow_dirty"; its options are: verify"#,
)]
#[case::cargo_invalid_verify(
    indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publish:
              verify: no thanks
    "},
    r#"package "demo": publish.verify is true or false"#,
)]
#[case::custom_argv_rejects_options(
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
)]
fn options_are_checked_against_the_publisher_at_load(#[case] yaml: &str, #[case] message: &str) {
    let error = load(yaml).unwrap_err();
    assert!(format!("{error:#}").contains(message), "{error:#}");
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
#[rstest]
#[case::top_level_for_core("owners: [any-victor]", "", "core", Some(&["any-victor"][..]))]
#[case::top_level_for_app("owners: [any-victor]", "", "app", Some(&["any-victor"][..]))]
#[case::package_override_for_app(
    "owners: [any-victor]",
    "owners: [any-victor, alice]",
    "app",
    Some(&["any-victor", "alice"][..]),
)]
#[case::package_override_leaves_core(
    "owners: [any-victor]",
    "owners: [any-victor, alice]",
    "core",
    Some(&["any-victor"][..]),
)]
#[case::neither_set("", "", "app", None)]
fn owners_default_to_the_top_level_list(
    #[case] top: &str,
    #[case] app: &str,
    #[case] package_name: &str,
    #[case] expected: Option<&[&str]>,
) {
    let config = with_owners(top, app).unwrap();
    let package = config.find(package_name).unwrap();
    let actual: Option<Vec<&str>> = config
        .owners_of(package)
        .map(|owners| owners.iter().map(String::as_str).collect());
    assert_eq!(actual.as_deref(), expected, "{package_name}");
}

/// An empty list or a login listed twice fails the load and names the
/// field, at the top level and on a package.
#[rstest]
#[case::top_level_empty("owners: []", "", "owners: must list at least one crates.io login")]
#[case::top_level_duplicate(
    "owners: [any-victor, any-victor]",
    "",
    r#"owners: lists "any-victor" twice"#
)]
#[case::package_empty(
    "",
    "owners: []",
    "packages[app].owners must list at least one crates.io login"
)]
#[case::package_duplicate(
    "owners: [any-victor]",
    "owners: [alice, alice]",
    r#"packages[app].owners lists "alice" twice"#
)]
fn an_empty_or_repeated_owners_list_fails_naming_the_field(
    #[case] top: &str,
    #[case] app: &str,
    #[case] expected: &str,
) {
    let error = format!("{:#}", with_owners(top, app).unwrap_err());
    assert!(error.contains(expected), "{top} {app}: {error}");
}

/// `release_workflow` is `release.yml` when omitted and accepts another
/// workflow file name.
#[rstest]
#[case::default("", "release.yml")]
#[case::yml("release_workflow: self-release.yml", "self-release.yml")]
#[case::yaml("release_workflow: publish.yaml", "publish.yaml")]
fn release_workflow_is_a_workflow_file_name(#[case] extra: &str, #[case] expected: &str) {
    let config = load(&formatdoc! {"
        {PACKAGE}{extra}
    "})
    .unwrap();
    assert_eq!(config.release_workflow, expected);
}

/// `release_workflow` refuses a path or a file that is not a workflow,
/// naming the field.
#[rstest]
#[case::nested_path(
    ".github/workflows/release.yml",
    "be a file name under .github/workflows/"
)]
#[case::wrong_extension("release.toml", "name a workflow file, ending in .yml or .yaml")]
#[case::empty(r#""""#, "be a file name under .github/workflows/")]
fn release_workflow_rejects_paths_and_non_workflows(#[case] name: &str, #[case] problem: &str) {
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

const NO_CHECKS: &[ReleaseCheck] = &[];

/// `release_checks` is `[registry, trust]` when omitted and takes `[]` or
/// any subset in declared order.
#[rstest]
#[case::default("", &[ReleaseCheck::Registry, ReleaseCheck::Trust][..])]
#[case::empty("release_checks: []", NO_CHECKS)]
#[case::registry_only("release_checks: [registry]", &[ReleaseCheck::Registry][..])]
#[case::reordered(
    "release_checks: [trust, registry]",
    &[ReleaseCheck::Trust, ReleaseCheck::Registry][..],
)]
fn release_checks_name_the_checks_release_runs(
    #[case] extra: &str,
    #[case] expected: &[ReleaseCheck],
) {
    let config = load(&formatdoc! {"
        {PACKAGE}{extra}
    "})
    .unwrap();
    assert_eq!(config.release_checks, expected, "{extra}");
}

#[test]
fn release_checks_rejects_a_duplicate_check() {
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
}

#[rstest]
#[case::field("release_checks")]
#[case::unknown("versions")]
#[case::registry("registry")]
#[case::trust("trust")]
fn release_checks_rejects_an_unknown_check(#[case] expected: &str) {
    let error = format!(
        "{:#}",
        load(&formatdoc! {"
            {PACKAGE}release_checks: [versions]
        "})
        .unwrap_err()
    );
    assert!(error.contains(expected), "{expected}: {error}");
}
