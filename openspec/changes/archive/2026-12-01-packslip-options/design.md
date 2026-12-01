# Design

## Context

See [proposal.md](proposal.md) for why.
[packslip-release](../2026-12-01-packslip-release/design.md) describes what ships today: the manifest, platforms from file names, `tarball`, per-target `prepare` and `build`, the bundle as a declared asset, and key mode.

Keyless mode runs the [`jdx/packslip` action][action] with `download` set to the plan's `uploaded` output.
Key mode attests this run's tarballs, then runs `verctl release sign`, which downloads the draft's tarballs through verctl's GitHub client, checks each digest, and runs `packslip create --key --no-log`.
packslip's CLI also signs keyless with the job's OIDC identity ([`--sign oidc`][create-sign]).

## Decisions

### 1. `packslip` is a mapping

```yaml
packslip:
  manifest: .ctl/packslip.toml
  attest: true
  pubkey: <release.pub line>
```

`manifest` names the committed release.toml, which must be tracked and parse as a TOML table.
Omitted, the packslip lists `assets.bin` and no resource.
`attest` takes `true`, `link` or `false`, as the action does, and is `true` when omitted.

`pubkey` is the line of the `release.pub` that `packslip keygen` wrote.
packslip cannot derive it from the secret key, and the bundle carries only a hash of it, so a release signed with a key needs it to verify the bundle.
The load refuses an empty value, and keyless signing ignores it.
A key without it fails `release packslip` before any request to GitHub, naming `packslip.pubkey`.

The path form is refused with an error that shows the mapping, and no reader keeps it.

### 2. Per-target packslip settings

packslip takes host minimums, a variant or other executables in an `[[artifact]]` entry named by the file's path ([artifact tables][artifact-tables]).
The path changes every version, so a committed file cannot name it.
A target may set `packslip`, a table verctl copies unread into that target's entry, with the tarball's path added:

```yaml
assets:
  darwin-arm64:
    packslip:
      requires: { os_min: "11.0" }
```

The table is an exception to the rule that verctl validates every declaration.
verctl refuses only a `path` key, because it sets the path itself.
Every other key is packslip's to validate, so a new packslip key needs no verctl code.

packslip drops an unknown key inside `requires` without an error ([misspelled keys][misspelled]).
So the release check reads each minimum back from the signed bundle.

Alternative: render `.ctl/packslip.toml` as a template with each tarball name in its context.
It lost because the manifest would no longer be a file packslip reads as it stands.

### 3. Generated files ship in the tarball

mise installs a man page only from a file, and runs a `cli-spec` command only when the user turns on `packslip.exec` ([resources][mise-resources]).
So a spec or a man page ships as a file in each tarball, where a Homebrew formula can install it too.

```yaml
assets:
  generated:
    - path: share/usage/{bin}.kdl
      run: ["{binary}", "--usage-spec"]
```

verctl runs each `run` and writes its standard output to `path`, under the directory the tarball is cut from, before it packs.
Each `path` joins the files packed.

The load refuses a `path` that is absolute, contains a `..` component, or repeats another entry's, so no file lands outside the tarball's directory or outside an install prefix.
It also refuses an empty path, a directory, and one that would replace a packed file such as the binary.

`{binary}` is the path of the binary the target built, or of the one `--prebuilt-self` staged, so both kinds of run pack the same files.
The asset job runs on the target's own platform, so the binary can run there.

Alternative: a separate release file built once in the `publish` job.
It lost because the tarball would no longer contain everything a host installs, and a formula would download it apart.

### 4. One verb signs the packslip, keyless or with a key

`verctl release packslip` replaces `verctl release sign`.
The signature it makes is a packslip's, so the verb names the packslip.
It does five things:

1. It downloads each declared tarball the draft has and `VERCTL_ASSETS_DIR` lacks, and checks each against GitHub's digest, as `release sign` does.
2. It writes a release.toml: the repository's manifest, plus one `[[artifact]]` entry per declared tarball with its path in `VERCTL_ASSETS_DIR` and its target's table.
3. It adds one `--provenance` link per tarball unless `attest` is `false`.
4. It runs `packslip create`: keyless with `--sign oidc` when `VERCTL_PACKSLIP_KEY` is unset, and with `--key` and `--no-log` when it is set.
5. It runs `packslip verify` on the bundle, and compares each `requires` key a target sets with the signed statement.
   Keyless, `verify` requires GitHub Actions' issuer and the certificate identity of the job that signs.
   With a key, it requires `packslip.pubkey` and accepts the missing log entry.

