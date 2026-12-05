# Design: Native Version PR Push

## Context

`ver version --pr` updates manifests, changelogs, pins, lockfiles, and served templates locally and removes consumed `.changeset/*.md` files.
`verctl_release::release::open_or_update_pr` then publishes those exact working-tree paths onto `verctl/release/<base>` and opens or updates the Version PR.

## Decisions

### 1. Shared local preparation in `verctl-git`

`verctl_git::prepare_branch_changes` opens the repository, runs every existing path through `repo.filter_pipeline(None)` (applying `.gitattributes` clean filters), records missing paths as deletions, and builds the resulting tree in memory via `repo.edit_tree`.
When the resulting tree matches `HEAD`'s tree, it returns `None` (`PushOutcome::Empty`) before any network call.
For every added or updated path it also records whether the parent tree already held an executable `100755` entry at that path, determining `PreparedBranchCommit::is_github_graphql_eligible()`.

### 2. Path A: Pure-Rust Smart HTTP `git-receive-pack` (`verctl-git`)

- **Ref discovery:** `GET <url>/info/refs?service=git-receive-pack` with HTTP Basic `x-access-token:<token>` (sensitive header), validating `# service=git-receive-pack` and decoding pkt-line advertised refs and capabilities.
- **Minimal object closure:** walk commits from `new_oid` stopping at OIDs advertised by the remote, and diff each commit's tree against its parents so only new commits, changed subtrees, and new blobs enter the pack.
- **PACK v2 encoder:** emit standard `PACK` v2 header (`PACK`, version 2, object count), variable-length type+size object headers (`OBJ_COMMIT=1`, `OBJ_TREE=2`, `OBJ_BLOB=3`) compressed with `flate2` (`zlib-rs`), and a trailing 20-byte SHA-1 checksum via `gix::hash::hasher`.
- **Receive pack:** `POST <url>/git-receive-pack` with `Content-Type: application/x-git-receive-pack-request`, pkt-line `<old_oid> <new_oid> refs/heads/<branch>\0<caps>\n`, flush `0000`, and PACK bytes. Decode `side-band-64k` (channels 1, 2, 3) or plain pkt-line `report-status`, failing on non-`unpack ok` or any `ng` status. All HTTP errors call `reqwest::Error::without_url` so tokens never leak.

### 3. Caller-key SSH and OpenPGP signing on Path A (`verctl-git`)

When resolved repository git config sets `commit.gpgsign = true`:

- Serialize the unsigned canonical commit payload via `gix::objs::WriteTo`.
- Read `gpg.format` (default `openpgp`; supports `ssh` and `openpgp`) and `user.signingkey` (error if unset).
- For `ssh`: invoke `gpg.ssh.program` (default `ssh-keygen`) with `-Y sign -n git -f <key>`, writing `key::<pubkey>` literals into a `0600` temporary file (matching Git's behavior for `signd` and hardware-backed keys) and expanding leading `~/` paths.
- For `openpgp`: invoke `gpg.program` (default `gpg`) with `--status-fd=2 -bsau <signingkey>`.
- Attach the armored signature as `("gpgsig", signature)` in `gix::objs::Commit::extra_headers` before `repo.write_object`.

### 4. Path B: GitHub Verified commits (`verctl-github` + `verctl-release`)

GitHub's GraphQL `createCommitOnBranch` mutation automatically GPG-signs commits (`Verified`) for GitHub Apps, `GITHUB_TOKEN`, and PATs, while REST `POST /git/commits` does not.
`FileAddition` accepts only `{ path, contents }` (base64): it deletes files via `fileChanges.deletions` and preserves mode when updating existing `100755` files, but cannot set `100755` on new files or represent `120000` symlinks.

To update an open Version PR branch without resetting `refs/heads/verctl/release/<base>` to `base` (which would make GitHub auto-close the PR):

1. If `refs/heads/<branch>` does not exist on GitHub, create it at `base_sha` via `POST /git/refs`, run `createCommitOnBranch` with `expectedHeadOid = base_sha`, and delete the newly created ref on failure.
2. If `refs/heads/<branch>` already exists, create a temporary staging ref `refs/heads/<branch>--staging-<short_sha>-<nonce>` at `base_sha`, run `createCommitOnBranch` on the staging ref to get the signed commit OID, force-update `refs/heads/<branch>` to that OID via `PATCH /git/refs/heads/<branch>`, and delete the staging ref unconditionally.

`open_or_update_pr` routes eligible commits (`is_github_graphql_eligible()`) to `verctl_github::commit_on_branch`, and commits containing new `100755` executables or `120000` symlinks to `verctl_git::commit_branch_and_push`.

## Risks and Verification

- **PACK v2 interoperability:** verify emitted packs with `git index-pack --strict --verify` and `git unpack-objects` against real repositories, plus `wiremock` Smart HTTP protocol tests covering ref discovery, side-band-64k, rejections, and token redaction.
- **Signing parity:** verify generated `gpgsig` headers with a real `ssh-keygen` ed25519 key (`git verify-commit` or `ssh-keygen -Y verify`) and test `key::` literal keys plus missing-key errors.
- **GitHub staging-ref cleanup:** verify with `wiremock` that both new-branch and existing-branch flows clean up temporary refs on success and error paths.
