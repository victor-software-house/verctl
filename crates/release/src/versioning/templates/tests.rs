use std::os::unix::fs::symlink;

use indoc::{formatdoc, indoc};
use rstest::rstest;
use verctl_core::config::Config;
use verctl_test_support::{Suite, TestRepo};

use super::*;

/// The one template every version case below renders.
const TEMPLATE: &str = indoc! {r#"
    {%- set path = "tasks/ver" -%}
    #!/usr/bin/env bash
    #MISE tools = { "packslip:victor-software-house/verctl" = "{{ versions["verctl"] }}", "cargo:ctl-core" = "{{ versions["ctl-core"] }}" }

    exec verctl "$@"
"#};

/// The one served file every version case below starts from.
const BEFORE: &str = indoc! {r#"
    #!/usr/bin/env bash
    #MISE tools = { "packslip:victor-software-house/verctl" = "0.0.1", "cargo:ctl-core" = "1.0.0" }

    exec verctl "$@"
"#};

const SERVED: &str = "tasks/ver/ver";
const TEMPLATE_PATH: &str = ".config/templates/ver.jinja";

/// What a release does to `BEFORE`: the exact bytes, or the failure.
enum Outcome {
    Serves(&'static str),
    Fails(&'static str),
}

fn versions(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(name, version)| ((*name).to_owned(), (*version).to_owned()))
        .collect()
}

/// A repo whose index contains exactly `files`, each with the given body.
fn repo<'suite>(suite: &'suite Suite, name: &str, files: &[(&str, &str)]) -> TestRepo<'suite> {
    let root = TestRepo::init(suite.scenario(name));
    for (path, body) in files {
        root.file(path, body);
        root.git(&["add", "-f", "--", path]);
    }
    root
}

fn read(root: &TestRepo<'_>, path: &str) -> String {
    root.root().read(path)
}

/// One template, one before, many releases: each asserted whole.
#[test]
fn one_template_serves_every_release_exactly() {
    let suite = Suite::new("templates-releases");
    let cases = [
        (
            "both packages move",
            &[("verctl", "0.0.2"), ("ctl-core", "1.2.3")][..],
            Outcome::Serves(indoc! {r#"
                #!/usr/bin/env bash
                #MISE tools = { "packslip:victor-software-house/verctl" = "0.0.2", "cargo:ctl-core" = "1.2.3" }

                exec verctl "$@"
            "#}),
        ),
        (
            "only the tool moves",
            &[("verctl", "1.0.0"), ("ctl-core", "1.0.0")][..],
            Outcome::Serves(indoc! {r#"
                #!/usr/bin/env bash
                #MISE tools = { "packslip:victor-software-house/verctl" = "1.0.0", "cargo:ctl-core" = "1.0.0" }

                exec verctl "$@"
            "#}),
        ),
        (
            "a release that changes nothing still serves the same bytes",
            &[("verctl", "0.0.1"), ("ctl-core", "1.0.0")][..],
            Outcome::Serves(BEFORE),
        ),
        (
            "a package the template names is not in the release",
            &[("verctl", "0.0.2")][..],
            Outcome::Fails(TEMPLATE_PATH),
        ),
        ("no packages at all", &[][..], Outcome::Fails(TEMPLATE_PATH)),
    ];
    for (index, (label, pairs, outcome)) in cases.into_iter().enumerate() {
        let root = repo(
            &suite,
            &format!("case-{index}"),
            &[(TEMPLATE_PATH, TEMPLATE), (SERVED, BEFORE)],
        );
        let result = write(
            root.path(),
            &Templates::default(),
            &[],
            &versions(pairs),
            None,
        );
        match outcome {
            Outcome::Serves(after) => {
                assert_eq!(result.unwrap(), [root.path().join(SERVED)], "{label}");
                assert_eq!(read(&root, SERVED), after, "{label}");
            }
            Outcome::Fails(named) => {
                let report = format!("{:#}", result.unwrap_err());
                assert!(report.contains(named), "{label}: {report}");
                assert_eq!(read(&root, SERVED), BEFORE, "{label}");
            }
        }
        assert_eq!(read(&root, TEMPLATE_PATH), TEMPLATE, "{label}");
    }
}

/// The Version PR is regenerated on every push to main, so a second render
/// of the same versions must produce the same bytes.
#[test]
fn rendering_twice_serves_the_same_bytes() {
    let suite = Suite::new("templates-idempotent");
    let root = repo(
        &suite,
        "twice",
        &[(TEMPLATE_PATH, TEMPLATE), (SERVED, BEFORE)],
    );
    let moved = versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]);
    write(root.path(), &Templates::default(), &[], &moved, None).unwrap();
    let once = read(&root, SERVED);
    write(root.path(), &Templates::default(), &[], &moved, None).unwrap();
    assert_eq!(read(&root, SERVED), once);
}

#[test]
fn a_plan_reports_the_served_file_without_writing_it() {
    let suite = Suite::new("templates-plan");
    let root = repo(
        &suite,
        "plan",
        &[(TEMPLATE_PATH, TEMPLATE), (SERVED, BEFORE)],
    );
    assert_eq!(
        plan(
            root.path(),
            &Templates::default(),
            &[],
            &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
            None,
        )
        .unwrap(),
        [root.path().join(SERVED)]
    );
    assert_eq!(read(&root, SERVED), BEFORE);
}

#[test]
fn a_broken_template_fails_before_writing_the_served_file() {
    let suite = Suite::new("templates-broken");
    let root = repo(
        &suite,
        "broken",
        &[(TEMPLATE_PATH, "pin {{ versions[\n"), (SERVED, BEFORE)],
    );
    let error = write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2")]),
        None,
    )
    .unwrap_err();
    assert!(
        format!("{error:#}").contains(TEMPLATE_PATH),
        "broken template error must name {TEMPLATE_PATH}: {error:#}"
    );
    assert_eq!(read(&root, SERVED), BEFORE);
}

/// `check` compares each served file with its rendering and names every
/// one that differs, a missing file included.
#[test]
fn drift_names_each_served_file_that_differs() {
    let suite = Suite::new("templates-drift");
    let current = versions(&[("verctl", "0.0.1"), ("ctl-core", "1.0.0")]);
    let root = repo(
        &suite,
        "drift",
        &[(TEMPLATE_PATH, TEMPLATE), (SERVED, BEFORE)],
    );
    assert_eq!(
        drift(root.path(), &Templates::default(), &[], &current, None).unwrap(),
        Vec::<Drift>::new()
    );
    root.file(SERVED, BEFORE.replace("0.0.1", "0.0.9"));
    let expected = [Drift {
        target: PathBuf::from(SERVED),
        template: PathBuf::from(TEMPLATE_PATH),
    }];
    assert_eq!(
        drift(root.path(), &Templates::default(), &[], &current, None).unwrap(),
        expected
    );
    root.root().remove(SERVED);
    assert_eq!(
        drift(root.path(), &Templates::default(), &[], &current, None).unwrap(),
        expected
    );
}

/// A template and a `pins` entry that claim one file stop the run before
/// anything is written.
/// The same file spelled with a leading `./` on either side still has two
/// owners.
#[test]
fn a_target_a_pin_also_rewrites_is_refused() {
    let suite = Suite::new("templates-pin-conflict");
    let dotted = TEMPLATE.replace(r#""tasks/ver""#, r#""./tasks/ver""#);
    for (index, (pin_file, template, expected_target)) in [
        (SERVED, TEMPLATE, "tasks/ver/ver"),
        ("./tasks/ver/ver", TEMPLATE, "tasks/ver/ver"),
        (SERVED, dotted.as_str(), "./tasks/ver/ver"),
    ]
    .into_iter()
    .enumerate()
    {
        let root = repo(
            &suite,
            &format!("case-{index}"),
            &[(TEMPLATE_PATH, template), (SERVED, BEFORE)],
        );
        let parsed = Config::parse(&formatdoc! {"
            packages:
              - name: verctl
                path: Cargo.toml
            pins:
              - file: {pin_file}
                tool: verctl
                package: verctl
        "})
        .unwrap();
        let error = write(
            root.path(),
            &Templates::default(),
            &parsed.pins,
            &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
            None,
        )
        .unwrap_err();
        assert_eq!(
            format!("{error:#}"),
            format!(
                "{expected_target} has two owners: template {TEMPLATE_PATH} renders it, and the pins entry for {pin_file} (package verctl) rewrites it; keep one"
            ),
            "{pin_file}"
        );
        assert_eq!(read(&root, SERVED), BEFORE, "{pin_file}");
    }
}

/// Which pairs exist at all. Here the tree varies and the versions stay
/// fixed.
#[test]
fn an_untracked_template_stops_the_run_and_one_outside_is_ignored() {
    let suite = Suite::new("templates-untracked");
    let moved = versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]);

    let stray_template = repo(&suite, "stray", &[(SERVED, BEFORE)]);
    stray_template.file(TEMPLATE_PATH, TEMPLATE);
    let error = write(
        stray_template.path(),
        &Templates::default(),
        &[],
        &moved,
        None,
    )
    .unwrap_err();
    insta::assert_snapshot!(format!("{error:#}"), @"a template git does not track renders nothing: .config/templates/ver.jinja — commit it or delete it");
    assert_eq!(
        read(&stray_template, SERVED),
        BEFORE,
        "the served file is left alone: the run stops before anything is written"
    );

    let outside = repo(
        &suite,
        "outside",
        &[("templates/changelog.jinja", "# {{ anything }}\n")],
    );
    assert_eq!(
        write(outside.path(), &Templates::default(), &[], &moved, None).unwrap(),
        Vec::<PathBuf>::new()
    );
    assert_eq!(
        read(&outside, "templates/changelog.jinja"),
        "# {{ anything }}\n"
    );
}

/// The layout does not matter, so the search ignores it. A template nested
/// under the source tree counts. Every loose one is named together instead
/// of one per release.
#[test]
fn every_untracked_template_is_named_at_whatever_depth_it_sits() {
    let suite = Suite::new("templates-untracked-nested");
    let root = repo(&suite, "nested", &[(SERVED, BEFORE)]);
    for path in [
        ".config/templates/ver.jinja",
        ".config/templates/nested/deeper/readme.jinja",
    ] {
        root.file(path, TEMPLATE);
    }
    root.file(".config/templates/notes.md", "not one\n");
    let error = write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
        None,
    )
    .unwrap_err();
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"a template git does not track renders nothing: .config/templates/nested/deeper/readme.jinja, .config/templates/ver.jinja — commit it or delete it"
    );
}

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
        None,
    );
    assert_eq!(result.unwrap(), [root.path().join(target)]);
    assert_eq!(read(&root, target), "served\n");
}