The identity is `https://github.com/<job_workflow_ref>`.
The verb requests the job's OIDC token for the audience `sigstore` from `ACTIONS_ID_TOKEN_REQUEST_URL` and reads the claim from the token's payload.
The runner issued the token, so the signature is not checked, and the token is never printed.
The claim names the reusable workflow when one runs the step and the caller's workflow otherwise, which is the signer.
Without the two request variables, keyless mode fails before any request to GitHub.

packslip refuses `--source-repository` beside `--identity`, so the verb passes only the identity.
`verify` still runs under the project `github.com/<owner>/<repo>` that `create --project` wrote into the statement.
A project name requires the certificate's source repository to be that repository, so the identity narrows the policy and does not replace it.

packslip reads each `[[artifact]]` entry's file at the path the entry gives ([merge rule][create-merge]).
The action's `download` input saves into a new temporary directory, which no entry written before it can name.
So the verb downloads, and the plan's `uploaded` output goes away.

The served `ver` task already installs packslip for key mode, and `mise.release.toml` gains it for verctl's own lane.

Alternative: keep the action for keyless mode and add a verb that only writes the release.toml.
It lost because two code paths would download the same files and sign the same manifest.

### 5. Attesting follows `attest`

With `attest: true`, the `publish` job attests this run's tarballs with `actions/attest-build-provenance` before the verb runs.
A tarball already on the draft was attested by the run that uploaded it, and the packslip links its attestation by digest, as key mode does today.

With `link`, each asset job attests its own tarball as it builds it, and `publish` runs no attest step.
The packslip links those attestations, as it does in a hand-written workflow whose jobs attest.
With `false`, nothing is attested or linked.

mise refuses a release without provenance once it has installed one with it ([provenance pin][provenance-pin]).
So `false` is a choice to make before the first release.
The `assets` and `publish` jobs request `attestations: write` whatever the value, because GitHub checks a called job's permissions when the run starts.

### 6. The workflow that runs the step signs

The certificate records the repository being released and the workflow file that ran.
packslip accepts a reusable workflow of another repository when the certificate's source repository is the project's ([forge identity][forge]).

The reusable workflow's bundles name `victor-software-house/verctl/.github/workflows/release.yml`.
`actions/packslip` runs the attest step and the verb in a hand-written workflow, whose bundles name that workflow.
Its inputs reach verctl through `env:` only.

## Risks

1. The keyless path moves from the action to packslip's CLI, so the first release after this change is the first keyless signature verctl makes itself.
   The release check runs `packslip verify` on that bundle.
2. GitHub attestations in a private repository need GitHub Enterprise Cloud.

[action]: https://github.com/jdx/packslip/blob/9d5b1c469ba90d26b6dbd0a0162e84a95da524d5/action.yml
[create-sign]: https://github.com/jdx/packslip/blob/9d5b1c469ba90d26b6dbd0a0162e84a95da524d5/src/main.rs#L678-L685
[create-merge]: https://github.com/jdx/packslip/blob/9d5b1c469ba90d26b6dbd0a0162e84a95da524d5/src/main.rs#L655-L663
[artifact-tables]: https://github.com/jdx/packslip/blob/9d5b1c469ba90d26b6dbd0a0162e84a95da524d5/content/docs/release-toml.md#artifact-tables
[misspelled]: https://github.com/jdx/packslip/blob/9d5b1c469ba90d26b6dbd0a0162e84a95da524d5/content/docs/release-toml.md#misspelled-and-repeated-keys
[forge]: https://github.com/jdx/packslip/blob/9d5b1c469ba90d26b6dbd0a0162e84a95da524d5/src/forge.rs#L1-L19
[mise-resources]: https://github.com/jdx/mise/blob/0ef4f855bc93ebcc8524b86463d1290420eed31f/docs/dev-tools/packslip-resources.md
[provenance-pin]: https://github.com/jdx/mise/blob/0ef4f855bc93ebcc8524b86463d1290420eed31f/src/packslip_forge.rs#L970-L990
