use std::os::unix::fs::symlink;
use std::path::Path;

use indoc::indoc;
use verctl_test_support::{Suite, TestRepo};

use super::commit::write_commit;
use super::tree_names;

pub(super) const SIMPLE_CARGO: &str = indoc! {r#"
    [package]
    version = "1.0.0"
"#};

#[test]
fn unexpected_dirty_fails_unless_globbed() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("dirty-glob"));
    repo.file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("secret.env", "TOKEN=leak\n");
    let allowed = [repo.path().join("Cargo.toml")];
    let err = crate::assert_only_allowed(repo.path(), &allowed, &[], crate::IgnoredFiles::Skip)
        .unwrap_err();
    assert!(format!("{err:#}").contains("secret.env"), "{err:#}");
    let staged = crate::assert_only_allowed(
        repo.path(),
        &allowed,
        &["*.env".into()],
        crate::IgnoredFiles::Skip,
    )
    .unwrap();
    assert_eq!(staged.len(), 1);
    assert!(staged[0].ends_with("secret.env"), "{staged:?}");
}

#[test]
fn stage_glob_collects_a_deleted_file() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("deleted-glob"));
    repo.file("Cargo.lock", "old\n")
        .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.remove("Cargo.lock");
    let staged = crate::assert_only_allowed(
        repo.path(),
        &[repo.path().join("Cargo.toml")],
        &["Cargo.lock".into()],
        crate::IgnoredFiles::Skip,
    )
    .unwrap();
    assert_eq!(staged.len(), 1);
    assert!(staged[0].ends_with("Cargo.lock"), "{staged:?}");
    assert!(!repo.root().exists("Cargo.lock"));
}

#[test]
fn stage_glob_collects_files_under_a_tree_not_the_directory() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("tree-glob"));
    repo.file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("src/lib.rs", "fn x() {}\n");
    let staged = crate::assert_only_allowed(
        repo.path(),
        &[repo.path().join("Cargo.toml")],
        &["src/**".into()],
        crate::IgnoredFiles::Skip,
    )
    .unwrap();
    assert_eq!(staged.len(), 1);
    assert!(staged[0].ends_with("src/lib.rs"), "{staged:?}");
    assert!(!staged.iter().any(|path| path.ends_with("src")));
}

#[test]
fn ignored_workdir_paths_are_not_unexpected() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("ignored-workdir"));
    repo.file(".gitignore", "/target\n")
        .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("target/debug/verctl", "bin\n");
    crate::assert_only_allowed(
        repo.path(),
        &[repo.path().join("Cargo.toml")],
        &[],
        crate::IgnoredFiles::Skip,
    )
    .unwrap();
}

#[test]
fn stage_ignored_opt_in_collects_gitignored_files() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("ignored-opt-in"));
    repo.file(".gitignore", "/generated.rs\n")
        .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("generated.rs", "gen\n");
    let allowed = [repo.path().join("Cargo.toml")];
    let off = crate::assert_only_allowed(
        repo.path(),
        &allowed,
        &["generated.rs".into()],
        crate::IgnoredFiles::Skip,
    )
    .unwrap();
    assert!(off.is_empty(), "{off:?}");
    let on = crate::assert_only_allowed(
        repo.path(),
        &allowed,
        &["generated.rs".into()],
        crate::IgnoredFiles::Include,
    )
    .unwrap();
    assert_eq!(on.len(), 1);
    assert!(on[0].ends_with("generated.rs"), "{on:?}");
}

#[test]
fn stage_ignored_recurses_a_gitignored_directory() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("ignored-dir"));
    repo.file(".gitignore", "/dist\n")
        .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("dist/out.js", "ok\n");
    let allowed = [repo.path().join("Cargo.toml")];
    let staged = crate::assert_only_allowed(
        repo.path(),
        &allowed,
        &["dist/**".into()],
        crate::IgnoredFiles::Include,
    )
    .unwrap();
    assert_eq!(staged.len(), 1);
    assert!(staged[0].ends_with("dist/out.js"), "{staged:?}");
}

#[test]
fn stage_ignored_pathspec_does_not_collect_other_ignored_trees() {
    let suite = Suite::new("git-status");
    let repo = TestRepo::init(suite.scenario("ignored-pathspec"));
    repo.file(
        ".gitignore",
        indoc! {"
            /dist
            /target
        "},
    )
    .file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file("dist/out.js", "ok\n")
        .file("target/debug/verctl", "bin\n")
        .file("target/CACHEDIR.TAG", "tag\n");
    let staged = crate::assert_only_allowed(
        repo.path(),
        &[repo.path().join("Cargo.toml")],
        &["dist/**".into()],
        crate::IgnoredFiles::Include,
    )
    .unwrap();
    assert_eq!(staged.len(), 1, "{staged:?}");
    assert!(staged[0].ends_with("dist/out.js"), "{staged:?}");
    assert!(
        !staged
            .iter()
            .any(|path| path.to_string_lossy().contains("target")),
        "{staged:?}"
    );
}

#[test]
fn dotted_relative_paths_stage() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("dotted-rel"));
    repo.file("Cargo.toml", SIMPLE_CARGO);
    repo.commit("init");
    repo.file(
        "Cargo.toml",
        indoc! {r#"
            [package]
            version = "1.0.1"
        "#},
    );
    let oid =
        write_commit(repo.path(), &[Path::new("./Cargo.toml").to_path_buf()]).expect("commit");
    let names = tree_names(&repo, &oid);
    assert!(names.iter().any(|name| name == "Cargo.toml"), "{names:?}");
}

/// `version --pr` runs from the repository root and finds it as `.`, and
/// gix then reports `.` as the workdir, which no path strips. The commit
/// resolves the workdir absolute first. The test binary runs in this
/// crate's checkout, which is that root.
#[test]
fn a_workdir_found_from_dot_resolves_paths() {
    let repo = crate::discover(Path::new(".")).unwrap();
    let workdir = crate::absolute_workdir(&repo).unwrap();
    assert!(workdir.is_absolute(), "{}", workdir.display());
    assert_eq!(
        crate::workdir_rel(&workdir, Path::new("./Cargo.toml")).unwrap(),
        Path::new("Cargo.toml")
    );
}

/// A checkout reached through a symlink has a workdir spelled through the
/// link, while the dirty-path check returns canonical paths; both resolve.
#[cfg(unix)]
#[test]
fn a_symlinked_workdir_takes_canonical_paths() {
    let suite = Suite::new("git-commit");
    let repo = TestRepo::init(suite.scenario("real"));
    repo.file("Cargo.toml", "version = 1\n");
    repo.commit("init");
    repo.file("Cargo.toml", "version = 2\n");
    let links = suite.scenario("links");
    let link = links.path().join("checkout");
    symlink(repo.path(), &link).unwrap();
    let canonical = repo.path().canonicalize().unwrap().join("Cargo.toml");
    let workdir = crate::absolute_workdir(&crate::discover(&link).unwrap()).unwrap();
    assert_eq!(
        crate::workdir_rel(&workdir, &canonical).unwrap(),
        Path::new("Cargo.toml")
    );
    assert_eq!(
        crate::workdir_rel(&workdir, &link.join("Cargo.toml")).unwrap(),
        Path::new("Cargo.toml")
    );
}
