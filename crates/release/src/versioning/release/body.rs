//! Version PR body formatting and safe Markdown truncation at GitHub's
//! 65,536-character pull request body limit.

/// The most characters GitHub accepts in a pull request body.
///
/// A longer body fails with "body is too long (maximum is 65536 characters)"
/// when the pull request is created or updated, as in the REST API's
/// `POST /repos/{owner}/{repo}/pulls`.
pub const PR_BODY_LIMIT: usize = 65_536;

/// The line a cut body ends with, so a reader knows where the rest is.
///
/// A Version PR's changelog is one section per package, and each package
/// keeps its own changelog file, so the line names no single file.
const CUT_NOTE: &str = "The rest of the changelog is in the changelog files in this pull \
                        request's diff.";

/// Two newlines (`\n\n`) separating the kept changelog from [`CUT_NOTE`].
const CUT_SEPARATOR_LEN: usize = 2;

/// Hidden HTML marker prefix recording graduated package names on a
/// fragment-free graduation Version PR so unrelated default-branch pushes do
/// not close it prematurely.
const GRADUATE_MARKER_PREFIX: &str = "<!-- verctl:graduate:";

/// Hidden HTML marker suffix closing [`GRADUATE_MARKER_PREFIX`].
const GRADUATE_MARKER_SUFFIX: &str = " -->";

/// The PR body: the changelog, trimmed, or a stock line when it is empty.
///
/// A changelog longer than [`PR_BODY_LIMIT`] is cut at a line boundary and
/// ends with a line that points at the changelog files in the diff. The cut
/// keeps every whole line that fits, never cuts inside a fenced code block,
/// and drops a heading that would end the body with nothing under it.
#[must_use]
pub fn pr_body(changelog: &str) -> String {
    pr_body_with_graduated(changelog, &[])
}

/// Like [`pr_body`], appending a hidden graduation marker when `graduated` is
/// non-empty so `close_stale_pr_for` keeps an open graduation Version PR alive
/// across unrelated default-branch pushes.
#[must_use]
pub fn pr_body_with_graduated(changelog: &str, graduated: &[String]) -> String {
    let marker = graduate_marker(graduated);
    let body = changelog.trim();
    let nl = '\n';
    if body.is_empty() {
        let stock = "Prepared by verctl.";
        return match marker {
            Some(tag) => format!("{stock}{nl}{nl}{tag}"),
            None => stock.to_owned(),
        };
    }
    let suffix_len = marker
        .as_ref()
        .map_or(0, |tag| CUT_SEPARATOR_LEN + tag.len());
    let limit = PR_BODY_LIMIT.saturating_sub(suffix_len);
    let base = if body.chars().count() <= limit {
        body.to_owned()
    } else {
        let cut_budget = limit.saturating_sub(CUT_SEPARATOR_LEN + CUT_NOTE.len());
        let budget_end = body
            .char_indices()
            .nth(cut_budget)
            .map_or(body.len(), |(index, _)| index);
        let kept = body[..cut_point(body, budget_end)].trim_end();
        if kept.is_empty() {
            CUT_NOTE.to_owned()
        } else {
            format!("{kept}{nl}{nl}{CUT_NOTE}")
        }
    };
    match marker {
        Some(tag) => format!("{base}{nl}{nl}{tag}"),
        None => base,
    }
}

/// Extract package names listed in a `<!-- verctl:graduate:... -->` marker
/// from a pull request body.
#[must_use]
pub fn graduated_packages_in_body(body: &str) -> Vec<String> {
    let Some(start) = body.rfind(GRADUATE_MARKER_PREFIX) else {
        return Vec::new();
    };
    let rest = &body[start + GRADUATE_MARKER_PREFIX.len()..];
    let Some(end) = rest.find(GRADUATE_MARKER_SUFFIX) else {
        return Vec::new();
    };
    rest[..end]
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

fn graduate_marker(graduated: &[String]) -> Option<String> {
    let mut names: Vec<&str> = graduated
        .iter()
        .map(String::as_str)
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() {
        return None;
    }
    names.sort_unstable();
    names.dedup();
    Some(format!(
        "{GRADUATE_MARKER_PREFIX}{}{GRADUATE_MARKER_SUFFIX}",
        names.join(",")
    ))
}

/// The byte offset at which to cut `body` so that what stays is whole lines
/// ending at or before `budget_end`, or `0` when no line boundary is safe.
///
/// The cut is the start of the last line that begins within the budget with no
/// fenced code block open. A heading left as the last line then goes too, so
/// the body never ends on a heading with nothing under it.
fn cut_point(body: &str, budget_end: usize) -> usize {
    let mut fence = None;
    let mut cut = 0;
    let mut start = 0;
    for line in body.split_inclusive('\n') {
        if start > budget_end {
            break;
        }
        if start > 0 && fence.is_none() {
            cut = start;
        }
        fence = fence_after(fence, line);
        start += line.len();
    }
    while let Some(last) = body[..cut].trim_end().lines().next_back() {
        if !is_heading(last) {
            break;
        }
        cut = body[..cut].trim_end().len() - last.len();
    }
    cut
}

/// Whether `line` is an ATX heading: one to six `#`, then a space or the end
/// of the line, indented by at most three spaces.
fn is_heading(line: &str) -> bool {
    let line = line.trim_end();
    let text = line.trim_start_matches(' ');
    if line.len() - text.len() > 3 {
        return false;
    }
    let hashes = text.chars().take_while(|&c| c == '#').count();
    (1..=6).contains(&hashes)
        && text[hashes..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
}

/// An open fenced code block: its fence character and the fence's length.
type Fence = (char, usize);

/// The fenced code block that is open after `line`, given the one open before
/// it.
///
/// A fence is a run of three or more backticks or tildes. A backtick fence's
/// opening line has no other backtick. A closing fence uses the same
/// character, is at least as long, and has nothing after it. Indentation is
/// ignored, so a fence nested in a list item counts.
fn fence_after(open: Option<Fence>, line: &str) -> Option<Fence> {
    let text = line.trim();
    let Some(marker) = text.chars().next().filter(|&c| c == '`' || c == '~') else {
        return open;
    };
    let run = text.chars().take_while(|&c| c == marker).count();
    let after = &text[run..];
    match open {
        None => (run >= 3 && !(marker == '`' && after.contains('`'))).then_some((marker, run)),
        Some((open_marker, open_run)) => {
            let closes = marker == open_marker && run >= open_run && after.is_empty();
            if closes { None } else { open }
        }
    }
}