/// Invalid schema declarations are refused naming the template and the rule.
#[test]
fn the_schema_refuses_invalid_declarations() {
    let suite = Suite::new("templates-schema-invalid");
    let cases = [
        ("path_parent", r#"{%- set path = "../escaped" -%}"#),
        ("path_absolute", r#"{%- set path = "/etc" -%}"#),
        ("name_slash", r#"{%- set name = "tasks/ver" -%}"#),
        ("name_parent", r#"{%- set name = ".." -%}"#),
        ("path_wrong_type", r"{%- set path = 5 -%}"),
        ("executable_wrong_type", r#"{%- set executable = "yes" -%}"#),
    ];
    let mut lines = Vec::new();
    for (label, declaration) in cases {
        let root = repo(
            &suite,
            label,
            &[(TEMPLATE_PATH, &format!("{declaration}served\n"))],
        );
        let error = write(
            root.path(),
            &Templates::default(),
            &[],
            &versions(&[("verctl", "0.0.2")]),
            None,
        )
        .unwrap_err();
        lines.push(format!("{label}: {error:#}"));
    }
    insta::assert_snapshot!(lines.join("\n"), @r#"
    path_parent: .config/templates/ver.jinja: declarations: path: must stay inside the repository

    path_absolute: .config/templates/ver.jinja: declarations: path: must stay inside the repository

    name_slash: .config/templates/ver.jinja: declarations: name: must be one file name

    name_parent: .config/templates/ver.jinja: declarations: name: must be one file name

    path_wrong_type: .config/templates/ver.jinja: declarations: cannot deserialize: invalid type: integer `5`, expected path string
    executable_wrong_type: .config/templates/ver.jinja: declarations: cannot deserialize: invalid type: string "yes", expected a boolean
    "#);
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
        None,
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
        None,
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
        None,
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
    fs::set_permissions(root.path().join(SERVED), fs::Permissions::from_mode(0o755)).unwrap();
    write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
        None,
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

#[test]
fn the_source_tree_and_suffix_are_configurable() {
    let suite = Suite::new("templates-configurable");
    let root = repo(
        &suite,
        "custom",
        &[("served/tasks/ver/ver.tmpl", TEMPLATE), (SERVED, BEFORE)],
    );
    let mut config = Templates::default();
    config.source = PathBuf::from("served");
    config.suffix = ".tmpl".to_owned();
    let rendered = write(
        root.path(),
        &config,
        &[],
        &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
        None,
    )
    .unwrap();
    assert_eq!(rendered, [root.path().join(SERVED)]);
    assert_eq!(
        read(&root, SERVED),
        indoc! {r#"
            #!/usr/bin/env bash
            #MISE tools = { "packslip:victor-software-house/verctl" = "0.0.2", "cargo:ctl-core" = "1.2.3" }

            exec verctl "$@"
        "#}
    );
}

/// One repository may contain several projects. The index lists paths from
/// the working tree. A project in a subdirectory has to be found by the
/// path it uses itself, and a sibling project's templates are not its.
#[test]
fn a_project_below_the_repository_root_serves_its_own_templates() {
    let suite = Suite::new("templates-subdir");
    let root = repo(
        &suite,
        "subdir",
        &[
            (&format!("tool/{TEMPLATE_PATH}"), TEMPLATE),
            (&format!("tool/{SERVED}"), BEFORE),
            (&format!("other/{TEMPLATE_PATH}"), TEMPLATE),
        ],
    );
    let project = root.path().join("tool");
    assert_eq!(
        write(
            &project,
            &Templates::default(),
            &[],
            &versions(&[("verctl", "0.0.2"), ("ctl-core", "0.1.0")]),
            None,
        )
        .unwrap(),
        [project.join(SERVED)],
        "the project's own template, named the way the project names it"
    );
    assert_eq!(
        fs::read_to_string(root.path().join(format!("other/{SERVED}"))).ok(),
        None,
        "a sibling project's template is not this one's to render"
    );
}

/// A repo that serves nothing is detected before anything is read on its
/// behalf. Rendering needs every package's version, and a repo with no
/// template must not pay for that map.
#[test]
fn a_repo_with_no_template_serves_nothing() {
    let suite = Suite::new("templates-none");
    let bare = repo(&suite, "bare", &[("README.md", "nothing to serve\n")]);
    assert!(!any(bare.path(), &Templates::default()).unwrap());
    let serving = repo(&suite, "serving", &[(TEMPLATE_PATH, TEMPLATE)]);
    assert!(any(serving.path(), &Templates::default()).unwrap());
}

fn assert_write_noop(root: &Path, pairs: &[(&str, &str)]) {
    assert_eq!(
        write(root, &Templates::default(), &[], &versions(pairs), None).unwrap(),
        Vec::<PathBuf>::new()
    );
}

/// Ignoring a file is a repo disowning it. That is the same statement
/// `tracked` reads the index for, so the author is never required to commit
/// the file.
#[test]
fn an_ignored_template_is_disowned_rather_than_forgotten() {
    let suite = Suite::new("templates-ignored");
    let root = repo(
        &suite,
        "ignored",
        &[(SERVED, BEFORE), (".gitignore", "*.local.jinja\n")],
    );
    root.file(".config/templates/draft.local.jinja", TEMPLATE);
    assert_write_noop(root.path(), &[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]);
    assert_eq!(read(&root, SERVED), BEFORE);
}

/// A symlink is not followed. A directory outside this repository therefore
/// cannot have its templates counted as ours. That would require whoever
/// ran the release to commit a file that is not theirs.
#[test]
fn a_symlink_out_of_the_repository_serves_nothing_of_its_own() {
    let suite = Suite::new("templates-symlink");
    let elsewhere = suite.scenario("elsewhere");
    elsewhere.file("foreign.jinja", TEMPLATE);

    let root = repo(&suite, "repo", &[(SERVED, BEFORE)]);
    let templates = root.root().dir(".config/templates");
    symlink(elsewhere.path(), templates.join("linked")).unwrap();
    assert_write_noop(root.path(), &[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]);
}

/// A template here is not untracked: there is no index to not carry it.
/// Such a tree cannot serve a file by tag at all. It renders nothing and
/// reports nothing, instead of failing the way a repository would, and
/// `version` still works there. A repository whose index cannot be read
/// is a different case, and `git::tracked` reports that as an error.
#[test]
fn a_tree_with_no_repository_has_no_templates() {
    let suite = Suite::new("templates-no-repo");
    let root = suite.scenario("plain");
    root.file(TEMPLATE_PATH, TEMPLATE);
    assert_write_noop(root.path(), &[("verctl", "0.0.2")]);
}

/// Two templates targeting the same file fail before any file is written,
/// naming the target and both templates, even when one uses a leading `./`.
#[test]
fn two_templates_targeting_one_file_are_refused() {
    let suite = Suite::new("templates-duplicate");
    let second = indoc! {r#"
        {%- set path = "./tasks/ver" -%}
        {%- set name = "ver" -%}
        #!/usr/bin/env bash
        exec verctl "$@"
    "#};
    let second_path = ".config/templates/ver-copy.jinja";
    let root = repo(
        &suite,
        "dup",
        &[
            (TEMPLATE_PATH, TEMPLATE),
            (second_path, second),
            (SERVED, BEFORE),
        ],
    );
    let error = write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
        None,
    )
    .unwrap_err();
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"tasks/ver/ver has two owners: templates .config/templates/ver-copy.jinja and .config/templates/ver.jinja both render it; keep one"
    );
    assert_eq!(read(&root, SERVED), BEFORE);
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
        None,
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
        None,
    )
    .unwrap_err();
    insta::assert_snapshot!(format!("{error:#}"), @".config/templates/bad.jinja: declarations: owner: cannot be empty — omit owner for verctl, or name the CLI that owns this template");
}
