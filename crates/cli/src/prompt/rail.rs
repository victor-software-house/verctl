use std::io::{Read, Write};

use super::keys::{Key, KeyReader};
use super::{Choice, PromptError, PromptResult, StyleMode};

/// Default answer highlighted on a [`Rail::confirm`] prompt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ConfirmDefault {
    /// Highlight `Yes` initially.
    Yes,
    /// Highlight `No` initially.
    No,
}

/// Whether widget redraws overwrite previous lines via ANSI cursor movement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RedrawMode {
    /// Erase the active widget frame before redrawing or collapsing (real TTY).
    Ansi,
    /// Append frames sequentially without cursor movement (plain test output).
    #[cfg(test)]
    Linear,
}

/// Vertical-rail interactive prompt session over generic streams.
#[derive(Debug)]
pub(crate) struct Rail<R, W> {
    keys: KeyReader<R>,
    out: W,
    style: StyleMode,
    redraw: RedrawMode,
}

impl<R: Read, W: Write> Rail<R, W> {
    /// Construct a rail for a real terminal (`stdin` + `stderr`).
    pub(crate) const fn interactive(input: R, out: W, style: StyleMode) -> Self {
        Self {
            keys: KeyReader::for_stdin(input),
            out,
            style,
            redraw: RedrawMode::Ansi,
        }
    }

    /// Construct a deterministic rail for unit tests.
    #[cfg(test)]
    pub(crate) const fn scripted(input: R, out: W, style: StyleMode, redraw: RedrawMode) -> Self {
        Self {
            keys: KeyReader::new(input),
            out,
            style,
            redraw,
        }
    }

    /// Print the top rail banner (`┌  <title>`).
    pub(crate) fn intro(&mut self, title: &str) -> PromptResult<()> {
        let bar = self.dim("┌");
        let heading = self.bold(title);
        writeln!(self.out, "{bar}  {heading}")?;
        writeln!(self.out, "{}", self.dim("│"))?;
        self.out.flush()?;
        Ok(())
    }

    /// Print a read-only summary block along the rail (`├  <title>`).
    pub(crate) fn note(&mut self, title: &str, lines: &[String]) -> PromptResult<()> {
        let elbow = self.dim("├");
        let heading = self.bold(title);
        writeln!(self.out, "{elbow}  {heading}")?;
        let rail = self.dim("│");
        for line in lines {
            writeln!(self.out, "{rail}  {line}")?;
        }
        writeln!(self.out, "{rail}")?;
        self.out.flush()?;
        Ok(())
    }

    /// Print the closing banner (`└  <message>`).
    pub(crate) fn outro(&mut self, message: &str) -> PromptResult<()> {
        let foot = self.dim("└");
        let text = self.green(message);
        writeln!(self.out, "{foot}  {text}")?;
        self.out.flush()?;
        Ok(())
    }

    /// Print a cancellation closing banner (`└  <message>`).
    pub(crate) fn outro_cancel(&mut self, message: &str) -> PromptResult<()> {
        let foot = self.dim("└");
        let text = self.yellow(message);
        writeln!(self.out, "{foot}  {text}")?;
        self.out.flush()?;
        Ok(())
    }

    /// Ask a Yes / No confirmation prompt.
    pub(crate) fn confirm(&mut self, title: &str, default: ConfirmDefault) -> PromptResult<bool> {
        let mut answer = matches!(default, ConfirmDefault::Yes);
        let mut drawn = 0_usize;
        self.hide_cursor()?;
        loop {
            let yes = if answer {
                format!("{} {}", self.green("●"), self.bold("Yes"))
            } else {
                format!("{} {}", self.dim("○"), self.dim("Yes"))
            };
            let no = if answer {
                format!("{} {}", self.dim("○"), self.dim("No"))
            } else {
                format!("{} {}", self.green("●"), self.bold("No"))
            };
            let lines = vec![
                format!("{}  {}", self.cyan("◆"), self.bold(title)),
                format!("{}  {yes} / {no}", self.cyan("│")),
                self.dim("└"),
            ];
            drawn = self.redraw_frame(drawn, &lines)?;
            match self.keys.next_key()? {
                Key::Left | Key::Right | Key::Up | Key::Down | Key::Tab | Key::Space => {
                    answer = !answer;
                }
                Key::Char('y' | 'Y') => {
                    answer = true;
                    break;
                }
                Key::Char('n' | 'N') => {
                    answer = false;
                    break;
                }
                Key::Enter => break,
                Key::Cancel | Key::Escape | Key::Eof => {
                    self.collapse_cancelled(drawn, title)?;
                    self.show_cursor()?;
                    return Err(PromptError::Cancelled);
                }
                Key::Backspace | Key::Char(_) | Key::Unknown => {}
            }
        }
        let summary = if answer { "Yes" } else { "No" };
        self.collapse_answered(drawn, title, summary)?;
        self.show_cursor()?;
        Ok(answer)
    }

