//! Minimal Git PACK v2 object collector and binary encoder
//! (`gitformat-pack(5)`).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;

use anyhow::{Context, Result, bail};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use gix::hash::{self, Kind as HashKind};
use gix::objs::Kind as ObjKind;
use gix::objs::tree::EntryKind;

/// Git PACK object type codes (`gitformat-pack(5)`).
const OBJ_COMMIT: u8 = 1;
const OBJ_TREE: u8 = 2;
const OBJ_BLOB: u8 = 3;
const OBJ_TAG: u8 = 4;

/// A raw uncompressed Git object ready for PACK v2 encoding.
#[derive(Debug)]
pub(super) struct PackObject {
    pub(super) kind: u8,
    pub(super) bytes: Vec<u8>,
}

/// Collects the minimal set of commits, trees, and blobs reachable from
/// `new_commit` that are not already reachable from `remote_oids`.
///
/// Uses `gix`'s commit revision walk with hidden remote tips so ancestors of
/// advertised remote refs are excluded in O(new commits) and shallow clones
/// stop cleanly at `repo.shallow_commits()` instead of failing on grafted
/// parents.
pub(super) fn collect_push_objects(
    repo: &gix::Repository,
    new_commit: gix::ObjectId,
    remote_oids: &BTreeSet<gix::ObjectId>,
) -> Result<Vec<PackObject>> {
    let local_remote_commits: Vec<gix::ObjectId> = remote_oids
        .iter()
        .filter_map(|oid| {
            repo.find_object(*oid)
                .ok()
                .and_then(|object| object.peel_to_commit().ok())
                .map(|commit| commit.id().detach())
        })
        .collect();

    let walk = repo
        .rev_walk([new_commit])
        .with_hidden(local_remote_commits)
        .all()
        .with_context(|| format!("walk commits from {new_commit} for push"))?;

    let mut commits_to_send = Vec::new();
    let mut sending_commits = BTreeSet::new();
    for info in walk {
        let info =
            info.with_context(|| format!("read commit while walking {new_commit} for push"))?;
        if sending_commits.insert(info.id) {
            commits_to_send.push(info.id);
        }
    }

    let mut packed_oids = BTreeSet::new();
    let mut out = Vec::new();
    for commit_oid in commits_to_send {
        push_raw_object(repo, commit_oid, &mut packed_oids, &mut out)?;
        let commit = repo
            .find_commit(commit_oid)
            .with_context(|| format!("read commit {commit_oid} tree for push"))?;
        let tree_oid = commit
            .tree_id()
            .with_context(|| format!("read commit {commit_oid} tree id"))?
            .detach();
        let mut parent_trees = Vec::new();
        for parent_id in commit.parent_ids() {
            if let Ok(parent_commit) = repo.find_commit(parent_id.detach())
                && let Ok(parent_tree_id) = parent_commit.tree_id()
            {
                let parent_tree_oid = parent_tree_id.detach();
                if !parent_trees.contains(&parent_tree_oid) {
                    parent_trees.push(parent_tree_oid);
                }
            }
        }
        collect_tree_diff_against(repo, tree_oid, &parent_trees, &mut packed_oids, &mut out)?;
    }
    Ok(out)
}

