use std::fs::{File, Permissions, set_permissions};
use std::io::Read;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use flate2::read::GzDecoder;
use indoc::indoc;
use tar::{Archive, EntryType};
use verctl_test_support::Suite;

use super::{SymlinkPolicy, write_tar_gz};

#[test]
fn writes_gzipped_tarball_preserving_order_modes_and_directories() {
    let suite = Suite::new("release-tarball");
    let dir = suite.scenario("order-modes");
    let script = indoc! {"
        #!/bin/sh
        echo hi
    "};
    let bin = dir.file("demo", script);
    set_permissions(&bin, Permissions::from_mode(0o755)).unwrap();
    let header = dir.file("include/example/vt.h", b"int vt(void);\n");
    set_permissions(&header, Permissions::from_mode(0o644)).unwrap();

    let archive = dir.path().join("demo.tar.gz");
    write_tar_gz(
        &archive,
        dir.path(),
        &["demo".into(), "include".into()],
        SymlinkPolicy::Reject,
    )
    .unwrap();

    let decoder = GzDecoder::new(File::open(&archive).unwrap());
    let mut tar = Archive::new(decoder);
    let mut entries = Vec::new();
    for entry in tar.entries().unwrap() {
        let mut entry = entry.unwrap();
        let path = entry
            .path()
            .unwrap()
            .display()
            .to_string()
            .trim_end_matches('/')
            .to_owned();
        let is_dir = entry.header().entry_type().is_dir();
        let mode = entry.header().mode().unwrap();
        let mut content = Vec::new();
        entry.read_to_end(&mut content).unwrap();
        entries.push((path, is_dir, mode, content));
    }
    assert_eq!(
        entries,
        [
            ("demo".to_owned(), false, 0o755, script.as_bytes().to_vec()),
            ("include".to_owned(), true, 0o755, Vec::new()),
            ("include/example".to_owned(), true, 0o755, Vec::new()),
            (
                "include/example/vt.h".to_owned(),
                false,
                0o644,
                b"int vt(void);\n".to_vec()
            ),
        ]
    );
}

#[test]
fn rejects_symlinks_under_reject_policy() {
    let suite = Suite::new("release-tarball");
    let dir = suite.scenario("reject-symlinks");
    let target = dir.file("secret.txt", b"secret");
    let link = dir.path().join("link.txt");
    symlink(&target, &link).unwrap();

    let archive = dir.path().join("demo.tar.gz");
    let error = write_tar_gz(
        &archive,
        dir.path(),
        &["link.txt".into()],
        SymlinkPolicy::Reject,
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("symlink"), "{error:#}");
    assert!(!archive.exists());
}

#[test]
fn vendored_policy_preserves_in_root_relative_symlinks_and_rejects_escapes() {
    let suite = Suite::new("release-tarball");
    let dir = suite.scenario("vendored-relative");
    dir.file("lib/libfoo.so.1", b"elf");
    let lib_dir = dir.path().join("lib");
    symlink("libfoo.so.1", lib_dir.join("libfoo.so")).unwrap();

    let archive = dir.path().join("vendored.tar.gz");
    write_tar_gz(
        &archive,
        dir.path(),
        &["lib".into()],
        SymlinkPolicy::PreserveRelativeInRoot,
    )
    .unwrap();

    let decoder = GzDecoder::new(File::open(&archive).unwrap());
    let mut tar = Archive::new(decoder);
    let mut found_link = None;
    for entry in tar.entries().unwrap() {
        let entry = entry.unwrap();
        if entry.header().entry_type() == EntryType::Symlink {
            found_link = Some((
                entry.path().unwrap().display().to_string(),
                entry
                    .link_name()
                    .expect("read link_name")
                    .expect("symlink target")
                    .into_owned(),
            ));
        }
    }
    assert_eq!(
        found_link,
        Some((
            "lib/libfoo.so".to_owned(),
            Path::new("libfoo.so.1").to_path_buf()
        ))
    );

    symlink("../../escape", lib_dir.join("bad.so")).unwrap();
    let bad_archive = dir.path().join("bad.tar.gz");
    let error = write_tar_gz(
        &bad_archive,
        dir.path(),
        &["lib".into()],
        SymlinkPolicy::PreserveRelativeInRoot,
    )
    .unwrap_err();
    assert!(
        format!("{error:#}").contains("outside archive root"),
        "{error:#}"
    );
    assert!(!bad_archive.exists());
}

#[test]
fn vendored_policy_rejects_chained_symlink_escape() {
    let suite = Suite::new("release-tarball");
    let outer = suite.scenario("chained-escape");
    outer.file("outside.txt", b"secret");
    let lib_dir = outer.dir("archive-root/lib");
    let root = outer.path().join("archive-root");
    symlink(".", lib_dir.join("d")).unwrap();
    symlink("d/../../outside.txt", lib_dir.join("e")).unwrap();

    let chained = outer.path().join("chained.tar.gz");
    let chained_err = write_tar_gz(
        &chained,
        &root,
        &["lib".into()],
        SymlinkPolicy::PreserveRelativeInRoot,
    )
    .unwrap_err();
    assert!(
        format!("{chained_err:#}").contains("outside archive root"),
        "{chained_err:#}"
    );
    assert!(!chained.exists());
}

#[test]
fn vendored_policy_rejects_absolute_symlink_escape() {
    let suite = Suite::new("release-tarball");
    let outer = suite.scenario("absolute-escape");
    let outside = outer.file("outside.txt", b"secret");
    let lib_dir = outer.dir("archive-root/lib");
    let root = outer.path().join("archive-root");
    symlink(&outside, lib_dir.join("abs.so")).unwrap();

    let abs = outer.path().join("abs.tar.gz");
    let abs_err = write_tar_gz(
        &abs,
        &root,
        &["lib".into()],
        SymlinkPolicy::PreserveRelativeInRoot,
    )
    .unwrap_err();
    assert!(
        format!("{abs_err:#}").contains("outside archive root"),
        "{abs_err:#}"
    );
    assert!(!abs.exists());
}

#[test]
fn vendored_policy_rejects_dangling_symlink() {
    let suite = Suite::new("release-tarball");
    let outer = suite.scenario("dangling");
    let lib_dir = outer.dir("archive-root/lib");
    let root = outer.path().join("archive-root");
    symlink("libmissing.so.1", lib_dir.join("dangling.so")).unwrap();

    let dangling = outer.path().join("dangling.tar.gz");
    let dangling_err = write_tar_gz(
        &dangling,
        &root,
        &["lib".into()],
        SymlinkPolicy::PreserveRelativeInRoot,
    )
    .unwrap_err();
    assert!(
        format!("{dangling_err:#}").contains("dangling symlink"),
        "{dangling_err:#}"
    );
    assert!(!dangling.exists());
}
