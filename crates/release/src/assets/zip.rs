//! Pure-Rust deterministic PKZIP writer for `format: zip` release assets.
//!
//! Writes Deflate-compressed zip archives using the workspace `flate2` crate
//! with deterministic DOS timestamps (`1980-01-01 00:00:00`) and preserved Unix
//! executable mode bits (`0755` vs `0644`).

use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use tempfile::NamedTempFile;

use super::staging;

const LOCAL_FILE_HEADER_SIG: u32 = 0x0403_4b50;
const CENTRAL_DIR_HEADER_SIG: u32 = 0x0201_4b50;
const END_OF_CENTRAL_DIR_SIG: u32 = 0x0605_4b50;
const VERSION_MADE_BY_UNIX: u16 = 0x0314;
const VERSION_NEEDED: u16 = 20;
const FLAG_UTF8: u16 = 0x0800;
const METHOD_DEFLATE: u16 = 8;
const DOS_TIME_ZERO: u16 = 0x0000;
const DOS_DATE_1980_01_01: u16 = 0x0021;
const UNIX_REGULAR_EXEC: u32 = 0o100_755;
const UNIX_REGULAR_PLAIN: u32 = 0o100_644;

struct CentralRecord {
    name: String,
    crc: u32,
    compressed_len: u32,
    uncompressed_len: u32,
    external_attr: u32,
    local_offset: u32,
}

/// Writes `archive` as a zip archive containing `entries` from `dir`.
///
/// Each entry keeps its relative path under `dir`; directories are expanded
/// recursively in sorted order. Symlinks are rejected.
pub(super) fn write_zip(archive: &Path, dir: &Path, entries: &[String]) -> Result<()> {
    let mut files = Vec::new();
    for entry in entries {
        let normalized = entry.trim_start_matches("./");
        let full = dir.join(normalized);
        collect_files(&full, normalized, &mut files)?;
    }
    files.sort_by(|left, right| left.0.cmp(&right.0));

    let parent = archive.parent().context("zip archive parent")?;
    let mut temp = NamedTempFile::new_in(parent)
        .with_context(|| format!("create temp zip in {}", parent.display()))?;
    let mut offset: u64 = 0;
    let mut records = Vec::with_capacity(files.len());

    for (name, path) in files {
        let (record, written) = write_local_entry(temp.as_file_mut(), &name, &path, offset)?;
        offset = offset
            .checked_add(written)
            .context("zip archive offset overflow")?;
        records.push(record);
    }

    write_central_directory(temp.as_file_mut(), &records, offset)?;
    temp.as_file_mut().flush()?;

    temp.persist(archive)
        .map_err(|error| error.error)
        .with_context(|| format!("write {}", archive.display()))?;
    Ok(())
}

fn write_local_entry(
    out: &mut impl Write,
    name: &str,
    path: &Path,
    offset: u64,
) -> Result<(CentralRecord, u64)> {
    let meta = fs::symlink_metadata(path).with_context(|| format!("inspect {}", path.display()))?;
    ensure!(
        meta.is_file(),
        "zip entry {} is not a regular file",
        path.display()
    );
    let raw = fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let uncompressed_len =
        u32::try_from(raw.len()).with_context(|| format!("{name} exceeds 4 GiB zip limit"))?;
    let mut crc = Crc::new();
    crc.update(&raw);
    let crc32 = crc.sum();

    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&raw)
        .with_context(|| format!("deflate {name}"))?;
    let compressed = encoder
        .finish()
        .with_context(|| format!("finish deflate {name}"))?;
    let compressed_len = u32::try_from(compressed.len())
        .with_context(|| format!("compressed {name} exceeds 4 GiB zip limit"))?;

    let name_bytes = name.as_bytes();
    let name_len = u16::try_from(name_bytes.len())
        .with_context(|| format!("zip entry name {name:?} exceeds 64 KiB"))?;
    let local_offset =
        u32::try_from(offset).with_context(|| format!("zip archive exceeds 4 GiB at {name}"))?;
    let mode = if is_executable_file(path, &meta) {
        UNIX_REGULAR_EXEC
    } else {
        UNIX_REGULAR_PLAIN
    };

    out.write_all(&LOCAL_FILE_HEADER_SIG.to_le_bytes())?;
    out.write_all(&VERSION_NEEDED.to_le_bytes())?;
    out.write_all(&FLAG_UTF8.to_le_bytes())?;
    out.write_all(&METHOD_DEFLATE.to_le_bytes())?;
    out.write_all(&DOS_TIME_ZERO.to_le_bytes())?;
    out.write_all(&DOS_DATE_1980_01_01.to_le_bytes())?;
    out.write_all(&crc32.to_le_bytes())?;
    out.write_all(&compressed_len.to_le_bytes())?;
    out.write_all(&uncompressed_len.to_le_bytes())?;
    out.write_all(&name_len.to_le_bytes())?;
    out.write_all(&0_u16.to_le_bytes())?;
    out.write_all(name_bytes)?;
    out.write_all(&compressed)?;

    let written = 30_u64
        .checked_add(u64::from(name_len))
        .and_then(|total| total.checked_add(u64::from(compressed_len)))
        .context("zip entry length overflow")?;
    Ok((
        CentralRecord {
            name: name.to_owned(),
            crc: crc32,
            compressed_len,
            uncompressed_len,
            external_attr: mode << 16,
            local_offset,
        },
        written,
    ))
}

