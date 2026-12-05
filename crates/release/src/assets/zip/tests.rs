use std::fs::{Permissions, set_permissions};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;

use flate2::read::DeflateDecoder;
use indoc::indoc;
use verctl_test_support::Suite;

use super::{UNIX_REGULAR_EXEC, UNIX_REGULAR_PLAIN, write_zip};

fn le_u16(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

fn le_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

#[test]
fn writes_valid_deflated_entries_preserving_unix_executable_bits() {
    let suite = Suite::new("release-zip");
    let dir = suite.scenario("deflated-entries");
    let script = indoc! {"
        #!/bin/sh
        echo hi
    "};
    let bin = dir.file("demo", script);
    set_permissions(&bin, Permissions::from_mode(0o755)).unwrap();
    let doc = dir.file("share/README.txt", b"hello zip");
    set_permissions(&doc, Permissions::from_mode(0o644)).unwrap();

    let archive = dir.path().join("demo.zip");
    write_zip(&archive, dir.path(), &["demo".into(), "share".into()]).unwrap();

    let bytes = dir.read_bytes("demo.zip");
    assert!(bytes.len() > 22);
    let eocd = bytes.len() - 22;
    assert_eq!(le_u32(&bytes[eocd..eocd + 4]), 0x0605_4b50);
    assert_eq!(le_u16(&bytes[eocd + 8..eocd + 10]), 2);
    let cd_offset = usize::try_from(le_u32(&bytes[eocd + 16..eocd + 20])).unwrap();

    let mut cursor = cd_offset;
    let mut unpacked = Vec::new();
    for _ in 0..2 {
        assert_eq!(le_u32(&bytes[cursor..cursor + 4]), 0x0201_4b50);
        let comp_len = usize::try_from(le_u32(&bytes[cursor + 20..cursor + 24])).unwrap();
        let name_len = usize::from(le_u16(&bytes[cursor + 28..cursor + 30]));
        let mode = le_u32(&bytes[cursor + 38..cursor + 42]) >> 16;
        let local_off = usize::try_from(le_u32(&bytes[cursor + 42..cursor + 46])).unwrap();
        let name = String::from_utf8(bytes[cursor + 46..cursor + 46 + name_len].to_vec()).unwrap();

        assert_eq!(le_u32(&bytes[local_off..local_off + 4]), 0x0403_4b50);
        let local_name_len = usize::from(le_u16(&bytes[local_off + 26..local_off + 28]));
        let data_start = local_off + 30 + local_name_len;
        let mut decoded = Vec::new();
        DeflateDecoder::new(&bytes[data_start..data_start + comp_len])
            .read_to_end(&mut decoded)
            .unwrap();
        unpacked.push((name, mode, decoded));
        cursor += 46 + name_len;
    }
    assert_eq!(
        unpacked,
        [
            (
                "demo".to_owned(),
                UNIX_REGULAR_EXEC,
                script.as_bytes().to_vec()
            ),
            (
                "share/README.txt".to_owned(),
                UNIX_REGULAR_PLAIN,
                b"hello zip".to_vec()
            ),
        ]
    );
}
