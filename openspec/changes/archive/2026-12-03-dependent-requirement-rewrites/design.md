# Design: rewrite out-of-range workspace dependent requirements

## Decisions

### Keep `PlanEntry` semver-compatible and compute rewrites from the plan

`PlanEntry` is an exhaustive public struct, so `prepare::plan_with_dependencies` returns the dependent rewrite map beside `Vec<PlanEntry>` and `prepare::apply_plan` derives rewrites from the same entry list.

- Alternative considered: add a `pub dependencies` field to `PlanEntry`.
- Why it lost: adding a public field to a non-`#[non_exhaustive]` struct breaks semver under `cargo semver-checks`.

### Preserve operator, `workspace:` prefix, and component precision

Rewrites keep bare vs `^`/`~`/`=` prefixes, keep `workspace:` prefixes on npm ranges, and keep 1-, 2-, or 3-component precision on stable versions (using full semver on prereleases). Dynamic specifiers (`workspace:*`, `workspace:^`, `workspace:~`, `catalog:`, path-only, `{ workspace = true }`) and requirements that already admit the new version stay untouched.

- Alternative considered: rewrite every internal dependency to an exact `=X.Y.Z` pin on every bump.
- Why it lost: rewriting in-range dependencies creates needless patch cascades and breaks repositories that intentionally use compatible ranges like `"0.3"`.

### Override and disable path

Repositories using dynamic workspace protocols (`workspace:*`), `{ workspace = true }`, or explicit `pins:` rules continue to work unchanged; only explicit out-of-range requirements between declared packages are rewritten.
