use std::fs;
use std::path::Path;
use std::time::Duration;

use indoc::{formatdoc, indoc};
use verctl_core::config::Config;
use verctl_core::registry_token::RegistryToken;
use verctl_registry::{self as registry, CRATES_IO_INDEX, CratesIo};
use verctl_test_support::{Root, Suite};

use crate::Writes;
use crate::publish::{
    Allow, BurstHandling, Entry, PendingRun, Scope, Uploaded, publish_checked, rate_limited,
    run_uploads,
};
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
    let error =
        publish_checked(&upload(&dir, 0, "", check), None, CRATES_IO_INDEX, &NO_WAIT).unwrap_err();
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
    let error =
        publish_checked(&upload(&dir, 1, "", check), None, CRATES_IO_INDEX, &NO_WAIT).unwrap_err();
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
        RegistryToken::resolve(Some("t0ken".into()), None, "CARGO_REGISTRIES_DEMO_TOKEN").unwrap();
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
    let Ok(Uploaded {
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