/// Walks `new_tree_oid` against `parent_tree_oids` in O(changed paths),
/// skipping unchanged subtrees without reading them from disk.
fn collect_tree_diff_against(
    repo: &gix::Repository,
    new_tree_oid: gix::ObjectId,
    parent_tree_oids: &[gix::ObjectId],
    packed_oids: &mut BTreeSet<gix::ObjectId>,
    out: &mut Vec<PackObject>,
) -> Result<()> {
    if parent_tree_oids.contains(&new_tree_oid) || packed_oids.contains(&new_tree_oid) {
        return Ok(());
    }
    push_raw_object(repo, new_tree_oid, packed_oids, out)?;
    let new_tree = repo
        .find_tree(new_tree_oid)
        .with_context(|| format!("read tree {new_tree_oid} for push"))?;

    let mut parent_entries: BTreeMap<Vec<u8>, Vec<(EntryKind, gix::ObjectId)>> = BTreeMap::new();
    for &parent_tree_oid in parent_tree_oids {
        let parent_tree = repo
            .find_tree(parent_tree_oid)
            .with_context(|| format!("read parent tree {parent_tree_oid} for push"))?;
        for entry in parent_tree.iter() {
            let entry =
                entry.with_context(|| format!("decode parent tree entry in {parent_tree_oid}"))?;
            parent_entries
                .entry(entry.filename().to_vec())
                .or_default()
                .push((entry.mode().kind(), entry.object_id()));
        }
    }

    for entry in new_tree.iter() {
        let entry = entry.with_context(|| format!("decode tree entry in {new_tree_oid}"))?;
        let oid = entry.object_id();
        if packed_oids.contains(&oid) {
            continue;
        }
        let filename: &[u8] = entry.filename();
        let matching_parents = parent_entries.get(filename);
        if matching_parents
            .is_some_and(|entries| entries.iter().any(|(_, parent_oid)| *parent_oid == oid))
        {
            continue;
        }
        match entry.mode().kind() {
            EntryKind::Tree => {
                let mut child_parents = Vec::new();
                if let Some(entries) = matching_parents {
                    for &(parent_kind, parent_oid) in entries {
                        if parent_kind == EntryKind::Tree && !child_parents.contains(&parent_oid) {
                            child_parents.push(parent_oid);
                        }
                    }
                }
                collect_tree_diff_against(repo, oid, &child_parents, packed_oids, out)?;
            }
            EntryKind::Blob | EntryKind::BlobExecutable | EntryKind::Link => {
                push_raw_object(repo, oid, packed_oids, out)?;
            }
            EntryKind::Commit => {}
        }
    }
    Ok(())
}

fn push_raw_object(
    repo: &gix::Repository,
    oid: gix::ObjectId,
    packed_oids: &mut BTreeSet<gix::ObjectId>,
    out: &mut Vec<PackObject>,
) -> Result<()> {
    if !packed_oids.insert(oid) {
        return Ok(());
    }
    let object = repo
        .find_object(oid)
        .with_context(|| format!("read object {oid} for push"))?
        .detach();
    let kind = match object.kind {
        ObjKind::Commit => OBJ_COMMIT,
        ObjKind::Tree => OBJ_TREE,
        ObjKind::Blob => OBJ_BLOB,
        ObjKind::Tag => OBJ_TAG,
    };
    out.push(PackObject {
        kind,
        bytes: object.data,
    });
    Ok(())
}

/// Encodes `objects` into a canonical Git PACK v2 byte stream with a trailing
/// `hash_kind` checksum (`gitformat-pack(5)`).
pub(super) fn encode_pack_v2(objects: &[PackObject], hash_kind: HashKind) -> Result<Vec<u8>> {
    let count = u32::try_from(objects.len()).context("pack object count exceeds u32::MAX")?;
    let mut pack = Vec::new();
    pack.extend_from_slice(b"PACK");
    pack.extend_from_slice(&2_u32.to_be_bytes());
    pack.extend_from_slice(&count.to_be_bytes());

    for object in objects {
        write_entry_header(object.kind, object.bytes.len(), &mut pack)?;
        let mut encoder = ZlibEncoder::new(&mut pack, Compression::default());
        encoder
            .write_all(&object.bytes)
            .context("compress pack object")?;
        let _ = encoder.finish().context("finish pack object compression")?;
    }

    let mut hasher = hash::hasher(hash_kind);
    hasher.update(&pack);
    let digest = hasher.try_finalize().context("compute PACK v2 checksum")?;
    pack.extend_from_slice(digest.as_bytes());
    Ok(pack)
}

/// Writes the variable-length Git PACK object header (3-bit type + size).
fn write_entry_header(kind: u8, mut size: usize, out: &mut Vec<u8>) -> Result<()> {
    if !(1..=4).contains(&kind) {
        bail!("unsupported PACK object type {kind}");
    }
    let low = u8::try_from(size & 0x0f).context("4-bit pack size mask")?;
    size >>= 4;
    let first = (kind << 4) | low | if size > 0 { 0x80 } else { 0 };
    out.push(first);
    while size > 0 {
        let chunk = u8::try_from(size & 0x7f).context("7-bit pack size mask")?;
        size >>= 7;
        out.push(chunk | if size > 0 { 0x80 } else { 0 });
    }
    Ok(())
}
