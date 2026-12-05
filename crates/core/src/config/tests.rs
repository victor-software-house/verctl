use indoc::{formatdoc, indoc};
use rstest::rstest;
use verctl_test_support::{SnapshotScope, Suite};

use super::*;
use crate::asset_rules;

/// A whole config, so what is under test is what a repo actually writes.
fn load(body: &str) -> Result<Config> {
    Config::parse(body)
}

/// The one package every fixture below needs, and nothing else.
const PACKAGE: &str = indoc! {"
    packages:
      - name: demo
        path: Cargo.toml
"};

/// `publisher: none` uploads nothing, so a registry or an upload command
/// beside it fails the load instead of being ignored.
#[test]
fn a_release_only_package_names_no_registry() {
    let config = load(indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publisher: none
    "})
    .unwrap();
    assert_eq!(config.packages[0].publisher.as_deref(), Some("none"));
    let error = load(&formatdoc! {r#"
        {PACKAGE}
        publishers:
          none:
            argv: ["true"]
    "#})
    .expect_err("publishers.none is reserved");
    assert!(
        format!("{error:#}").contains("publishers.none is reserved"),
        "{error:#}"
    );
    for extra in ["registry: crates-io", "publish: [cargo, publish]"] {
        let error = load(&formatdoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                publisher: none
                {extra}
        "})
        .expect_err(extra);
        assert!(
            format!("{error:#}").contains("has publisher: none"),
            "{extra}: {error:#}"
        );
    }
}

/// `packslip` is a mapping of `manifest`, `attest` and `pubkey`, and the
/// path form it replaced fails with the mapping to write.
#[test]
fn packslip_is_a_mapping_and_the_path_form_shows_it() {
    let with = |packslip: &str| {
        load(&formatdoc! {"
            {PACKAGE}
            assets:
              linux-x64: {{}}
            packslip: {packslip}
        "})
    };
    let both = with("{ manifest: .config/packslip.toml, attest: link }").unwrap();
    let both = both.packslip.expect("packslip");
    assert_eq!(
        both.manifest.as_deref(),
        Some(Path::new(".config/packslip.toml"))
    );
    assert_eq!(both.attest, Attest::Link);
    let off = with("{ attest: false }")
        .unwrap()
        .packslip
        .expect("packslip");
    assert_eq!((off.manifest, off.attest), (None, Attest::False));
    let empty = with("{}").unwrap().packslip.expect("packslip");
    assert_eq!(
        (empty.manifest, empty.attest, empty.pubkey),
        (None, Attest::True, None)
    );
    let keyed = with("{ pubkey: RWQexample }")
        .unwrap()
        .packslip
        .expect("packslip");
    assert_eq!(keyed.pubkey.as_deref(), Some("RWQexample"));
    let report = format!(
        "{:#}",
        with(".config/packslip.toml").expect_err("path form")
    );
    assert!(
        report.contains("packslip: { manifest: .config/packslip.toml }"),
        "{report}"
    );
}

/// A `pubkey` with no text in it fails the load, naming the field.
#[test]
fn a_blank_pubkey_fails_the_load() {
    let reports: Vec<String> = ["''", "'  '"]
        .into_iter()
        .map(|blank| {
            let error = load(&formatdoc! {"
                {PACKAGE}
                assets:
                  linux-x64: {{}}
                packslip: {{ pubkey: {blank} }}
            "})
            .expect_err(blank);
            format!("{blank}: {error:#}")
        })
        .collect();
    insta::assert_snapshot!(reports.join("\n"), @"
    '': .config/ver.yaml:7:21: packslip.pubkey: cannot be empty — it is the line of the release.pub that `packslip keygen` wrote
    '  ': .config/ver.yaml:7:21: packslip.pubkey: cannot be empty — it is the line of the release.pub that `packslip keygen` wrote
    ");
}

/// An `attest` that is not `true`, `link`, or `false` names the field and
/// the three values.
#[test]
fn an_unknown_attest_mode_names_the_three_values() {
    let reports: Vec<String> = [
        indoc! {"
            assets:
              linux-x64: {}
            packslip: { attest: maybe }
        "},
        indoc! {"
            assets:
              attest: maybe
              linux-x64: {}
        "},
    ]
    .into_iter()
    .map(|snippet| {
        let error = load(&format!("{PACKAGE}{snippet}")).expect_err("maybe is no mode");
        format!("{error:#}")
    })
    .collect();
    insta::assert_snapshot!(reports.join("\n"), @r#"
    .config/ver.yaml:6:21: attest must be true, link, or false, not "maybe"
    .config/ver.yaml:5:11: attest must be true, link, or false, not "maybe"
    "#);
}

/// A target's `packslip` table is kept as written, and renders as TOML.
#[test]
fn a_target_packslip_table_is_kept_unread() {
    let config = load(&formatdoc! {r#"
        {PACKAGE}
        assets:
          darwin-arm64:
            packslip:
              requires: {{ os_min: "11.0" }}
    "#})
    .unwrap();
    let table = config.assets.expect("assets").targets["darwin-arm64"]
        .packslip
        .clone();
    assert_eq!(table.to_string(), "requires = { os_min = \"11.0\" }\n");
}

/// A target that sets no `packslip` has an empty table.
#[test]
fn a_target_without_a_packslip_table_has_an_empty_one() {
    let config = load(&formatdoc! {"
        {PACKAGE}
        assets:
          linux-x64: {{}}
    "})
    .unwrap();
    let table = &config.assets.expect("assets").targets["linux-x64"].packslip;
    assert_eq!(table.entries().count(), 0);
}

/// The tarball's `path` is verctl's to write, and TOML has no null.
#[test]
fn a_target_packslip_table_refuses_a_path_and_a_null() {
    for (key, said) in [
        ("path: elsewhere.tar.gz", "packslip.path"),
        ("requires: ~", "null has no TOML form"),
    ] {
        let error = load(&formatdoc! {"
            {PACKAGE}
            assets:
              darwin-arm64:
                packslip:
                  {key}
        "})
        .expect_err(key);
        let report = format!("{error:#}");
        assert!(report.contains(said), "{key}: {report}");
    }
}

/// A candidate tag is lowercase letters. Another spelling fails the load,
/// naming the package and the field.
#[test]
fn a_prerelease_is_lowercase_letters() {
    for tag in ["rc", "alpha", "beta", "next", "canary"] {
        let config = load(&formatdoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                prerelease: {tag}
        "})
        .expect(tag);
        let spec = config.find("demo").expect("demo");
        assert_eq!(spec.prerelease.as_ref().map(Prerelease::as_str), Some(tag));
    }
    let rejected: Vec<String> = ["rc1", "RC", "rc.1", "1", "x", "latest", r#""""#]
        .into_iter()
        .map(|tag| {
            let error = load(&formatdoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    prerelease: {tag}
            "})
            .expect_err(tag);
            format!("{tag}: {error:#}")
        })
        .collect();
    insta::assert_snapshot!(rejected.join("\n"), @r#"
    rc1: .config/ver.yaml:2:3: packages: package "demo" has prerelease "rc1", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals
    RC: .config/ver.yaml:2:3: packages: package "demo" has prerelease "RC", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals
    rc.1: .config/ver.yaml:2:3: packages: package "demo" has prerelease "rc.1", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals
    1: .config/ver.yaml:2:3: packages: package "demo" has prerelease "1", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals
    x: .config/ver.yaml:2:3: packages: package "demo" has prerelease "x", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals
    latest: .config/ver.yaml:2:3: packages: package "demo" has prerelease "latest", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals
    "": .config/ver.yaml:2:3: packages: package "demo" has prerelease "", which is not a tag; a prerelease tag is lowercase ASCII letters only, such as rc, beta, or next; never x, which npm reads as a version range, and never latest, which every plain install resolves; remove digits, dots, and capitals
    "#);
}

/// `marker: true` already marks where the version is. A driver beside it
/// fails the load instead of being ignored. `after` still applies.
#[test]
fn a_marker_names_no_driver() {
    for extra in [
        "driver: cargo",
        "format: toml",
        "keys: [project.version]",
        "read: [cat]",
        "write: [cat]",
    ] {
        let error = load(&formatdoc! {"
            packages:
              - name: ci
                path: ci.yml
                marker: true
                {extra}
        "})
        .expect_err(extra);
        assert!(
            format!("{error:#}").contains("has marker: true"),
            "{extra}: {error:#}"
        );
    }
    load(indoc! {"
        packages:
          - name: ci
            path: ci.yml
            marker: true
            after: mise run render
    "})
    .expect("after runs beside a marker");
}

/// No stock recipe uploads to the Python Package Index, so a Python
/// package names its publisher, or `none`, before anything is released.
#[test]
fn a_python_package_names_its_publisher() {
    let error = load(indoc! {"
        packages:
          - name: demo
            path: pyproject.toml
    "})
    .expect_err("no publisher");
    assert!(
        format!("{error:#}").contains("needs a publisher"),
        "{error:#}"
    );
    for named in [
        "publisher: none",
        "publish: [uv, publish]",
        "publisher: pypi",
    ] {
        load(&formatdoc! {"
            packages:
              - name: demo
                path: pyproject.toml
                {named}
            publishers:
              pypi:
                argv: [uv, publish]
        "})
        .unwrap_or_else(|error| panic!("{named}: {error:#}"));
    }
    load(indoc! {"
        packages:
          - name: demo
            path: pyproject.toml
        publishers:
          demo:
            argv: [uv, publish]
    "})
    .expect("a publishers entry under the package name");
}

/// A `path` is relative to the repository, not to the directory the
/// declarations happen to sit in, so `.config` never lands in front of it.
#[test]
fn the_root_is_the_directory_holding_the_config_dir() {
    let cases = [
        (".config/ver.toml", "."),
        (".config/ver.yaml", "."),
        ("crates/foo/.config/ver.toml", "crates/foo"),
        ("/srv/repo/.config/ver.toml", "/srv/repo"),
        ("ver.toml", "."),
        ("/tmp/scratch/ver.yaml", "/tmp/scratch"),
    ];
    for (config, expected) in cases {
        assert_eq!(root_of(Path::new(config)), Path::new(expected), "{config}");
    }
}

/// Every arity a repo can write, in the spelling it writes it.
#[test]
fn every_occurrence_form_parses_and_means_what_it_says() {
    let config = load(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/config/occurrences.yaml"
    )))
    .unwrap();
    let allowed: Vec<Vec<usize>> = config.pins[0]
        .patterns
        .iter()
        .map(|pattern| (0..4).filter(|n| pattern.occurrences.allows(*n)).collect())
        .collect();
    assert_eq!(
        allowed,
        [
            vec![1],       // omitted: exactly once
            vec![1],       // once
            vec![1, 2, 3], // many
            vec![0],       // never
            vec![2],       // exactly 2
            vec![2, 3],    // at least 2
        ]
    );
}

/// A section verctl does not know is a typo. A typo that loads is a
/// release that does none of what the section was meant to do.
#[test]
fn a_misspelled_section_stops_the_load() {
    let error = load(&formatdoc! {r#"
        {PACKAGE}
        pattern:
          install:
            match: "demo@{{version}} --"
    "#})
    .expect_err("pattern is not a section");
    assert!(format!("{error:#}").contains("pattern"), "{error:#}");
}

/// A bound is one key and its number. A second key means the arity was
/// mistyped, and falling through to whichever variant the first key
/// satisfies would pin a count nobody wrote.
#[test]
fn a_bound_with_a_second_key_is_not_the_bound_it_starts_with() {
    let error = load(&formatdoc! {r#"
        {PACKAGE}
        patterns:
          wrong:
            match: "a@{{version}} --"
            occurrences: {{exactly: 2, at_leats: 3}}

        pins:
          - file: README.md
            package: demo
            patterns: [wrong]
    "#})
    .expect_err("at_leats is not a key");
    assert!(format!("{error:#}").contains(ARITY), "{error:#}");
}

/// A count that is not a whole number is the same mistake as a wrong
/// key. It is reported in the same words instead of serde's.
#[test]
fn a_bound_with_a_bad_count_names_the_arity() {
    for count in ["-1", "many"] {
        let error = load(&formatdoc! {r#"
            {PACKAGE}
            patterns:
              wrong:
                match: "a@{{version}} --"
                occurrences: {{exactly: {count}}}

            pins:
              - file: README.md
                package: demo
                patterns: [wrong]
        "#})
        .expect_err("the count is not a whole number");
        assert!(format!("{error:#}").contains(ARITY), "{count}: {error:#}");
    }
}

#[test]
fn an_unknown_arity_is_not_silently_a_default() {
    let broken = load(&formatdoc! {r#"
        {PACKAGE}
        patterns:
          wrong:
            match: "a@{{version}} --"
            occurrences: sometimes

        pins:
          - file: README.md
            package: demo
            patterns: [wrong]
    "#});
    let error = broken.expect_err("unknown occurrences");
    insta::assert_snapshot!(
        format!("{error:#}"),
        @".config/ver.yaml:8:18: must be once, many, never, {exactly: N}, or {at_least: N}"
    );
}

/// One spelling, named once, carried by two files: what ids are for.
#[test]
fn one_named_pattern_serves_every_file_that_lists_it() {
    let config = load(&formatdoc! {r#"
        {PACKAGE}
        patterns:
          install:
            match: "demo@{{version}} --"
          mention:
            match: "v{{version}} --"
            occurrences: many

        pins:
          - file: README.md
            package: demo
            patterns: [install, mention]
          - file: docs/install.md
            package: demo
            patterns: [install]
    "#})
    .unwrap();
    let carried: Vec<Vec<&str>> = config
        .pins
        .iter()
        .map(|pin| {
            pin.patterns
                .iter()
                .map(|pattern| pattern.r#match.as_str())
                .collect()
        })
        .collect();
    assert_eq!(
        carried,
        [
            vec!["demo@{version} --", "v{version} --"],
            vec!["demo@{version} --"]
        ],
        "each file carries the patterns it lists, in the order it lists them"
    );
}

/// Each side of `{version}` needs text a version cannot contain, or the
/// line under `whole_line`. Every refusal names the pattern and the side.
#[test]
fn a_pattern_marks_where_the_version_starts_and_ends() {
    let only = "contains only digits, '.', '-', and '+'";
    let cases = [
        ("name-{version}.tar.gz", false, None),
        ("download/v{version}-linux", false, None),
        ("v{version}.tar", false, None),
        ("demo@{version} --", false, None),
        ("`demo@{version}`", false, None),
        ("verctl-{version}", true, None),
        ("version: {version}", true, None),
        ("{version}", true, None),
        (
            "{version}",
            false,
            Some("nothing before {version}".to_owned()),
        ),
        (
            "verctl-{version}",
            false,
            Some("nothing after {version}".to_owned()),
        ),
        (
            "version: {version}",
            false,
            Some("skill: nothing after {version}".to_owned()),
        ),
        (
            "verctl@{version}.",
            false,
            Some(format!(r#""." after {{version}} {only}"#)),
        ),
        (
            "v{version}-",
            false,
            Some(format!(r#""-" after {{version}} {only}"#)),
        ),
        (
            "v{version}+",
            false,
            Some(format!(r#""+" after {{version}} {only}"#)),
        ),
        (
            "-{version}",
            false,
            Some(format!(r#""-" before {{version}} {only}"#)),
        ),
        (
            "{version}.1",
            false,
            Some("nothing before {version}".to_owned()),
        ),
        (
            "{version}.1",
            true,
            Some(format!(r#"".1" after {{version}} {only}"#)),
        ),
        (
            "version: {version}-",
            true,
            Some(format!(r#""-" after {{version}} {only}"#)),
        ),
    ];
    assert_bounds(cases);
}

/// A digit, or a `.` and a digit, next to `{version}` lets a longer version
/// match in part, whatever the rest of the literal contains.
#[test]
fn a_digit_next_to_the_version_leaves_the_side_open() {
    let near = "puts a digit, or a '.' and a digit, next to the version";
    assert_bounds([
        ("v{version}.tar", false, None),
        ("v{version}-1x", false, None),
        (
            "v{version}.5x",
            false,
            Some(format!(r#"".5x" after {{version}} {near}"#)),
        ),
        (
            "v{version}1x",
            false,
            Some(format!(r#""1x" after {{version}} {near}"#)),
        ),
        (
            "x1.{version}-linux",
            false,
            Some(format!(r#""x1." before {{version}} {near}"#)),
        ),
        (
            "x1{version}-linux",
            false,
            Some(format!(r#""x1" before {{version}} {near}"#)),
        ),
        (
            "{version}.1x",
            true,
            Some(format!(r#"".1x" after {{version}} {near}"#)),
        ),
    ]);
}

/// Loads one `skill` pattern per case and checks that it loads, or that
/// the refusal names the needle.
fn assert_bounds<const N: usize>(cases: [(&str, bool, Option<String>); N]) {
    for (text, whole_line, refusal) in cases {
        let loaded = load(&formatdoc! {"
            {PACKAGE}
            patterns:
              skill:
                match: '{text}'
                whole_line: {whole_line}

            pins:
              - file: README.md
                package: demo
                patterns: [skill]
        "});
        match (loaded, refusal) {
            (Ok(_), None) => {}
            (Err(error), Some(needle)) => {
                let report = format!("{error:#}");
                assert!(report.contains(needle.as_str()), "{text}: {report}");
            }
            (outcome, _) => panic!("{text} (whole_line: {whole_line}): {outcome:?}"),
        }
    }
}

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
#[test]
fn an_unknown_key_under_a_package_fails() {
    let reports: Vec<String> = [
        "publsher: none",
        "foramt: toml",
        indoc! {"
            keys: [package.version]
                kes: [x]"},
    ]
    .into_iter()
    .map(|line| {
        let error = load(&formatdoc! {"
            packages:
              - name: demo
                path: Cargo.toml
                {line}
        "})
        .unwrap_err();
        format!("{error:#}")
    })
    .collect();
    insta::assert_snapshot!(reports.join("\n"), @r#"
    .config/ver.yaml:2:3: packages: package "demo" has a key verctl does not read: publsher; check the spelling
    .config/ver.yaml:2:3: packages: package "demo" has a key verctl does not read: foramt; check the spelling
    .config/ver.yaml:2:3: packages: package "demo" has a key verctl does not read: kes; check the spelling
    "#);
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
#[test]
fn options_are_checked_against_the_publisher_at_load() {
    for (yaml, message) in [
        (
            indoc! {"
                packages:
                  - name: web
                    path: package.json
                    publish:
                      verify: false
            "},
            r#"package "web": bun has no publish option "verify"; its options are: access, auth, provenance"#,
        ),
        (
            indoc! {"
                packages:
                  - name: web
                    path: package.json
                    publish:
                      provenance: maybe
            "},
            r#"package "web": publish.provenance is true, false, or "auto""#,
        ),
        (
            indoc! {"
                packages:
                  - name: web
                    path: package.json
                    publish:
                      auth: magic
            "},
            r#"package "web": publish.auth is "auto", "token", or "oidc""#,
        ),
        (
            indoc! {"
                packages:
                  - name: web
                    path: package.json
                    publish:
                      access: internal
            "},
            r#"package "web": publish.access is "public" or "restricted""#,
        ),
        (
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    publish:
                      allow_dirty: true
            "},
            r#"package "demo": cargo has no publish option "allow_dirty"; its options are: verify"#,
        ),
        (
            indoc! {"
                packages:
                  - name: demo
                    path: Cargo.toml
                    publish:
                      verify: no thanks
            "},
            r#"package "demo": publish.verify is true or false"#,
        ),
        (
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
        ),
    ] {
        let error = load(yaml).unwrap_err();
        assert!(format!("{error:#}").contains(message), "{error:#}");
    }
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
#[test]
fn owners_default_to_the_top_level_list() {
    let config = with_owners("owners: [any-victor]", "").unwrap();
    for name in ["core", "app"] {
        let package = config.find(name).unwrap();
        assert_eq!(
            config.owners_of(package),
            Some(["any-victor".to_owned()].as_slice()),
            "{name}"
        );
    }
    let config = with_owners("owners: [any-victor]", "owners: [any-victor, alice]").unwrap();
    assert_eq!(
        config.owners_of(config.find("app").unwrap()),
        Some(["any-victor".to_owned(), "alice".to_owned()].as_slice())
    );
    assert_eq!(
        config.owners_of(config.find("core").unwrap()),
        Some(["any-victor".to_owned()].as_slice())
    );
    let config = with_owners("", "").unwrap();
    assert_eq!(config.owners_of(config.find("app").unwrap()), None);
}

/// An empty list or a login listed twice fails the load and names the
/// field, at the top level and on a package.
#[test]
fn an_empty_or_repeated_owners_list_fails_naming_the_field() {
    for (top, app, expected) in [
        (
            "owners: []",
            "",
            "owners: must list at least one crates.io login",
        ),
        (
            "owners: [any-victor, any-victor]",
            "",
            r#"owners: lists "any-victor" twice"#,
        ),
        (
            "",
            "owners: []",
            "packages[app].owners must list at least one crates.io login",
        ),
        (
            "owners: [any-victor]",
            "owners: [alice, alice]",
            r#"packages[app].owners lists "alice" twice"#,
        ),
    ] {
        let error = format!("{:#}", with_owners(top, app).unwrap_err());
        assert!(error.contains(expected), "{top} {app}: {error}");
    }
}

/// `release_workflow` is `release.yml` when omitted, takes another file
/// name, and refuses a path or a file that is not a workflow, naming the
/// field.
#[test]
fn release_workflow_is_a_workflow_file_name() {
    assert_eq!(load(PACKAGE).unwrap().release_workflow, "release.yml");
    for name in ["self-release.yml", "publish.yaml"] {
        let config = load(&formatdoc! {"
            {PACKAGE}release_workflow: {name}
        "})
        .unwrap();
        assert_eq!(config.release_workflow, name);
    }
    for (name, problem) in [
        (
            ".github/workflows/release.yml",
            "be a file name under .github/workflows/",
        ),
        (
            "release.toml",
            "name a workflow file, ending in .yml or .yaml",
        ),
        (r#""""#, "be a file name under .github/workflows/"),
    ] {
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
}

/// `release_checks` is `[registry, trust]` when omitted, takes `[]` and
/// any one name, and refuses a name listed twice or one release does not
/// run, naming the field.
#[test]
fn release_checks_name_the_checks_release_runs() {
    assert_eq!(
        load(PACKAGE).unwrap().release_checks,
        [ReleaseCheck::Registry, ReleaseCheck::Trust]
    );
    for (list, expected) in [
        ("[]", [].as_slice()),
        ("[registry]", [ReleaseCheck::Registry].as_slice()),
        (
            "[trust, registry]",
            [ReleaseCheck::Trust, ReleaseCheck::Registry].as_slice(),
        ),
    ] {
        let config = load(&formatdoc! {"
            {PACKAGE}release_checks: {list}
        "})
        .unwrap();
        assert_eq!(config.release_checks, expected, "{list}");
    }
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
    let error = format!(
        "{:#}",
        load(&formatdoc! {"
            {PACKAGE}release_checks: [versions]
        "})
        .unwrap_err()
    );
    for name in ["release_checks", "versions", "registry", "trust"] {
        assert!(error.contains(name), "{name}: {error}");
    }
}

#[test]
fn asset_formats_and_names_load_and_validate() {
    let config = load(&formatdoc! {"
        {PACKAGE}assets:
          linux-x64: {{}}
          darwin-arm64:
            format: zip
          macos-pkg:
            format: raw
            file: build/App.pkg
          external-pkg:
            format: raw
            external: true
            name: Other.pkg
    "})
    .unwrap();
    let targets = &config.assets.as_ref().unwrap().targets;
    assert_eq!(targets["linux-x64"].format, AssetFormat::TarGz);
    assert_eq!(targets["darwin-arm64"].format, AssetFormat::Zip);
    assert_eq!(targets["macos-pkg"].format, AssetFormat::Raw);
    assert!(!targets["macos-pkg"].external);
    assert!(targets["external-pkg"].external);
    assert_eq!(
        asset_rules::asset_name(
            "darwin-arm64",
            &targets["darwin-arm64"],
            "demo",
            "1.2.3",
            Some("darwin"),
            Some("arm64"),
            Some("aarch64-apple-darwin"),
        ),
        Some("demo_1.2.3_macos_arm64.zip".to_owned())
    );
    assert_eq!(
        asset_rules::asset_name(
            "macos-pkg",
            &targets["macos-pkg"],
            "demo",
            "1.2.3",
            None,
            None,
            None,
        ),
        Some("App.pkg".to_owned())
    );
    assert_eq!(
        asset_rules::asset_name(
            "external-pkg",
            &targets["external-pkg"],
            "demo",
            "1.2.3",
            None,
            None,
            None,
        ),
        Some("Other.pkg".to_owned())
    );
}

#[test]
fn invalid_asset_format_and_name_combinations_fail_load() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  linux-x64:
                    format: 7z
            "},
            "tar.gz, zip, or raw",
        ),
        (
            indoc! {"
                assets:
                  linux-x64:
                    name: demo.tar.gz
                    tarball: demo.tar.gz
            "},
            "assets.linux-x64.tarball",
        ),
        (
            indoc! {"
                assets:
                  macos-pkg:
                    format: raw
                    tarball: App.tar.gz
                    file: build/App.pkg
            "},
            "assets.macos-pkg.tarball",
        ),
        (
            indoc! {"
                assets:
                  macos-pkg:
                    format: raw
            "},
            "assets.macos-pkg.file",
        ),
        (
            indoc! {"
                assets:
                  macos-pkg:
                    format: raw
                    external: true
            "},
            "assets.macos-pkg.name",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}

#[test]
fn invalid_raw_file_and_generated_combinations_fail_load() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  linux-x64:
                    format: tar.gz
                    file: build/demo
            "},
            "assets.linux-x64.file",
        ),
        (
            indoc! {"
                assets:
                  dir: dist
                  files: [demo]
                  macos-pkg:
                    format: raw
                    file: build/App.pkg
                    files: [App.pkg]
            "},
            "assets.macos-pkg.files",
        ),
        (
            indoc! {"
                assets:
                  macos-pkg:
                    format: raw
                    file: ../App.pkg
            "},
            "must stay inside the repository",
        ),
        (
            indoc! {r#"
                assets:
                  generated:
                    - path: share/usage/{bin}.kdl
                      run: ["{binary}", --usage-spec]
                  macos-pkg:
                    format: raw
                    file: build/App.pkg
            "#},
            "assets.generated",
        ),
        (
            indoc! {"
                assets:
                  first-pkg:
                    format: raw
                    file: build/App.pkg
                  second-pkg:
                    format: raw
                    external: true
                    name: App.pkg
            "},
            "App.pkg",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}

#[test]
fn trusted_publishing_only_defaults_true_and_supports_overrides() {
    let default_cfg = load(PACKAGE).unwrap();
    assert!(default_cfg.trusted_publishing_only);
    assert!(default_cfg.trusted_publishing_only_of(&default_cfg.packages[0]));

    let overridden = load(indoc! {"
        trusted_publishing_only: false
        packages:
          - name: inherited
            path: a/Cargo.toml
          - name: strict
            path: b/Cargo.toml
            trusted_publishing_only: true
    "})
    .unwrap();
    assert!(!overridden.trusted_publishing_only);
    assert!(!overridden.trusted_publishing_only_of(&overridden.packages[0]));
    assert!(overridden.trusted_publishing_only_of(&overridden.packages[1]));
}

#[test]
fn steps_and_attach_points_parse_and_resolve() {
    let cfg = load(indoc! {"
        steps:
          version-file:
            task: version:write-file
            writes: [src/version.rs]
          smoke:
            run: [bun, run, smoke]
          announce:
            task: release:announce
            check: [bun, run, announce:sent]
        at:
          version: [version-file]
          verify: [smoke]
          released: [announce]
        packages:
          - name: demo
            path: Cargo.toml
    "})
    .unwrap();
    assert_eq!(
        cfg.steps["version-file"].argv(),
        vec!["mise", "run", "--raw", "version:write-file"]
    );
    assert_eq!(cfg.steps["smoke"].argv(), vec!["bun", "run", "smoke"]);
    assert_eq!(cfg.at.released, vec!["announce"]);
}

#[test]
fn ecosystems_and_publish_step_override_parse() {
    let cfg = load(indoc! {"
        steps:
          demo-publish: { task: release:demo }
          uv-lock: { run: [uv, lock], writes: [uv.lock] }
          pypi-publish: { run: [uv, publish] }
        ecosystems:
          uv-python:
            lockfile: uv-lock
            publish: pypi-publish
        packages:
          - name: demo
            path: Cargo.toml
            publish: demo-publish
          - name: pytool
            path: pyproject.toml
            ecosystem: uv-python
    "})
    .unwrap();
    assert_eq!(cfg.packages[0].publish_step(), Some("demo-publish"));
    assert_eq!(cfg.packages[1].lockfile_step(&cfg), Some("uv-lock"));
    assert_eq!(
        cfg.packages[1].effective_publish_step(&cfg),
        Some("pypi-publish")
    );
}

#[test]
fn explicit_publisher_overrides_ecosystem_publish_step() {
    let cfg = load(indoc! {"
        steps:
          eco-publish: { run: [echo, eco] }
        ecosystems:
          custom:
            publish: eco-publish
        packages:
          - name: demo
            path: Cargo.toml
            ecosystem: custom
            publisher: cargo
    "})
    .unwrap();
    assert_eq!(cfg.packages[0].effective_publish_step(&cfg), None);
}

#[test]
fn release_only_ecosystem_rejects_publish_options() {
    let error = format!(
        "{:#}",
        load(indoc! {"
            steps:
              uv-lock: { run: [uv, lock], writes: [uv.lock] }
            ecosystems:
              lock-only:
                lockfile: uv-lock
            packages:
              - name: demo
                path: VERSION
                ecosystem: lock-only
                publish:
                  verify: false
        "})
        .expect_err("release-only ecosystem must reject publish options")
    );
    assert!(error.contains("publish"), "{error}");
}

#[test]
fn invalid_steps_at_and_ecosystems_are_refused() {
    for (snippet, expected) in [
        (
            indoc! {"
                steps:
                  both:
                    task: a
                    run: [b]
                at:
                  verify: [both]
            "},
            "set either task or run, not both",
        ),
        (
            indoc! {"
                steps:
                  neither: {}
                at:
                  verify: [neither]
            "},
            "must set either task or run",
        ),
        (
            indoc! {"
                steps:
                  unused:
                    run: [true]
            "},
            "nothing references it",
        ),
        (
            indoc! {"
                steps:
                  announce:
                    run: [echo, hi]
                at:
                  released: [announce]
            "},
            "declares no check",
        ),
        (
            indoc! {"
                steps:
                  dirty:
                    run: [true]
                    writes: [out.txt]
                at:
                  verify: [dirty]
            "},
            "verify steps may change nothing",
        ),
        (
            indoc! {"
                at:
                  version: [missing]
            "},
            "not declared under steps",
        ),
        (
            indoc! {"
                steps:
                  ok:
                    run: [true]
                at:
                  verify: [ok, ok]
            "},
            "twice",
        ),
        (
            indoc! {"
                steps:
                  ok:
                    run: [true]
                ecosystems:
                  cargo:
                    publish: ok
            "},
            "built-in ecosystem",
        ),
        (
            indoc! {"
                steps:
                  ok:
                    run: [true]
                ecosystems:
                  unused-eco:
                    publish: ok
            "},
            "no package selects it",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}

#[test]
fn macos_signing_fields_parse_cleanly() {
    let config = load(&formatdoc! {r#"
        {PACKAGE}
        runners:
          mac:
            labels: [xcode-27]
        assets:
          darwin-arm64:
            macos_signing: app
            info_plist: packaging/Info.plist
            sign: [mise, run, macos:sign-binary, "{{binary}}"]
          macos-pkg:
            runner: mac
            os: darwin
            arch: arm64
            format: raw
            file: build/App.pkg
            macos_signing: installer
    "#})
    .unwrap();
    let assets = config.assets.as_ref().unwrap();
    let cli = &assets.targets["darwin-arm64"];
    assert_eq!(cli.macos_signing, MacosSigning::App);
    assert_eq!(
        cli.info_plist.as_deref(),
        Some(Path::new("packaging/Info.plist"))
    );
    assert_eq!(
        cli.sign.as_deref(),
        Some(
            &[
                "mise".to_owned(),
                "run".to_owned(),
                "macos:sign-binary".to_owned(),
                "{binary}".to_owned(),
            ][..]
        )
    );
    let pkg = &assets.targets["macos-pkg"];
    assert_eq!(pkg.macos_signing, MacosSigning::Installer);
}

#[test]
fn macos_signing_rejects_invalid_combinations() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  linux-x64:
                    macos_signing: app
            "},
            "assets.linux-x64.macos_signing",
        ),
        (
            indoc! {"
                assets:
                  darwin-arm64:
                    info_plist: packaging/Info.plist
            "},
            "assets.darwin-arm64.info_plist",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-pkg:
                    runner: mac
                    os: darwin
                    arch: arm64
                    format: raw
                    file: build/App.pkg
                    macos_signing: installer
                    info_plist: packaging/Info.plist
            "},
            "assets.macos-pkg.info_plist",
        ),
        (
            indoc! {"
                assets:
                  darwin-arm64:
                    sign: [codesign]
            "},
            "assets.darwin-arm64.sign",
        ),
        (
            indoc! {"
                assets:
                  darwin-arm64:
                    macos_signing: app
                    sign: []
            "},
            "assets.darwin-arm64.sign",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bin:
                    runner: mac
                    os: darwin
                    arch: arm64
                    format: raw
                    file: build/tool.dmg
                    macos_signing: app
            "},
            "assets.macos-bin.file",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}

#[test]
fn multi_file_raw_outputs_and_attest_parse_cleanly() {
    let config = load(&formatdoc! {"
        {PACKAGE}
        runners:
          mac:
            labels: [xcode-27]
        assets:
          attest: true
          macos-bundle:
            runner: mac
            os: darwin
            arch: arm64
            format: raw
            macos_signing: installer
            outputs:
              - file: build/app.pkg
              - file: build/App.app.zip
                name: App-{{version}}.app.zip
              - file: build/app.mobileconfig
    "})
    .unwrap();
    let assets = config.assets.as_ref().unwrap();
    assert_eq!(assets.attest, Some(Attest::True));
    assert!(Assets::is_setting("attest"));
    assert_eq!(
        assets.targets["macos-bundle"]
            .outputs
            .as_ref()
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn multi_file_raw_outputs_and_attest_reject_invalid_configs() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  linux-x64:
                    outputs:
                      - file: build/app.pkg
            "},
            "assets.linux-x64.outputs only applies when format is raw",
        ),
        (
            indoc! {"
                assets:
                  macos-bundle:
                    format: raw
                    external: true
                    outputs:
                      - file: build/app.pkg
            "},
            "assets.macos-bundle.outputs cannot be set when external is true",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    format: raw
                    outputs: []
            "},
            "assets.macos-bundle.outputs must declare at least one output",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    format: raw
                    file: build/app.pkg
                    outputs:
                      - file: build/app.pkg
            "},
            "assets.macos-bundle.outputs cannot be set beside file",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    format: raw
                    name: App.pkg
                    outputs:
                      - file: build/app.pkg
            "},
            "assets.macos-bundle.outputs cannot be set beside name",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}

#[test]
fn multi_file_raw_outputs_reject_clashes_and_invalid_signing() {
    for (snippet, expected) in [
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    format: raw
                    outputs:
                      - file: build/a/app.pkg
                      - file: build/b/app.pkg
            "},
            "writes app.pkg more than once",
        ),
        (
            indoc! {"
                runners:
                  mac:
                    labels: [xcode-27]
                assets:
                  macos-bundle:
                    runner: mac
                    os: darwin
                    arch: arm64
                    format: raw
                    macos_signing: installer
                    outputs:
                      - file: build/app.pkg
                      - file: build/tool.dmg
            "},
            "assets.macos-bundle.outputs[1].file",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}

#[test]
fn standalone_assets_attest_rejects_invalid_configs() {
    for (snippet, expected) in [
        (
            indoc! {"
                assets:
                  attest: link
                  linux-x64: {}
                packslip:
                  attest: true
            "},
            "conflicts with packslip.attest",
        ),
        (
            indoc! {"
                assets:
                  attest: true
            "},
            "needs at least one assets target",
        ),
    ] {
        let error = format!(
            "{:#}",
            load(&format!("{PACKAGE}{snippet}")).expect_err(expected)
        );
        assert!(error.contains(expected), "{snippet} | error: {error}");
    }
}

#[test]
fn all_supported_config_formats_parse_identically() {
    let toml_doc = indoc! {r#"
        owners = ["alice"]
        release_workflow = "ship.yml"
        packages = [{ name = "demo", path = "Cargo.toml" }]
        pins = [{ file = "README.md", patterns = ["readme"], package = "demo" }]
        [patterns.readme]
        match = 'version = "{version}"'
        [assets.darwin-arm64]
        [assets.linux-x64-musl]
        [packslip]
        attest = "link"
    "#};
    let yaml_doc = indoc! {r#"
        owners: [alice]
        release_workflow: ship.yml
        packages:
          - name: demo
            path: Cargo.toml
        patterns:
          readme:
            match: 'version = "{version}"'
        pins:
          - file: README.md
            patterns: [readme]
            package: demo
        assets:
          darwin-arm64: {}
          linux-x64-musl: {}
        packslip:
          attest: link
    "#};
    let commented_json = indoc! {r#"
        {
          // JSONC allows comments and trailing commas
          "owners": ["alice"],
          "release_workflow": "ship.yml",
          "packages": [{ "name": "demo", "path": "Cargo.toml" }],
          "patterns": { "readme": { "match": "version = \"{version}\"" } },
          "pins": [{ "file": "README.md", "patterns": ["readme"], "package": "demo" }],
          "assets": { "darwin-arm64": {}, "linux-x64-musl": {} },
          "packslip": { "attest": "link" },
        }
    "#};
    let strict_json = indoc! {r#"
        {
          "owners": ["alice"],
          "release_workflow": "ship.yml",
          "packages": [{ "name": "demo", "path": "Cargo.toml" }],
          "patterns": { "readme": { "match": "version = \"{version}\"" } },
          "pins": [{ "file": "README.md", "patterns": ["readme"], "package": "demo" }],
          "assets": { "darwin-arm64": {}, "linux-x64-musl": {} },
          "packslip": { "attest": "link" }
        }
    "#};

    let suite = Suite::new("config-discovery");
    let mut rendered: Vec<(&str, String)> = Vec::new();
    for (ext, body) in [
        ("toml", toml_doc),
        ("yaml", yaml_doc),
        ("yml", yaml_doc),
        ("jsonc", commented_json),
        ("json", strict_json),
    ] {
        let dir = suite.scenario(ext);
        let file = dir.file(format!("{DIR}/{STEM}.{ext}"), body);
        let resolved = resolve_in(dir.path(), None).expect("resolve discovered config");
        assert_eq!(resolved, file);
        let parsed = Config::load(&resolved).expect("load config");
        let from_mem = Config::parse_as(&file, body).expect("parse_as");
        assert_eq!(format!("{parsed:#?}"), format!("{from_mem:#?}"), "{ext}");
        rendered.push((ext, format!("{parsed:#?}")));
    }

    let (_, baseline) = &rendered[0];
    for (ext, snapshot) in &rendered[1..] {
        assert_eq!(snapshot, baseline, "{ext} differed from toml");
    }
}

#[test]
fn config_discovery_rejects_duplicate_stems_and_reports_missing_toml() {
    let suite = Suite::new("config-discovery");
    let dir = suite.scenario("duplicates");
    let _guard = SnapshotScope::new()
        .path(dir.path(), "<root>")
        .bind_to_scope();
    assert_eq!(discover(dir.path()).expect("discover empty"), None);

    let missing = format!("{:#}", resolve_in(dir.path(), None).expect_err("missing"));
    insta::assert_snapshot!(missing, @"<root>/.config/ver.toml: config file not found; name the file *.json, *.jsonc, *.toml, *.yaml, or *.yml");

    dir.file(format!("{DIR}/ver.toml"), "");
    dir.file(format!("{DIR}/ver.yaml"), "");

    let dup = format!("{:#}", resolve_in(dir.path(), None).expect_err("duplicate"));
    insta::assert_snapshot!(dup, @"<root>/.config/ver: multiple config files found: <root>/.config/ver.toml, <root>/.config/ver.yaml; keep only one");
}

#[test]
fn config_load_rejects_unsupported_extension() {
    let suite = Suite::new("config-discovery");
    let dir = suite.scenario("unsupported-ext");
    let bad = dir.file("ver.txt", "packages = []");
    let error = format!("{:#}", Config::load(&bad).expect_err("unsupported ext"));
    assert!(error.contains("ver.txt"), "{error}");
}

#[test]
fn npm_publish_options_cover_restricted_token_and_provenance_modes() {
    use crate::publisher_spec::{NpmAccess, NpmAuth, NpmPacker, NpmProvenance, NpmPublish};

    assert_eq!(NpmPacker::from_name("cargo"), None);
    assert_eq!(NpmAccess::Restricted.as_str(), "restricted");

    let cfg = Config::parse(indoc! {"
        packages:
          - name: web
            path: package.json
            publish:
              access: restricted
              auth: token
              provenance: false
    "})
    .expect("valid restricted token config");
    let opts = NpmPublish::read("web", "bun", cfg.packages[0].publish_options()).expect("read");
    assert_eq!(opts.access, Some(NpmAccess::Restricted));
    assert_eq!(opts.auth, NpmAuth::Token);
    assert_eq!(opts.provenance, NpmProvenance::Never);
    assert_eq!(
        opts.note().as_deref(),
        Some("access restricted, auth token, no provenance")
    );

    let auto_cfg = Config::parse(indoc! {"
        packages:
          - name: web
            path: package.json
            publish:
              auth: auto
              provenance: auto
    "})
    .expect("valid auto config");
    let auto_opts =
        NpmPublish::read("web", "bun", auto_cfg.packages[0].publish_options()).expect("auto");
    assert_eq!(auto_opts.note(), None);
}
