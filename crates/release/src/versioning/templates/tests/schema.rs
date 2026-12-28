use std::{
    fs::{self, Permissions},
    os::unix::fs::PermissionsExt,
};

use indoc::indoc;
use rstest::rstest;
use verctl_core::config::Templates;
use verctl_test_support::Suite;

use super::{BEFORE, SERVED, TEMPLATE, TEMPLATE_PATH, read, repo, versions};
use crate::templates::write;

/// Valid schema declarations decide where a template lands.
#[rstest]
#[case::default_root("", "ver")]
#[case::directory(r#"{%- set path = "tasks/ver" -%}"#, "tasks/ver/ver")]
#[case::name(r#"{%- set name = "mise.toml" -%}"#, "mise.toml")]
#[case::both(
    indoc! {r#"
        {%- set path = "examples" -%}
        {%- set name = "mise.toml" -%}
    "#},
    "examples/mise.toml"
)]
#[case::computed(r#"{%- set path = "tasks/" ~ "ver" -%}"#, "tasks/ver/ver")]
fn the_schema_places_valid_templates(#[case] declaration: &str, #[case] target: &str) {
    let suite = Suite::new("templates-schema-valid");
    let root = repo(
        &suite,
        "case",
        &[(TEMPLATE_PATH, &format!("{declaration}served\n"))],
    );
    let result = write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2")]),
    );
    assert_eq!(result.unwrap(), [root.path().join(target)]);
    assert_eq!(read(&root, target), "served\n");
}

/// Invalid schema declarations are refused naming the template and the rule.
#[rstest]
#[case::path_parent(
    r#"{%- set path = "../escaped" -%}"#,
    ".config/templates/ver.jinja: declarations: path: must stay inside the repository\n"
)]
#[case::path_absolute(
    r#"{%- set path = "/etc" -%}"#,
    ".config/templates/ver.jinja: declarations: path: must stay inside the repository\n"
)]
#[case::name_slash(
    r#"{%- set name = "tasks/ver" -%}"#,
    ".config/templates/ver.jinja: declarations: name: must be one file name\n"
)]
#[case::name_parent(
    r#"{%- set name = ".." -%}"#,
    ".config/templates/ver.jinja: declarations: name: must be one file name\n"
)]
#[case::path_wrong_type(
    "{%- set path = 5 -%}",
    ".config/templates/ver.jinja: declarations: cannot deserialize: invalid type: integer `5`, expected path string"
)]
#[case::executable_wrong_type(
    r#"{%- set executable = "yes" -%}"#,
    r#".config/templates/ver.jinja: declarations: cannot deserialize: invalid type: string "yes", expected a boolean"#
)]
fn the_schema_refuses_invalid_declarations(#[case] declaration: &str, #[case] expected: &str) {
    let suite = Suite::new("templates-schema-invalid");
    let root = repo(
        &suite,
        "case",
        &[(TEMPLATE_PATH, &format!("{declaration}served\n"))],
    );
    let error = write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2")]),
    )
    .unwrap_err();
    assert_eq!(format!("{error:#}"), expected);
}

/// A template's other variables are its own business. A `tool` it uses to
/// build a line is not a declaration and must not fail the schema.
#[test]
fn an_export_the_schema_does_not_know_is_the_templates_own() {
    let suite = Suite::new("templates-extra-export");
    let root = repo(
        &suite,
        "extra",
        &[(
            TEMPLATE_PATH,
            indoc! {r#"
                {%- set tool = "packslip:victor-software-house/verctl" -%}
                {%- set path = "tasks/ver" -%}
                {{ tool }} = "{{ versions["verctl"] }}"
            "#},
        )],
    );
    write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2")]),
    )
    .unwrap();
    assert_eq!(
        read(&root, "tasks/ver/ver"),
        "packslip:victor-software-house/verctl = \"0.0.2\"\n"
    );
}

/// The target's own path, however deep, with no template beside it: a
/// README template does not sit in the repo root next to `README.md`.
#[test]
fn a_flat_template_names_a_target_at_any_depth() {
    let suite = Suite::new("templates-flat-depth");
    let root = repo(
        &suite,
        "flat",
        &[
            (
                ".config/templates/readme.jinja",
                indoc! {r#"
                    {%- set name = "README.md" -%}
                    Run verctl@{{ versions["verctl"] }}.
                "#},
            ),
            ("README.md", "Run verctl@0.0.1.\n"),
            (TEMPLATE_PATH, TEMPLATE),
            (SERVED, BEFORE),
        ],
    );
    let mut rendered = write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
    )
    .unwrap();
    rendered.sort();
    assert_eq!(
        rendered,
        [root.path().join("README.md"), root.path().join(SERVED)]
    );
    assert_eq!(read(&root, "README.md"), "Run verctl@0.0.2.\n");
    assert!(!root.path().join("README.md.jinja").exists());
    assert!(!root.path().join(".config/templates/tasks").exists());
}

