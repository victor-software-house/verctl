use std::error::Error;
use std::io::{self, Cursor, ErrorKind};

use ctl_core::color::ColorMode;
use indoc::indoc;
use rstest::rstest;

use super::{
    Choice, ConfirmDefault, Key, KeyReader, PromptError, Rail, RedrawMode, StreamTarget, StyleMode,
};

#[rstest]
#[case::arrow_up(b"\x1b[A", Key::Up)]
#[case::arrow_down(b"\x1b[B", Key::Down)]
#[case::arrow_right(b"\x1b[C", Key::Right)]
#[case::arrow_left(b"\x1b[D", Key::Left)]
#[case::ss3_up(b"\x1bOA", Key::Up)]
#[case::ss3_down(b"\x1bOB", Key::Down)]
#[case::ss3_right(b"\x1bOC", Key::Right)]
#[case::ss3_left(b"\x1bOD", Key::Left)]
#[case::enter_cr(b"\r", Key::Enter)]
#[case::enter_lf(b"\n", Key::Enter)]
#[case::space(b" ", Key::Space)]
#[case::tab(b"\t", Key::Tab)]
#[case::backspace_del(b"\x7f", Key::Backspace)]
#[case::backspace_bs(b"\x08", Key::Backspace)]
#[case::cancel_ctrl_c(b"\x03", Key::Cancel)]
#[case::cancel_ctrl_d(b"\x04", Key::Cancel)]
#[case::bare_escape(b"\x1b", Key::Escape)]
#[case::alt_key_unknown(b"\x1bx", Key::Unknown)]
#[case::truncated_csi_unknown(b"\x1b[", Key::Unknown)]
#[case::csi_home_unknown(b"\x1b[H", Key::Unknown)]
#[case::csi_end_unknown(b"\x1b[F", Key::Unknown)]
#[case::csi_delete_unknown(b"\x1b[3~", Key::Unknown)]
#[case::csi_modified_arrow_unknown(b"\x1b[1;2A", Key::Unknown)]
#[case::csi_sgr_mouse_unknown(b"\x1b[<0;10;5M", Key::Unknown)]
#[case::ctrl_l_unknown(b"\x0c", Key::Unknown)]
#[case::invalid_utf8_unknown(b"\xff", Key::Unknown)]
#[case::truncated_utf8_eof(&[0xc3], Key::Eof)]
#[case::utf8_two_byte("é".as_bytes(), Key::Char('é'))]
#[case::utf8_three_byte("✔".as_bytes(), Key::Char('✔'))]
#[case::utf8_four_byte("𝕏".as_bytes(), Key::Char('𝕏'))]
#[case::eof(b"", Key::Eof)]
fn key_reader_decodes_sequences(#[case] raw: &[u8], #[case] expected: Key) {
    let mut reader = KeyReader::new(Cursor::new(raw));
    let key = reader.next_key().expect("decode key");
    assert_eq!(key, expected);
}

#[test]
fn sgr_mouse_sequence_drains_without_leaking_printable_bytes() {
    let mut reader = KeyReader::new(Cursor::new(b"\x1b[<0;123;45Ma"));
    assert_eq!(reader.next_key().expect("mouse"), Key::Unknown);
    assert_eq!(reader.next_key().expect("char"), Key::Char('a'));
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
        Cursor::new(b"rc x\x7f\r"),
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

#[test]
fn styled_ansi_rail_exercises_all_widgets_empty_and_cancel_paths() {
    let mut output = Vec::new();
    let mut rail = Rail::scripted(
        Cursor::new(b"y\x03jj\r\x03kj a\r\x1b"),
        &mut output,
        StyleMode::Styled,
        RedrawMode::Ansi,
    );
    rail.intro("ver init").expect("intro");
    rail.note("Detected", &["Cargo.toml".to_owned()])
        .expect("note");
    assert!(
        rail.confirm("Proceed?", ConfirmDefault::No)
            .expect("confirm y")
    );
    assert!(matches!(
        rail.confirm("Cancel me?", ConfirmDefault::Yes),
        Err(PromptError::Cancelled)
    ));

    let empty: Vec<Choice<&str>> = Vec::new();
    assert!(matches!(
        rail.select("Empty", &empty, 0),
        Err(PromptError::Cancelled)
    ));
    assert!(
        rail.multiselect("Empty", &empty)
            .expect("empty multi")
            .is_empty()
    );

    let choices = vec![
        Choice::new("a", "alpha").hint("first"),
        Choice::new("b", "beta"),
    ];
    assert_eq!(rail.select("Pick", &choices, 0).expect("select"), "a");
    assert!(matches!(
        rail.select("Cancel select", &choices, 0),
        Err(PromptError::Cancelled)
    ));

    let toggled = rail.multiselect("Toggle all", &choices).expect("multi");
    assert_eq!(toggled, vec!["a", "b"]);
    assert!(matches!(
        rail.multiselect("Cancel multi", &choices),
        Err(PromptError::Cancelled)
    ));

    rail.outro("Done").expect("outro");
    rail.outro_cancel("Aborted").expect("outro cancel");
    let rendered = String::from_utf8(output).expect("utf8 styled");
    assert_eq!(
        rendered.lines().next(),
        Some("\x1b[2m┌\x1b[0m  \x1b[1mver init\x1b[0m")
    );
    assert_eq!(
        rendered.lines().last(),
        Some("\x1b[2m└\x1b[0m  \x1b[33mAborted\x1b[0m")
    );
}

#[test]
fn prompt_error_formatting_and_style_resolution_work() {
    assert_eq!(PromptError::Cancelled.to_string(), "init canceled");
    assert!(PromptError::Cancelled.source().is_none());

    let io_err = PromptError::from(io::Error::new(ErrorKind::BrokenPipe, "closed"));
    assert!(io_err.to_string().contains("closed"));
    assert!(io_err.source().is_some());

    assert_eq!(
        StyleMode::resolve(ColorMode::Always, StreamTarget::Pipe),
        StyleMode::Styled
    );
    assert_eq!(
        StyleMode::resolve(ColorMode::Never, StreamTarget::Terminal),
        StyleMode::Plain
    );
    let _ = StyleMode::resolve(ColorMode::Auto, StreamTarget::Terminal);
    let _ = StyleMode::resolve(ColorMode::Auto, StreamTarget::Pipe);
}
