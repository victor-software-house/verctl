use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use flate2::read::GzDecoder;
use indoc::indoc;
use tar::{Archive, EntryType};

use super::{SymlinkPolicy, write_tar_gz};

#[test]
fn writes_gzipped_tarball_preserving_order_modes_and_directories() {
    let dir = tempfile::TempDir::new().unwrap();
    let bin = dir.path().join("demo");
    let header = dir.path().join("include/example/vt.h");
    let script = indoc! {"
        #!/bin/sh
        echo hi
    "};
    fs::create_dir_all(header.parent().unwrap()).unwrap();
    fs::write(&bin, script).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(&header, b"int vt(void);\n").unwrap();
    fs::set_permissions(&header, fs::Permissions::from_mode(0o644)).unwrap();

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
    let dir = tempfile::TempDir::new().unwrap();
    let target = dir.path().join("secret.txt");
    let link = dir.path().join("link.txt");
    fs::write(&target, b"secret").unwrap();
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
    let dir = tempfile::TempDir::new().unwrap();
    let lib_dir = dir.path().join("lib");
    fs::create_dir_all(&lib_dir).unwrap();
    fs::write(lib_dir.join("libfoo.so.1"), b"elf").unwrap();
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
fn vendored_policy_rejects_chained_and_absolute_symlink_escapes() {
    let outer = tempfile::TempDir::new().unwrap();
    fs::write(outer.path().join("outside.txt"), b"secret").unwrap();
    let root = outer.path().join("archive-root");
    let lib_dir = root.join("lib");
    fs::create_dir_all(&lib_dir).unwrap();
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

    fs::remove_file(lib_dir.join("e")).unwrap();
    fs::remove_file(lib_dir.join("d")).unwrap();
    symlink(outer.path().join("outside.txt"), lib_dir.join("abs.so")).unwrap();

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

    fs::remove_file(lib_dir.join("abs.so")).unwrap();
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