    /// Ask the operator to pick one item from `choices`.
    pub(crate) fn select<T: Clone>(
        &mut self,
        title: &str,
        choices: &[Choice<T>],
        initial: usize,
    ) -> PromptResult<T> {
        if choices.is_empty() {
            return Err(PromptError::Cancelled);
        }
        let mut cursor = initial.min(choices.len() - 1);
        let mut drawn = 0_usize;
        self.hide_cursor()?;
        loop {
            let mut lines = Vec::with_capacity(choices.len() + 2);
            lines.push(format!("{}  {}", self.cyan("◆"), self.bold(title)));
            for (index, choice) in choices.iter().enumerate() {
                let marker = if index == cursor { self.green("●") } else { self.dim("○") };
                let label =
                    if index == cursor { self.bold(&choice.label) } else { choice.label.clone() };
                let hint = choice
                    .hint
                    .as_deref()
                    .map(|text| format!("  {}", self.dim(text)))
                    .unwrap_or_default();
                lines.push(format!("{}  {marker} {label}{hint}", self.cyan("│")));
            }
            lines.push(self.dim("└"));
            drawn = self.redraw_frame(drawn, &lines)?;
            match self.keys.next_key()? {
                Key::Up | Key::Char('k') => {
                    cursor = if cursor == 0 { choices.len() - 1 } else { cursor - 1 };
                }
                Key::Down | Key::Char('j') => {
                    cursor = (cursor + 1) % choices.len();
                }
                Key::Enter => break,
                Key::Cancel | Key::Escape | Key::Eof => {
                    self.collapse_cancelled(drawn, title)?;
                    self.show_cursor()?;
                    return Err(PromptError::Cancelled);
                }
                Key::Left
                | Key::Right
                | Key::Space
                | Key::Tab
                | Key::Backspace
                | Key::Char(_)
                | Key::Unknown => {}
            }
        }
        let chosen = &choices[cursor];
        self.collapse_answered(drawn, title, &chosen.label)?;
        self.show_cursor()?;
        Ok(chosen.selection.clone())
    }

    /// Ask the operator to pick zero or more items from `choices`.
    pub(crate) fn multiselect<T: Clone>(
        &mut self,
        title: &str,
        choices: &[Choice<T>],
    ) -> PromptResult<Vec<T>> {
        if choices.is_empty() {
            return Ok(Vec::new());
        }
        let mut checked: Vec<bool> = choices.iter().map(|choice| choice.selected).collect();
        let mut cursor = 0_usize;
        let mut drawn = 0_usize;
        self.hide_cursor()?;
        loop {
            let mut lines = Vec::with_capacity(choices.len() + 3);
            lines.push(format!("{}  {}", self.cyan("◆"), self.bold(title)));
            for (index, choice) in choices.iter().enumerate() {
                let box_glyph = if checked[index] { self.green("◼") } else { self.dim("◻") };
                let label =
                    if index == cursor { self.bold(&choice.label) } else { choice.label.clone() };
                let hint = choice
                    .hint
                    .as_deref()
                    .map(|text| format!("  {}", self.dim(text)))
                    .unwrap_or_default();
                let pointer = if index == cursor { ">" } else { " " };
                lines.push(format!(
                    "{} {pointer}{box_glyph} {label}{hint}",
                    self.cyan("│")
                ));
            }
            lines.push(format!(
                "{}  {}",
                self.dim("│"),
                self.dim("space toggle · a all · enter confirm")
            ));
            lines.push(self.dim("└"));
            drawn = self.redraw_frame(drawn, &lines)?;
            match self.keys.next_key()? {
                Key::Up | Key::Char('k') => {
                    cursor = if cursor == 0 { choices.len() - 1 } else { cursor - 1 };
                }
                Key::Down | Key::Char('j') => {
                    cursor = (cursor + 1) % choices.len();
                }
                Key::Space => {
                    checked[cursor] = !checked[cursor];
                }
                Key::Char('a' | 'A') => {
                    let target = !checked.iter().all(|is_on| *is_on);
                    for flag in &mut checked {
                        *flag = target;
                    }
                }
                Key::Enter => break,
                Key::Cancel | Key::Escape | Key::Eof => {
                    self.collapse_cancelled(drawn, title)?;
                    self.show_cursor()?;
                    return Err(PromptError::Cancelled);
                }
                Key::Left
                | Key::Right
                | Key::Tab
                | Key::Backspace
                | Key::Char(_)
                | Key::Unknown => {}
            }
        }
        let selected_labels: Vec<&str> = choices
            .iter()
            .zip(&checked)
            .filter_map(|(choice, is_on)| is_on.then_some(choice.label.as_str()))
            .collect();
        let summary = if selected_labels.is_empty() {
            "none".to_owned()
        } else {
            selected_labels.join(", ")
        };
        self.collapse_answered(drawn, title, &summary)?;
        self.show_cursor()?;
        Ok(choices
            .iter()
            .zip(checked)
            .filter_map(|(choice, is_on)| is_on.then(|| choice.selection.clone()))
            .collect())
    }

