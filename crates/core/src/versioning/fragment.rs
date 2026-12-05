use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fmt, fs};

use anyhow::{Context, Result, bail, ensure};
use ctl_core::input::Input;
use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use crate::config::Prerelease;

/// How far a fragment moves a package's version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Bump {
    /// No version change.
    None,
    /// Patch release.
    Patch,
    /// Minor release.
    Minor,
    /// Major release.
    Major,
}

impl Bump {
    /// Read `major`, `minor`, `patch`, or `none`.
    ///
    /// # Errors
    ///
    /// Returns an error when `raw` is any other string.
    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "none" => Ok(Self::None),
            "patch" => Ok(Self::Patch),
            "minor" => Ok(Self::Minor),
            "major" => Ok(Self::Major),
            other => {
                bail!("unknown bump type {other:?} (expected major, minor, patch, patch!, or none)")
            }
        }
    }

    /// The lowercase name `parse` reads.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Patch => "patch",
            Self::Minor => "minor",
            Self::Major => "major",
        }
    }
}

/// Whether a fragment enters or switches a prerelease train or graduates a
/// prerelease back to stable for a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrereleaseIntent {
    /// Enter or switch to this prerelease tag (for example `minor-rc`).
    Tag(Prerelease),
    /// Graduate a prerelease package back to its stable version (`graduate`).
    Graduate,
}

/// A package named in a fragment's frontmatter, with its bump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageBump {
    /// Package name.
    pub name: String,
    /// Bump the fragment declares.
    pub bump: Bump,
    /// Whether the bump is `patch!`: a patch that breaks the package's API on
    /// purpose. While the fragment is pending, `semver` skips the package, and
    /// the changelog lists the entry under Breaking. Only a patch carries it,
    /// because a minor or major already allows a break.
    pub breaking: bool,
    /// Optional per-package prerelease transition (`<bump>-<tag>` or
    /// `graduate`).
    pub prerelease: Option<PrereleaseIntent>,
}

impl PackageBump {
    /// The suffix that marks a breaking patch, as `!` marks a breaking change
    /// in a Conventional Commits type ([Conventional Commits 1.0.0]).
    ///
    /// [Conventional Commits 1.0.0]: https://www.conventionalcommits.org/en/v1.0.0/
    pub const BREAKING: char = '!';

    /// Read `name: raw`, where `raw` is a [`Bump`], `patch!`,
    /// `<bump>[!]-<tag>`, or `graduate`.
    ///
    /// # Errors
    ///
    /// Returns an error when `raw` is no bump, when `!` follows anything but
    /// `patch`, or when a prerelease suffix is not lowercase ASCII letters.
    pub fn parse(name: String, raw: &str) -> Result<Self> {
        if raw == "graduate" {
            return Ok(Self {
                name,
                bump: Bump::None,
                breaking: false,
                prerelease: Some(PrereleaseIntent::Graduate),
            });
        }
        let (bump_raw, prerelease) = match raw.split_once('-') {
            Some((left, tag_raw)) => {
                let tag = Prerelease::new(tag_raw)
                    .with_context(|| format!("{name}: {raw:?}: prerelease tag {tag_raw:?}"))?;
                (left, Some(PrereleaseIntent::Tag(tag)))
            }
            None => (raw, None),
        };
        let (bare, breaking) = bump_raw
            .strip_suffix(Self::BREAKING)
            .map_or((bump_raw, false), |bare| (bare, true));
        let bump = Bump::parse(bare)?;
        ensure!(
            !breaking || bump == Bump::Patch,
            "{name}: {raw:?}: `!` goes only on patch: a minor or major already allows an API break, and none releases nothing"
        );
        Ok(Self {
            name,
            bump,
            breaking,
            prerelease,
        })
    }
}

/// The changelog heading a fragment's entry goes under, from `verctl:group` or
/// `_.kind`. Headings follow [Keep a Changelog]'s user-facing order and place
/// `Breaking` last.
///
/// [Keep a Changelog]: https://keepachangelog.com/en/1.1.0/
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Group {
    /// New functionality.
    Added,
    /// Changed behaviour.
    Changed,
    /// Performance improvements.
    Performance,
    /// Bug fixes.
    Fixed,
    /// Features scheduled for removal.
    Deprecated,
    /// Removed features or flags.
    Removed,
    /// Security fixes and advisories.
    Security,
    /// Breaking API or behavior changes.
    Breaking,
}

