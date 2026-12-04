use std::os::unix::fs::symlink;

use indoc::{formatdoc, indoc};
use tempfile::TempDir;
use verctl_core::config::Config;

use super::*;
use crate::test_git;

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
fn repo(files: &[(&str, &str)]) -> TempDir {
    let root = TempDir::new().unwrap();
    test_git::init(root.path());
    for (path, body) in files {
        let full = root.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(&full, body).unwrap();
        test_git::git(root.path(), &["add", "-f", "--", path]);
    }
    root
}

fn read(root: &TempDir, path: &str) -> String {
    fs::read_to_string(root.path().join(path)).unwrap()
}

/// One template, one before, many releases: each asserted whole.
#[test]
fn one_template_serves_every_release_exactly() {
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
    for (label, pairs, outcome) in cases {
        let root = repo(&[(TEMPLATE_PATH, TEMPLATE), (SERVED, BEFORE)]);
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
    let root = repo(&[(TEMPLATE_PATH, TEMPLATE), (SERVED, BEFORE)]);
    let moved = versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]);
    write(root.path(), &Templates::default(), &[], &moved, None).unwrap();
    let once = read(&root, SERVED);
    write(root.path(), &Templates::default(), &[], &moved, None).unwrap();
    assert_eq!(read(&root, SERVED), once);
}

#[test]
fn a_plan_reports_the_served_file_without_writing_it() {
    let root = repo(&[(TEMPLATE_PATH, TEMPLATE), (SERVED, BEFORE)]);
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
    let root = repo(&[(TEMPLATE_PATH, "pin {{ versions[\n"), (SERVED, BEFORE)]);
    write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2")]),
        None,
    )
    .unwrap_err();
    assert_eq!(read(&root, SERVED), BEFORE);
}

/// `check` compares each served file with its rendering and names every
/// one that differs, a missing file included.
#[test]
fn drift_names_each_served_file_that_differs() {
    let current = versions(&[("verctl", "0.0.1"), ("ctl-core", "1.0.0")]);
    let root = repo(&[(TEMPLATE_PATH, TEMPLATE), (SERVED, BEFORE)]);
    assert_eq!(
        drift(root.path(), &Templates::default(), &[], &current, None).unwrap(),
        Vec::<Drift>::new()
    );
    fs::write(root.path().join(SERVED), BEFORE.replace("0.0.1", "0.0.9")).unwrap();
    let expected = [Drift {
        target: PathBuf::from(SERVED),
        template: PathBuf::from(TEMPLATE_PATH),
    }];
    assert_eq!(
        drift(root.path(), &Templates::default(), &[], &current, None).unwrap(),
        expected
    );
    fs::remove_file(root.path().join(SERVED)).unwrap();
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
    let dotted = TEMPLATE.replace(r#""tasks/ver""#, r#""./tasks/ver""#);
    for (pin_file, template) in [
        (SERVED, TEMPLATE),
        ("./tasks/ver/ver", TEMPLATE),
        (SERVED, dotted.as_str()),
    ] {
        let root = repo(&[(TEMPLATE_PATH, template), (SERVED, BEFORE)]);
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
        let message = format!("{error:#}");
        assert!(
            message.contains("tasks/ver/ver has two owners"),
            "{pin_file}: {message}"
        );
        assert!(message.contains(TEMPLATE_PATH), "{pin_file}: {message}");
        assert!(message.contains("package verctl"), "{pin_file}: {message}");
        assert_eq!(read(&root, SERVED), BEFORE, "{pin_file}");
    }
}

/// Which pairs exist at all. Here the tree varies and the versions stay
/// fixed.
#[test]
fn an_untracked_template_stops_the_run_and_one_outside_is_ignored() {
    let moved = versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]);

    let stray_template = repo(&[(SERVED, BEFORE)]);
    let path = stray_template.path().join(TEMPLATE_PATH);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, TEMPLATE).unwrap();
    let error = write(
        stray_template.path(),
        &Templates::default(),
        &[],
        &moved,
        None,
    )
    .unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains(TEMPLATE_PATH), "{text}");
    assert!(text.contains("commit it or delete it"), "{text}");
    assert_eq!(
        read(&stray_template, SERVED),
        BEFORE,
        "the served file is left alone: the run stops before anything is written"
    );

    let outside = repo(&[("templates/changelog.jinja", "# {{ anything }}\n")]);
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
    let root = repo(&[(SERVED, BEFORE)]);
    for path in [
        ".config/templates/ver.jinja",
        ".config/templates/nested/deeper/readme.jinja",
    ] {
        let full = root.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(&full, TEMPLATE).unwrap();
    }
    fs::write(root.path().join(".config/templates/notes.md"), "not one\n").unwrap();
    let error = write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
        None,
    )
    .unwrap_err();
    let text = format!("{error:#}");
    assert!(text.contains(".config/templates/ver.jinja"), "{text}");
    assert!(
        text.contains(".config/templates/nested/deeper/readme.jinja"),
        "{text}"
    );
    assert!(
        !text.contains("notes.md"),
        "a file without the suffix is not a template: {text}"
    );
}

