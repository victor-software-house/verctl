# verctl agent instructions

`verctl` consumes Changesets-format fragments and prepares a Version PR.  
It is not `@changesets/cli` and not a forkctl verb.

## Invocation

```sh
mise run ver status
mise run ver instructions
```

Never `mise run ver --`.

The `--` in `#USAGE mount` is mise's completion bootstrap.

## Commands

| Command | Aliases | Purpose |
|:--|:--|:--|
| `instructions` | — | Print the installed-version operator contract |
| `status` | — | List pending fragments, the asset plan, and HEAD's incomplete releases. `--github-output` writes the release workflow's plan |
| `check` | — | Run the named checks, or `fragments` and `served` when none is named |
| `bump` | — | Apply fragment bumps. `--pr` opens the Version PR. `--dry-run` previews |
| `release` | — | Release the versions on HEAD: publish with cargo or bun, and create the GitHub Release. `release asset <target>` builds one asset, `release packslip` signs the packslip, `release --new` may create the crates crates.io lacks, `release trust` registers the trusted publisher, and `release bootstrap` is `release --new` then `release trust` |
| `render` | — | Rewrite pins and render served templates at the versions on HEAD |
| `ci` | — | Plan the validation jobs declared in `[ci]` |
| `semver` | — | Check the API of each crates.io crate whose next release is a patch |
| `completion` | — | Print the script that loads shell completion for this command |

Every long option also reads `VERCTL_<LONG>`, with `-` turned into `_`: `VERCTL_CONFIG`, `VERCTL_DRY_RUN`, `VERCTL_FORMAT`, and so on.  
A flag on the command line wins over its variable, and an empty variable is unset.  
Hand-typed flags carry short forms (`-c`, `-d`, `-n`, `-f`, `-q`, `-a`, `-p`/`-P`, `-v`, `-s`, `-N`, `-r`, `-W`, `-B`, `-T`), while CI-only options stay long-only.  
`--help` names each one.  
An action or a CI step sets them in `env:` and runs the bare verb.  
It never rebuilds argv in a shell.

`--min-version <VERSION>` on any command fails before the command runs when this verctl is older than `<VERSION>`.  
Versions compare in semver order, so a candidate such as `0.8.6-rc.14` orders below `0.8.6`.  
A release workflow passes it as a flag, because a verctl that predates the option fails on an unknown flag and would ignore an unknown variable.

Install a released tarball through mise's packslip backend (`packslip:victor-software-house/verctl`, with `lazy = true` and `lazy_bins = ["ver"]`), or `cargo install verctl`.  
The shipped executable is `ver` (crate `verctl`, environment prefix `VERCTL_*`).  
mise registers shell completions, usage specs, and `skills/verctl` directly from the packslip release; to load completions manually, run `source <(ver completion zsh)`, `source <(ver completion bash)`, or `ver completion fish | source`.  
`ver completion powershell` (alias `pwsh`) and `ver completion elvish` print the registration for PowerShell and elvish.  
Tool-invoking commands (`release`, `release asset`, `release packslip`, `bump`, `semver`) emit one notice when run outside `mise`; pass `--no-mise-notice` (`VERCTL_NO_MISE_NOTICE=true`) to suppress it.

## Output

One typed report feeds ctl-core pretty, colorless, and JSON output.  
JSON is never coloured, whatever `CLICOLOR_FORCE` or `FORCE_COLOR` set.  
A parse error under `--format json` is a JSON error even when the bad argument comes first.

Piped output is `tsv`, tab-separated lines, unless a flag or variable names a format.  
`--format pretty` or `VERCTL_FORMAT=pretty` gives the table a terminal shows.  
`--format json`, or its shorthand `--json`, gives the report as JSON, and `csv` and `markdown` are built in too.  
`--stream` writes each record as the command produces it.

A failed run writes its error to stderr and nothing to stdout.  
Under `--format json` the error is one JSON object, whose `message` is the outermost error and whose `causes` list the rest.

## Input document

Every command takes `--input FILE`, or `--input -` for stdin, and `--input-format NAME`.  
`VERCTL_INPUT` and `VERCTL_INPUT_FORMAT` set them.  
The document is YAML or JSON: a file's extension names its format, and stdin needs `--input-format`.  
Its keys are the long option names and positional ids of the selected command, such as `dir` and `config` for `status`.

The command line beats the environment, the environment beats the document, and the document beats the default.  
A key that loses is dropped.  
An unknown key fails the run with exit code 2, naming the file, the line, and the key.

```yaml
# doc.yaml
dir: other/.changeset
```

`verctl status --input doc.yaml` then runs as `verctl status --dir other/.changeset`.

## Workflow

