use indoc::{formatdoc, indoc};
use rstest::rstest;

use super::load;

const ONE_PACKAGE: &str = indoc! {"
    packages:
      - name: demo
        path: Cargo.toml
"};

#[test]
fn a_proposal_left_out_is_todays_title_and_message() {
    let config = load(ONE_PACKAGE).unwrap();
    assert_eq!(config.proposal.title(), "chore(release): version packages");
    assert_eq!(
        config.proposal.commit_message(),
        "chore(release): version packages"
    );
}

#[test]
fn a_title_alone_is_also_the_commit_message() {
    let config = load(&formatdoc! {"
        {ONE_PACKAGE}proposal:
          title: 'chore: release'
    "})
    .unwrap();
    assert_eq!(config.proposal.title(), "chore: release");
    assert_eq!(config.proposal.commit_message(), "chore: release");
}

#[test]
fn an_empty_title_and_message_are_unset() {
    let config = load(&formatdoc! {"
        {ONE_PACKAGE}proposal:
          title: ''
          commit_message: ''
    "})
    .unwrap();
    assert_eq!(config.proposal.title(), "chore(release): version packages");
    assert_eq!(
        config.proposal.commit_message(),
        "chore(release): version packages"
    );
}

#[test]
fn a_commit_message_differs_from_the_title() {
    let config = load(&formatdoc! {"
        {ONE_PACKAGE}proposal:
          title: 'chore: release'
          commit_message: 'chore: release [skip ci]'
    "})
    .unwrap();
    assert_eq!(config.proposal.title(), "chore: release");
    assert_eq!(config.proposal.commit_message(), "chore: release [skip ci]");
}

#[rstest]
#[case(" release")]
#[case("")]
#[case(" ~")]
#[case(" null")]
fn a_version_label_is_refused_with_what_to_do(#[case] value: &str) {
    let error = load(&formatdoc! {"
        {ONE_PACKAGE}prepare:
          version_label:{value}
    "})
    .unwrap_err();
    let error = format!("{error:#}");
    assert!(
        error.contains(
            "prepare.version_label is removed: the Version PR is no longer labeled; delete this key"
        ),
        "{value:?}: {error}"
    );
}

/// A misspelled key under a package, whether its own or a flattened
/// driver field, fails the load and names the key and the package.
#[rstest]
#[case::publisher_typo(
    "publsher: none",
    r#".config/ver.yaml:2:3: packages: package "demo" has a key verctl does not read: publsher; check the spelling"#,
)]
#[case::format_typo(
    "foramt: toml",
    r#".config/ver.yaml:2:3: packages: package "demo" has a key verctl does not read: foramt; check the spelling"#,
)]
#[case::keys_typo(
    indoc! {"
        keys: [package.version]
            kes: [x]"},
    r#".config/ver.yaml:2:3: packages: package "demo" has a key verctl does not read: kes; check the spelling"#,
)]
fn an_unknown_key_under_a_package_fails(#[case] line: &str, #[case] expected: &str) {
    let error = load(&formatdoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            {line}
    "})
    .unwrap_err();
    assert_eq!(format!("{error:#}"), expected);
}

#[test]
fn known_package_and_driver_keys_load() {
    load(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            format: toml
            keys: [package.version]
            publisher: none
    "})
    .unwrap();
}

#[test]
fn an_unknown_key_under_a_pin_fails() {
    let error = load(&formatdoc! {"
        {ONE_PACKAGE}pins:
          - file: README.md
            package: demo
            tool: github:acme/demo
            pattern: [readme]
    "})
    .unwrap_err();
    assert!(format!("{error:#}").contains("pattern"), "{error:#}");
}

#[test]
fn an_unknown_key_under_a_pattern_fails() {
    let error = load(&formatdoc! {"
        {ONE_PACKAGE}patterns:
          readme:
            match: 'demo@{{version}} in CI'
            ocurrences: many
        pins:
          - file: README.md
            package: demo
            patterns: [readme]
    "})
    .unwrap_err();
    assert!(format!("{error:#}").contains("ocurrences"), "{error:#}");
}

#[test]
fn an_unknown_key_under_prepare_fails() {
    let error = load(&formatdoc! {"
        {ONE_PACKAGE}prepare:
          stages: [docs]
    "})
    .unwrap_err();
    assert!(format!("{error:#}").contains("stages"), "{error:#}");
}

#[test]
fn an_unknown_key_under_proposal_fails() {
    let error = load(&formatdoc! {"
        {ONE_PACKAGE}proposal:
          label: release
    "})
    .unwrap_err();
    assert!(format!("{error:#}").contains("label"), "{error:#}");
}