fn write_central_directory(
    out: &mut impl Write,
    records: &[CentralRecord],
    cd_offset_u64: u64,
) -> Result<()> {
    let cd_offset = u32::try_from(cd_offset_u64).context("zip central directory exceeds 4 GiB")?;
    let mut cd_size: u64 = 0;

    for record in records {
        let name_bytes = record.name.as_bytes();
        let name_len = u16::try_from(name_bytes.len())
            .with_context(|| format!("zip entry name {:?} exceeds 64 KiB", record.name))?;
        out.write_all(&CENTRAL_DIR_HEADER_SIG.to_le_bytes())?;
        out.write_all(&VERSION_MADE_BY_UNIX.to_le_bytes())?;
        out.write_all(&VERSION_NEEDED.to_le_bytes())?;
        out.write_all(&FLAG_UTF8.to_le_bytes())?;
        out.write_all(&METHOD_DEFLATE.to_le_bytes())?;
        out.write_all(&DOS_TIME_ZERO.to_le_bytes())?;
        out.write_all(&DOS_DATE_1980_01_01.to_le_bytes())?;
        out.write_all(&record.crc.to_le_bytes())?;
        out.write_all(&record.compressed_len.to_le_bytes())?;
        out.write_all(&record.uncompressed_len.to_le_bytes())?;
        out.write_all(&name_len.to_le_bytes())?;
        out.write_all(&0_u16.to_le_bytes())?;
        out.write_all(&0_u16.to_le_bytes())?;
        out.write_all(&0_u16.to_le_bytes())?;
        out.write_all(&0_u16.to_le_bytes())?;
        out.write_all(&record.external_attr.to_le_bytes())?;
        out.write_all(&record.local_offset.to_le_bytes())?;
        out.write_all(name_bytes)?;

        cd_size = cd_size
            .checked_add(46)
            .and_then(|total| total.checked_add(u64::from(name_len)))
            .context("zip central directory size overflow")?;
    }

    let entry_count = u16::try_from(records.len()).context("zip archive has over 65535 entries")?;
    let cd_size_u32 = u32::try_from(cd_size).context("zip central directory exceeds 4 GiB")?;
    out.write_all(&END_OF_CENTRAL_DIR_SIG.to_le_bytes())?;
    out.write_all(&0_u16.to_le_bytes())?;
    out.write_all(&0_u16.to_le_bytes())?;
    out.write_all(&entry_count.to_le_bytes())?;
    out.write_all(&entry_count.to_le_bytes())?;
    out.write_all(&cd_size_u32.to_le_bytes())?;
    out.write_all(&cd_offset.to_le_bytes())?;
    out.write_all(&0_u16.to_le_bytes())?;
    Ok(())
}

fn collect_files(path: &Path, archive_name: &str, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    let meta = fs::symlink_metadata(path).with_context(|| format!("inspect {}", path.display()))?;
    if meta.file_type().is_symlink() {
        bail!("zip refuses symlink {}", path.display());
    }
    if meta.is_file() {
        out.push((archive_name.to_owned(), path.to_path_buf()));
        return Ok(());
    }
    if meta.is_dir() {
        for (child_name, child_path) in staging::sorted_dir_entries(path)? {
            let next_archive = format!("{archive_name}/{child_name}");
            collect_files(&child_path, &next_archive, out)?;
        }
        return Ok(());
    }
    bail!(
        "zip entry {} is neither a regular file nor a directory",
        path.display()
    )
}

#[cfg(test)]
mod tests;

#[cfg(unix)]
fn is_executable_file(_path: &Path, meta: &fs::Metadata) -> bool {
    (meta.permissions().mode() & 0o111) != 0
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path, _meta: &fs::Metadata) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("exe")
                || ext.eq_ignore_ascii_case("cmd")
                || ext.eq_ignore_ascii_case("bat")
        })
}