impl Group {
    /// The legacy frontmatter key. A colon cannot appear in a Cargo or npm
    /// package name, so the key never shadows a package.
    pub const KEY: &'static str = "verctl:group";

    /// Every group, in canonical heading order (`Breaking` last).
    pub const ALL: [Self; 8] = [
        Self::Added,
        Self::Changed,
        Self::Performance,
        Self::Fixed,
        Self::Deprecated,
        Self::Removed,
        Self::Security,
        Self::Breaking,
    ];

    /// Read a group name or shorthand alias.
    ///
    /// # Errors
    ///
    /// Returns an error when `raw` is any other string.
    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "added" | "feat" => Ok(Self::Added),
            "changed" => Ok(Self::Changed),
            "performance" | "perf" => Ok(Self::Performance),
            "fixed" | "fix" => Ok(Self::Fixed),
            "deprecated" | "deprecate" => Ok(Self::Deprecated),
            "removed" | "remove" => Ok(Self::Removed),
            "security" => Ok(Self::Security),
            "breaking" => Ok(Self::Breaking),
            other => bail!(
                "unknown {} {other:?} (expected added, changed, performance, fixed, deprecated, removed, security, or breaking)",
                Self::KEY
            ),
        }
    }

    /// The capitalised changelog heading.
    #[must_use]
    pub fn heading(self) -> &'static str {
        match self {
            Self::Added => "Added",
            Self::Changed => "Changed",
            Self::Performance => "Performance",
            Self::Fixed => "Fixed",
            Self::Deprecated => "Deprecated",
            Self::Removed => "Removed",
            Self::Security => "Security",
            Self::Breaking => "Breaking",
        }
    }
}

impl<'de> Deserialize<'de> for Group {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

/// Optional structured release-note metadata stored under the reserved `_:`
/// frontmatter key (matching Changesets v3).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
#[non_exhaustive]
pub struct FragmentMeta {
    /// Semantic changelog group (`added`/`feat`, `changed`,
    /// `performance`/`perf`, `fixed`/`fix`, `deprecated`/`deprecate`,
    /// `removed`/`remove`, `security`, `breaking`).
    #[serde(default)]
    pub kind: Option<Group>,
    /// Optional subsystem prefix rendered bold before the summary
    /// (`**core**:`).
    #[serde(default)]
    pub scope: Option<String>,
    /// Promote this entry into Version PR and GitHub Release highlights.
    #[serde(default)]
    pub highlight: bool,
    /// Omit this entry when graduating a prerelease train to stable.
    #[serde(default)]
    pub prerelease_only: bool,
    /// Earlier fragment file stems (without `.md`) replaced by this entry on
    /// stable graduation; their pull request links merge onto this bullet.
    #[serde(default)]
    pub supersedes: Vec<String>,
    /// Replacement summary rendered on stable graduation while candidate
    /// sections render the fragment body.
    #[serde(default)]
    pub stable_summary: Option<String>,
    /// Optional migration instructions rendered beneath the bullet.
    #[serde(default)]
    pub migration: Option<String>,
}

impl FragmentMeta {
    /// Reserved Changesets v3 metadata key.
    pub const KEY: &'static str = "_";

    fn validate(&self, own_stem: Option<&str>) -> Result<()> {
        if let Some(scope) = &self.scope {
            ensure!(!scope.trim().is_empty(), "_.scope must not be empty");
        }
        if let Some(summary) = &self.stable_summary {
            ensure!(
                !summary.trim().is_empty(),
                "_.stable_summary must not be empty"
            );
        }
        if let Some(migration) = &self.migration {
            ensure!(
                !migration.trim().is_empty(),
                "_.migration must not be empty"
            );
        }
        for target in &self.supersedes {
            ensure!(
                !target.trim().is_empty(),
                "_.supersedes must not contain an empty fragment name"
            );
            if let Some(stem) = own_stem {
                ensure!(
                    target != stem,
                    "_.supersedes cannot reference its own fragment {stem:?}"
                );
            }
        }
        Ok(())
    }
}

/// Optional editorial release summary loaded from
/// `.changeset/RELEASE_HEADER.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReleaseHeader {
    /// Optional headline appended to the GitHub Release title.
    pub headline: Option<String>,
    /// Trimmed Markdown summary prepended to release notes.
    pub summary: String,
}