1. A pull request that changes behaviour adds a fragment ([Fragments](#fragments)).
2. Each push to the default branch runs the release workflow ([Release workflow](#release-workflow)).  
   It releases every incomplete version HEAD has, from HEAD, then opens or updates the Version PR.
3. A person merges the Version PR, and verctl never merges it ([Version PR](#version-pr)).
4. The push that merges it releases the new versions ([Release](#release)).  
   That is the registry publish, the tag and GitHub Release, and the assets.

## Configuration

`.config/ver.toml` (or `.config/ver.{yaml,yml,jsonc,json}`, discovered automatically when `-c` is omitted) contains the configuration, and one section covers each top-level key:

| Key | Section |
|:--|:--|
| `packages`, `drivers` | [Version files](#version-files), `first_minor` under [The first release](#the-first-release), and `prerelease` under [Release candidates](#release-candidates) |
| `changelog` | [Changelog](#changelog) |
| `prepare`, `proposal` | [Version PR](#version-pr) |
| `publishers` | [Publishers](#publishers) |
| `tags` | [Tags and GitHub Releases](#tags-and-github-releases) |
| `assets`, `vendored` | [Assets](#assets) |
| `patterns`, `pins`, `templates` | [Pins and templates](#pins-and-templates) |
| `runners`, `ci` | [Runners and CI](#runners-and-ci) |
| `owners`, `release_workflow`, `trusted_publishing_only` | [Registry and trust checks](#registry-and-trust-checks) |
| `release_checks` | [The release proof](#the-release-proof) |

## Fragments

### Format

`.changeset/<slug>.md`.  
YAML fence.  
Quoted or unquoted keys.  
Values are `major`, `minor`, `patch`, or `none`.  
Body is the changelog summary.

```md
---
forkctl: patch
"@scope/pkg": patch
---

What changed.
```

An optional `verctl:group` key or `_:` metadata block files the entry under one of eight ordered headings: `added` (`feat`), `changed`, `performance` (`perf`), `fixed` (`fix`), `deprecated` (`deprecate`), `removed` (`remove`), `security`, or `breaking`.
The colon or `_:` namespace keeps metadata from colliding with package names.
`_:` also supports `scope`, `highlight`, `prerelease_only`, `supersedes` (merging superseded PR links on promotion), `stable_summary`, and `migration`.
A section where no fragment names a group stays a flat list.
Once one does, headings appear in canonical order above, and a fragment without a group goes under `### Changed`.
An optional `.changeset/RELEASE_HEADER.md` adds an editorial summary paragraph to the next release section and is consumed with the Version PR.

`patch!` in place of `patch` marks a patch that breaks the package's API on purpose.  
While the fragment is pending, `semver` skips the package, and the entry goes under `### Breaking`, above the other headings.  
The Version PR consumes the fragment, so the next release is checked again.  
`!` goes only on patch, because a minor or major already allows a break.

### The first release

A new package starts at `0.0.0`.  
Its first fragment is a `patch`, so its first release is `0.0.1`: `0.0.x` is the initial line.  
Moving to `0.1.0`, where a package claims a usable API, or to `1.0.0` is a separate operator decision.  
It is never the first fragment's bump.

`release` and `status` leave a package at `0.0.0` out before any lookup.  
So a repo can adopt the release workflow before its first release.  
A crates.io package at `0.0.0` (standalone or Cargo workspace) joins the plan in two cases ([First publish](#first-publish)): crates.io lists `0.0.0` for a crate with no tag, or `--new` allows a missing crate.  
No binary assets are owed at `0.0.0`.

`bump` and `check` refuse a `minor` or `major` fragment on a package at `0.0.0`, including its pre-releases and builds, naming the package.  
To open at `0.1.0` on purpose, the operator sets `first_minor: true` on that package in `.config/ver.toml`.
The key does nothing once the package has released.

A crate crates.io lacks first publishes through `verctl release --new` ([First publish](#first-publish)), at the version the default branch has.  
For a standalone package that version is `0.0.0`, so `check registry` fails a standalone package that crates.io lacks at any other version.  
A member of a shared-version group, such as a workspace member with `version.workspace = true`, first publishes at the group's version, and the rule leaves it out.

### Release candidates

Enter a prerelease train without editing `.config/ver.toml` by suffixing a fragment bump with `-<tag>` (such as `minor-rc`, `patch!-rc`, or `none-rc`).
You can also pass `--prerelease <tag>` (`VERCTL_PRERELEASE`) to `ver bump` or `release.yml`.
The tag is lowercase ASCII letters only, such as `rc`, `beta` or `next`, and never `x` or `latest`, which npm reads as a version range and as the default install.
When `.config/ver.toml` omits `prerelease`, a manifest at `<base>-<tag>.<count>` stays on `<tag>` across later fragments and stays unchanged with no fragment pending.
Promote back to stable without editing `.config/ver.toml` by running `ver bump --promote` (`VERCTL_PROMOTE`), passing `promote: true` to `release.yml`, or writing `<package>: promote` in a fragment.
Pass `--package <name>` (`VERCTL_PACKAGE`) to scope multi-package repositories.
Setting `prerelease: <tag>` in `.config/ver.toml` remains supported as a permanent prerelease channel, and promotion refuses a package while that static pin is set.

The base follows the highest pending bump:

1. A stable version bumps as without the key: `0.8.1` with a patch gives `0.8.2-rc.1`.
2. A candidate keeps its base when the base already has the bump: `0.8.2-rc.1` with a patch gives `0.8.2-rc.2`.
   A patch always does, a minor when the patch is 0, and a major when the minor and patch are 0.
3. Otherwise the base bumps again, and the count starts at 1: `1.2.4-rc.1` with a minor gives `1.3.0-rc.1`.

Changing the tag starts the count at 1, and the new tag must sort above the current one: `rc` after `beta`, never `beta` after `rc`.
A current prerelease that is not `<tag>.<count>`, such as `0.8.2-rc1`, fails the plan, naming the version and the shape verctl writes.

A candidate is versioned, published, tagged and released by the same path a stable version takes:

- cargo uploads it unchanged; crates.io and Cargo never pick a prerelease unless a consumer names it.
- The stock bun upload adds `--tag <tag>`, so `latest` stays the stable version.
  A `publish` command a repository writes gets nothing added, so it names its own `--tag`.
- Its GitHub Release is a prerelease that never becomes the repository's latest.
- Pins move to it, so its served tasks and actions run the candidate's own binary.

The stable version after candidates renders its CHANGELOG section from the pending fragments and from every fragment the candidates since the last stable version consumed.
The first candidate under a new tag, with no fragment pending, lists what the earlier candidates consumed.
verctl reads those fragments from the first-parent history, so a shallow clone that ends before them fails the plan, naming the commit, before any file changes.
The candidate sections stay in the CHANGELOG below the stable one.

### Validation

`verctl check [CHECK]...` runs each check it names once, in the order `fragments`, `served`, `versions`, `registry`, `trust`, and the report lists each check that ran.  
Bare `check` runs `fragments` and `served`, which need only the checkout, with no network and no token.  
`--all` (`-a`) runs every check, including any named beside it.  
An unknown name exits 2 and lists the known ones.

`check fragments` plans the pending fragments against `.config/ver.toml` the way `bump` does.  
A repo that runs it in its verify task therefore fails the pull request that adds such a fragment.

`check served` renders every template and rewrites every `pins` entry in memory, at the versions the manifests contain.  
This happens with or without fragments.  
It fails on each served file whose bytes differ, naming the file and its template.  
A pin fails too when it names another version or its pattern matches nothing.

`verctl render` writes what `check served` compares, so it fixes a hand edit and a template change alike.  
A file that a template renders and a `pins` entry also names has two owners.  
`bump`, `check`, and `render` refuse it before writing anything.

### Registry and trust checks

`check registry` needs the network, and no token for its crate proofs.  
For each crate the repository publishes to crates.io, it proves that the crate exists, that its owners include every login `owners` lists, and that crates.io enforces `trustpub_only` unless `trusted_publishing_only = false` opts out.
It also reports whether the crate's newest version came through trusted publishing from this repository.  
That report is evidence and never fails the check.  
A rerun repeats every request.

The existence proof applies to each crate the default branch's tip already publishes under `.config/ver.toml`, found as `check versions` finds that branch.  
A crate the default branch has and crates.io lacks fails, naming `verctl release bootstrap <name>` as the fix.

A crate only the checked commit adds, enables publishing on, or brings under a new `.config/ver.toml` passes while crates.io lacks it.  
Its notice names `verctl release bootstrap` as the step once it lands.  
When crates.io has that name, the owner proof applies to it as to any crate.

A standalone package that crates.io lacks fails when its version is not `0.0.0`, whether the default branch has it or only the checked commit adds it.  
The failure names the crate, its version, and `0.0.0`, and says `verctl release --new` publishes it there.  
A workspace member is exempt.  
The release proof runs `registry`, so it inherits the rule.

`check trust` reads an owner's crates.io token with the `trusted-publishing` scope from `VERCTL_OWNER_TOKEN`, because crates.io serves trusted publisher entries to owners alone.  
It fails each crate with no entry naming this repository and the workflow file `release_workflow` names, and fails each crate whose crates.io `trustpub_only` setting is false unless `trusted_publishing_only = false` opts out.
Without the token it fails, naming the variable, and sends no request.

The top-level `owners` lists the crates.io logins every package's crates must have as owners, and a package's own `owners` replaces it for that package.  
Omitted at both levels, a package has no owner proof, and `check registry` shows a notice for it.  
An empty list or a login listed twice fails the load.

The top-level `trusted_publishing_only` defaults to `true`, and a package's own `trusted_publishing_only` overrides it for that package.
When enabled, `check registry` and `check trust` fail any existing crate on crates.io whose `trustpub_only` flag is false, and `release trust` and `release bootstrap` enable `trustpub_only` after ensuring the trusted publisher entry exists.
Set `trusted_publishing_only = false` on the repository or package to keep API-token publishing allowed.

`release_workflow` names the file under `.github/workflows/` whose run publishes, `release.yml` when omitted.  
crates.io matches an entry against the calling workflow that the OIDC token names.  
A repository on verctl's reusable workflow therefore names its own caller file.  
A value that is not a plain file name ending in `.yml` or `.yaml` fails the load.

`--crates-io-api <URL>` (`VERCTL_CRATES_IO_API`) names the crates.io API both checks read, crates.io itself when omitted.  
crates.io's staging instance, `https://staging.crates.io/api/v1`, is the other use.

### The release gate

`check registry` also fails while the default branch has a version whose release is incomplete, so HEAD never moves past an unreleased version.  
It names each pending release as `<name>@<version>`.

It fails only when the Actions event, `GITHUB_EVENT_NAME`, is `pull_request`, `pull_request_target`, or `merge_group`, and then it needs `GITHUB_TOKEN` or `GH_TOKEN`, naming `GITHUB_TOKEN` when none is set.  
On any other event, and locally, the pending release is a notice and the check never fails on it.  
`release` and `release --dry-run` run `registry` without the gate, because that run is the pending release, or changes nothing.

The pending releases are the incomplete ones at HEAD, as `status` lists them, whose version equals the one the merge-base with the default branch has, the comparison `check versions` makes.  
So the Version PR, or a merge group whose earlier entry is the Version PR, does not block itself on its own new versions.

Before it decides, the check lists the runs of the `release_workflow` file at the default branch's tip that are `queued`, `waiting`, `pending`, or `in_progress`.  
While one runs it reads again every 30 seconds, and it searches for the pending releases once none does.  
`--release-wait <SECONDS>` (`VERCTL_RELEASE_WAIT`, 1800 when omitted) bounds the wait, and past it the check fails naming the run's URL and the limit.  
`--crates-io-index <URL>` (`VERCTL_CRATES_IO_INDEX`) names the sparse index the search reads, crates.io itself when omitted.

A pull request labelled `verctl: repair-release` passes the release gate when every file it changes since the default branch's merge-base is release/CI plumbing (`.github/workflows/`, `.config/`, `.ctl/`, `mise*.toml`, `mise*.lock`, `mise-tasks/`, `tasks/`, `actions/`, `.copier-answers.yml`).  
Any fragment, manifest, changelog, lockfile, or source file edit fails under `verctl: repair-release`.  
A pull request labelled `verctl: bypass-gate` bypasses the release gate, for a release that can never complete.  
The label bypasses the gate alone: every other `registry` proof still applies.  
The check then shows a notice per pending release that names the label.  
A pull request reads its labels from the event payload at `GITHUB_EVENT_PATH`.  
A merge group reads the pull request number from its head ref, `gh-readonly-queue/<base>/pr-<n>-<sha>`, and that pull request's labels through the API.

### Gate enforcement

The release gate only protects the default branch where a rule makes `check registry` required.  
`status` names the enforcement level from `GET /repos/{owner}/{repo}/rules/branches/{default}`:

| Enforcement | Rules | What enforces the gate |
|:--|:--|:--|
| `merge queue` | a `required_status_checks` rule and a `merge_queue` rule | the job that runs `check registry` is required on the merge-group commit |
| `rulesets without a queue` | a `required_status_checks` rule and no `merge_queue` rule | the job is required on every pull request, with "require branches to be up to date", so it runs again after the Version PR lands |
| `neither` | no `required_status_checks` rule, whatever other rules apply | nothing makes `check registry` required: `status` shows the gate is reported, not enforced, so run `check versions registry` on the Version PR, updated to the default branch's tip, before merging it, and again if the default branch moves |

Without a token, or when GitHub answers the read with a 403 or a 404, `status` shows the enforcement level as unknown and says why.  
That never fails `status`.  
JSON contains the level as `enforcement`, with a `state` of `merge-queue`, `rulesets-without-a-queue`, `neither`, or `unknown`.

### Authoring rules

Write the fragment on the same PR that ships the behavior.  
Do not save them up for a release dump.

Do not invent a third fragment format.  
Do not infer bumps from `feat:` / `fix:` commit subjects.

## Changelog

### Templates

Render through minijinja (Jinja2) files.  
Defaults live in `crates/core/templates/` (`changelog-entry.md.jinja`, `dependency-changelog.md.jinja`, `changelog-section.md.jinja`, `version-pr.md.jinja`, `version-pr-plain.md.jinja`, `github-release.md.jinja`, `step-summary.md.jinja`).
Repos may override the paths.

### Links and credits

Each section writes an ISO `YYYY-MM-DD` date by default (set `changelog.dates = false` to omit dates) and links the version heading to the GitHub compare URL against the prior tag (comparing against the last stable tag on prerelease promotion).
Each entry links where its fragment came from.
That is the pull request a trailing `(#N)` names in the subject of the first-parent commit that added the fragment, else that commit.
Links use the `origin` remote.
A checkout without a GitHub `origin` writes bare entries.
All generated Markdown (`CHANGELOG.md`, Version PR bodies, GitHub Releases, and `$GITHUB_STEP_SUMMARY`) renders declaratively from compile-time typed Askama templates, with minijinja for custom repository overrides.
Override the stock templates in `.config/ver.toml` with `changelog.template`, `proposal.template`, and `release_notes.template`.

Release notes credit no maintainer.  
List maintainers and the Apps that open pull requests in `changelog.internal_authors` in `.config/ver.toml`.  
With a token, an entry credits its pull request author only when all three apply:

- the login is not listed;
- the author is a person (`type` `User`);
- the pull request comes from a fork.

Without a token no one is credited.  
GitHub's `author_association` cannot decide it.  
The App token behind a Version PR reads a private organization member as `CONTRIBUTOR`.

### Template context

Context: `summary` is a fragment's first paragraph, and the link and period follow its last line.  
`continuations` contains each later line.  
The stock template indents every line after the first two spaces under the bullet.  
So a second paragraph, a list, or a code fence stays in the entry.

The rest are `pull_request`, `commit`, `summary_has_terminal`, `summary_ends_with_colon`, `summary_before_colon`, `dependencies`, and `summary_body`.  
`summary_body` is the summary without one trailing period, and `summary_before_colon` strips a single trailing prose colon when `summary_ends_with_colon` is true, for an entry that ends with a reference.

## Release workflow

Releases run through verctl's reusable workflow, `victor-software-house/verctl/.github/workflows/release.yml`.  
A thin caller (`examples/workflows/release.yml`) calls it on push to the default branch and on `workflow_dispatch`.  
It plans every incomplete release of the versions HEAD has and publishes them from HEAD.  
Then it builds the tarballs the draft Release lacks.
One job uploads them to the draft, publishes to the registries, and publishes the draft last, which creates the tag.
Last it opens or updates the Version PR.

### Inputs and secrets

Every input is optional and defaults to verctl's:

- `version-pr`, `publish`, `assets`, `config`, and `runner`;
- `mise-version` and `mise-env`;
- `registry-token-env`, `crates-io-trusted-publishing`, `allow-static-registry-token`, and `environment`;
- `verctl-artifact`, for verctl's own release only: each job runs a verctl build from the calling run, and each asset job packs it with `--prebuilt-self` for a target of its compiled triple, and compiles every other target.

The secrets are `app-client-id`, `app-private-key`, and `registry-token` (non-crates.io only, gated behind `allow-static-registry-token: true`).

The plan job first requires verctl 0.8.6-rc.14 or later, through `verctl status --min-version`.  
The caller's pin chooses verctl apart from the workflow ref, so move both together.

Every job checks out the commit that started the run.  
The later jobs install the verctl the plan job checked with `mise install --locked`, from that commit's lock.

`mise-env` sets `MISE_ENV` for every job, `ci` by default.  
A repository keeps tools that only its own tasks need, such as a Python stack, in a profile `mise-env` leaves out, such as `mise.dev.toml`.  
Then no release job installs them.

Propose runs `prepare.after`.  
A tool that task needs stays in a profile `mise-env` loads, or is declared in that task's own `tools`.  
mise installs a task's own tools when propose runs that task.

### Registry tokens in the workflow

`crates-io-trusted-publishing` defaults to `true`, and `release.yml` enables crates.io OIDC trusted publishing automatically whenever `plan` writes `crates-io=true`.
Each crate lists the caller's repository and workflow file as its trusted publisher; non-crates.io repositories write `crates-io=false` and skip the crates.io OIDC step automatically.

`environment` names a GitHub environment for the publish job, the only job that reads a registry token.
So a non-crates.io static token can live only in an environment that admits the default branch.
Empty runs it in no environment.

For non-crates.io registries that do not support OIDC trusted publishing, set `allow-static-registry-token: true` (default `false`) and map the token's stored name to the `registry-token` secret.
Only the publish job receives the environment's value.
The workflow reads no secret by a computed name, so a caller never passes `secrets: inherit`.
`registry-token-env` names only the variable the publisher reads the token from.

`release.yml` refuses `secrets.registry-token` whenever `plan` reports `crates-io=true` or when `allow-static-registry-token` is `false`.
New crates are never created from CI: `release.yml` always runs `publish` with `VERCTL_STAGE_MISSING: "true"`, staging built assets onto the mutable draft Release until an operator runs `verctl release bootstrap` locally.

### Permissions and the ver task

Every job requests `id-token: write`, so every caller grants it.  
The publish job needs it for trusted publishing.  
Every job needs it for `victor-software-house/actions/mise`, which downloads tools through the organization's release mirror.  
A job without the grant downloads from GitHub and logs a notice.

The plan job needs `contents: write`, beside the publish and propose jobs.  
GitHub lists a draft Release only to a token with push access, and without it the plan cannot see a draft.  
A caller grants `contents: write` to the whole called workflow.

The `assets` and `publish` jobs request `attestations: write`, so every caller grants it too, whether or not it sets `packslip`.  
GitHub checks a called job's permissions when the run starts, so a caller that moves its pin to a release with the signing step adds the grant in the same change.

Steps set `env:` and run `ver <verb>` directly from `PATH` (provided by mise shims via `packslip:victor-software-house/verctl`).  
Without the App secrets the Version PR is opened with `GITHUB_TOKEN`.  
That needs the setting `Allow GitHub Actions to create and approve pull requests`, and the Version PR's own CI does not start.  
The actions under `actions/` remain for hand-written workflows.

### Adoption

Migrating from `version-pr.yml` and `publish.yml`:

1. In one pull request, add the caller as `.github/workflows/release.yml` and delete both.
2. Close the open `version-packages` pull request and delete that branch.
3. Move any setting the old workflows carried into inputs.

Each release runs at the commit that started the run, so a release pending before the adoption releases from the first run after it.

### Workflow changes and the 403

GitHub refuses to create a Release with 403 "Resource not accessible by integration" when the release commit's `.github/workflows` differs from the default branch.  
The Releases API then needs `workflows: write`, which `GITHUB_TOKEN` lacks.

`release` runs at HEAD, and its workflow proof refuses a HEAD whose `.github/workflows` differs from the default branch tip.  
So the draft is created where the 403 cannot happen.  
Only a run allowed past that proof with `--allow-workflow-change` can meet it.  
The draft comes before every upload, so the 403 then stops the run with nothing published, and `release` names the permission.  
Rerun from the default branch tip, or with a token that has it.

## Version PR

verctl never merges the Version PR and never enables auto-merge on it.  
A release starts only when a person merges the Version PR.  
Open it with a GitHub App token: a pull request opened with the job's `GITHUB_TOKEN` starts no CI.

### The version commit

`bump` writes versions and a CHANGELOG.md next to each manifest.  
It consumes fragments as `changeset version` does, a fragment that bumps nothing included.  
When a bumped workspace package leaves an explicit dependency requirement in another declared `Cargo.toml` or `package.json` out of range, `bump` rewrites it keeping its operator and precision.  
It bumps that dependent by a patch unless already bumped, and lists the update under `- Updated dependencies:` in its CHANGELOG.md.  
Dynamic workspace and catalog specs (`workspace:*`, `workspace:^`, `workspace:~`, `catalog:`, path-only, `{ workspace = true }`) and requirements that still admit the new version stay untouched.

Then it runs each lockfile owner, a package's own `after`, and `prepare.after`, one argv each.  
Each command runs once: a `prepare.after` that repeats an owner's command in the same directory runs once.  
The report's `after` lists each command it ran.

`prepare.stage` lists extra globs those commands may write.  
Any other dirty path fails.

`bump --dry-run` and `bump --preview` print the same plan and write nothing.  
`bump --pr --dry-run` also lists consumed fragments and whether the Version PR would open or update.  
Preview does not require GitHub auth.

### Lockfiles

Once the versions are written, verctl refreshes each lockfile beside the manifest or above it in the repository.  
It runs the lockfile's owner in the lockfile's directory:

- `cargo update --workspace` for `Cargo.lock`;
- the package manager's install for a JavaScript lockfile;
- `uv lock` for `uv.lock`.

`bump` commits that lockfile with no `prepare.stage` entry.  
A lockfile that verctl parses and that records no version for the bumped package cannot change, as with the root workspace of a `bun.lock`, so its owner does not run and `bump` does not commit it.  
A lockfile that verctl cannot read or parse keeps its owner.

### Branch, title, and auth

`--pr` also opens or force-updates `verctl/release/<base>`, where `<base>` is the branch the PR targets.  
The PR body is the changelog.  
GitHub accepts at most 65,536 characters in a PR body.  
A longer changelog is cut:

- after the last line that fits;
- never inside a fenced code block;
- with a heading that would end the kept text dropped;
- followed by a line that points at the changelog files in the PR's diff.

The PR targets `GITHUB_REF_NAME`, else `VERCTL_DEFAULT_BRANCH`, else the branch `origin/HEAD` names.  
With none of them, `--pr` fails rather than guess `main`.

`proposal.title` and `proposal.commit_message` in `.config/ver.toml` set the title and commit message.  
Unset or empty, the title is `chore(release): version packages` and the message is the title.  
The Version PR gets no label.

When no pending fragments remain and a token is set, `bump --pr` closes any open `verctl/release/<base>` pull request whose base commit is in `HEAD`'s history (`fetch-depth: 0` in CI) with a comment naming the base branch and `HEAD` commit.

Auth is `GITHUB_TOKEN` / `GH_TOKEN` only.  
Push uses that token over HTTPS instead of the machine's git or ssh account.  
`--pr` authors GitHub-Verified commits through GraphQL `createCommitOnBranch` for regular file edits, deletions, and updates to existing executables.  
Mode-changing executables and symlinks push natively over Git Smart HTTP `git-receive-pack`, honoring `commit.gpgsign` when configured.

The push needs no `git` binary on `PATH` and skips repository hooks.  
verctl does not call `gh`.  
Local `--pr` is recovery when that same token is already in the environment.

verctl reads the repository that covers the directory it runs in, as it is on disk.  
Inside a git hook it ignores `GIT_INDEX_FILE`, `GIT_WORK_TREE`, and `GIT_DIR`, and it never writes the index.

### The version check

Do not hand-edit versions.  
`verctl check versions` compares each declared manifest to the merge-base of HEAD and the default branch.  
It fails when they differ.  
CI does not skip.  
A fragment-only commit does not change versions.

A version the default branch carries at its merge-base with HEAD is not a hand edit either.  
So merging the default branch into another branch passes.

On Actions the check first fetches `VERCTL_DEFAULT_BRANCH`, the event's default branch, and `GITHUB_BASE_REF`, with their whole history.  
It does so when the checkout lacks them or is shallow.  
So the depth-1 pull request checkout of `actions/checkout` needs no `fetch-depth`.  
A full clone that has them fetches nothing.

### Exceptions to the comparison

The version comparison gives way in three cases:

- locally, on a `verctl/release/<base>` branch, where the replay of the Version PR runs instead;
- when the GitHub event's pull request is a Version PR, where the replay runs instead;
- in a merge queue run (a `merge_group` event), which skips the check.

A Version PR's head repository is this repository, and its head branch is `verctl/release/<base>` for the base it targets.  
A merge queue entry's pull request already compared its own versions, and an entry behind the Version PR has its versions.

Labels, title, and body are never read, and neither is `GITHUB_HEAD_REF`.  
When a version differs, the check reads the pull request's head repository, head branch, and base through the API.  
So the job needs `GITHUB_TOKEN` with `pull-requests: read`.  
A pull request that changes no version reads nothing.

### Replaying the Version PR

On a Version PR the check also replays the version step on the merge-base.  
It fails each change the replay does not make.  
The replay writes each planned manifest through its driver, applies each pin, prepends each CHANGELOG section, and removes each consumed fragment.

The replay runs no lockfile owner and no `prepare.after` command, and makes no network call.  
So it gives the same answer with or without a registry.  
A lockfile may change only in the versions of workspace members the plan moves, directly or through `workspace.package.version`.  
It must record each at its new version.

A changed `yarn.lock` or `bun.lockb` fails, since verctl does not read them.  
So does a changed `pnpm-lock.yaml`, `poetry.lock`, or `pdm.lock`, which records no workspace version.  
A served file must equal its template's render.  
A path that `prepare.stage` names at the merge-base may change, and the Version PR's review covers its content.

The error lists every difference.  
`ver bump --pr` rewrites the Version PR.

### Other pull requests

A pull request that is not the Version PR fails when it adds a CHANGELOG section for a version.  
A heading names its version last, as in `## demo 1.2.0` or `## 1.2.0`.

A version is not added when the CHANGELOG already had it at the merge-base.  
It is also not added when the release branch had it at that branch's merge-base with HEAD.  
So fixing a heading's name and merging the release branch both pass.

Such a pull request also fails when it changes whether a package publishes and adds no fragment that bumps it above `none`.  
Only a release publishes it under the new setting.  
Whether it publishes comes from four settings:

- its `publisher`;
- the members a workspace package uploads;
- a Cargo `publish` key, inherited from the workspace root with `publish.workspace`;
- `private` in `package.json`.

A setting the release branch already has at its merge-base with HEAD passes too.  
A merge queue run skips both rules.

## Release

### HEAD is the release reference

`release` ships the versions HEAD's manifests contain, from HEAD, then a GitHub Release, whichever commit set each version.  
A version HEAD's manifests do not contain stays unreleased: no run releases it.

Its release tag may instead sit on a commit that HEAD has only through a merge.  
An example is a forkctl append publish on a merge's second parent.  
That passes when the package's version there equals its version at HEAD.
A release tag on a commit that has no file at the package's path, such as one made before the version moved to a `VERSION` file, passes too, because the tag's name already says the version.
A tag on a commit HEAD does not contain, or at another version, fails.

A release is complete when the registry lists the version, its tag and published Release exist, and the Release has every declared asset.  
verctl checks a release for an asset target only when `.config/ver.toml` declares it both at HEAD and at the release's commit: the commit its tag names, or HEAD.  
A target added later never reopens a release.  
`--skip-assets` (`VERCTL_SKIP_ASSETS`) leaves assets out.

### The release proof

Once the plan finds something to release, and before the draft, `release` runs each check `release_checks` names, as `check registry` and `check trust` run them.  
Only registry state can change between the merge and the release: an owner removed, a crate taken, a trusted publisher deleted.

A failed check stops the run, naming each failure, with no draft, upload, tag, or Release.  
A complete release runs no proof.

`release_checks` lists names from `registry` and `trust`, and is `[registry, trust]` when omitted.  
`[]` turns the proof off.  
Another name, or a name listed twice, fails the load.  
`trust` runs only when `VERCTL_OWNER_TOKEN` contains an owner's token, and the report lists it as `skipped` otherwise.

The proof replays no `bump`, runs no `cargo publish --dry-run`, and builds no tarball.  
The Version PR's `check versions`, CI's `cargo package`, and the release workflow's asset matrix prove those before the release.

`release --dry-run` (`-n`) takes the path of a release through every read and stops before the first write: no draft, upload or tag.  
It runs the same proof, reads GitHub for each tag and Release, and reads each registry listing, so it fails where the release would, with the same message.  
It needs `GITHUB_TOKEN` and no registry or owner token, and it does not look for the declared tarballs.  
It lists each upload it would make, each version the registry already lists as `already`, and each tag as `would create <tag>`, `would create draft <tag>` or `would complete <tag>`.  
A failed proof check fails it as it fails the release, before any later read, with the packages still to release and each failure in the report.

`--crates-io-api <URL>` (`VERCTL_CRATES_IO_API`) names the crates.io API the proof reads.  
`--crates-io-index <URL>` (`VERCTL_CRATES_IO_INDEX`) names the sparse index that `release` and `status` read to learn whether a version is published.  
Both default to crates.io, and crates.io's staging instance (`https://staging.crates.io/api/v1` and `https://index.staging.crates.io`) is the other use.

### Publish hooks

Top-level `publish` declares optional `before` and `after` argv commands around registry uploads.  
`publish.before` runs once in the repository root after HEAD and release proofs pass and before drafts or uploads start; a non-zero exit stops the run with nothing published.  
`publish.after` runs once after all registry uploads succeed and before drafts finalize into tags; a non-zero exit records a draft stop so reruns resume without creating a broken tag.  
Both hooks receive `VERCTL_PUBLISH_PACKAGES` as a JSON array of `{ name, version, path, publisher }` objects with all GitHub and registry credentials stripped, and neither runs on `--dry-run` or `--releases-only`.

### The release order

`release` makes every step it can undo first.  
It creates a draft Release at HEAD, with no tag, and uploads every declared tarball to it.  
Then it publishes to the registries in config order, and skips each version a registry already lists.  
Last it publishes the draft, which creates the tag at HEAD, and reads the tag back to prove it names HEAD.  
GitHub can serve a new tag late, so a 404 on the release's own tag is read again, at most 5 reads within 30 seconds.  
An immutable Release takes no asset once published, so the tarballs go on the draft first.

A failure before the last step leaves no tag, and a rerun resumes.  
A draft the rerun finds at HEAD keeps the tarballs it contains.  
A draft at another commit has tarballs built from other code, so `release` deletes it and creates a new one.  
A published Release whose tag names a commit other than HEAD fails the run before any upload.  
A draft is incomplete even when it has every asset.

When an upload fails, `release` appends a stop record to the draft's notes before it exits: an HTML comment with the package, the cause, and the time the registry gave for the next attempt.  
`status` reports a release with some, but not all, of its registry-checked uploads live as `partially published: <live> of <total> crates live`, with the cause and the resume time the record contains, as the last run reported them.  
A record that does not parse shows as `stop record unreadable`, and a draft with no record shows the count alone.  
The record is display only: what is live comes from the registry, a rerun replaces the record, and publishing the draft drops it.

`--assets-dir <dir>` (`VERCTL_ASSETS_DIR`) contains the declared tarballs the draft lacks.  
The run fails before any write when a declared tarball is neither on the draft nor in the directory.  
`--skip-assets` declares no asset, so a draft found is published without its assets.  
`--declared-assets` (`VERCTL_DECLARED_ASSETS`) names the asset files a run declares, comma separated.  
The workflow sets it from the plan, so a leg declares what the plan scheduled.  
Without it, `release` declares the targets HEAD's config names.  
`--releases-only` (`VERCTL_RELEASES_ONLY`) creates and publishes tags and Releases and starts no publisher.  
It refuses a package whose version the registry does not list.

A hand-written workflow builds each tarball with `actions/asset`, hands the tarballs to its release job, and runs `actions/publish` there with `assets-dir`.  
`actions/asset` uploads nothing, so no tag exists before the registry uploads.  
A vendored set's Release is still created published, so immutable Releases are not yet safe for a repository with vendored sets.

A published Release that lacks a declared asset stays incomplete, and only the missing targets are planned, unless GitHub keeps it immutable.  
An immutable Release can take no asset, so it counts complete and plans no asset job.  
`status` and `release` then warn, naming the tag and the missing assets, that a later version must ship them.

### Status

`status` lists HEAD's incomplete releases under `unreleased`.  
With `--github-output <file>` it fetches the full history and needs `GITHUB_TOKEN` or `GH_TOKEN`.  
It then writes `commits` (a JSON list containing HEAD when anything is pending), `pending`, `assets` (a job matrix of commit, target, and labels), and `declared` (the comma-separated asset names HEAD's Release is expected to contain).  
It writes them beside the asset plan's `has_assets`, `tag`, and `matrix`.  
It also writes `verctl-version`, the version of the verctl that ran.

Without `--github-output`, `status` fetches nothing.  
With no token, or when a lookup cannot run, it reports `unreleased` as not checked.  
JSON shows `null` there and puts the reason in `unreleased_unchecked`.

`status` also names the enforcement level of the default branch's rules, as [Gate enforcement](#gate-enforcement) describes.

A lookup cannot run in a shallow clone, with no GitHub `origin`, or with no answer from GitHub or a registry.  
No answer means a failed connection, a timeout, or a 5xx.  
A spent rate limit, a 429 or a 403 with `x-ratelimit-remaining: 0`, counts as no answer.

Under `--github-output` that failure fails the run.  
Any other error, such as a release tag on the wrong commit or a 401 from a bad token, fails `status` in both modes.

### Refusals

`release` releases every incomplete version HEAD has.  
When every release is complete, `release` reports `nothing to release` and exits zero.  
Its JSON report's `outcome` is `nothing-to-release` or `released`.

`release` refuses unless all three apply:

- each package version has a matching CHANGELOG heading, which the Version PR writes;
- HEAD is an ancestor of the default branch (`origin/HEAD`, then `GITHUB_BASE_REF`, then `main`/`master`);
- `.github/workflows/` at the commit the run executes is the same tree as at the default branch's tip.

Actions runs the workflows of `GITHUB_SHA`, so `release` compares that commit's tree when the variable names a commit in the repository, and HEAD's otherwise.  
In the reusable workflow HEAD is the run's commit, so the two trees differ only when the default branch moved since the run started.

A run whose `GITHUB_SHA` is an old commit executes the workflows as they were then.  
Changed steps or permissions can then publish to the registry and fail to tag.

`--allow-off-default-branch` (`VERCTL_ALLOW_OFF_DEFAULT_BRANCH`) and `--allow-workflow-change` (`VERCTL_ALLOW_WORKFLOW_CHANGE`) let a run go past either of the last two.  
The report lists each under `allowed`: a row in the human view, and `allowed: [{check, reason}]` in JSON.  
A check that cannot run, as with no `origin` or no default-branch ref, refuses even with a flag set.

The reusable `release.yml` takes the `allow-workflow-change` and `allow-off-default-branch` boolean inputs, default `false`, and passes them through `env:`.

### First publish

crates.io's trusted publishing cannot create a crate, and an entry can only be added to a crate that exists.  
Two operations cover that, and `release bootstrap` is their shorthand.

`verctl release --new` (`VERCTL_NEW`) lets a local release create each crate crates.io lacks, with the registry token, at the version the default branch has.
It runs locally only (`CI` and `GITHUB_ACTIONS` are refused), and everything else is the release: its proofs, its draft Release, and the tag the draft's publish creates, so a workspace member gets no tag of its own.
It needs `VERCTL_REGISTRY_TOKEN`, checked before any write, and fails naming it otherwise.
Both tokens may be set locally: an upload of a crate crates.io lacks uses the registry token, and every other upload uses `VERCTL_TRUSTED_PUBLISHING_TOKEN` when it is set.
Without `--new` or `--stage-missing`, a crate crates.io lacks fails the release proof.
With `--stage-missing` (`VERCTL_STAGE_MISSING`), when missing crates are the only proof failures, `release` opens or reuses the mutable draft Release at HEAD and uploads any missing declared assets into it.
When `VERCTL_TRUSTED_PUBLISHING_TOKEN` is set and `--releases-only` is unset, it also publishes eligible existing crates.io crates that do not transitively depend on a missing crate via OIDC so a local `verctl release bootstrap` does not deadlock on existing `trustpub_only` prerequisites.
It creates no tag, writes a GitHub Actions job summary when `GITHUB_STEP_SUMMARY` is set, writes `staged=true` to `--github-output`, and exits zero with `awaiting-bootstrap`.
`release.yml` always sets `VERCTL_STAGE_MISSING: "true"` and skips `propose` while `staged` is true, so a single local `verctl release bootstrap` creates the missing crates, registers trusted publishing, and publishes that exact draft into the immutable Release and tag.
With `--new`, `registry` and `trust` pass that crate with a notice, and the release report notes each crate the run created.  
The `0.0.0` rule still fails a standalone package off `0.0.0`.  
No command takes a version to publish.

A crates.io package at `0.0.0` (standalone or Cargo workspace) that crates.io lacks, or lists with no tag, is planned like any other incomplete version.  
No binary assets are owed at `0.0.0`, and the draft Release publishes last and creates its tag.  
`status --new` (`VERCTL_NEW`) plans the same, for the workflow's plan job.  
`release --dry-run --new` plans what the run plans, reading the crates.io listing of each crates.io package at `0.0.0`, and needs `GITHUB_TOKEN` and no registry token.  
A notice names `VERCTL_REGISTRY_TOKEN` when it is unset, and only a real run fails without it.

`verctl release trust [CRATE]...` takes one or more crates, or every crate when none is named.  
It lists each crate's trusted publisher entries and adds this repository's entry only when none names it, because crates.io accepts duplicates.  
The entry names the `origin` repository, the workflow file `release_workflow` names, and no environment, so it is the entry `check trust` proves.  
Once the entry is present, it sets crates.io `trustpub_only = true` unless `trusted_publishing_only = false` in `.config/ver.toml` or `--allow-token-publish` (`VERCTL_ALLOW_TOKEN_PUBLISH`) opts out.
`--allow-token-publish` skips enabling `trustpub_only` for that run only; pair it with `trusted_publishing_only = false` in `.config/ver.toml` so `check registry` and `check trust` continue to pass.
It reports `already set` when both match, `enforced` (`would enforce` under `--dry-run`) when the entry already existed and only `trustpub_only` changed, and never edits or deletes another entry.
It needs `VERCTL_OWNER_TOKEN` before any request, a dry run included.  
A crate crates.io lacks fails with the bootstrap that creates it, a crate that has 5 entries, the crates.io limit, fails naming the limit, and the other crates are still handled.  
The run exits non-zero when any row failed.  
On a 429 it waits for the `Retry-After` header, seconds or an HTTP date, and sends the request again, at most 10 times.  
`--dry-run` (`-n`) lists what would change and sends no `POST` or `PATCH`, and `--crates-io-api` (`VERCTL_CRATES_IO_API`) names the API it reads.

`verctl release bootstrap [CRATE]...` runs `release --new`, then `release trust` for each crate that run created, including enabling `trustpub_only = true` unless `trusted_publishing_only = false` or `--allow-token-publish` (`VERCTL_ALLOW_TOKEN_PUBLISH`) opts out.
When run locally without `VERCTL_TRUSTED_PUBLISHING_TOKEN`, any existing workspace crate that already enforces `trustpub_only = true` is deferred to OIDC CI and the draft Release stays unpublished until the release workflow reruns.
It takes every option `release` takes, such as `--assets-dir` and `--allow-workflow-change`, which go after `bootstrap`.  
With crate names, only those crates may be created, and another crate crates.io lacks fails the proof as it does without `--new`.  
An unknown name fails before any request and lists the crates that exist.  
It needs `VERCTL_REGISTRY_TOKEN` and `VERCTL_OWNER_TOKEN`, both checked before any write, each missing one named.  
`--dry-run` needs neither, only `GITHUB_TOKEN`, and prints the release it would make and the entry it would add for each crate that release would create.  
The report is the release's, with a `trust` table of the entries it added.

`verctl release bootstrap` paces new-crate uploads proactively against crates.io's `PublishNew` burst (5 crates, 10-minute refill) and both `release` and `release bootstrap` pace updates against `PublishUpdate` (30 crates, 1-minute refill).  
Stock crates.io uploads with a registry token package once via `cargo package` and upload directly to `PUT <api>/crates/new` over `reqwest`, reading real HTTP `429` status codes, `Retry-After` headers, and registry warnings without re-packaging on retry.  
Before waiting on a burst window, on a pre-spent `429`, or on any fatal upload error, `release bootstrap` registers trusted publishing for every crate created so far right away.  
Plain `release` stops on a reactive `429`, records the retry time in its draft Release, and skips every published crate on rerun.

For npm-family packages targeting public npm (`registry.npmjs.org` or another OIDC-capable npm registry), `verctl release bootstrap [PACKAGE]...` and `verctl release trust [PACKAGE]...` run interactively with no pre-minted static token required.
They authenticate once per registry through npm's browser web login (`POST /-/v1/login`) and pack tarballs with the package's resolved packer (`bun`, `pnpm`, `npm`, or `yarn`).
They also handle `401` 2FA OTP browser approval automatically, wait for packument and `HEAD <dist.tarball>` readiness, and register the repository's GitHub Actions OIDC trusted publisher (`release_workflow`).

### Registry tokens

`release` reads the registry token from `VERCTL_REGISTRY_TOKEN` or `VERCTL_TRUSTED_PUBLISHING_TOKEN`, which no flag takes.  
It fails when both are set, unless `--new` is set locally.
Whenever `CI` or `GITHUB_ACTIONS` indicates CI, `release` refuses `VERCTL_REGISTRY_TOKEN` for crates.io uploads and refuses `VERCTL_REGISTRY_TOKEN` for non-crates.io registries unless `--allow-static-registry-token` (`VERCTL_ALLOW_STATIC_REGISTRY_TOKEN=true`) is set.
It runs each publisher, and the registry `query` that checks it, with the token under `--registry-token-env`.  
That option (`VERCTL_REGISTRY_TOKEN_ENV`) defaults to `CARGO_REGISTRY_TOKEN`, and a value that is not a variable name is a usage error.

No other command it starts sees either token variable, or the owner's token in `VERCTL_OWNER_TOKEN`.  
No command it starts sees `GITHUB_TOKEN` or `GH_TOKEN`, so a publisher, a build script, and `assets.prepare` and `assets.build` run without the job's contents token.  
A publisher that reads `GITHUB_TOKEN` gets the registry token there when `--registry-token-env` is `GITHUB_TOKEN`.  
The publish step of `release.yml` mints `VERCTL_TRUSTED_PUBLISHING_TOKEN` automatically when `plan` writes `crates-io=true` (continuing on error so all-new crates can stage) and passes `VERCTL_ALLOW_STATIC_REGISTRY_TOKEN` and `VERCTL_REGISTRY_TOKEN` to `verctl release`, which enforces the crates.io refusal and static-token opt-in.

### Default branch and git auth

`release` does not sniff the commit subject.  
It does not treat `GITHUB_REF_NAME` as the default, since that is the branch being pushed.  
`verctl release` points `origin/HEAD` at `origin/<default>` only when `VERCTL_DEFAULT_BRANCH` is set.  
It fetches that one ref, with history and not at depth 1, only when it is missing.

With `VERCTL_DEFAULT_BRANCH` set, `release` and `status --github-output` first fetch the whole history of that branch when the clone is shallow.  
So a depth-1 checkout still finds each release tag's commit.  
Without it, a shallow clone fails, and the error points to fetching the history.

GitHub git HTTPS authenticates as `x-access-token`.  
The token is never in the URL and never sent as Bearer.  
Locally `git clone` already has the ref; otherwise run `git remote set-head origin --auto`.

## Publishers

A package's manifest names its publisher: `Cargo.toml` publishes with cargo, and `package.json` publishes through verctl's npm registry client using the repository's lockfile packer (`bun`, `pnpm`, `npm`, or `yarn`, defaulting to `bun`).
`cargo`, `bun`, `pnpm`, `npm`, and `yarn` are stock recipes.
Name `publisher` only to choose another.
A `publishers` entry contains a command, argv plus placeholders, and adds another stack without a new verb.

### Publish options

`publish` as a mapping contains options of the package's publisher.
Options keep the publisher's upload command, its registry check, and the member-by-member upload of a workspace.
`publish` as a list replaces the whole upload command, and the package then has no registry check unless it sets `query`.

Cargo has one option, `verify`, which is `true` when omitted.
`verify: false` adds `--no-verify`, so `cargo publish` uploads without building the packed crate again.
Set it when CI already builds the packed crate on every commit the default branch receives, such as a `cargo package` step the merge queue requires.

npm-family publishers (`bun`, `pnpm`, `npm`, `yarn`) pack a `.tgz` archive with the package manager and upload directly through `verctl-registry`'s npm HTTP client.
They accept three options:

- `access`: `"public"` or `"restricted"` (defaults to `package.json`'s `publishConfig.access`, else `"public"` on `registry.npmjs.org` and `"restricted"` on other registries).
- `auth`: `"auto"` (default: GitHub Actions OIDC on public npm, static token or `GITHUB_TOKEN` on GitHub Packages), `"oidc"`, or `"token"`.
  In CI, static `VERCTL_REGISTRY_TOKEN` is refused for public npm unless `auth = "token"` is explicit.
- `provenance`: `"auto"` (default: signs and attaches a keyless Sigstore v0.3 SLSA provenance bundle on public GitHub Actions repositories publishing a public package via OIDC), `true` (`"always"`), or `false` (`"never"`).

An option the publisher does not have, a value of the wrong type, and options beside a replaced command fail the load.  
The error shows the setting to remove.  
The plan lists an option that differs from its default beside the publisher, such as `cargo, no verify`.

### Release only

`publisher: none` releases a package on GitHub only, with no registry upload.  
`release` creates its tag and Release, and `release asset` its tarballs.  
A `publishers.none` entry fails the load, and every other publisher must render a command.

A manifest that opts out of publishing needs no `publisher: none`.  
That is a `Cargo.toml` with `publish = false` or `publish = []`, set on the package or inherited from its workspace, or a `package.json` with `"private": true`.  
A named `publisher`, a `publish` list, or a `publishers` entry with its own `argv` is used as written, whatever the manifest contains.

A `registry` or `publish` beside `publisher: none` fails the load, and beside a manifest that opts out it fails the plan.

### Registry checks

Before a publisher runs, `release` checks the registry.
A stock cargo package whose publish target is crates.io is read from the crates.io sparse index.
Its publish target is crates.io when its `registry`, its manifest's `publish`, and Cargo's `registry.default` all agree.
A stock npm-family package (`bun`, `pnpm`, `npm`, `yarn`) checks the registry packument and confirms `HEAD <dist.tarball>` returns `200 OK` directly over HTTP.
Any other package runs its recipe's `query` in its directory.

A listed version is `already`, and its publisher does not run.  
After a publish, `release` checks again for about two minutes, counting a failed check as not listed yet.  
It fails unless the registry lists the version.

A package with no check succeeds on a zero exit or on a version-exists message on stderr.  
A package has no check with `query: []`, with an overridden command, or as a cargo package with another target and no `query`.

### Workspaces and rate limits

A stock cargo package whose `path` is a virtual workspace manifest publishes each workspace member that publishes, dependencies first.  
A virtual workspace manifest has a `[workspace]` table and no `[package]`.  
Each member publishes as `cargo publish --package <member>` and is checked against the index on its own.  
When a workspace member depends on another published member of the same workspace and its upload passes `--locked` or `--frozen`, `release` passes `CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow` on the first and only attempt.  
Cargo's `min-publish-age` already exempts locked `Cargo.lock` entries, so the bypass applies only to workspace sibling dependencies rewritten from path dependencies.  
Workspace leaves, standalone crates, and uploads without `--locked` or `--frozen` run with Cargo's publish-age cooldown active.  
A `publish` list on the package runs that one command instead, and `publish` options apply to each member.

A registry rate limit (status 429) stops the run before any tag and names the crate and the time the registry gives.  
A rerun then skips every member the index lists.  
GitHub Packages for bun uses a nearby `bunfig.toml` as `--config`.

## Tags and GitHub Releases

Tag names come from `tags.template` (default `v{version}`).  
The placeholders are `{version}` and `{name}`, the same vocabulary `patterns.match` uses.  
A template with no `{name}` names one tag and refuses when the release has more than one distinct version.  
A template with `{name}` names one tag and one Release per package.

Each Release body renders declaratively from its CHANGELOG section (`packages[].changelog`, default `CHANGELOG.md` beside the manifest) via `github-release.jinja` (or `release_notes.template`), shifting subheadings for single-package releases and adding an optional `release_notes.headline`, workspace package table, artifact verification notes, and compare link.
A template that would render the same tag for two packages fails at plan time.

A Release whose version has a prerelease is created with `prerelease: true` and `make_latest: false`, so the repository's latest stays the stable one.
A stable Release keeps GitHub's defaults.

Each Release is created as a draft at HEAD (`target_commitish` is that SHA), with no tag.  
Publishing it with `draft: false` creates the tag at that SHA, keeping the prerelease and latest settings above.  
Every lookup of a Release also reads drafts, which GitHub lists only to a token with push access.  
After publishing, and when a Release already exists, the tag is read, and the run fails if it names another commit.  
A retry at the same commit is a no-op.

## Assets

### Package tarballs

After the Version PR merges, the next push runs the reusable workflow's `publish` job at that commit.  
A hand-written workflow uses `victor-software-house/verctl/actions/publish` instead.  
Native tarballs are the `assets` matrix, only when an `assets` target is declared.  
`verctl status` shows the matrix.

`verctl release asset <target>` (`VERCTL_TARGET`) builds the tarball and uploads nothing, as `actions/asset` does.  
`verctl release` uploads it to the draft from `--assets-dir`, before any registry upload.  
`--dry-run` builds it the same way.  
A tarball contains the one `binary` (default `target/{triple}/release/{bin}`), packed as `bin`.
`--prebuilt-self` (`VERCTL_PREBUILT_SELF`, `true` or `false`) packs the running verctl as `bin` for a target whose `triple` is the one this verctl was compiled for, and runs neither `prepare` nor `build` for it.  
A target with another triple builds with its own `prepare` and `build`, so a glibc build never ships in a musl tarball.  
It refuses a release of another version than the running verctl's, and a target that packs `files`.  
It does not combine with `--vendored`.  
verctl's own release workflow sets it, so each tarball contains the build the run made once per platform.

When a release has more, such as a second executable, a service unit, or a licence, set `assets.dir` and `assets.files` instead of `binary`.  
`release asset` checks that each listed path exists, then packs `tar czf <asset> -C <dir> <files>`.  
It replaces `{bin}`, `{version}`, `{id}`, `{os}`, `{arch}`, and `{triple}` in them.

A target that ships other files, such as a tool built only on Linux, lists its own `files` under `assets.<target>`.  
They replace `assets.files` for that target, and `release asset` checks and packs exactly that list.

The reusable `.github/workflows/release.yml` workflow provisions the musl C toolchain on Linux `-musl` legs through `victor-software-house/actions/musl-tools`.  
A target that needs another toolchain sets its own `prepare` and `build` under `assets.<target>`.  
Each replaces the shared `assets.prepare` or `assets.build` for that target alone, with the same placeholders.  
A target without one takes the shared value, or the stock rust recipe when none is set.  
A target's own `build` drops the stock `prepare`, as the shared `build` does.

`assets.generated` lists files that `release asset` writes from a command's output and packs beside the binary, such as a usage spec: `- { path: "share/usage/{bin}.kdl", run: ["{binary}", "--usage-spec"] }`.  
`run` uses no shell, and `{binary}` is the binary the target built, or the one `--prebuilt-self` staged.  
`path` is relative to the directory the tarball is cut from, and replaces `{bin}`, `{id}`, `{os}`, `{arch}`, and `{triple}`.  
The load checks each path for each target.  
It stays inside the tarball, and each component uses only ASCII letters, digits, `.`, `_`, and `-`.  
It neither equals, contains, nor sits under another path or a packed file such as the binary, compared without `.` components and with case folded.  
verctl writes each file as a new regular file and refuses a path whose directory is a link.  
A command that fails fails `release asset` and writes no tarball.

### Tarball names

A target's tarball is `{bin}_{version}_{os}_{arch}.tar.gz`, with `macos` for `darwin`, or `{bin}_{version}_{os}_{arch}_musl.tar.gz` for the built-in `linux-x64-musl` and `linux-arm64-musl` targets.  
`assets.<target>.tarball` names its own, with `{bin}`, `{version}`, `{os}`, and `{arch}`, ending in `.tar.gz`.  
Two custom targets for one os and arch each set one.  
`assets.<target>.format` selects `tar.gz` (default), `zip`, or `raw`.  
`assets.<target>.name` sets the uploaded file name for any format, with `{bin}`, `{version}`, `{os}`, `{arch}`, and `{id}`, and cannot be set beside `tarball`.  
A `raw` target requires `file` or `outputs` inside the repository when `external` is `false`, rejects symlinks on source and destination, and copies each file atomically without `tar`.  
An `external: true` target omits `runner`, stays in `declared` and Release completeness checks, and is omitted from the `assets` build matrix.  
`assets.attest` (`true`, `link`, or `false`) attests declared release assets in `.github/workflows/release.yml` without requiring `packslip`.  
A macOS target may set `macos_signing` (`none`, `app`, or `installer`), optional `info_plist`, and optional `sign` argv.  
It may also declare `macos` for Tier 2 (`bundle`) or Tier 3 (`xcode`) packaging, single-ticket `pkg` notarization, `mobileconfig` signing, and `verify` assertions (`icon_name`, `entitlements`, `distribution`, `payload_owners`).  
Archive targets sign with Developer ID Application, notarize via `xcrun notarytool`, and verify hardened runtime with no ad-hoc fallback.  
Signed `raw` targets verify `.pkg`, `.app.zip`, or `.mobileconfig` files before staging.  
Upload requests set `Content-Type` from the asset filename suffix, and the reusable `release.yml` accepts `external-assets-artifact` and exposes `pending`, `released`, `tag`, and `version` outputs.  
Two targets that render the same name fail the load, naming both.

### Packslip

`packslip` in `.config/ver.toml` is a mapping of `manifest`, `attest`, and `pubkey`, and each key is optional.  
`packslip: <path>` is refused with the mapping to write: `packslip: { manifest: <path> }`.

`manifest` is the path of a committed packslip `release.toml`: the executables and the resources, such as completions, a usage spec, and a skill, that ship beside them.  
The load fails when git does not track it or it is not a TOML table.  
verctl does not read its keys, and packslip validates them when it signs.  
Without `manifest`, the packslip lists `assets.bin` and no resource.

With `packslip` set, `packslip.sigstore.json` is a declared asset of the Release that carries the tarballs, so `status` counts that Release incomplete until the bundle is uploaded.  
The reusable workflow's `publish` job runs `mise run ver release packslip`, then `release`.

`attest` is `true`, `link`, or `false`, and `true` when omitted.  
With `true`, the `publish` job attests this run's tarballs with `actions/attest-build-provenance` before it signs.  
With `link`, each asset job attests its own tarball, and `publish` attests nothing.  
With `false`, nothing is attested and the packslip links no attestation.  
A tarball already on the draft was attested by the run that uploaded it, and the packslip links its attestation by digest.  
mise refuses a release without provenance once it has installed one with it, so choose `false` before the first release.  
The `assets` and `publish` jobs request `attestations: write` whatever the mode, so a caller grants it when it moves its pin to the release that adds it.

`assets.<target>.packslip` is a table that verctl copies unread into that target's `[[artifact]]` entry, with the tarball's path added, such as `requires: { os_min: "11.0" }` for a macOS minimum.  
packslip validates every key, so a key packslip adds later needs no verctl code.  
packslip drops an unknown key inside `requires` without an error, so read each minimum back from the signed bundle.  
The load refuses only a `path` key, which verctl writes itself.

`verctl release packslip` signs the packslip, keyless or with a key.  
It takes the plan's values from `--manifest`, `--tag`, `--release-version`, `--commit`, `--attest`, and `--assets-dir`, each bound to its `VERCTL_*` variable.  
When `--manifest` or `--attest` is omitted, the config's `packslip.manifest` or `packslip.attest` counts.  
It downloads each declared tarball that the draft has and `--assets-dir` lacks with `GITHUB_TOKEN`, and checks each against the digest GitHub reports.  
It writes a `release.toml`: the manifest, or `bin = [assets.bin]` when there is none, and an `[[artifact]]` entry for each declared tarball, with its path in `--assets-dir` and its target's `packslip` table.  
It then runs `packslip create`, which writes the bundle into `--assets-dir`, with a `--provenance` link to each tarball's GitHub attestation unless `attest` is `false`.  
Then it runs `packslip verify` on the bundle, and fails naming the target and key when the signed statement lacks a `requires` key that a target's `packslip` table sets.  
A keyless bundle must come from the job's issuer and the repository, and a key-signed one must match `pubkey` and may lack a log entry.

Without `VERCTL_PACKSLIP_KEY`, the signature is keyless, made with `--sign oidc` and the job's identity.  
It writes the organization, repository, workflow, and tag to the public Sigstore log.  
A private repository passes the `packslip-key` secret, the text of the key file that `packslip keygen` writes, to sign with `--key` and `--no-log` instead, so no log entry is recorded.  
The key text comes from `VERCTL_PACKSLIP_KEY` alone: no flag takes it, and no command verctl starts inherits it.  
It goes to a `0600` file in a temporary directory, under `RUNNER_TEMP` when that is set, which the verb removes when it returns.  
A key of only whitespace fails the run, because it would sign keyless.  
`pubkey` is the line of the `release.pub` that `packslip keygen` wrote.  
Signing with `VERCTL_PACKSLIP_KEY` needs it, because packslip cannot derive it from the secret key, and the run fails before any request to GitHub when it is unset.  
Keyless signing ignores it, and the load fails when it has no text.  
For a private repository, the attestations use GitHub's private Sigstore instance, an Enterprise Cloud feature.  
A consumer of a key-signed packslip sets the mise tool options `pubkey` (the `release.pub` line) and `allow_unlogged = true`.

The verb needs `packslip` on `PATH`, declared in `mise.toml` `[tools]` (for example `packslip = { version = "1.11.5", lazy = true, lazy_bins = ["packslip"] }`) so repositories can override its version freely and lock it in `mise.lock`.

A hand-written workflow runs `actions/packslip` after its asset jobs.  
It attests the tarballs in `assets-dir` when `attest` is `true`, then runs `verctl release packslip`, with every value in `env:`.  
The job needs `id-token: write` and `attestations: write`, and the bundle names the workflow that runs the action.

`status --github-output` writes `packslip` (the manifest path, empty when none), `packslip-attest` (the mode, empty when the config sets no `packslip`), `version`, and `commit`.  
`release` uploads `packslip.sigstore.json` from `--assets-dir` (`VERCTL_ASSETS_DIR`) with the tarballs.  
When the bundle is not there, it uploads the tarballs, leaves the draft, and warns `draft <url> lacks packslip.sigstore.json`.  
A rerun signs again and publishes.

### Vendored sets

A vendored set is release assets built from someone else's source, at that source's version, so mise can install them as a `github:` tool.  
Declare it as `vendored.<name>` with these keys:

- `version`;
- `tag` (default `{name}-{version}`);
- `archive` (default `{name}-{version}-{id}.tar.gz`), which must contain `{id}` and end in `.tar.gz`;
- an optional `build` argv;
- `dir`, and the `files` to pack from it;
- optional `notes`;
- `targets`, each naming one `runner`.

Fragments never bump its version and `release` never reads it.  
A config that vendors may declare no packages.  
`verctl status --vendored <name>` (`VERCTL_VENDORED`) plans the set.  
With `--github-output` it writes the same `has_assets`, `tag`, and `matrix` outputs, and no others.  
It needs no token and looks up no release.

### Building a vendored set

`verctl release asset <id> --vendored <name>` runs `build` with `{name}`, `{version}`, and `{id}` replaced.  
It then packs `tar czf <archive> -C <dir> <files>`.  
Unless `--dry-run`, it then creates the Release at HEAD when it is missing, never marked latest, with `notes` as its body.  
It attaches the archive and `<archive>.sha256`, written from the digest GitHub reports for the stored archive.

An asset the Release already has is `already`.  
To replace an archive, delete it and its `.sha256` together.

## Version files

### Manifests

A package's `path` names the file that contains its version.  
`Cargo.toml`, `package.json`, and `pyproject.toml` need no driver.  
`bump` rewrites `workspace.package.version` or `package.version`, `version`, and `project.version` in place and keeps every other byte.

A `pyproject.toml` whose `project.dynamic` lists `version` fails, because its build backend sets the version.  
Write a static one, keep it in a `VERSION` file, or declare a driver.  
verctl has no stock Python publisher, so a `pyproject.toml` package names its `publisher`, or `none`.

### Go modules

A `go.mod` keeps its version as a `// vX.Y.Z` comment at the end of its `module` line, and reads as `0.0.0` without one.  
A `Deprecated:` notice that ends the comments directly above that line fails the bump.  
Go reads that notice together with the version comment.

A bump to v2 or later fails until the module path ends in `/v<major>`.  
A Go module with no publisher releases on GitHub only.

### VERSION files and markers

A `VERSION` file contains one version and a newline.  
A missing one reads as `0.0.0`: `check` leaves it missing and `bump` writes it.  
Its directory must exist, or the plan fails before any write.  
With no publisher, a `VERSION` package releases on GitHub only.

`marker: true` makes any file a package.  
Its version is the one line such as `# version: 1.2.0`, `// version: 1.2.0`, or `<!-- version: 1.2.0 -->`, and no such line, or two, fails.  
It takes no driver, and with no publisher it releases on GitHub only.

### Files verctl cannot read

Some files store a version in a form verctl cannot read, such as a Swift constant or an XcodeGen `project.yml`.  
Keep that package's version in a `VERSION` file, and move the other file in one of two ways:

- Generate it from a served template that reads `versions["<package>"]`.
- When a person edits it, list it under `pins` with a pattern, such as `MARKETING_VERSION: "{version}"`.

Never declare a `drivers` entry whose tasks rewrite that line with `sed` or another regular expression.  
Such a script repeats the match a pattern declares, without the boundary checks that keep a longer version from matching by its numeric head.

## Pins and templates

### Pins

Consumers run their pin, because the verctl they install is independent of the version they release.  
`verctl render` rewrites collocated `packslip:…/verctl` entries (and `?ref=v…` includes) and renders every template, at the versions on HEAD.  
`bump` does the same at the versions it writes, so the Version PR commit contains them.

`release` pushes nothing but the tag.  
`bump` rewrites `pins` on the Version PR commit the tag will name, so the released tree carries its own pins.  
A pin that must name an already-published tarball, such as a repo's own bootstrap tool, is not a `pins` entry.

### Version patterns

A `patterns.match` needs a boundary on each side of `{version}`.  
A side's literal is the text between `{version}` and the pattern's edge, on that side.

A side is bounded when its literal contains at least one character that is not a digit, `.`, `-`, or `+`.  
Under `whole_line: true`, the line start or end bounds the side, unless the literal on that side is made only of those four characters.

The character next to `{version}` must not be a digit, or a `.` with a digit beyond it: `v{version}.5x` would read `v1.2.3.5x` as 1.2.3.

Loading `.config/ver.toml` refuses a pattern with an open side, naming it and the side.
`{version}` matches a version verctl writes, stable or a candidate `<tag>.<count>`, so `0.8.2-rc.1` moves to `0.8.2-rc.2` or to `0.8.2` whole.  
A version verctl never writes, such as `1.2.3-linux` or `1.0.0+build.5`, matches nothing, so the pin fails instead of dropping part of it.

An include whose `?ref=v…` contains a whole version moves the same way.
One that starts with a digit and is not a whole version, such as `?ref=v1.2.3_local`, fails, naming the file, instead of having its numeric head rewritten.

### Served templates

Prefer a template over a pin.  
A served file under `.config/templates/` declares its own target in top-level `{%- set … -%}` exports.  
It is rendered onto the Version PR commit, so it cannot drift.  
A `pins` entry admits a file is hand-authored.

Commit the template: one the repo neither tracks nor ignores fails the run.  
Rendering nothing would leave the stale file served.  
An ignored one is disowned and left alone, and a symlink is not followed.  
One outside the source tree was never verctl's to render, which keeps this crate's changelog templates out.  
See docs/served-files.md.

### Served mise tasks

A served mise task execs the tool from `PATH`, never `"$(mise where <tool>)/<tool>"`.  
`mise where` resolves a version from the surrounding config, so it ignores the task's own `#MISE tools` pin.  
mise already puts that pin first on `PATH`.

Drop the `mise where` call only in the same change that renders the pin from a template.  
Otherwise the task freezes on whatever version the file happens to name.

## Runners and CI

Machines are configuration instead of a hardcoded map.  
A machine is declared once under `runners` with `labels`, the literal GitHub label list.  
GitHub reads the list as AND: one machine, however many labels.  
Jobs name machines: a `ci` job takes `runners`, one check each, and an `assets` target takes a single `runner`, because one tarball is one machine.

A name resolves against `runners` or fails; only labels reach `runs-on`.  
Omit `ci` for one `verify` on `ubuntu-26.04`.  
PR CI stays unary by default: compiling a PR on two hosts wastes time.

A built-in target (`darwin-arm64`, `linux-x64`, `linux-arm64`, `linux-x64-musl`, `linux-arm64-musl`) fills in `runner`, `os`, `arch`, and `triple`; any other name must state all four.  
`verctl ci` writes the matrix for a `plan` job, since `runs-on` exists before the job does.

The release workflow's `plan`, `publish`, and `propose` jobs run on its `runner` input, a JSON label list that defaults to `["ubuntu-26.04"]`.  
It is never a `.config/ver.toml` key, and there is no `release` runner section.

## Docs and semver

### docs.rs

verctl waits for no docs.rs build.  
docs.rs builds every crates.io release on its own, so a repository checks its docs build before the release, in its pull request CI.  
A docs.rs build that still fails shows on docs.rs, and a crate owner can rebuild it from crates.io.

### semver

`semver` checks the public API of each crates.io crate whose next release is a patch.  
Patch is the default bump, and a real API break bumps the minor.  
It builds rustdoc JSON for both the current tree and the baseline release git tag (from `tags.template`), using `--locked` whenever `Cargo.lock` exists, then runs `cargo semver-checks --current-rustdoc ... --baseline-rustdoc ... --release-type minor` offline so only an API break fails.

It skips a crate whose package has a pending `minor` or `major` fragment.  
It skips one whose package a pending fragment bumps by `patch!`, for that release only.  
On the Version PR the fragment is gone, so it skips a crate one patch above crates.io whose new CHANGELOG section contains `### Breaking`.

It also skips one whose manifest's major.minor differs from that baseline, because the Version PR already moved it.  
A crate with no crates.io release is skipped too.

A crate with no library target, or a proc-macro, is left out, as cargo-semver-checks leaves it.

A workspace package counts once per publishing member.  
The rule covers 0.x: a crate with a library target at 1.0 or later fails the run.  
Reaching 1.0 is an operator decision that revisits the rule.  
It needs `cargo-semver-checks` on `PATH` and reads the crates.io index.  
When a baseline release tag is absent locally, `semver` fetches that tag from `origin` on demand; if the tag does not exist locally or on `origin`, the check fails naming the missing tag.

## Steps and ecosystems

Declare named extension steps under `steps` with either `task` (`mise run --raw <task>`) or `run` (an argv), plus optional `writes` and `check`.
Attach steps at `version`, `verify`, or `released` under top-level `at` or `packages[].at`, override a package's `lockfile` or `publish` block with a step name, or declare a stack under `ecosystems`.

Every step receives `VERCTL_PLAN`, and package-scoped steps also receive `VERCTL_PACKAGE`, `VERCTL_VERSION`, `VERCTL_PREVIOUS_VERSION`, `VERCTL_TAG`, and `VERCTL_RELEASE_COMMIT`, with credentials stripped.
`version` and lockfile steps may modify only tracked or non-ignored untracked paths listed in `writes` (gitignored build caches stay out of scope), and parsed lockfiles are checked against the bumped manifest version.
`verify` steps run before any draft, publish, or tag and may modify nothing.
`released` steps require `check` and report `<step>: already` when `check` exits zero.

Workspace packages publish in dependency order.
A publishing package cannot depend on a non-publishing workspace package, Cargo cycles fail at load, and Bun cycles publish in their `.config/ver.toml` order.

## Stop conditions

Stop and ask in any of these cases:

- a fragment is not valid YAML;
- a package name is unknown to the declarations;
- a `major` fragment lands on a 0.x package;
- verctl refuses a `0.0.0` package's bump.

`first_minor` and `prerelease` are the operator's to set.