    /// Ask for a single line of text input.
    pub(crate) fn input(
        &mut self,
        title: &str,
        placeholder: &str,
        initial: &str,
    ) -> PromptResult<String> {
        let mut buffer = initial.to_owned();
        let mut drawn = 0_usize;
        loop {
            let display = if buffer.is_empty() { self.dim(placeholder) } else { buffer.clone() };
            let lines = vec![
                format!("{}  {}", self.cyan("◆"), self.bold(title)),
                format!("{}  {display}", self.cyan("│")),
                self.dim("└"),
            ];
            drawn = self.redraw_frame(drawn, &lines)?;
            match self.keys.next_key()? {
                Key::Enter => break,
                Key::Backspace => {
                    let _ = buffer.pop();
                }
                Key::Space => buffer.push(' '),
                Key::Char(ch) => buffer.push(ch),
                Key::Cancel | Key::Escape | Key::Eof => {
                    self.collapse_cancelled(drawn, title)?;
                    return Err(PromptError::Cancelled);
                }
                Key::Up | Key::Down | Key::Left | Key::Right | Key::Tab | Key::Unknown => {}
            }
        }
        let trimmed = buffer.trim().to_owned();
        let summary = if trimmed.is_empty() { "(none)" } else { &trimmed };
        self.collapse_answered(drawn, title, summary)?;
        Ok(trimmed)
    }

    fn redraw_frame(&mut self, previous_lines: usize, lines: &[String]) -> PromptResult<usize> {
        self.clear_previous(previous_lines)?;
        for line in lines {
            writeln!(self.out, "{line}")?;
        }
        self.out.flush()?;
        Ok(lines.len())
    }

    fn collapse_answered(
        &mut self,
        previous_lines: usize,
        title: &str,
        summary: &str,
    ) -> PromptResult<()> {
        self.clear_previous(previous_lines)?;
        writeln!(self.out, "{}  {title}", self.green("✔"))?;
        writeln!(self.out, "{}  {}", self.dim("│"), self.dim(summary))?;
        writeln!(self.out, "{}", self.dim("│"))?;
        self.out.flush()?;
        Ok(())
    }

    fn collapse_cancelled(&mut self, previous_lines: usize, title: &str) -> PromptResult<()> {
        self.clear_previous(previous_lines)?;
        writeln!(self.out, "{}  {title}", self.yellow("▲"))?;
        writeln!(self.out, "{}", self.dim("│"))?;
        self.out.flush()?;
        Ok(())
    }

    fn clear_previous(&mut self, previous_lines: usize) -> PromptResult<()> {
        if self.redraw == RedrawMode::Ansi && previous_lines > 0 {
            write!(self.out, "\x1b[{previous_lines}A\r\x1b[J")?;
        }
        Ok(())
    }

    fn hide_cursor(&mut self) -> PromptResult<()> {
        if self.redraw == RedrawMode::Ansi {
            write!(self.out, "\x1b[?25l")?;
            self.out.flush()?;
        }
        Ok(())
    }

    fn show_cursor(&mut self) -> PromptResult<()> {
        if self.redraw == RedrawMode::Ansi {
            write!(self.out, "\x1b[?25h")?;
            self.out.flush()?;
        }
        Ok(())
    }

    fn bold(&self, text: &str) -> String {
        self.paint("1", text)
    }

    fn dim(&self, text: &str) -> String {
        self.paint("2", text)
    }

    fn cyan(&self, text: &str) -> String {
        self.paint("36", text)
    }

    fn green(&self, text: &str) -> String {
        self.paint("32", text)
    }

    fn yellow(&self, text: &str) -> String {
        self.paint("33", text)
    }

    fn paint(&self, sgr: &str, text: &str) -> String {
        match self.style {
            StyleMode::Styled => format!("\x1b[{sgr}m{text}\x1b[0m"),
            StyleMode::Plain => text.to_owned(),
        }
    }
}
