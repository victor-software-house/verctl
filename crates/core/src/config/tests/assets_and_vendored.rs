use indoc::{formatdoc, indoc};

use super::super::*;
use super::{PACKAGE, load};

/// Every rule the schema declares, each naming what a repo has to fix.
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one case per rule; a table, not logic"
)]
fn a_config_that_breaks_a_rule_stops_the_load() {
    let cases = [
        (
            "an id no patterns section declares",
            formatdoc! {r#"
                {PACKAGE}
                patterns:
                  install:
                    match: "demo@{{version}} --"

                pins:
                  - file: README.md
                    package: demo
                    patterns: [install, instal]
            "#},
            "pins[0].pattern_ids: no patterns.instal",
        ),
        (
            "the same id listed twice",
            formatdoc! {r#"
                {PACKAGE}
                patterns:
                  install:
                    match: "demo@{{version}} --"

                pins:
                  - file: README.md
                    package: demo
                    patterns: [install, install]
            "#},
            r#"pins[0].pattern_ids: lists "install" twice"#,
        ),
        (
            "a pattern no pin lists",
            formatdoc! {r#"
                {PACKAGE}
                patterns:
                  install:
                    match: "demo@{{version}} --"
                  orphan:
                    match: "old@{{version}} --"

                pins:
                  - file: README.md
                    package: demo
                    patterns: [install]
            "#},
            r#"patterns: "orphan" is declared and no pin lists it"#,
        ),
        (
            "a pin with nothing to rewrite",
            formatdoc! {"
                {PACKAGE}
                pins:
                  - file: README.md
                    package: demo
            "},
            "pins[0].pattern_ids: needs a tool or a pattern to rewrite",
        ),
        (
            "a spelling with nowhere to put the version",
            formatdoc! {r#"
                {PACKAGE}
                patterns:
                  install:
                    match: "demo@1.2.3"

                pins:
                  - file: README.md
                    package: demo
                    patterns: [install]
            "#},
            "patterns: install: match says {version} 0 times",
        ),
        (
            "a pin reaching out of the repository",
            formatdoc! {r#"
                {PACKAGE}
                patterns:
                  install:
                    match: "demo@{{version}} --"

                pins:
                  - file: ../elsewhere/README.md
                    package: demo
                    patterns: [install]
            "#},
            "pins[0].file: must stay inside the repository",
        ),
        (
            "a pin naming an undeclared package",
            formatdoc! {r#"
                {PACKAGE}
                patterns:
                  install:
                    match: "demo@{{version}} --"

                pins:
                  - file: README.md
                    package: ghost
                    patterns: [install]
            "#},
            r#"pins[0].package: "ghost" is not a declared package"#,
        ),
        (
            "a machine no label can find",
            formatdoc! {"
                {PACKAGE}
                runners:
                  ghost:
                    labels: []
            "},
            "runners.ghost.labels: must declare at least one label",
        ),
        (
            "a suffix that makes every file a template",
            formatdoc! {r#"
                {PACKAGE}
                templates:
                  suffix: ""
            "#},
            "templates.suffix: cannot be empty — it is what marks a file",
        ),
        (
            "a tag template naming a placeholder that does not exist",
            formatdoc! {r#"
                {PACKAGE}
                tags:
                  template: "v{{ver}}"
            "#},
            "tags.template: names {ver}, and the only placeholders are {version} and {name}",
        ),
        (
            "a tag template with no placeholder",
            formatdoc! {r#"
                {PACKAGE}
                tags:
                  template: "latest"
            "#},
            "tags.template: has no placeholder",
        ),
        (
            "a tag template with only the package name",
            formatdoc! {r#"
                {PACKAGE}
                tags:
                  template: "{{name}}"
            "#},
            "tags.template: must say {version}",
        ),
        (
            "an empty tag template",
            formatdoc! {r#"
                {PACKAGE}
                tags:
                  template: ""
            "#},
            "tags.template: cannot be empty",
        ),
        (
            "a tag template with a leftover brace",
            formatdoc! {r#"
                {PACKAGE}
                tags:
                  template: "v{{version}}}}"
            "#},
            "tags.template: has a '{' or '}' that is not {version} or {name}",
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

/// The package config followed by `section`, an `assets` mapping.
fn assets(section: &str) -> String {
    format!("{PACKAGE}{section}")
}

#[test]
fn asset_files_are_packed_from_their_dir() {
    let config = load(&assets(indoc! {"
        assets:
          dir: target/{triple}/release
          files: [demo, demod, LICENSE]
          linux-x64: {}
    "}))
    .unwrap();
    let recipe = config.assets.unwrap();
    assert_eq!(recipe.dir, Some(PathBuf::from("target/{triple}/release")));
    assert_eq!(
        recipe.files,
        [
            PathBuf::from("demo"),
            PathBuf::from("demod"),
            PathBuf::from("LICENSE")
        ]
    );
    assert_eq!(recipe.targets.keys().collect::<Vec<_>>(), ["linux-x64"]);
}

#[test]
fn a_target_lists_its_own_files() {
    let config = load(&assets(indoc! {"
        assets:
          dir: out/{triple}
          darwin-arm64:
            files: [proof]
          linux-x64:
            files: [bench, proof]
    "}))
    .unwrap();
    let recipe = config.assets.unwrap();
    assert_eq!(recipe.files, Vec::<PathBuf>::new());
    assert_eq!(
        recipe.targets["darwin-arm64"].files,
        Some(vec![PathBuf::from("proof")])
    );
    assert_eq!(
        recipe.targets["linux-x64"].files,
        Some(vec![PathBuf::from("bench"), PathBuf::from("proof")])
    );
}

#[test]
fn asset_files_reject_what_they_cannot_pack() {
    let cases = [
        (
            "dir without files",
            indoc! {"
                assets:
                  dir: out
                  linux-x64: {}
            "},
            "must come with files",
        ),
        (
            "dir with no files",
            indoc! {"
                assets:
                  dir: out
                  files: []
                  linux-x64: {}
            "},
            "must come with files",
        ),
        (
            "files without dir",
            indoc! {"
                assets:
                  files: [demo]
                  linux-x64: {}
            "},
            "must come with dir",
        ),
        (
            "binary beside files",
            indoc! {"
                assets:
                  binary: out/{bin}
                  dir: out
                  files: [demo]
                  linux-x64: {}
            "},
            "list the binary in files",
        ),
        (
            "dir outside the repo",
            indoc! {"
                assets:
                  dir: /tmp
                  files: [demo]
                  linux-x64: {}
            "},
            "must stay inside the repository",
        ),
        (
            "a file outside the repo",
            indoc! {"
                assets:
                  dir: out
                  files: [../secret]
                  linux-x64: {}
            "},
            "must stay inside the repository",
        ),
    ];
    assert_asset_rejections(&cases);
}

fn assert_asset_rejections(cases: &[(&str, &str, &str)]) {
    for &(scenario, section, expected) in cases {
        let error = load(&assets(section)).expect_err(scenario);
        assert!(
            format!("{error:#}").contains(expected),
            "{scenario}: {error:#}"
        );
    }
}

#[test]
fn asset_target_files_reject_what_they_cannot_pack() {
    let cases = [
        (
            "target files without dir",
            indoc! {"
                assets:
                  linux-x64:
                    files: [demo]
            "},
            "assets.linux-x64.files: must come with assets.dir",
        ),
        (
            "an empty target list",
            indoc! {"
                assets:
                  dir: out
                  files: [demo]
                  linux-x64:
                    files: []
            "},
            "assets.linux-x64.files: must declare at least one file",
        ),
        (
            "binary beside target files",
            indoc! {"
                assets:
                  binary: out/{bin}
                  darwin-arm64: {}
                  linux-x64:
                    files: [demo]
            "},
            "assets.binary: must be omitted when assets.linux-x64.files lists what the tarball contains",
        ),
        (
            "a target file outside the repo",
            indoc! {"
                assets:
                  dir: out
                  linux-x64:
                    files: [../secret]
            "},
            "assets.linux-x64.files[0]: must stay inside the repository",
        ),
        (
            "dir with a target that lists no files",
            indoc! {"
                assets:
                  dir: out
                  darwin-arm64: {}
                  linux-x64:
                    files: [demo]
            "},
            "must come with files",
        ),
    ];
    assert_asset_rejections(&cases);
}

/// The targets map is flattened under `assets`, so the file has no
/// `targets` key. The problem names the path the file contains and sits on
/// the line of `files`, the sixth after the three package lines.
#[test]
fn an_asset_target_problem_sits_on_its_own_line() {
    let error = load(&assets(indoc! {"
        assets:
          linux-x64:
            files: [demo]
    "}))
    .expect_err("target files without dir");
    assert!(
        format!("{error:#}")
            .contains(".config/ver.yaml:6:12: assets.linux-x64.files: must come with assets.dir"),
        "{error:#}"
    );
}
