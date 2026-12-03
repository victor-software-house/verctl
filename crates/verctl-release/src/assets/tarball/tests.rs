use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::{PermissionsExt, symlink};

use flate2::read::GzDecoder;
use indoc::indoc;
use tar::Archive;

use super::write_tar_gz;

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
    write_tar_gz(&archive, dir.path(), &["demo".into(), "include".into()]).unwrap();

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
fn rejects_symlinks_in_tarball_entries() {
    let dir = tempfile::TempDir::new().unwrap();
    let target = dir.path().join("secret.txt");
    let link = dir.path().join("link.txt");
    fs::write(&target, b"secret").unwrap();
    symlink(&target, &link).unwrap();

    let archive = dir.path().join("demo.tar.gz");
    let error = write_tar_gz(&archive, dir.path(), &["link.txt".into()]).unwrap_err();
    assert!(format!("{error:#}").contains("symlink"), "{error:#}");
    assert!(!archive.exists());
}
