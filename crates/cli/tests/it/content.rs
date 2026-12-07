//! The check on the content of a Version PR. A branch passes when every change
//! is one the version step makes from the merge-base. Every other change fails
//! and is named.
//!
//! Each fixture commits a merge-base on `main`. It then builds the Version PR
//! on `verctl/release/main` with the version step's own library calls. The
//! expected bytes therefore come from the code under test.

mod changelogs;
mod lockfiles;
mod pin_checks;

use std::os::unix::fs::symlink;
use std::path::Path;

use indoc::{formatdoc, indoc};
use verctl::config::Config;
use verctl::{
    changelog, content, fragment, git, pins, prepare, pull_request, release, templates, versions,
};

use crate::common;
use crate::common::{Suite, TestRepo};

const ORIGIN: &str = "https://github.com/victor-software-house/demo.git";

/// A repository whose merge-base is on `main`, tracked as `origin/main`.
struct Repo<'suite>(TestRepo<'suite>);

impl<'suite> Repo<'suite> {
    fn new(suite: &'suite Suite, name: &str, config: &str) -> Self {
        let repo = TestRepo::init(suite.scenario(name));
        let _ = common::write_config(repo.root(), config);
        Self(repo)
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn write(&self, relative: &str, body: &str) {
        self.0.file(relative, body);
    }

    fn read(&self, relative: &str) -> String {
        self.0.root().read(relative)
    }

    fn copy(&self, name: &str, relative: &str) {
        self.write(relative, &testdata(name));
    }

    /// Commit the merge-base on `main`, track it as `origin/main`, and start
    /// the Version PR branch from it.
    fn branch(&self) {
        let sha = self.0.commit("base");
        self.0.git(&["remote", "add", "origin", ORIGIN]);
        self.0
            .git(&["update-ref", "refs/remotes/origin/main", &sha]);
        self.0.git(&["checkout", "-q", "-b", "verctl/release/main"]);
    }

    /// What `verctl version` writes before it runs any command: manifests,
    /// pins, served files, CHANGELOG sections, and consumed fragments.
    fn version_step(&self) {
        let root = self.root();
        let config = self.config();
        let fragments = fragment::load_dir(&root.join(".changeset")).expect("fragments");
        let (plan, dep_rewrites) =
            prepare::plan_with_dependencies(&config, &fragments, root).expect("plan");
        let dep_entries = prepare::changelog_dependencies(&dep_rewrites);
        let recovered =
            release::recovered_fragments(root, &root.join(".changeset"), &plan, &fragments)
                .expect("recovered");
        let origins = release::origins_with(root, None, &config.changelog, &fragments, &recovered)
            .expect("origins");
        let shown: Vec<fragment::Fragment> = recovered
            .iter()
            .map(|entry| entry.fragment.clone())
            .chain(fragments.iter().cloned())
            .collect();
        let planned: Vec<(String, String)> = plan
            .iter()
            .map(|entry| (entry.name.clone(), entry.to.clone()))
            .collect();
        prepare::apply_plan(&plan).expect("apply");
        prepare::apply_unbumped_dependents(&config, root, &plan).expect("dependents");
        pins::write(root, &config.pins, &planned).expect("pins");
        if templates::any(root, &config.templates).expect("templates") {
            let versions = release::served_versions(root, &config, &planned);
            templates::write(root, &config.templates, &config.pins, &versions).expect("render");
        }
        let date = config.changelog.dates.then(changelog::utc_date_today);
        let compare_urls = release::compare_urls_for(&config, root, &plan);
        let header = fragment::load_release_header(&root.join(".changeset")).expect("header");
        let options = release::SectionOptions {
            date: date.as_deref(),
            compare_urls: &compare_urls,
            summary: header.as_ref().map(|hdr| hdr.summary.as_str()),
            template: None,
        };
        release::write_changelogs_with_options(
            &config,
            root,
            &plan,
            &shown,
            &origins,
            &dep_entries,
            &options,
        )
        .expect("changelogs");
        release::consume_fragments(release::contributing_fragments(&plan, &fragments))
            .expect("consume");
    }

    fn commit(&self) {
        self.0.commit("version");
    }

    fn config(&self) -> Config {
        Config::load(&self.root().join(common::TEST_CONFIG_FILE)).expect("config")
    }

    fn check(&self) -> anyhow::Result<Vec<String>> {
        let inputs = content::Inputs::new(
            self.root().join(common::TEST_CONFIG_FILE),
            self.root().join(".changeset"),
        );
        content::check(
            self.root(),
            &self.config(),
            &inputs,
            &versions::stock_candidates(),
        )
    }

    fn passes(&self) {
        if let Err(error) = self.check() {
            panic!("{error:#}");
        }
    }

    /// The check fails, and its message lists each of `names`.
    fn fails_naming(&self, names: &[&str]) {
        let message = format!("{:#}", self.check().expect_err("the check passed"));
        for name in names {
            assert!(message.contains(name), "{name} missing from: {message}");
        }
    }
}

/// A fragment containing `bumps`, one `package: bump` line.
fn fragment(bumps: &str) -> String {
    formatdoc! {"
        ---
        {bumps}
        ---

        Change.
    "}
}

const DEMO_CONFIG: &str = indoc! {"
    packages:
      - name: demo
        path: Cargo.toml
"};

/// `demo` 1.0.0 at `Cargo.toml` with a CHANGELOG, and `pending` as its only
/// fragment when there is one.
fn crate_repo<'suite>(suite: &'suite Suite, name: &str, pending: Option<&str>) -> Repo<'suite> {
    let repo = Repo::new(suite, name, DEMO_CONFIG);
    repo.write(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"

            [dependencies]
            foo = "1.0"
        "#},
    );
    repo.write("src/lib.rs", "");
    repo.write(
        "CHANGELOG.md",
        indoc! {"
            # Changelog

            ## 1.0.0

            - Start.
        "},
    );
    if let Some(bumps) = pending {
        repo.write(".changeset/fix.md", &fragment(bumps));
    }
    repo.branch();
    repo
}

#[test]
fn a_version_pr_that_applies_the_plan_passes() {
    let suite = Suite::new("content-applies-plan");
    let repo = crate_repo(&suite, "plan", Some("demo: patch"));
    repo.version_step();
    repo.commit();
    assert!(repo.read("Cargo.toml").contains(r#"version = "1.0.1""#));
    repo.passes();
}

#[test]
fn a_version_pr_that_carries_a_source_change_fails() {
    let suite = Suite::new("content-source-change");
    let repo = crate_repo(&suite, "source", Some("demo: patch"));
    repo.version_step();
    repo.write("src/main.rs", "fn main() {}");
    repo.commit();
    repo.fails_naming(&["src/main.rs", "does not write"]);
}

/// A symlink contains no bytes the version step writes, so retargeting one is a
/// change the version step does not make.
#[test]
fn a_version_pr_that_retargets_a_symlink_fails() {
    let suite = Suite::new("content-symlink-retarget");
    let repo = crate_repo(&suite, "symlink", Some("demo: patch"));
    symlink("Cargo.toml", repo.root().join("link")).expect("symlink");
    repo.0.commit("link");
    repo.0
        .git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    repo.version_step();
    repo.0.root().remove("link");
    symlink("CHANGELOG.md", repo.root().join("link")).expect("symlink");
    repo.commit();
    repo.fails_naming(&["link", "does not write"]);
}

/// An uncommitted retarget counts too: the local version branch checks the
/// working tree.
#[test]
fn an_uncommitted_symlink_retarget_fails() {
    let suite = Suite::new("content-symlink-uncommitted");
    let repo = crate_repo(&suite, "symlink", Some("demo: patch"));
    symlink("Cargo.toml", repo.root().join("link")).expect("symlink");
    repo.0.commit("link");
    repo.0
        .git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    repo.version_step();
    repo.0.root().remove("link");
    symlink("CHANGELOG.md", repo.root().join("link")).expect("symlink");
    repo.fails_naming(&["link", "does not write"]);
}

/// A submodule moved to another commit is a change the version step does not
/// make.
#[test]
fn a_version_pr_that_moves_a_submodule_fails() {
    let suite = Suite::new("content-submodule");
    let repo = crate_repo(&suite, "submodule", Some("demo: patch"));
    let head = repo.0.git(&["rev-parse", "HEAD"]);
    repo.0.root().dir("vendor/sub");
    let gitlink = |sha: &str| {
        repo.0.git(&[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{sha},vendor/sub"),
        ]);
    };
    gitlink(&head);
    repo.0.git(&["commit", "-q", "-m", "submodule"]);
    repo.0
        .git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    repo.version_step();
    gitlink(&"1".repeat(40));
    repo.commit();
    repo.fails_naming(&["vendor/sub", "does not write"]);
}

/// The write set comes from the merge-base, so adding a path to
/// `prepare.stage` on the Version PR does not let it change that path.
#[test]
fn a_version_pr_that_widens_its_own_write_set_fails() {
    let suite = Suite::new("content-widen-write-set");
    let repo = crate_repo(&suite, "widen", Some("demo: patch"));
    repo.version_step();
    let _ = common::write_config(
        repo.0.root(),
        indoc! {"
            prepare:
              stage: [src/lib.rs]
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    repo.write("src/lib.rs", "pub fn added() {}");
    repo.commit();
    repo.fails_naming(&["src/lib.rs", ".config/ver.yaml"]);
}

/// The pull request that removes `prepare.version_label` has a merge-base
/// config the running verctl refuses. The check is skipped with a notice that
/// names it and the load error, and the config on HEAD still loads.
#[test]
fn a_merge_base_config_that_does_not_load_skips_the_check_with_a_notice() {
    let suite = Suite::new("content-invalid-merge-base");
    let repo = Repo::new(
        &suite,
        "merge-base",
        indoc! {"
            prepare:
              version_label: true
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    repo.write(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    );
    repo.write(".changeset/fix.md", &fragment("demo: patch"));
    repo.branch();
    let _ = common::write_config(
        repo.0.root(),
        indoc! {"
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    repo.commit();
    let redact_temp = |notice: &str| {
        let marker = "does not load: ";
        let suffix = "/.config/ver.yaml";
        if let Some(start) = notice.find(marker) {
            let after_marker = start + marker.len();
            if let Some(rel) = notice[after_marker..].find(suffix) {
                return format!(
                    "{}<temp>{}",
                    &notice[..after_marker],
                    &notice[after_marker + rel..]
                );
            }
        }
        notice.to_owned()
    };
    let notices = repo.check().expect("the check is skipped");
    assert_eq!(notices.len(), 1, "{notices:?}");
    insta::assert_snapshot!(redact_temp(&notices[0]), @"the Version PR content check is skipped: the config at the merge-base does not load: <temp>/.config/ver.yaml:2:3: prepare: prepare.version_label is removed: the Version PR is no longer labeled; delete this key");

    let inputs = content::Inputs::new(
        repo.root().join(common::TEST_CONFIG_FILE),
        repo.root().join(".changeset"),
    );
    let candidates = versions::stock_candidates();
    let base = git::MergeBase::read(repo.root(), &candidates)
        .expect("merge-base")
        .expect("a merge-base");
    let found = pull_request::problems(repo.root(), &repo.config(), &inputs, &base, &candidates)
        .expect("the rule is skipped");
    assert!(found.problems.is_empty(), "{found:?}");
    assert_eq!(found.notices.len(), 1, "{found:?}");
    insta::assert_snapshot!(redact_temp(&found.notices[0]), @"the publish-setting rule is skipped: the config at the merge-base does not load: <temp>/.config/ver.yaml:2:3: prepare: prepare.version_label is removed: the Version PR is no longer labeled; delete this key");
}

#[test]
fn a_path_prepare_stage_names_at_the_merge_base_may_change() {
    let suite = Suite::new("content-prepare-stage");
    let repo = Repo::new(
        &suite,
        "stage",
        indoc! {"
            prepare:
              stage: [docs/version.txt]
            packages:
              - name: demo
                path: Cargo.toml
        "},
    );
    repo.write(
        "Cargo.toml",
        indoc! {r#"
            [package]
            name = "demo"
            version = "1.0.0"
        "#},
    );
    repo.write("docs/version.txt", "1.0.0");
    repo.write(".changeset/fix.md", &fragment("demo: patch"));
    repo.branch();
    repo.version_step();
    repo.write("docs/version.txt", "1.0.1");
    repo.commit();
    repo.passes();
}

#[test]
fn a_version_pr_that_adds_a_dependency_fails() {
    let suite = Suite::new("content-add-dep");
    let repo = crate_repo(&suite, "dep", Some("demo: patch"));
    repo.version_step();
    let manifest = repo.read("Cargo.toml");
    repo.write("Cargo.toml", &format!(r#"{manifest}serde = "1""#));
    repo.commit();
    repo.fails_naming(&["Cargo.toml", "dependencies.serde"]);
}

#[test]
fn a_requirement_no_pin_explains_fails() {
    let suite = Suite::new("content-req-no-pin");
    let repo = crate_repo(&suite, "req", Some("demo: patch"));
    repo.version_step();
    let manifest = repo
        .read("Cargo.toml")
        .replace(r#"foo = "1.0""#, r#"foo = "1.1""#);
    repo.write("Cargo.toml", &manifest);
    repo.commit();
    repo.fails_naming(&["Cargo.toml", "dependencies.foo"]);
}

/// A version moved by hand, with no fragment to plan it, is a change the
/// version step does not make.
#[test]
fn a_version_no_fragment_plans_fails() {
    let suite = Suite::new("content-no-fragment");
    let repo = crate_repo(&suite, "no-frag", None);
    let manifest = repo.read("Cargo.toml").replace("1.0.0", "1.0.1");
    repo.write("Cargo.toml", &manifest);
    repo.commit();
    repo.fails_naming(&["Cargo.toml", "does not write"]);
}

#[test]
fn a_version_pr_without_the_changelog_section_fails() {
    let suite = Suite::new("content-no-changelog");
    let repo = crate_repo(&suite, "no-changelog", Some("demo: patch"));
    let changelog = repo.read("CHANGELOG.md");
    repo.version_step();
    repo.write("CHANGELOG.md", &changelog);
    repo.commit();
    repo.fails_naming(&["CHANGELOG.md", "demo 1.0.1"]);
}

#[test]
fn a_version_pr_that_rewrites_an_older_changelog_section_fails() {
    let suite = Suite::new("content-older-changelog");
    let repo = crate_repo(&suite, "older", Some("demo: patch"));
    repo.version_step();
    let changelog = repo.read("CHANGELOG.md").replace("- Start.", "- Started.");
    repo.write("CHANGELOG.md", &changelog);
    repo.commit();
    repo.fails_naming(&["CHANGELOG.md", "line"]);
}

#[test]
fn a_version_pr_that_keeps_a_consumed_fragment_fails() {
    let suite = Suite::new("content-kept-fragment");
    let repo = crate_repo(&suite, "kept", Some("demo: patch"));
    let pending = repo.read(".changeset/fix.md");
    repo.version_step();
    repo.write(".changeset/fix.md", &pending);
    repo.commit();
    repo.fails_naming(&[".changeset/fix.md", "removes"]);
}

#[test]
fn a_fragment_that_bumps_nothing_is_consumed_on_the_version_pr() {
    let suite = Suite::new("content-none-bump");
    let repo = crate_repo(&suite, "none-bump", Some("demo: none"));
    repo.version_step();
    repo.commit();
    assert!(!repo.root().join(".changeset/fix.md").exists());
    repo.passes();
}

/// A lockfile from `tests/fixtures/lockfiles`.
fn testdata(name: &str) -> String {
    verctl_test_support::fixtures!("lockfiles").read(name)
}
