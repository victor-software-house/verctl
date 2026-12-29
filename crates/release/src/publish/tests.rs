#[cfg(unix)]
mod checked;
mod npm;
mod npm_readiness;

use indoc::indoc;
use verctl_core::config::Config;
use verctl_test_support::Suite;

use super::{Entry, already_published, tags_for};
use crate::Writes;

mod head {
    use crate::{
        pending::{self, Plan},
        publish::at_head,
    };

    fn commit(sha: &str, name: &str, version: &str) -> pending::Commit {
        pending::Commit {
            sha: sha.into(),
            packages: vec![pending::Package {
                name: name.into(),
                version: version.into(),
                listed: false,
            }],
            declared: Vec::new(),
        }
    }

    /// A run at HEAD releases the plan's commit, whichever earlier commit
    /// set the versions in it.
    #[test]
    fn the_plan_at_head_is_released() {
        let pending = Plan {
            commits: vec![commit("ccc", "app", "0.2.1")],
            ..Plan::default()
        };
        let here = at_head(&pending, "ccc").unwrap();
        assert_eq!(here.packages[0].name, "app");
    }

    /// A plan that names a commit other than HEAD is a bug, and the error
    /// names both.
    #[test]
    fn a_plan_that_names_another_commit_fails_loudly() {
        let pending = Plan {
            commits: vec![commit("aaa", "core", "0.3.1")],
            ..Plan::default()
        };
        let error = at_head(&pending, "bbb").unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("names aaa, not HEAD bbb"), "{message}");
    }
}

/// Which tag a run drafts, and which assets it declares for it.
mod declared {
    use indoc::indoc;
    use verctl_core::config::Config;
    use verctl_test_support::{Root, Suite};

    use crate::publish::{Scope, assets_of, declared_assets};

