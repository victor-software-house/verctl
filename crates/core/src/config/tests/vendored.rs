use indoc::{formatdoc, indoc};

use super::load;

/// A vendored set with every required key over one declared machine and
/// no package, plus `extra` as one more key of the set.
fn vendored(extra: &str) -> String {
    formatdoc! {"
        runners:
          linux:
            labels: [ubuntu-26.04]
        vendored:
          lib:
            version: 1.4.0
            dir: out
            files: [lib]
            targets:
              linux-x64:
                runner: linux
            {extra}
    "}
}

#[test]
fn a_vendored_set_alone_is_a_config_and_takes_the_default_names() {
    let config = load(&vendored("")).unwrap();
    assert!(config.packages.is_empty());
    let set = &config.vendored["lib"];
    assert_eq!(set.tag, "{name}-{version}");
    assert_eq!(set.archive, "{name}-{version}-{id}.tar.gz");
    assert_eq!(set.build, Vec::<String>::new());
    assert_eq!(set.notes, None);
}

#[test]
fn a_config_with_no_package_and_no_vendored_set_fails() {
    let error = load("runners: {}\n").unwrap_err();
    assert!(
        format!("{error:#}").contains("must declare at least one package, or a vendored set"),
        "{error:#}"
    );
}

#[test]
fn a_vendored_set_without_targets_fails() {
    let error = load(indoc! {"
        vendored:
          lib:
            version: 1.4.0
            dir: out
            files: [lib]
            targets: {}
    "})
    .unwrap_err();
    assert!(
        format!("{error:#}").contains("must declare at least one target"),
        "{error:#}"
    );
}

#[test]
fn a_vendored_set_rejects_what_it_cannot_publish() {
    let base = vendored("");
    let cases = [
        (
            "archive without the target",
            vendored("archive: lib.tar.gz"),
            "must contain {id}",
        ),
        (
            "archive in another format",
            vendored(r#"archive: "{id}.zip""#),
            "must end in .tar.gz",
        ),
        (
            "archive in a directory",
            vendored(r#"archive: "dist/{id}.tar.gz""#),
            "must be one file name",
        ),
        (
            "archive with a typo",
            vendored(r#"archive: "{ids}.tar.gz""#),
            "that is not {name}, {version}, {id}",
        ),
        (
            "tag that varies by target",
            vendored(r#"tag: "lib-{id}""#),
            "that is not {name}, {version}",
        ),
        ("empty tag", vendored(r#"tag: """#), "cannot be empty"),
        (
            "notes outside the repo",
            vendored("notes: ../notes.md"),
            "must stay inside the repository",
        ),
        ("unknown key", vendored("bin: lib"), "bin"),
        (
            "empty version",
            base.replace("version: 1.4.0", r#"version: """#),
            "cannot be empty",
        ),
        (
            "dir outside the repo",
            base.replace("dir: out", "dir: /tmp"),
            "must stay inside the repository",
        ),
        (
            "no files",
            base.replace("files: [lib]", "files: []"),
            "must declare at least one file",
        ),
        (
            "a file outside the repo",
            base.replace("files: [lib]", "files: [../secret]"),
            "must stay inside the repository",
        ),
        (
            "version with a path separator",
            base.replace("version: 1.4.0", "version: 1.4/../../x"),
            "must be one plain name",
        ),
        (
            "target key with a parent step",
            base.replace("linux-x64:", r#""..":"#),
            "must be one plain name",
        ),
        (
            "target key with a path separator",
            base.replace("linux-x64:", "a/b:"),
            "must be one plain name",
        ),
        (
            "set name with a path separator",
            base.replace("  lib:", r#"  "../lib":"#),
            "must be one plain name",
        ),
        (
            "undeclared machine",
            base.replace("runner: linux", "runner: big"),
            r#""big" is not declared in runners (declared: linux)"#,
        ),
    ];
    for (scenario, body, expected) in cases {
        let error = load(&body).expect_err(scenario);
        assert!(
            format!("{error:#}").contains(expected),
            "{scenario}: {error:#}"
        );
    }
}
