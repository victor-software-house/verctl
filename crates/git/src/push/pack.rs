//! Minimal Git PACK v2 object collector and binary encoder
//! (`gitformat-pack(5)`).

use std::collections::BTreeSet;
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
    let mut walk_parents: Vec<gix::ObjectId> = Vec::new();
    for info in walk {
        let info =
            info.with_context(|| format!("read commit while walking {new_commit} for push"))?;
        if sending_commits.insert(info.id) {
            walk_parents.extend(info.parent_ids.iter().copied());
            commits_to_send.push(info.id);
        }
    }

    let mut boundary_trees = BTreeSet::new();
    for parent_oid in walk_parents {
        if !sending_commits.contains(&parent_oid)
            && let Ok(parent_commit) = repo.find_commit(parent_oid)
            && let Ok(tree_id) = parent_commit.tree_id()
        {
            boundary_trees.insert(tree_id.detach());
        }
    }

    let mut have_objects = BTreeSet::new();
    for tree_oid in &boundary_trees {
        collect_have_trees(repo, *tree_oid, &mut have_objects)?;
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
        collect_tree_diff(repo, tree_oid, &have_objects, &mut packed_oids, &mut out)?;
    }
    Ok(out)
}

/// Records all subtree and blob OIDs reachable from an existing remote boundary
/// tree so unchanged subtrees are skipped in O(1) during `collect_tree_diff`.
fn collect_have_trees(
    repo: &gix::Repository,
    tree_oid: gix::ObjectId,
    have: &mut BTreeSet<gix::ObjectId>,
) -> Result<()> {
    if !have.insert(tree_oid) {
        return Ok(());
    }
    let tree = repo
        .find_tree(tree_oid)
        .with_context(|| format!("read remote boundary tree {tree_oid}"))?;
    for entry in tree.iter() {
        let entry = entry.with_context(|| format!("decode tree entry in {tree_oid}"))?;
        let oid = entry.object_id();
        match entry.mode().kind() {
            EntryKind::Tree => collect_have_trees(repo, oid, have)?,
            EntryKind::Blob | EntryKind::BlobExecutable | EntryKind::Link => {
                have.insert(oid);
            }
            EntryKind::Commit => {}
        }
    }
    Ok(())
}

/// Walks `tree_oid` and emits every tree, blob, and symlink object not present
/// in `have_objects`.
fn collect_tree_diff(
    repo: &gix::Repository,
    tree_oid: gix::ObjectId,
    have_objects: &BTreeSet<gix::ObjectId>,
    packed_oids: &mut BTreeSet<gix::ObjectId>,
    out: &mut Vec<PackObject>,
) -> Result<()> {
    if have_objects.contains(&tree_oid) || packed_oids.contains(&tree_oid) {
        return Ok(());
    }
    push_raw_object(repo, tree_oid, packed_oids, out)?;
    let tree = repo
        .find_tree(tree_oid)
        .with_context(|| format!("read tree {tree_oid} for push"))?;
    for entry in tree.iter() {
        let entry = entry.with_context(|| format!("decode tree entry in {tree_oid}"))?;
        let oid = entry.object_id();
        if have_objects.contains(&oid) || packed_oids.contains(&oid) {
            continue;
        }
        match entry.mode().kind() {
            EntryKind::Tree => collect_tree_diff(repo, oid, have_objects, packed_oids, out)?,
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
        .with_context(|| format!("read object {oid} for push"))?;
    let kind = match object.kind {
        ObjKind::Commit => OBJ_COMMIT,
        ObjKind::Tree => OBJ_TREE,
        ObjKind::Blob => OBJ_BLOB,
        ObjKind::Tag => OBJ_TAG,
    };
    out.push(PackObject {
        kind,
        bytes: object.data.clone(),
    });
    Ok(())
}

/// Encodes `objects` into a canonical Git PACK v2 byte stream with trailing
/// SHA-1 checksum (`gitformat-pack(5)`).
pub(super) fn encode_pack_v2(objects: &[PackObject]) -> Result<Vec<u8>> {
    let count = u32::try_from(objects.len()).context("pack object count exceeds u32::MAX")?;
    let mut pack = Vec::new();
    pack.extend_from_slice(b"PACK");
    pack.extend_from_slice(&2_u32.to_be_bytes());
    pack.extend_from_slice(&count.to_be_bytes());

    for object in objects {
        write_entry_header(object.kind, object.bytes.len(), &mut pack)?;
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(&object.bytes)
            .context("compress pack object")?;
        let compressed = encoder.finish().context("finish pack object compression")?;
        pack.extend_from_slice(&compressed);
    }

    let mut hasher = hash::hasher(HashKind::Sha1);
    hasher.update(&pack);
    let digest = hasher
        .try_finalize()
        .context("compute PACK v2 SHA-1 checksum")?;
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
