use std::io::Cursor;

use indoc::indoc;
use rstest::rstest;

use super::{Choice, ConfirmDefault, Key, KeyReader, PromptError, Rail, RedrawMode, StyleMode};

#[rstest]
#[case::arrow_up(b"\x1b[A", Key::Up)]
#[case::arrow_down(b"\x1b[B", Key::Down)]
#[case::arrow_right(b"\x1b[C", Key::Right)]
#[case::arrow_left(b"\x1b[D", Key::Left)]
#[case::ss3_up(b"\x1bOA", Key::Up)]
#[case::enter_cr(b"\r", Key::Enter)]
#[case::enter_lf(b"\n", Key::Enter)]
#[case::space(b" ", Key::Space)]
#[case::backspace(b"\x7f", Key::Backspace)]
#[case::cancel_ctrl_c(b"\x03", Key::Cancel)]
#[case::bare_escape(b"\x1b", Key::Escape)]
#[case::csi_home_unknown(b"\x1b[H", Key::Unknown)]
#[case::csi_end_unknown(b"\x1b[F", Key::Unknown)]
#[case::csi_delete_unknown(b"\x1b[3~", Key::Unknown)]
#[case::csi_modified_arrow_unknown(b"\x1b[1;2A", Key::Unknown)]
#[case::ctrl_l_unknown(b"\x0c", Key::Unknown)]
#[case::invalid_utf8_unknown(b"\xff", Key::Unknown)]
#[case::utf8_char("é".as_bytes(), Key::Char('é'))]
#[case::eof(b"", Key::Eof)]
fn key_reader_decodes_sequences(#[case] raw: &[u8], #[case] expected: Key) {
    let mut reader = KeyReader::new(Cursor::new(raw));
    let key = reader.next_key().expect("decode key");
    assert_eq!(key, expected);
}

#[test]
fn confirm_toggles_and_submits_without_ansi_in_plain_mode() {
    let mut output = Vec::new();
    let mut rail = Rail::scripted(
        Cursor::new(b"\x1b[C\r"),
        &mut output,
        StyleMode::Plain,
        RedrawMode::Linear,
    );
    let accepted = rail
        .confirm("Use recommended defaults?", ConfirmDefault::Yes)
        .expect("confirm");
    assert!(!accepted);
    let rendered = String::from_utf8(output).expect("utf8 output");
    assert!(!rendered.contains('\x1b'));
    assert_eq!(
        rendered,
        indoc! {"
            ◆  Use recommended defaults?
            │  ● Yes / ○ No
            └
            ◆  Use recommended defaults?
            │  ○ Yes / ● No
            └
            ✔  Use recommended defaults?
            │  No
            │
        "}
    );
}

#[test]
fn select_moves_cursor_and_wraps() {
    let choices = vec![
        Choice::new("toml", ".config/ver.toml").hint("recommended"),
        Choice::new("yaml", ".config/ver.yaml"),
        Choice::new("jsonc", ".config/ver.jsonc"),
    ];
    let mut output = Vec::new();
    let mut rail = Rail::scripted(
        Cursor::new(b"\x1b[A\r"),
        &mut output,
        StyleMode::Plain,
        RedrawMode::Linear,
    );
    let selected = rail.select("Config format", &choices, 0).expect("select");
    assert_eq!(selected, "jsonc");
}

#[test]
fn multiselect_toggles_individual_and_all_items() {
    let choices = vec![
        Choice::new("a", "first").checked(),
        Choice::new("b", "second"),
        Choice::new("c", "third"),
    ];
    let mut output = Vec::new();
    // Move down to `b`, toggle it on, then confirm.
    let mut rail = Rail::scripted(
        Cursor::new(b"\x1b[B \r"),
        &mut output,
        StyleMode::Plain,
        RedrawMode::Linear,
    );
    let selected = rail.multiselect("Targets", &choices).expect("multiselect");
    assert_eq!(selected, vec!["a", "b"]);
}

#[test]
fn input_edits_with_backspace_and_cancels_on_ctrl_c() {
    let mut output = Vec::new();
    let mut rail = Rail::scripted(
        Cursor::new(b"rcx\x7f\r"),
        &mut output,
        StyleMode::Plain,
        RedrawMode::Linear,
    );
    let value = rail
        .input("Prerelease tag", "rc", "")
        .expect("input submit");
    assert_eq!(value, "rc");

    let mut cancel_out = Vec::new();
    let mut cancel_rail = Rail::scripted(
        Cursor::new(b"\x03"),
        &mut cancel_out,
        StyleMode::Plain,
        RedrawMode::Linear,
    );
    let err = cancel_rail
        .input("Prerelease tag", "rc", "")
        .expect_err("ctrl-c cancels");
    assert!(matches!(err, PromptError::Cancelled));
}

#[test]
fn unknown_escape_and_control_keys_do_not_cancel_widgets() {
    let mut output = Vec::new();
    let mut rail = Rail::scripted(
        Cursor::new(b"\x1b[H\x1b[3~\x0crc\r"),
        &mut output,
        StyleMode::Plain,
        RedrawMode::Linear,
    );
    let value = rail
        .input("Prerelease tag", "rc", "")
        .expect("unknown keys ignored");
    assert_eq!(value, "rc");

    let mut confirm_out = Vec::new();
    let mut confirm_rail = Rail::scripted(
        Cursor::new(b"\x1b[F\x1b[5~\x0c\r"),
        &mut confirm_out,
        StyleMode::Plain,
        RedrawMode::Linear,
    );
    let accepted = confirm_rail
        .confirm("Use recommended defaults?", ConfirmDefault::Yes)
        .expect("unknown keys do not cancel confirm");
    assert!(accepted);
}