/// File name of the optional editorial release header inside `.changeset/`.
pub const RELEASE_HEADER_FILE: &str = "RELEASE_HEADER.md";

/// Load `.changeset/RELEASE_HEADER.md` if present in `dir`.
///
/// # Errors
///
/// Returns an error when the file exists but cannot be read or contains
/// invalid frontmatter.
pub fn load_release_header(dir: &Path) -> Result<Option<ReleaseHeader>> {
    let path = dir.join(RELEASE_HEADER_FILE);
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path).with_context(|| path.display().to_string())?;
    parse_release_header(&raw, &path).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseHeaderMatter {
    #[serde(default)]
    headline: Option<String>,
}

/// Parse an editorial release header from raw Markdown with optional YAML
/// frontmatter carrying `headline:`.
///
/// # Errors
///
/// Returns an error when frontmatter is present and invalid or `headline` is
/// blank.
pub fn parse_release_header(raw: &str, path: &Path) -> Result<ReleaseHeader> {
    let input = Input::new(path.display().to_string(), raw);
    let (headline, body) = match input.frontmatter() {
        Some((matter, rest)) => {
            let parsed: ReleaseHeaderMatter = if matter.text().trim().is_empty() {
                ReleaseHeaderMatter { headline: None }
            } else {
                matter.parse()?
            };
            if let Some(headline) = &parsed.headline {
                ensure!(
                    !headline.trim().is_empty(),
                    "{}: headline must not be empty",
                    path.display()
                );
            }
            (parsed.headline.map(|text| text.trim().to_owned()), rest)
        }
        None => (None, raw),
    };
    Ok(ReleaseHeader {
        headline,
        summary: body.trim().to_owned(),
    })
}

/// One Changesets-format file under `.changeset/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fragment {
    /// The fragment file.
    pub path: PathBuf,
    /// Packages the frontmatter bumps.
    pub packages: Vec<PackageBump>,
    /// The body, trimmed. It becomes the changelog entry.
    pub summary: String,
    /// The heading this entry goes under.
    ///
    /// `None` marks a fragment that names no group. It lands under
    /// [`Group::Changed`] when another entry in the same section names one.
    /// A section where none does stays a flat list.
    pub group: Option<Group>,
    /// Optional structured metadata from the reserved `_:` block.
    pub meta: FragmentMeta,
}

impl Fragment {
    /// The largest bump among the packages.
    #[must_use]
    pub fn max_bump(&self) -> Bump {
        self.packages
            .iter()
            .map(|package| package.bump)
            .max()
            .unwrap_or(Bump::None)
    }

    /// The file stem of this fragment without `.md` or any recovered `@<sha>`
    /// suffix, used to match `_.supersedes` references.
    #[must_use]
    pub fn stem(&self) -> Option<&str> {
        let name = self.path.file_name()?.to_str()?;
        let without_sha = name.split('@').next().unwrap_or(name);
        without_sha.strip_suffix(".md").or(Some(without_sha))
    }
}

enum FrontmatterEntry {
    Text(String),
    Meta(FragmentMeta),
}

impl<'de> Deserialize<'de> for FrontmatterEntry {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct EntryVisitor;

        impl<'de> Visitor<'de> for EntryVisitor {
            type Value = FrontmatterEntry;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a bump string or `_:` metadata mapping")
            }

            fn visit_str<E>(self, value: &str) -> std::result::Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(FrontmatterEntry::Text(value.to_owned()))
            }

            fn visit_string<E>(self, value: String) -> std::result::Result<Self::Value, E>
            where
                E: de::Error,
            {
                Ok(FrontmatterEntry::Text(value))
            }

            fn visit_map<M>(self, map: M) -> std::result::Result<Self::Value, M::Error>
            where
                M: MapAccess<'de>,
            {
                let meta = FragmentMeta::deserialize(de::value::MapAccessDeserializer::new(map))?;
                Ok(FrontmatterEntry::Meta(meta))
            }
        }

        deserializer.deserialize_any(EntryVisitor)
    }
}

