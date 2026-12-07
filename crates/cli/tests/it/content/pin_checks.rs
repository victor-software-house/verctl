use indoc::indoc;

use super::{DEMO_CONFIG, Repo, fragment};
use crate::common::Suite;

/// qctl: the README and the skill pin the version, which moves in each
/// pinned line and nowhere else.
fn qctl_repo<'suite>(suite: &'suite Suite, name: &str) -> Repo<'suite> {
    let repo = Repo::new(
        suite,
        name,
        indoc! {r#"
            packages:
              - name: qctl
                path: Cargo.toml
            patterns:
              install:
                match: "cargo install qctl@{version} --locked"
                occurrences: once
              frontmatter:
                match: "version: {version}"
                whole_line: true
                occurrences: once
            pins:
              - file: README.md
                package: qctl
                patterns: [install]
              - file: skills/qctl/SKILL.md
                package: qctl
                patterns: [frontmatter]
        "#},
    );
    repo.write(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "qctl"
            version = "0.6.0"
        "#},
    );
    repo.write(
        "README.md",
        indoc! {"
            # qctl

            Run `cargo install qctl@0.6.0 --locked`.
        "},
    );
    repo.write(
        "skills/qctl/SKILL.md",
        indoc! {"
            ---
            name: qctl
            version: 0.6.0
            ---

            Operate the queue.
        "},
    );
    repo.write(".changeset/feat.md", &fragment("qctl: minor"));
    repo.branch();
    repo
}

#[test]
fn pinned_files_on_the_version_pr_pass() {
    let suite = Suite::new("content-pinned-pass");
    let repo = qctl_repo(&suite, "pass");
    repo.version_step();
    repo.commit();
    assert_eq!(
        repo.read("README.md"),
        indoc! {"
            # qctl

            Run `cargo install qctl@0.7.0 --locked`.
        "}
    );
    assert_eq!(
        repo.read("skills/qctl/SKILL.md"),
        indoc! {"
            ---
            name: qctl
            version: 0.7.0
            ---

            Operate the queue.
        "}
    );
    repo.passes();
}

#[test]
fn a_pinned_file_changed_beyond_its_pins_fails() {
    let suite = Suite::new("content-pinned-extra");
    let repo = qctl_repo(&suite, "extra");
    repo.version_step();
    let readme = repo
        .read("README.md")
        .replace("# qctl", "# qctl, the queue");
    repo.write("README.md", &readme);
    repo.commit();
    repo.fails_naming(&["README.md", "line 1"]);
}

#[test]
fn a_served_file_edited_by_hand_fails() {
    let suite = Suite::new("content-served-hand-edit");
    let repo = Repo::new(&suite, "served", DEMO_CONFIG);
    repo.write(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "0.1.0"
        "#},
    );
    repo.write(
        ".config/templates/mise.toml.jinja",
        indoc! {r#"
            {%- set path = "examples" -%}
            [tools]
            "cargo:demo" = "{{ versions["demo"] }}"
        "#},
    );
    repo.write("examples/mise.toml", "");
    repo.write(".changeset/fix.md", &fragment("demo: patch"));
    repo.branch();
    repo.version_step();
    let served = repo.read("examples/mise.toml");
    assert!(served.contains(r#""0.1.1""#), "{served}");
    repo.write("examples/mise.toml", &served.replace("0.1.1", "0.1.0"));
    repo.commit();
    repo.fails_naming(&["examples/mise.toml", "mise.toml.jinja"]);
}