/// One template body, every declaration a repo might write: what the
/// schema accepts, where it lands, and what it refuses.
#[test]
fn the_schema_decides_where_a_template_lands() {
    let cases = [
        (
            "nothing declared: the template's own name, at the root",
            "",
            Ok("ver"),
        ),
        (
            "a directory",
            r#"{%- set path = "tasks/ver" -%}"#,
            Ok("tasks/ver/ver"),
        ),
        (
            "a name",
            r#"{%- set name = "mise.toml" -%}"#,
            Ok("mise.toml"),
        ),
        (
            "both",
            indoc! {r#"
                {%- set path = "examples" -%}
                {%- set name = "mise.toml" -%}
            "#},
            Ok("examples/mise.toml"),
        ),
        (
            "a computed declaration is still a declaration",
            r#"{%- set path = "tasks/" ~ "ver" -%}"#,
            Ok("tasks/ver/ver"),
        ),
        (
            "a path that climbs out",
            r#"{%- set path = "../escaped" -%}"#,
            Err("path: must stay inside the repository"),
        ),
        (
            "an absolute path",
            r#"{%- set path = "/etc" -%}"#,
            Err("path: must stay inside the repository"),
        ),
        (
            "a name that is a path",
            r#"{%- set name = "tasks/ver" -%}"#,
            Err("name: must be one file name"),
        ),
        (
            "a name that climbs out",
            r#"{%- set name = ".." -%}"#,
            Err("name: must be one file name"),
        ),
        (
            "a path of the wrong type",
            r"{%- set path = 5 -%}",
            Err("invalid type"),
        ),
        (
            "an executable of the wrong type",
            r#"{%- set executable = "yes" -%}"#,
            Err("expected a boolean"),
        ),
    ];
    for (label, declaration, expected) in cases {
        let root = repo(&[(TEMPLATE_PATH, &format!("{declaration}served\n"))]);
        let result = write(
            root.path(),
            &Templates::default(),
            &[],
            &versions(&[("verctl", "0.0.2")]),
            None,
        );
        match expected {
            Ok(target) => {
                assert_eq!(result.unwrap(), [root.path().join(target)], "{label}");
                assert_eq!(read(&root, target), "served\n", "{label}");
            }
            Err(complaint) => {
                let report = format!("{:#}", result.unwrap_err());
                assert!(report.contains(complaint), "{label}: {report}");
                assert!(report.contains(TEMPLATE_PATH), "{label}: {report}");
            }
        }
    }
}

/// A template's other variables are its own business. A `tool` it uses to
/// build a line is not a declaration and must not fail the schema.
#[test]
fn an_export_the_schema_does_not_know_is_the_templates_own() {
    let root = repo(&[(
        TEMPLATE_PATH,
        indoc! {r#"
            {%- set tool = "packslip:victor-software-house/verctl" -%}
            {%- set path = "tasks/ver" -%}
            {{ tool }} = "{{ versions["verctl"] }}"
        "#},
    )]);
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
    let root = repo(&[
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
    ]);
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
    let root = repo(&[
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
    ]);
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
    let root = repo(&[(TEMPLATE_PATH, TEMPLATE), (SERVED, BEFORE)]);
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
    let root = repo(&[("served/tasks/ver/ver.tmpl", TEMPLATE), (SERVED, BEFORE)]);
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
    let root = repo(&[
        (&format!("tool/{TEMPLATE_PATH}"), TEMPLATE),
        (&format!("tool/{SERVED}"), BEFORE),
        (&format!("other/{TEMPLATE_PATH}"), TEMPLATE),
    ]);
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
    let bare = repo(&[("README.md", "nothing to serve\n")]);
    assert!(!any(bare.path(), &Templates::default()).unwrap());
    let serving = repo(&[(TEMPLATE_PATH, TEMPLATE)]);
    assert!(any(serving.path(), &Templates::default()).unwrap());
}

/// Ignoring a file is a repo disowning it. That is the same statement
/// `tracked` reads the index for, so the author is never required to commit
/// the file.
#[test]
fn an_ignored_template_is_disowned_rather_than_forgotten() {
    let root = repo(&[(SERVED, BEFORE), (".gitignore", "*.local.jinja\n")]);
    let scratch = root.path().join(".config/templates/draft.local.jinja");
    fs::create_dir_all(scratch.parent().unwrap()).unwrap();
    fs::write(&scratch, TEMPLATE).unwrap();
    assert_eq!(
        write(
            root.path(),
            &Templates::default(),
            &[],
            &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
            None,
        )
        .unwrap(),
        Vec::<PathBuf>::new()
    );
    assert_eq!(read(&root, SERVED), BEFORE);
}

/// A symlink is not followed. A directory outside this repository therefore
/// cannot have its templates counted as ours. That would require whoever
/// ran the release to commit a file that is not theirs.
#[test]
fn a_symlink_out_of_the_repository_serves_nothing_of_its_own() {
    let elsewhere = TempDir::new().unwrap();
    fs::write(elsewhere.path().join("foreign.jinja"), TEMPLATE).unwrap();

    let root = repo(&[(SERVED, BEFORE)]);
    let templates = root.path().join(".config/templates");
    fs::create_dir_all(&templates).unwrap();
    symlink(elsewhere.path(), templates.join("linked")).unwrap();
    assert_eq!(
        write(
            root.path(),
            &Templates::default(),
            &[],
            &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
            None,
        )
        .unwrap(),
        Vec::<PathBuf>::new()
    );
}

/// A template here is not untracked: there is no index to not carry it.
/// Such a tree cannot serve a file by tag at all. It renders nothing and
/// reports nothing, instead of failing the way a repository would, and
/// `version` still works there. A repository whose index cannot be read
/// is a different case, and `git::tracked` reports that as an error.
#[test]
fn a_tree_with_no_repository_has_no_templates() {
    let root = TempDir::new().unwrap();
    let path = root.path().join(TEMPLATE_PATH);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, TEMPLATE).unwrap();
    assert_eq!(
        write(
            root.path(),
            &Templates::default(),
            &[],
            &versions(&[("verctl", "0.0.2")]),
            None,
        )
        .unwrap(),
        Vec::<PathBuf>::new()
    );
}

/// Two templates targeting the same file fail before any file is written,
/// naming the target and both templates, even when one uses a leading `./`.
#[test]
fn two_templates_targeting_one_file_are_refused() {
    let second = indoc! {r#"
        {%- set path = "./tasks/ver" -%}
        {%- set name = "ver" -%}
        #!/usr/bin/env bash
        exec verctl "$@"
    "#};
    let second_path = ".config/templates/ver-copy.jinja";
    let root = repo(&[
        (TEMPLATE_PATH, TEMPLATE),
        (second_path, second),
        (SERVED, BEFORE),
    ]);
    let error = write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]),
        None,
    )
    .unwrap_err();
    let message = format!("{error:#}");
    assert!(
        message.contains("tasks/ver/ver has two owners"),
        "{message}"
    );
    assert!(message.contains(TEMPLATE_PATH), "{message}");
    assert!(message.contains(second_path), "{message}");
    assert_eq!(read(&root, SERVED), BEFORE);
}

/// A template declaring another CLI as `owner` is skipped by verctl even when
/// it uses variables verctl does not supply, carries non-verctl export shapes,
/// or targets a path verctl renders.
#[test]
fn a_template_owned_by_another_cli_is_skipped() {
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
    let root = repo(&[
        (".config/templates/a-foreign.jinja", foreign_template),
        (".config/templates/b-foreign-schema.jinja", foreign_schema),
        (".config/templates/c-owned.jinja", explicit_verctl),
        (SERVED, BEFORE),
    ]);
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
    let empty_owner = indoc! {r#"
        {%- set owner = "" -%}
        hello
    "#};
    let root = repo(&[(".config/templates/bad.jinja", empty_owner)]);
    let error = write(
        root.path(),
        &Templates::default(),
        &[],
        &versions(&[("verctl", "0.0.2")]),
        None,
    )
    .unwrap_err();
    let message = format!("{error:#}");
    assert!(message.contains("owner"), "{message}");
    assert!(message.contains("cannot be empty"), "{message}");
}
