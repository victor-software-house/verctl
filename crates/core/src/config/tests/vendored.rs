use indoc::{formatdoc, indoc};
use rstest::rstest;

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

#[rstest]
#[case::archive_without_target("archive: lib.tar.gz", "must contain {id}")]
#[case::archive_in_another_format(r#"archive: "{id}.zip""#, "must end in .tar.gz")]
#[case::archive_in_a_directory(r#"archive: "dist/{id}.tar.gz""#, "must be one file name")]
#[case::archive_with_a_typo(r#"archive: "{ids}.tar.gz""#, "that is not {name}, {version}, {id}")]
#[case::tag_varying_by_target(r#"tag: "lib-{id}""#, "that is not {name}, {version}")]
#[case::empty_tag(r#"tag: """#, "cannot be empty")]
#[case::notes_outside_repo("notes: ../notes.md", "must stay inside the repository")]
#[case::unknown_key("bin: lib", "bin")]
fn a_vendored_set_rejects_invalid_extra_keys(#[case] extra: &str, #[case] expected: &str) {
    let error = load(&vendored(extra)).expect_err(expected);
    assert!(
        format!("{error:#}").contains(expected),
        "{extra}: {error:#}"
    );
}

#[rstest]
#[case::empty_version("version: 1.4.0", r#"version: """#, "cannot be empty")]
#[case::dir_outside_repo("dir: out", "dir: /tmp", "must stay inside the repository")]
#[case::no_files("files: [lib]", "files: []", "must declare at least one file")]
#[case::file_outside_repo(
    "files: [lib]",
    "files: [../secret]",
    "must stay inside the repository"
)]
#[case::version_with_path_separator(
    "version: 1.4.0",
    "version: 1.4/../../x",
    "must be one plain name"
)]
#[case::target_key_with_parent_step("linux-x64:", r#""..":"#, "must be one plain name")]
#[case::target_key_with_path_separator("linux-x64:", "a/b:", "must be one plain name")]
#[case::set_name_with_path_separator("  lib:", r#"  "../lib":"#, "must be one plain name")]
#[case::undeclared_machine(
    "runner: linux",
    "runner: big",
    r#""big" is not declared in runners (declared: linux)"#
)]
fn a_vendored_set_rejects_invalid_fields(
    #[case] from: &str,
    #[case] to: &str,
    #[case] expected: &str,
) {
    let body = vendored("").replace(from, to);
    let error = load(&body).expect_err(expected);
    assert!(
        format!("{error:#}").contains(expected),
        "{from} -> {to}: {error:#}"
    );
}
