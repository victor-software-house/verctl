use std::env;

use indoc::indoc;
use verctl_core::config::Config;
use verctl_test_support::Suite;

use super::{Entry, already_published, tags_for};

mod head {
    use super::super::at_head;
    use crate::pending;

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
        let pending = pending::Plan {
            commits: vec![commit("ccc", "app", "0.2.1")],
            ..pending::Plan::default()
        };
        let here = at_head(&pending, "ccc").unwrap();
        assert_eq!(here.packages[0].name, "app");
    }

    /// A plan that names a commit other than HEAD is a bug, and the error
    /// names both.
    #[test]
    fn a_plan_that_names_another_commit_fails_loudly() {
        let pending = pending::Plan {
            commits: vec![commit("aaa", "core", "0.3.1")],
            ..pending::Plan::default()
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

    use super::super::{Scope, assets_of, declared_assets};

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

    use super::super::lacking;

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

#[cfg(unix)]
mod checked {
    use std::fs;
    use std::path::Path;
    use std::time::Duration;

    use indoc::{formatdoc, indoc};
    use verctl_core::config::Config;
    use verctl_core::registry_token::RegistryToken;
    use verctl_registry::{self as registry, CRATES_IO_INDEX, CratesIo};
    use verctl_test_support::{Root, Suite};

    use super::super::{
        Allow, BurstHandling, Entry, PendingRun, Scope, publish_checked, rate_limited, run_uploads,
    };
    use crate::Writes;
    use crate::publisher::Upload;

    const NO_WAIT: [Duration; 2] = [Duration::ZERO, Duration::ZERO];

    /// What crates.io prints for a new crate over its burst.
    const RATE_LIMITED: &str = indoc! {"
        error: failed to publish demo v0.4.6 to registry at https://crates.io

        Caused by:
          the remote server responded with an error (status 429 Too Many Requests): You have published too many new crates in a short period of time. Please try again after Sat, 19 Oct 2026 01:23:45 GMT or email help@crates.io to have your limit increased.
    "};

    /// The argv that runs `body` as a shell script written to `name`.
    ///
    /// The script runs through `sh` instead of being executed itself.
    /// Tests run in parallel, and a freshly written file can still be open
    /// in a child that another test forked.
    /// Executing it then fails with `ETXTBSY` (Text file busy).
    fn script(dir: &Root<'_>, name: &str, body: &str) -> Vec<String> {
        let path = dir.file(name, body);
        vec!["sh".to_owned(), path.display().to_string()]
    }

    /// An upload under `check` whose publisher records that it ran,
    /// prints `stderr`, then exits with `code`.
    fn upload(dir: &Root<'_>, code: u8, stderr: &str, check: registry::Check) -> Upload {
        let ran = dir.path().join("published");
        let said = dir.file("stderr", stderr);
        let argv = script(
            dir,
            "publisher",
            &formatdoc! {r#"
                #!/bin/sh
                touch "{ran}"
                cat "{said}" >&2
                exit {code}
            "#, ran = ran.display(), said = said.display()},
        );
        Upload {
            name: "demo".into(),
            version: "0.4.6".into(),
            manifest: dir.path().join("Cargo.toml"),
            argv,
            check,
            workspace_deps: Vec::new(),
            npm: None,
        }
    }

    /// A query that prints the version from its `listed_after`-th call on.
    /// It counts calls in a file and exits non-zero before that.
    fn query(dir: &Root<'_>, listed_after: u32) -> registry::Check {
        let calls = dir.path().join("calls");
        let argv = script(
            dir,
            "query",
            &formatdoc! {r#"
                #!/bin/sh
                n=$(($(cat "{calls}" 2>/dev/null || echo 0) + 1))
                echo "$n" > "{calls}"
                if [ "$n" -ge {listed_after} ]; then
                  echo 0.4.6
                  exit 0
                fi
                exit 1
            "#, calls = calls.display()},
        );
        registry::Check::Query {
            argv,
            dir: dir.path().to_path_buf(),
        }
    }

    fn ran(dir: &Path) -> bool {
        dir.join("published").exists()
    }

    #[test]
    fn a_listed_version_skips_the_publisher() {
        let suite = Suite::new("publish-checked-listed");
        let dir = suite.scenario("listed");
        let check = query(&dir, 1);
        let note =
            publish_checked(&upload(&dir, 0, "", check), None, CRATES_IO_INDEX, &NO_WAIT).unwrap();
        assert_eq!(note.as_deref(), Some("already"));
        assert!(!ran(dir.path()));
    }

    #[test]
    fn a_publisher_that_exits_zero_without_publishing_fails() {
        let suite = Suite::new("publish-checked-silent-exit");
        let dir = suite.scenario("silent");
        let check = query(&dir, 99);
        let error = publish_checked(&upload(&dir, 0, "", check), None, CRATES_IO_INDEX, &NO_WAIT)
            .unwrap_err();
        assert!(ran(dir.path()));
        assert!(format!("{error:#}").contains("demo@0.4.6"), "{error:#}");
    }

    #[test]
    fn registry_metadata_that_lags_the_publish_passes() {
        let suite = Suite::new("publish-checked-lag");
        let dir = suite.scenario("lag");
        let check = query(&dir, 3);
        let note =
            publish_checked(&upload(&dir, 0, "", check), None, CRATES_IO_INDEX, &NO_WAIT).unwrap();
        assert_eq!(note, None);
        assert!(ran(dir.path()));
    }

    #[test]
    fn a_failed_publisher_fails_without_waiting() {
        let suite = Suite::new("publish-checked-failed");
        let dir = suite.scenario("failed");
        let check = query(&dir, 2);
        let error = publish_checked(&upload(&dir, 1, "", check), None, CRATES_IO_INDEX, &NO_WAIT)
            .unwrap_err();
        assert!(format!("{error:#}").contains("demo@0.4.6"), "{error:#}");
    }

    #[test]
    fn without_a_check_a_zero_exit_publishes() {
        let suite = Suite::new("publish-checked-unchecked");
        let dir = suite.scenario("unchecked");
        let upload = upload(&dir, 0, "", registry::Check::Unchecked);
        let note = publish_checked(&upload, None, CRATES_IO_INDEX, &NO_WAIT).unwrap();
        assert_eq!(note, None);
        assert!(ran(dir.path()));
    }

    /// The publisher and its registry query read the token from the
    /// variable the operator named.
    #[test]
    fn the_publisher_and_its_query_run_with_the_registry_token() {
        let suite = Suite::new("publish-checked-token");
        let dir = suite.scenario("token");
        let seen = dir.path().join("seen");
        let queried = dir.path().join("queried");
        let argv = script(
            &dir,
            "publisher",
            &formatdoc! {r#"
                #!/bin/sh
                printf '%s' "$CARGO_REGISTRIES_DEMO_TOKEN" > "{seen}"
            "#, seen = seen.display()},
        );
        let check = registry::Check::Query {
            argv: script(
                &dir,
                "query",
                &formatdoc! {r#"
                    #!/bin/sh
                    printf '%s' "$CARGO_REGISTRIES_DEMO_TOKEN" >> "{queried}"
                    if [ -f "{seen}" ]; then echo 0.4.6; exit 0; fi
                    exit 1
                "#, queried = queried.display(), seen = seen.display()},
            ),
            dir: dir.path().to_path_buf(),
        };
        let upload = Upload {
            name: "demo".into(),
            version: "0.4.6".into(),
            manifest: dir.path().join("Cargo.toml"),
            argv,
            check,
            workspace_deps: Vec::new(),
            npm: None,
        };
        let token =
            RegistryToken::resolve(Some("t0ken".into()), None, "CARGO_REGISTRIES_DEMO_TOKEN")
                .unwrap();
        let note = publish_checked(
            &upload,
            token.as_ref().map(RegistryToken::env),
            CRATES_IO_INDEX,
            &NO_WAIT,
        )
        .unwrap();
        assert_eq!(note, None);
        assert_eq!(fs::read_to_string(&seen).unwrap(), "t0ken");
        assert_eq!(fs::read_to_string(&queried).unwrap(), "t0ken".repeat(2));
    }

    #[test]
    fn a_rate_limit_names_the_crate_and_the_retry_time() {
        let suite = Suite::new("publish-checked-rate-limit");
        let dir = suite.scenario("rate-limit");
        let check = query(&dir, 99);
        let upload = upload(&dir, 101, RATE_LIMITED, check);
        let error = publish_checked(&upload, None, CRATES_IO_INDEX, &NO_WAIT).unwrap_err();
        insta::assert_snapshot!(
            format!("{error:#}"),
            @"demo@0.4.6: the registry's rate limit stopped the upload (try again after Sat, 19 Oct 2026 01:23:45 GMT). No tag exists until the draft Release is published, after the last upload. Rerun release then: it skips every crate the registry already lists."
        );
    }

    /// An upload of `ctl-layout` whose publisher appends the cooldown
    /// setting it runs under to `runs`, or `unset`, and exits zero under
    /// `allow`.
    fn sibling_upload(dir: &Root<'_>, workspace_deps: &[&str]) -> Upload {
        cooldown_script(dir, "ctl-layout", workspace_deps, "true")
    }

    /// Like [`sibling_upload`], except it exits 101 even under `allow`.
    fn failing_sibling_upload(dir: &Root<'_>, workspace_deps: &[&str]) -> Upload {
        cooldown_script(dir, "ctl-layout", workspace_deps, "false")
    }

    fn cooldown_script(
        dir: &Root<'_>,
        name: &str,
        workspace_deps: &[&str],
        succeeds_under_allow: &str,
    ) -> Upload {
        let mut argv = script(
            dir,
            name,
            &formatdoc! {r#"
                #!/bin/sh
                v="$CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE"
                [ -n "$v" ] || v=unset
                echo "{name}:$v" >> "{runs}"
                if [ "$v" = allow ] && [ "{succeeds_under_allow}" = true ]; then
                  exit 0
                fi
                exit 101
            "#, runs = dir.path().join("runs").display()},
        );
        argv.push("--locked".to_owned());
        Upload {
            name: name.into(),
            version: "0.8.0-rc.2".into(),
            manifest: dir.path().join("Cargo.toml"),
            argv,
            check: registry::Check::Unchecked,
            workspace_deps: workspace_deps.iter().map(|dep| (*dep).to_owned()).collect(),
            npm: None,
        }
    }

    /// The cooldown setting each run of the publisher saw, one per line.
    fn runs(dir: &Path) -> String {
        fs::read_to_string(dir.join("runs")).unwrap()
    }

    #[test]
    fn a_publisher_without_locked_keeps_cooldown_enabled() {
        let suite = Suite::new("publish-checked-no-locked");
        let dir = suite.scenario("no-locked");
        let mut upload = sibling_upload(&dir, &["ctl-text"]);
        upload.argv.retain(|arg| arg != "--locked");
        let error = publish_checked(&upload, None, CRATES_IO_INDEX, &NO_WAIT).unwrap_err();
        assert!(
            format!("{error:#}").contains("ctl-layout@0.8.0-rc.2"),
            "{error:#}"
        );
        assert_eq!(runs(dir.path()), "ctl-layout:unset\n");
    }

    #[test]
    fn a_publisher_under_frozen_disables_cooldown_up_front_for_sibling_deps() {
        let suite = Suite::new("publish-checked-frozen");
        let dir = suite.scenario("frozen");
        let mut upload = sibling_upload(&dir, &["ctl-text"]);
        for arg in &mut upload.argv {
            if arg == "--locked" {
                "--frozen".clone_into(arg);
            }
        }
        let note = publish_checked(&upload, None, CRATES_IO_INDEX, &NO_WAIT).unwrap();
        assert_eq!(note, None);
        assert_eq!(runs(dir.path()), "ctl-layout:allow\n");
    }

    #[test]
    fn a_locked_member_with_sibling_deps_publishes_on_the_first_attempt() {
        let suite = Suite::new("publish-checked-locked");
        let dir = suite.scenario("locked");
        let upload = sibling_upload(&dir, &["ctl-text"]);
        let note = publish_checked(&upload, None, CRATES_IO_INDEX, &NO_WAIT).unwrap();
        assert_eq!(note, None);
        assert_eq!(runs(dir.path()), "ctl-layout:allow\n");
    }

    /// A leaf crate with no workspace sibling dependency keeps cooldown on
    /// while its dependent passes `allow` on its first and only attempt.
    #[test]
    fn an_entry_disables_cooldown_only_for_members_with_workspace_deps() {
        let suite = Suite::new("publish-checked-cooldown-split");
        let dir = suite.scenario("split");
        let mut text_argv = script(
            &dir,
            "ctl-text",
            &formatdoc! {r#"
                #!/bin/sh
                v="$CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE"
                [ -n "$v" ] || v=unset
                echo "ctl-text:$v" >> "{runs}"
                exit 0
            "#, runs = dir.path().join("runs").display()},
        );
        text_argv.push("--locked".to_owned());
        let text = Upload {
            name: "ctl-text".into(),
            version: "0.8.0-rc.2".into(),
            manifest: dir.path().join("Cargo.toml"),
            argv: text_argv,
            check: registry::Check::Unchecked,
            workspace_deps: Vec::new(),
            npm: None,
        };
        let layout = sibling_upload(&dir, &["ctl-text"]);
        let entry = Entry {
            name: "ctl-core".into(),
            version: "0.8.0-rc.2".into(),
            noun: "crate".into(),
            label: "cargo".into(),
            argv: layout.argv.clone(),
        };
        let config = Config::default();
        let scope = Scope::default();
        let inputs = PendingRun {
            config: &config,
            config_path: dir.path(),
            root: dir.path(),
            mode: Writes::Apply,
            scope: &scope,
            allow: Allow::default(),
            registry_token: None,
            crates_io: CratesIo::PUBLIC,
        };
        let Ok(super::super::Uploaded {
            packages: lines,
            created,
            deferred: _,
            warnings: _,
        }) = run_uploads(
            &inputs,
            vec![(&entry, vec![text, layout])],
            None,
            &mut BurstHandling::release_only(),
        )
        else {
            panic!("the uploads stopped");
        };
        let names: Vec<&str> = lines.iter().map(|line| line.name.as_str()).collect();
        assert_eq!(names, ["ctl-text", "ctl-layout"]);
        assert_eq!(created, Vec::<String>::new());
        assert_eq!(
            runs(dir.path()),
            indoc! {"
                ctl-text:unset
                ctl-layout:allow
            "}
        );
    }

    #[test]
    fn a_failed_sibling_upload_stops_after_one_attempt() {
        let suite = Suite::new("publish-checked-sibling-fail");
        let dir = suite.scenario("sibling-fail");
        let upload = failing_sibling_upload(&dir, &["ctl-text"]);
        let error = publish_checked(&upload, None, CRATES_IO_INDEX, &NO_WAIT).unwrap_err();
        assert!(
            format!("{error:#}").contains("ctl-layout@0.8.0-rc.2"),
            "{error:#}"
        );
        assert_eq!(runs(dir.path()), "ctl-layout:allow\n");
    }

    #[test]
    fn a_leaf_member_keeps_cooldown_enabled() {
        let suite = Suite::new("publish-checked-leaf");
        let dir = suite.scenario("leaf");
        let upload = sibling_upload(&dir, &[]);
        let error = publish_checked(&upload, None, CRATES_IO_INDEX, &NO_WAIT).unwrap_err();
        assert!(
            format!("{error:#}").contains("ctl-layout@0.8.0-rc.2"),
            "{error:#}"
        );
        assert_eq!(runs(dir.path()), "ctl-layout:unset\n");
    }

    #[test]
    fn a_rate_limit_without_a_time_still_says_so() {
        assert_eq!(
            rate_limited("status 429 Too Many Requests")
                .map(|limit| limit.to_string())
                .as_deref(),
            Some("429 Too Many Requests")
        );
        assert!(rate_limited("error: token is required").is_none());
    }

    #[test]
    fn rate_limited_extracts_imf_fixdate_from_current_crates_io_wording() {
        let current = indoc! {"
            error: failed to publish demo-themes v0.2.0-rc.1 to registry at https://crates.io

            Caused by:
              the remote server responded with an error (status 429 Too Many Requests): You have published too many new crates in a short period of time. Please try again after Wed, 02 Dec 2026 15:49:31 GMT and see https://crates.io/docs/rate-limits for more details.
        "};
        let parsed = rate_limited(current).unwrap();
        assert_eq!(
            parsed.retry_after.as_deref(),
            Some("Wed, 02 Dec 2026 15:49:31 GMT")
        );
        assert!(parsed.retry_at.is_some());
        let legacy_valid = indoc! {"
            error: failed to publish demo v0.4.6 to registry at https://crates.io

            Caused by:
              the remote server responded with an error (status 429 Too Many Requests): You have published too many new crates in a short period of time. Please try again after Mon, 19 Oct 2026 01:23:45 GMT or email help@crates.io to have your limit increased.
        "};
        let legacy = rate_limited(legacy_valid).unwrap();
        assert_eq!(
            legacy.retry_after.as_deref(),
            Some("Mon, 19 Oct 2026 01:23:45 GMT")
        );
        assert!(legacy.retry_at.is_some());
        let bad_weekday = rate_limited(RATE_LIMITED).unwrap();
        assert_eq!(
            bad_weekday.retry_after.as_deref(),
            Some("Sat, 19 Oct 2026 01:23:45 GMT")
        );
        assert!(bad_weekday.retry_at.is_none());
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
fn resolve_npm_token_handles_explicit_token_and_missing_credentials() {
    use super::npm_auth::resolve_npm_token;
    use crate::publisher::{NpmAccess, NpmAuth, NpmPacker, NpmProvenance, NpmUpload};

    let auto = NpmUpload {
        packer: NpmPacker::Bun,
        registry: "https://registry.npmjs.org".into(),
        access: NpmAccess::Public,
        auth: NpmAuth::Auto,
        provenance: NpmProvenance::Auto,
        dist_tag: "latest".into(),
    };
    let explicit =
        resolve_npm_token(&auto, "@acme/pkg", Some(("NPM_TOKEN", "t"))).expect("explicit token");
    assert_eq!(explicit.token, "t");
    assert!(!explicit.used_oidc);

    let token_mode = NpmUpload {
        auth: NpmAuth::Token,
        ..auto.clone()
    };
    let explicit_tok = resolve_npm_token(&token_mode, "@acme/pkg", Some(("NPM_TOKEN", "s")))
        .expect("token mode explicit");
    assert_eq!(explicit_tok.token, "s");
    assert!(!explicit_tok.used_oidc);

    let missing_tok =
        resolve_npm_token(&token_mode, "@acme/pkg", None).expect_err("token mode without token");
    assert_eq!(
        format!("{missing_tok:#}"),
        "npm token publish for @acme/pkg needs VERCTL_REGISTRY_TOKEN (or GITHUB_TOKEN for npm.pkg.github.com)"
    );

    let oidc_mode = NpmUpload {
        auth: NpmAuth::Oidc,
        ..auto
    };
    if env::var_os("ACTIONS_ID_TOKEN_REQUEST_URL").is_none() {
        let missing_oidc =
            resolve_npm_token(&oidc_mode, "@acme/pkg", None).expect_err("oidc without env");
        assert_eq!(
            format!("{missing_oidc:#}"),
            "npm OIDC publish for @acme/pkg needs ACTIONS_ID_TOKEN_REQUEST_URL and ACTIONS_ID_TOKEN_REQUEST_TOKEN (grant id-token: write on GitHub Actions)"
        );
    }
}

use verctl_registry::npm::PackedNpmPackage;

fn make_test_packed_npm() -> PackedNpmPackage {
    use std::fs::File;

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tar::{Builder, Header};
    use verctl_registry::npm::inspect_packed_tarball;

    let suite = Suite::new("publish-npm-provenance");
    let dir = suite.scenario("tgz");
    let tar_path = dir.path().join("pkg.tgz");
    let file = File::create(&tar_path).expect("tar");
    let mut builder = Builder::new(GzEncoder::new(file, Compression::default()));
    let body = br#"{"name":"@acme/web","version":"1.0.0"}"#;
    let mut header = Header::new_gnu();
    header.set_size(u64::try_from(body.len()).expect("len"));
    header.set_mode(0o644);
    header.set_cksum();
    builder
        .append_data(&mut header, "package/package.json", &body[..])
        .expect("append");
    builder.into_inner().expect("gz").finish().expect("finish");
    inspect_packed_tarball(
        &tar_path,
        "@acme/web",
        "1.0.0",
        "public",
        "https://registry.npmjs.org",
        "latest",
    )
    .expect("inspect")
}

async fn mount_sigstore_test_mocks(server: &wiremock::MockServer) {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use indoc::formatdoc;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, ResponseTemplate};

    let leaf_b64 = STANDARD.encode(b"leaf-cert-der");
    let leaf_pem = formatdoc! {"
        -----BEGIN CERTIFICATE-----
        {leaf_b64}
        -----END CERTIFICATE-----
    "};
    Mock::given(method("POST"))
        .and(path("/api/v2/signingCert"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "signedCertificateEmbeddedSct": { "chain": { "certificates": [leaf_pem] } }
        })))
        .mount(server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v1/log/entries"))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "uuid": {
                "body": STANDARD.encode(b"body"),
                "integratedTime": 1_733_400_000_i64,
                "logID": "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff",
                "logIndex": 7_i64
            }
        })))
        .mount(server)
        .await;
}

#[test]
fn resolve_npm_token_with_covers_github_packages_and_auto_oidc() {
    use super::npm_auth::{ResolvedNpmAuth, resolve_npm_token_with};
    use crate::publisher::{NpmAccess, NpmAuth, NpmPacker, NpmProvenance, NpmUpload};

    let gh_pkg = NpmUpload {
        packer: NpmPacker::Bun,
        registry: "https://npm.pkg.github.com".into(),
        access: NpmAccess::Restricted,
        auth: NpmAuth::Auto,
        provenance: NpmProvenance::Auto,
        dist_tag: "latest".into(),
    };
    let gh_tok = resolve_npm_token_with(
        &gh_pkg,
        "@acme/web",
        None,
        |k| (k == "GITHUB_TOKEN").then(|| "ghp_tok".into()),
        |_, _| unreachable!(),
    )
    .expect("gh packages auto uses GITHUB_TOKEN");
    assert_eq!(gh_tok.token, "ghp_tok");
    let gh_tok_mode = NpmUpload {
        auth: NpmAuth::Token,
        ..gh_pkg.clone()
    };
    assert_eq!(
        resolve_npm_token_with(
            &gh_tok_mode,
            "@acme/web",
            None,
            |k| (k == "GITHUB_TOKEN").then(|| "ghp_tok".into()),
            |_, _| unreachable!(),
        )
        .expect("token mode uses GITHUB_TOKEN")
        .token,
        "ghp_tok"
    );
    let _ = resolve_npm_token_with(&gh_pkg, "@acme/web", None, |_| None, |_, _| unreachable!())
        .expect_err("auto without creds fails");

    let base_npm = NpmUpload {
        packer: NpmPacker::Bun,
        registry: "https://registry.npmjs.org".into(),
        access: NpmAccess::Public,
        auth: NpmAuth::Auto,
        provenance: NpmProvenance::Never,
        dist_tag: "latest".into(),
    };
    let oidc_auto = resolve_npm_token_with(
        &base_npm,
        "@acme/web",
        None,
        |k| {
            matches!(
                k,
                "ACTIONS_ID_TOKEN_REQUEST_URL" | "ACTIONS_ID_TOKEN_REQUEST_TOKEN"
            )
            .then(|| "x".into())
        },
        |_, _| {
            Ok(ResolvedNpmAuth {
                token: "oidc_tok".into(),
                used_oidc: true,
            })
        },
    )
    .expect("auto oidc");
    assert!(oidc_auto.used_oidc);
}

#[tokio::test]
async fn maybe_attach_npm_provenance_with_covers_policy_and_sigstore_signing() {
    use std::collections::BTreeMap;

    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use tokio::task::spawn_blocking;
    use verctl_registry::npm::SIGSTORE_BUNDLE_V03_MEDIA_TYPE;
    use wiremock::MockServer;

    use super::npm_auth::{ResolvedNpmAuth, maybe_attach_npm_provenance_with};
    use crate::publisher::{NpmAccess, NpmAuth, NpmPacker, NpmProvenance, NpmUpload};

    let server = MockServer::start().await;
    let uri = server.uri();
    mount_sigstore_test_mocks(&server).await;

    let mut packed = make_test_packed_npm();
    let base_npm = NpmUpload {
        packer: NpmPacker::Bun,
        registry: "https://registry.npmjs.org".into(),
        access: NpmAccess::Public,
        auth: NpmAuth::Auto,
        provenance: NpmProvenance::Never,
        dist_tag: "latest".into(),
    };
    let oidc_auto = ResolvedNpmAuth {
        token: "oidc_tok".into(),
        used_oidc: true,
    };

    maybe_attach_npm_provenance_with(
        &base_npm,
        &oidc_auto,
        &mut packed,
        &uri,
        &uri,
        |_| None,
        |_, _| Ok(String::new()),
    )
    .expect("never skips");
    assert!(
        packed.document["_attachments"]
            .get("@acme/web-1.0.0.sigstore")
            .is_none()
    );

    let auto_npm = NpmUpload {
        provenance: NpmProvenance::Auto,
        ..base_npm.clone()
    };
    maybe_attach_npm_provenance_with(
        &auto_npm,
        &oidc_auto,
        &mut packed,
        &uri,
        &uri,
        |_| None,
        |_, _| Ok(String::new()),
    )
    .expect("auto skips when repo not public");

    let always_npm = NpmUpload {
        provenance: NpmProvenance::Always,
        ..base_npm
    };
    let env_map = BTreeMap::from([
        ("GITHUB_REPOSITORY", "acme/web"),
        ("GITHUB_REPOSITORY_ID", "1"),
        ("GITHUB_REPOSITORY_OWNER_ID", "2"),
        ("GITHUB_SHA", "deadbeef"),
        ("GITHUB_REF", "refs/heads/main"),
        (
            "GITHUB_WORKFLOW_REF",
            "acme/web/.github/workflows/release.yml@refs/heads/main",
        ),
        ("GITHUB_RUN_ID", "9"),
        ("GITHUB_EVENT_NAME", "push"),
    ]);
    let jwt = format!(
        "h.{}.s",
        URL_SAFE_NO_PAD.encode(r#"{"sub":"repo:acme/web:ref:refs/heads/main"}"#)
    );
    let signed = spawn_blocking(move || {
        maybe_attach_npm_provenance_with(
            &always_npm,
            &oidc_auto,
            &mut packed,
            &uri,
            &uri,
            |k| env_map.get(k).map(|v| (*v).to_owned()),
            |_, _| Ok(jwt.clone()),
        )?;
        Ok::<_, anyhow::Error>(packed)
    })
    .await
    .expect("join")
    .expect("signed provenance");
    assert_eq!(
        signed.document["_attachments"]["@acme/web-1.0.0.sigstore"]["content_type"],
        SIGSTORE_BUNDLE_V03_MEDIA_TYPE
    );
}

async fn mount_upload_npm_mocks(server: &wiremock::MockServer, uri: &str) {
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, ResponseTemplate};

    Mock::given(method("PUT"))
        .and(path("/@acme%2fweb"))
        .respond_with(ResponseTemplate::new(201))
        .up_to_n_times(1)
        .mount(server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/@acme%2fweb"))
        .respond_with(ResponseTemplate::new(409))
        .up_to_n_times(1)
        .mount(server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/@acme%2fweb"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "9"))
        .up_to_n_times(1)
        .mount(server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/@acme%2fweb"))
        .respond_with(
            ResponseTemplate::new(401)
                .insert_header("www-authenticate", "OTP")
                .set_body_json(json!({
                    "authUrl": format!("{uri}/otp"),
                    "doneUrl": format!("{uri}/done"),
                })),
        )
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/@acme%2fweb"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "versions": { "1.0.0": {} }
        })))
        .mount(server)
        .await;
}

#[tokio::test]
async fn upload_packed_npm_covers_published_already_rate_limit_and_otp() {
    use std::path::PathBuf;
    use std::time::Duration;

    use tokio::task::spawn_blocking;
    use verctl_registry::Check;
    use wiremock::MockServer;

    use super::upload::upload_packed_npm;
    use crate::publisher::Upload;

    let server = MockServer::start().await;
    let uri = server.uri();
    mount_upload_npm_mocks(&server, &uri).await;

    let packed = make_test_packed_npm();
    let upload = Upload {
        name: "@acme/web".into(),
        version: "1.0.0".into(),
        manifest: PathBuf::from("package.json"),
        argv: Vec::new(),
        check: Check::Npm {
            registry: uri.clone(),
            name: "@acme/web".into(),
        },
        workspace_deps: Vec::new(),
        npm: None,
    };

    let (r1, r2, r3, r4) = spawn_blocking({
        let uri = uri.clone();
        move || {
            let delays = [Duration::ZERO];
            let published = upload_packed_npm(
                &upload,
                &uri,
                "tok",
                &packed,
                "@acme/web@1.0.0",
                "",
                &delays,
            );
            let already = upload_packed_npm(
                &upload,
                &uri,
                "tok",
                &packed,
                "@acme/web@1.0.0",
                "",
                &delays,
            );
            let rate_limited = upload_packed_npm(
                &upload,
                &uri,
                "tok",
                &packed,
                "@acme/web@1.0.0",
                "",
                &delays,
            );
            let otp = upload_packed_npm(
                &upload,
                &uri,
                "tok",
                &packed,
                "@acme/web@1.0.0",
                "",
                &delays,
            );
            (published, already, rate_limited, otp)
        }
    })
    .await
    .expect("join");

    assert_eq!(r1.expect("201"), None);
    assert_eq!(r2.expect("409").as_deref(), Some("already"));
    assert!(r3.expect_err("429").is::<super::burst::RateLimited>());
    let otp_err = format!("{:#}", r4.expect_err("401 otp")).replace(&uri, "<registry>");
    insta::assert_snapshot!(
        otp_err,
        @"npm publish @acme/web@1.0.0 to <registry> requires interactive 2FA OTP; run `verctl release bootstrap` locally for initial publish or configure npm OIDC trusted publishing with `verctl release trust`"
    );
}
