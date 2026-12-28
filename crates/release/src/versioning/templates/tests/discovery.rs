use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use indoc::indoc;
use verctl_core::config::Templates;
use verctl_test_support::Suite;

use super::{BEFORE, SERVED, TEMPLATE, TEMPLATE_PATH, read, repo, versions};
use crate::templates::{any, write};

/// Which pairs exist at all. Here the tree varies and the versions stay
/// fixed.
#[test]
fn an_untracked_template_stops_the_run_and_one_outside_is_ignored() {
    let suite = Suite::new("templates-untracked");
    let moved = versions(&[("verctl", "0.0.2"), ("ctl-core", "1.2.3")]);

    let stray_template = repo(&suite, "stray", &[(SERVED, BEFORE)]);
    stray_template.file(TEMPLATE_PATH, TEMPLATE);
    let error = write(stray_template.path(), &Templates::default(), &[], &moved).unwrap_err();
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
        write(outside.path(), &Templates::default(), &[], &moved).unwrap(),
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
    )
    .unwrap_err();
    insta::assert_snapshot!(
        format!("{error:#}"),
        @"a template git does not track renders nothing: .config/templates/nested/deeper/readme.jinja, .config/templates/ver.jinja — commit it or delete it"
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
        write(root, &Templates::default(), &[], &versions(pairs)).unwrap(),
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