/// The one mode bit git records, declared by the template that needs it.
/// A served task file is executable; the README beside it is not.
#[test]
fn a_template_declares_the_one_mode_bit_git_records() {
    let suite = Suite::new("templates-mode-bit");
    let root = repo(
        &suite,
        "mode",
        &[
            (
                ".config/templates/ver.jinja",
                indoc! {r#"
                    {%- set path = "tasks/ver" -%}
                    {%- set executable = true -%}
                    #!/usr/bin/env bash
                    exec verctl@{{ versions["verctl"] }} "$@"
                "#},
            ),
            (SERVED, BEFORE),
            (
                ".config/templates/readme.jinja",
                indoc! {r#"
                    {%- set name = "README.md" -%}
                    {%- set executable = false -%}
                    Run verctl@{{ versions["verctl"] }}.
                "#},
            ),
            ("README.md", "Run verctl@0.0.1.\n"),
        ],
    );
    write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2")]),
    )
    .unwrap();
    let mode = |path: &str| {
        fs::metadata(root.path().join(path))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode(SERVED), 0o755);
    assert_eq!(mode("README.md"), 0o644);
    assert!(
        read(&root, SERVED).starts_with("#!/usr/bin/env bash\n"),
        "{}",
        read(&root, SERVED)
    );
}

/// An undeclared mode does not mean "leave it". A served file's mode is
/// part of what the tag carries. The default is 0644, so a stale 0755 is
/// corrected.
#[test]
fn a_template_that_says_nothing_about_mode_serves_0644() {
    let suite = Suite::new("templates-default-mode");
    let root = repo(
        &suite,
        "default-mode",
        &[(TEMPLATE_PATH, TEMPLATE), (SERVED, BEFORE)],
    );
    fs::set_permissions(root.path().join(SERVED), Permissions::from_mode(0o755)).unwrap();
    write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
    )
    .unwrap();
    assert_eq!(
        fs::metadata(root.path().join(SERVED))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o644
    );
}

/// A template declaring another CLI as `owner` is skipped by verctl even when
/// it uses variables verctl does not supply, carries non-verctl export shapes,
/// or targets a path verctl renders.
#[test]
fn a_template_owned_by_another_cli_is_skipped() {
    let suite = Suite::new("templates-foreign-owner");
    let foreign_template = indoc! {r#"
        {%- set owner = "qctl" -%}
        {%- set path = "tasks/ver" -%}
        {%- set name = "ver" -%}
        {{ qctl_only_variable }}
    "#};
    let foreign_schema = indoc! {r#"
        {%- set owner = "qctl" -%}
        {%- set path = 5 -%}
        {%- set name = "nested/name" -%}
        {%- set executable = "0755" -%}
        static body
    "#};
    let explicit_verctl = indoc! {r#"
        {%- set owner = "verctl" -%}
        {%- set path = "tasks/ver" -%}
        {%- set name = "ver" -%}
        verctl {{ versions["verctl"] }}
    "#};
    let root = repo(
        &suite,
        "foreign",
        &[
            (".config/templates/a-foreign.jinja", foreign_template),
            (".config/templates/b-foreign-schema.jinja", foreign_schema),
            (".config/templates/c-owned.jinja", explicit_verctl),
            (SERVED, BEFORE),
        ],
    );
    let written = write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2")]),
    )
    .unwrap();
    assert_eq!(written, [root.path().join(SERVED)]);
    assert_eq!(read(&root, SERVED), "verctl 0.0.2\n");
}

/// An empty `owner` declaration fails schema validation instead of silently
/// skipping or falling back.
#[test]
fn an_empty_owner_declaration_fails_validation() {
    let suite = Suite::new("templates-empty-owner");
    let empty_owner = indoc! {r#"
        {%- set owner = "" -%}
        hello
    "#};
    let root = repo(
        &suite,
        "empty-owner",
        &[(".config/templates/bad.jinja", empty_owner)],
    );
    let error = write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2")]),
    )
    .unwrap_err();
    insta::assert_snapshot!(format!("{error:#}"), @".config/templates/bad.jinja: declarations: owner: cannot be empty — omit owner for verctl, or name the CLI that owns this template");
}
