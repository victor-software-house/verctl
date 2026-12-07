use indoc::{formatdoc, indoc};
use verctl::release;

#[test]
fn pr_body_is_the_changelog() {
    assert_eq!(release::pr_body("").unwrap(), "Prepared by verctl.");
    let notes = indoc! {"
        ## demo 1.0.1

        - Patch.
    "};
    assert_eq!(release::pr_body(notes).unwrap(), notes.trim());
}

const CUT_NOTE_END: &str = "in this pull request's diff.";

fn sections(count: usize, entry: &str) -> String {
    (1..=count)
        .map(|n| {
            formatdoc! {"
                ## demo 1.0.{n}

                - {entry}
            "}
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn kept_before_note(body: &str) -> &str {
    let nl = '\n';
    let separator = format!("{nl}{nl}");
    let Some((kept, note)) = body.rsplit_once(&separator) else {
        panic!("a cut body ends with the note, got: {body}");
    };
    assert!(note.ends_with(CUT_NOTE_END), "{note}");
    kept
}

#[test]
fn pr_body_at_the_limit_is_unchanged() {
    let heading = "## demo 1.0.1 ";
    let pad = release::PR_BODY_LIMIT - heading.chars().count();
    let notes = format!("{heading}{}", "é".repeat(pad));
    assert_eq!(notes.chars().count(), release::PR_BODY_LIMIT);
    assert_eq!(release::pr_body(&notes).unwrap(), notes);
}

#[test]
fn pr_body_over_the_limit_keeps_the_bullets_that_fit() {
    let bullets = (1..=2_000)
        .map(|n| format!("- change {n}, written at some length"))
        .collect::<Vec<_>>()
        .join("\n");
    let notes = formatdoc! {"
        ## demo 1.0.1

        ### Patch Changes

        {bullets}
    "};
    assert!(notes.chars().count() > release::PR_BODY_LIMIT);
    let body = release::pr_body(&notes).unwrap();
    assert!(body.chars().count() <= release::PR_BODY_LIMIT);
    let kept = kept_before_note(&body);
    let expected_prefix = indoc! {"
        ## demo 1.0.1

        ### Patch Changes

        - change 1,"};
    assert!(kept.starts_with(expected_prefix), "{kept}");
    assert!(notes.starts_with(kept));
    assert!(
        notes[kept.len()..]
            .strip_prefix('\n')
            .is_some_and(|rest| rest.starts_with("- change "))
    );
    assert!(kept.chars().count() > release::PR_BODY_LIMIT - 200);
}

#[test]
fn pr_body_cut_drops_a_heading_left_at_the_end() {
    let notes = format!(
        "{}{}",
        indoc! {"
            - one

            ### Late heading

            - "},
        "a".repeat(release::PR_BODY_LIMIT)
    );
    let body = release::pr_body(&notes).unwrap();
    assert_eq!(kept_before_note(&body), "- one");
}

#[test]
fn pr_body_cut_keeps_whole_multibyte_characters() {
    let notes = sections(2_000, "日本語のメモ 🦀 é ü, written at some length");
    assert!(notes.chars().count() > release::PR_BODY_LIMIT);
    let body = release::pr_body(&notes).unwrap();
    assert!(body.chars().count() <= release::PR_BODY_LIMIT);
    let kept = kept_before_note(&body);
    assert!(notes.starts_with(kept));
    assert!(kept.ends_with("written at some length"));
}

#[test]
fn pr_body_cut_never_lands_inside_a_fenced_code_block() {
    let code = formatdoc! {"
        # not a heading
        let kept = false;
    "}
    .repeat(release::PR_BODY_LIMIT / 20);
    let notes = formatdoc! {"
        ## demo 1.0.2

        - Patch.

        ## demo 1.0.1

        ```
        {code}```
    "};
    let body = release::pr_body(&notes).unwrap();
    assert!(body.chars().count() <= release::PR_BODY_LIMIT);
    assert_eq!(
        kept_before_note(&body),
        indoc! {"
            ## demo 1.0.2

            - Patch."}
    );
}

#[test]
fn pr_body_with_no_safe_cut_is_only_the_note() {
    let notes = "a".repeat(release::PR_BODY_LIMIT + 1);
    let body = release::pr_body(&notes).unwrap();
    assert!(body.starts_with("The rest of the changelog"), "{body}");
    assert!(body.ends_with(CUT_NOTE_END), "{body}");
}
