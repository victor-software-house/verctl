## MODIFIED Requirements

### Requirement: Each changelog entry links a pull request or commit

verctl SHALL link each
changelog entry to a pull request.
A trailing `(#N)` in the subject of the first-parent commit that added its
fragment names that pull request.
verctl SHALL link that commit when the subject names no pull request.
When the fragment's first paragraph ends with a single prose colon, verctl SHALL place the link before the colon and SHALL NOT append a period after it.

#### Scenario: Fragment first paragraph ends in a colon

- **WHEN** `.changeset/list.md` has first paragraph `Fix two bugs:` followed by a bullet list, was added by pull request `#12` in `acme/demo`, and `verctl version --dry-run` runs
- **THEN** the first line reads `- Fix two bugs ([#12](https://github.com/acme/demo/pull/12)):` with no trailing period after the colon

#### Scenario: Bare fragment first paragraph ends in a colon

- **WHEN** `.changeset/list.md` has first paragraph `Fix two bugs:` with no pull request or commit reference, and `verctl version --dry-run` runs
- **THEN** the first line reads `- Fix two bugs:` with no trailing period after the colon