    fn demo<'suite>(suite: &'suite Suite, name: &str, yaml: &str) -> (Root<'suite>, Config) {
        let dir = suite.scenario(name);
        dir.file(
            "Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo"
                version = "1.2.0"
            "#},
        );
        (dir, Config::parse(yaml).unwrap())
    }

    const TARGETS: &str = indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publisher: none
        assets:
          darwin-arm64: {}
          linux-x64: {}
    "};

    const NO_TARGETS: &str = indoc! {"
        packages:
          - name: demo
            path: Cargo.toml
            publisher: none
    "};

    /// The declared assets belong to the first package's tag. Another tag
    /// of the same run, and a run with no target, are published at once.
    #[test]
    fn only_the_carrier_tag_is_drafted() {
        let suite = Suite::new("publish-declared-carrier");
        let (dir, config) = demo(&suite, "targets", TARGETS);
        let declared = declared_assets(&config, dir.path(), &Scope::default()).unwrap();
        let names = [
            "demo_1.2.0_macos_arm64.tar.gz".to_owned(),
            "demo_1.2.0_linux_x64.tar.gz".to_owned(),
        ];
        assert_eq!(assets_of(&declared, "v1.2.0"), names);
        assert_eq!(assets_of(&declared, "other@1.2.0"), Vec::<String>::new());

        let (dir, config) = demo(&suite, "no-targets", NO_TARGETS);
        let none = declared_assets(&config, dir.path(), &Scope::default()).unwrap();
        assert_eq!(assets_of(&none, "v1.2.0"), Vec::<String>::new());
    }

    #[test]
    fn assets_skipped_declare_nothing() {
        let suite = Suite::new("publish-declared-skipped");
        let (dir, config) = demo(&suite, "skipped", TARGETS);
        let scope = Scope {
            skip_assets: true,
            ..Scope::default()
        };
        let declared = declared_assets(&config, dir.path(), &scope).unwrap();
        assert_eq!(assets_of(&declared, "v1.2.0"), Vec::<String>::new());
    }

    #[test]
    fn zero_version_declares_no_assets() {
        let suite = Suite::new("publish-declared-zero");
        let dir = suite.scenario("zero");
        dir.file(
            "Cargo.toml",
            indoc! {r#"
                [package]
                name = "demo"
                version = "0.0.0"
            "#},
        );
        let config = Config::parse(TARGETS).unwrap();
        let declared = declared_assets(&config, dir.path(), &Scope::default()).unwrap();
        assert_eq!(declared, None);
    }

    /// The error for a run that declares `name` through
    /// `--declared-assets`.
    fn refused(name: &str) -> String {
        let suite = Suite::new("publish-declared-refused");
        let (dir, config) = demo(&suite, "refused", TARGETS);
        let scope = Scope {
            declared_assets: vec!["demo_1.2.0_linux_x64.tar.gz".to_owned(), name.to_owned()],
            ..Scope::default()
        };
        let error = declared_assets(&config, dir.path(), &scope).unwrap_err();
        format!("{error:#}")
    }

    #[test]
    fn a_name_with_a_parent_directory_is_refused() {
        let message = refused("../demo.tar.gz");
        assert!(message.contains(": ../demo.tar.gz;"), "{message}");
    }

    #[test]
    fn a_name_with_a_directory_is_refused() {
        let message = refused("dist/demo.tar.gz");
        assert!(message.contains(": dist/demo.tar.gz;"), "{message}");
    }

    #[test]
    fn an_absolute_name_is_refused() {
        let message = refused("/tmp/demo.tar.gz");
        assert!(message.contains(": /tmp/demo.tar.gz;"), "{message}");
    }

    #[test]
    fn a_bare_parent_is_refused() {
        let message = refused("..");
        insta::assert_snapshot!(message, @"an asset name must be a plain file name, with no directory, `..`, or root: ..; fix --declared-assets or the asset targets");
    }

    /// A leg declares the plan's set instead of the targets its own config
    /// names.
    #[test]
    fn the_plans_assets_replace_the_commits_own() {
        let suite = Suite::new("publish-declared-override");
        let (dir, config) = demo(&suite, "override", TARGETS);
        let scope = Scope {
            declared_assets: vec!["demo_1.2.0_linux_x64.tar.gz".to_owned()],
            ..Scope::default()
        };
        let declared = declared_assets(&config, dir.path(), &scope).unwrap();
        assert_eq!(
            assets_of(&declared, "v1.2.0"),
            ["demo_1.2.0_linux_x64.tar.gz".to_owned()]
        );
    }
}

/// Which declared tarballs a run uploads, and from where.
mod lacking {
    use verctl_test_support::{SnapshotScope, Suite};

    use crate::publish::lacking;

    fn names() -> Vec<String> {
        vec!["a.tar.gz".to_owned(), "b.tar.gz".to_owned()]
    }

    /// A draft that contains every declared tarball needs no directory.
    #[test]
    fn a_draft_with_every_asset_needs_no_directory() {
        let files = lacking(&names(), &["a.tar.gz", "b.tar.gz"], None).unwrap();
        assert!(files.is_empty(), "{files:?}");
    }

    /// Only the tarballs the draft lacks come from the directory.
    #[test]
    fn only_what_the_draft_lacks_is_uploaded() {
        let suite = Suite::new("publish-lacking-partial");
        let dir = suite.scenario("assets");
        dir.file("b.tar.gz", "b");
        let files = lacking(&names(), &["a.tar.gz"], Some(dir.path())).unwrap();
        assert_eq!(files, [dir.path().join("b.tar.gz")]);
    }

    #[test]
    fn no_directory_names_the_flags() {
        let error = lacking(&names(), &[], None).unwrap_err();
        insta::assert_snapshot!(
            format!("{error:#}"),
            @"the release declares a.tar.gz, b.tar.gz, which its Release lacks; pass --assets-dir with the tarballs release asset built, or --skip-assets to release without them"
        );
    }

    #[test]
    fn a_missing_tarball_is_named_with_the_flag() {
        let suite = Suite::new("publish-lacking-missing");
        let dir = suite.scenario("assets");
        dir.file("a.tar.gz", "a");
        let error = lacking(&names(), &[], Some(dir.path())).unwrap_err();
        let _guard = SnapshotScope::new()
            .path(dir.path(), "<dir>")
            .bind_to_scope();
        insta::assert_snapshot!(format!("{error:#}"), @"--assets-dir <dir> lacks b.tar.gz, which the release declares; build them with release asset, or pass --skip-assets to release without them");
    }
}

fn entry(name: &str, version: &str) -> Entry {
    Entry {
        name: name.into(),
        version: version.into(),
        noun: "crate".into(),
        label: "cargo".into(),
        argv: vec!["true".into()],
    }
}

fn config(tags: &str) -> Config {
    let body = if tags.is_empty() {
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "}
        .to_owned()
    } else {
        formatdoc_config(tags)
    };
    Config::parse(&body).unwrap_or_else(|error| panic!("{error:#}"))
}

fn formatdoc_config(tags: &str) -> String {
    use ctl_core::formatdoc;
    formatdoc! {"
        packages:
          - name: demo
            path: Cargo.toml

        tags:
          template: {tags:?}
    "}
}

#[test]
fn already_uploaded_is_ok() {
    assert!(already_published(
        "crate ctl-core@0.0.1 already exists on crates.io"
    ));
    assert!(already_published("error: crate already uploaded"));
    assert!(already_published("version already exists"));
    assert!(!already_published("token is required"));
}

#[test]
fn default_template_is_one_v_version_tag() {
    let planned = tags_for(&config(""), &[entry("demo", "1.2.3")]).unwrap();
    assert_eq!(planned.len(), 1);
    assert_eq!(planned[0].tag, "v1.2.3");
    assert_eq!(planned[0].packages.len(), 1);
}

#[test]
fn shared_version_across_packages_is_one_tag() {
    let planned = tags_for(&config(""), &[entry("a", "1.0.0"), entry("b", "1.0.0")]).unwrap();
    assert_eq!(planned.len(), 1);
    assert_eq!(planned[0].tag, "v1.0.0");
    assert_eq!(planned[0].packages.len(), 2);
}

#[test]
fn differing_versions_without_name_refuse() {
    let error = tags_for(&config(""), &[entry("a", "1.0.0"), entry("b", "2.0.0")])
        .expect_err("must refuse");
    insta::assert_snapshot!(
        format!("{error:#}"),
        @r#"tags.template "v{version}" has no {name}, so it can only name one tag, but this release has more than one version: a@1.0.0, b@2.0.0"#
    );
}

#[test]
fn per_package_template_names_each_tag() {
    let planned = tags_for(
        &config("{name}@{version}"),
        &[entry("a", "1.0.0"), entry("b", "2.0.0")],
    )
    .unwrap();
    assert_eq!(
        planned
            .iter()
            .map(|tag| tag.tag.as_str())
            .collect::<Vec<_>>(),
        ["a@1.0.0", "b@2.0.0"]
    );
    assert!(planned.iter().all(|tag| tag.packages.len() == 1));
}

#[test]
fn same_version_with_name_still_one_tag_each() {
    let planned = tags_for(
        &config("{name}@{version}"),
        &[entry("a", "1.0.0"), entry("b", "1.0.0")],
    )
    .unwrap();
    assert_eq!(
        planned
            .iter()
            .map(|tag| tag.tag.as_str())
            .collect::<Vec<_>>(),
        ["a@1.0.0", "b@1.0.0"]
    );
}

#[test]
fn colliding_per_package_template_refuses() {
    let error = tags_for(
        &config("{name}@{version}"),
        &[entry("dup", "1.0.0"), entry("dup", "1.0.0")],
    )
    .expect_err("same rendered tag");
    assert!(format!("{error:#}").contains("same tag"), "{error:#}");
}

#[test]
fn nested_go_module_prefixes_tag_with_its_directory() {
    let cfg = Config::parse(indoc! {"
        packages:
          - name: tools
            path: tools/go.mod
    "})
    .unwrap();
    let planned = tags_for(&cfg, &[entry("tools", "1.2.3")]).unwrap();
    assert_eq!(planned.len(), 1);
    assert_eq!(planned[0].tag, "tools/v1.2.3");
}

#[test]
fn root_and_nested_go_modules_each_get_their_go_tag() {
    let cfg = Config::parse(indoc! {"
        packages:
          - name: root
            path: go.mod
          - name: cli
            path: cmd/cli/go.mod
    "})
    .unwrap();
    let planned = tags_for(&cfg, &[entry("root", "1.0.0"), entry("cli", "0.4.0")]).unwrap();
    assert_eq!(
        planned
            .iter()
            .map(|tag| tag.tag.as_str())
            .collect::<Vec<_>>(),
        ["v1.0.0", "cmd/cli/v0.4.0"]
    );
}

#[test]
fn nested_go_module_with_name_template_keeps_custom_tag() {
    let cfg = Config::parse(indoc! {r#"
        packages:
          - name: cli
            path: cmd/cli/go.mod
        tags:
          template: "{name}@{version}"
    "#})
    .unwrap();
    let planned = tags_for(&cfg, &[entry("cli", "1.2.3")]).unwrap();
    assert_eq!(planned.len(), 1);
    assert_eq!(planned[0].tag, "cli@1.2.3");
}

#[test]
fn go_submodule_prefix_rejects_parent_and_absolute_paths() {
    let cfg = Config::parse(indoc! {"
        packages:
          - name: parent
            path: ../cli/go.mod
          - name: root_abs
            path: /tmp/cli/go.mod
    "})
    .unwrap();
    assert_eq!(cfg.packages[0].go_submodule_prefix(), None);
    assert_eq!(cfg.packages[1].go_submodule_prefix(), None);
}

#[test]
fn nested_go_module_uses_repo_root_when_config_lives_in_subdirectory() {
    let cfg = Config::parse(indoc! {"
        packages:
          - name: cli
            path: go.mod
    "})
    .unwrap();
    let suite = Suite::new("publish-nested-go");
    let repo = suite.scenario("repo");
    let config_root = repo.dir("cmd/cli");
    let planned = super::tags_for_in(
        &cfg,
        &[entry("cli", "1.2.3")],
        Some((&config_root, repo.path())),
    )
    .unwrap();
    assert_eq!(planned.len(), 1);
    assert_eq!(planned[0].tag, "cmd/cli/v1.2.3");
}

#[test]
fn publish_run_delegates_to_run_pending_with_defaults() {
    let suite = Suite::new("publish-run-wrapper");
    let dir = suite.scenario("no-git");
    let err = super::run(
        &Config::default(),
        &dir.path().join(".config/ver.toml"),
        dir.path(),
        Writes::DryRun,
    )
    .expect_err("non-git directory fails full_history check");
    assert!(!format!("{err:#}").is_empty(), "non-empty error");
}