/// Parse a fragment from its raw text. `path` names it in errors.
///
/// # Errors
///
/// Returns an error when:
///
/// - the text does not start with front matter;
/// - the front matter is not a valid mapping of package bumps and optional `_:`
///   metadata;
/// - `verctl:group` or `_.kind` is unknown, or both are set together;
/// - `_.supersedes` references itself or any metadata field is empty;
/// - it names no package;
/// - a bump is not `major`, `minor`, `patch`, `patch!`, `<bump>-<tag>`,
///   `graduate`, or `none`.
pub fn parse_str(raw: &str, path: impl Into<PathBuf>) -> Result<Fragment> {
    let path = path.into();
    let input = Input::new(path.display().to_string(), raw);
    let Some((matter, body)) = input.frontmatter() else {
        bail!("{} changeset must start with ---", path.display());
    };
    let mut mapping: BTreeMap<String, FrontmatterEntry> =
        if matter.text().trim().is_empty() { BTreeMap::new() } else { matter.parse()? };
    let legacy_group = match mapping.remove(Group::KEY) {
        Some(FrontmatterEntry::Text(raw_group)) => {
            Some(Group::parse(&raw_group).with_context(|| path.display().to_string())?)
        }
        Some(FrontmatterEntry::Meta(_)) => {
            bail!("{}: {} must be a string", path.display(), Group::KEY);
        }
        None => None,
    };
    let meta = match mapping.remove(FragmentMeta::KEY) {
        Some(FrontmatterEntry::Meta(parsed)) => parsed,
        Some(FrontmatterEntry::Text(_)) => {
            bail!("{}: `_` metadata must be a YAML mapping", path.display());
        }
        None => FragmentMeta::default(),
    };
    ensure!(
        !(legacy_group.is_some() && meta.kind.is_some()),
        "{}: set either {} or `_.kind`, not both",
        path.display(),
        Group::KEY
    );
    let own_stem = path
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.split('@').next().unwrap_or(name))
        .and_then(|name| name.strip_suffix(".md"));
    meta.validate(own_stem)
        .with_context(|| path.display().to_string())?;
    let group = legacy_group.or(meta.kind);
    ensure!(
        !mapping.is_empty(),
        "{} front matter has no packages",
        path.display()
    );
    let mut packages = Vec::new();
    for (name, value) in mapping {
        let FrontmatterEntry::Text(bump_raw) = value else {
            bail!("{}: package {name:?} bump must be a string", path.display());
        };
        packages
            .push(PackageBump::parse(name, &bump_raw).with_context(|| path.display().to_string())?);
    }
    Ok(Fragment {
        path,
        packages,
        summary: body.trim().to_owned(),
        group,
        meta,
    })
}

/// Load every fragment in `dir`, sorted by path. A missing directory yields
/// none.
///
/// # Errors
///
/// Returns an error when `dir` cannot be read, or when a fragment file in it
/// cannot be read or fails [`parse_str`].
pub fn load_dir(dir: &Path) -> Result<Vec<Fragment>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut paths: Vec<PathBuf> = fs::read_dir(dir)
        .with_context(|| dir.display().to_string())?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_fragment_path(path))
        .collect();
    paths.sort();
    let mut fragments = Vec::new();
    for path in paths {
        let raw = fs::read_to_string(&path).with_context(|| path.display().to_string())?;
        fragments.push(parse_str(&raw, path)?);
    }
    Ok(fragments)
}

/// Non-fragment Markdown guide and header files ignored inside `.changeset/`.
const IGNORED_FILES: [&str; 6] = [
    "README.md",
    "config.md",
    RELEASE_HEADER_FILE,
    "AGENTS.md",
    "CLAUDE.md",
    "GEMINI.md",
];

/// Whether `path` names a Changesets fragment Markdown file (a `.md` file
/// other than repository guides, `config.md`, or `RELEASE_HEADER.md`).
#[must_use]
pub fn is_fragment_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    path.extension().is_some_and(|ext| ext == "md")
        && !IGNORED_FILES
            .iter()
            .any(|ignored| name.eq_ignore_ascii_case(ignored))
}
