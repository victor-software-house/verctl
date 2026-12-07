//! Zero-dependency interactive terminal prompt rail for `ver init`.
//!
//! Renders a calm vertical rail (`┌`, `│`, `◆`, `✔`, `└`) on `stderr` using
//! Unix `termios` raw mode (`libc`) and standard ANSI escape sequences, with
//! deterministic generic `Read`/`Write` drivers for unit tests.

use std::error::Error;
use std::io::{self, IsTerminal};
use std::{env, fmt};

use ctl_core::color::ColorMode;

mod keys;
mod rail;
mod raw;

#[cfg(test)]
pub(crate) use keys::{Key, KeyReader};
#[cfg(test)]
pub(crate) use rail::RedrawMode;
pub(crate) use rail::{ConfirmDefault, Rail};
pub(crate) use raw::{RawGuard, RawStdin};

/// Outcome of an interactive prompt step.
pub(crate) type PromptResult<T> = Result<T, PromptError>;

/// Errors produced while driving the interactive prompt rail.
#[derive(Debug)]
pub(crate) enum PromptError {
    /// The operator aborted the prompt (`Ctrl+C`, `Ctrl+D`, `Esc`, or EOF).
    Cancelled,
    /// An underlying terminal read or write failed.
    Io(io::Error),
}

impl fmt::Display for PromptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("init canceled"),
            Self::Io(error) => write!(f, "interactive prompt I/O failed: {error}"),
        }
    }
}

impl Error for PromptError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Cancelled => None,
            Self::Io(error) => Some(error),
        }
    }
}

impl From<io::Error> for PromptError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Whether the prompt stream is attached to a terminal or a pipe.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StreamTarget {
    /// Attached to an interactive terminal.
    Terminal,
    /// Redirected to a file or pipe.
    Pipe,
}

/// Whether the prompt rail emits ANSI SGR styling codes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum StyleMode {
    /// Emit ANSI SGR styling codes.
    Styled,
    /// Plain text without ANSI SGR color sequences.
    Plain,
}

impl StyleMode {
    /// Resolve `mode` against the environment and whether `stderr` is a TTY.
    #[must_use]
    pub(crate) fn for_stderr(mode: ColorMode) -> Self {
        let stream = if io::stderr().is_terminal() {
            StreamTarget::Terminal
        } else {
            StreamTarget::Pipe
        };
        Self::resolve(mode, stream)
    }

    /// Resolve `mode` for an explicit `stream` using the standard `NO_COLOR`,
    /// `CLICOLOR_FORCE`, `FORCE_COLOR`, `CLICOLOR`, and `TERM` rules.
    #[must_use]
    pub(crate) fn resolve(mode: ColorMode, stream: StreamTarget) -> Self {
        match mode {
            ColorMode::Always => Self::Styled,
            ColorMode::Never => Self::Plain,
            ColorMode::Auto => resolve_auto_style(stream),
        }
    }
}

fn resolve_auto_style(stream: StreamTarget) -> StyleMode {
    if env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        return StyleMode::Plain;
    }
    if env::var("CLICOLOR_FORCE").is_ok_and(|value| !value.is_empty() && value != "0") {
        return StyleMode::Styled;
    }
    if env::var("FORCE_COLOR")
        .is_ok_and(|value| !value.is_empty() && value != "0" && value != "false")
    {
        return StyleMode::Styled;
    }
    if env::var("CLICOLOR").ok().as_deref() == Some("0")
        || env::var("TERM").ok().as_deref() == Some("dumb")
    {
        return StyleMode::Plain;
    }
    match stream {
        StreamTarget::Terminal => StyleMode::Styled,
        StreamTarget::Pipe => StyleMode::Plain,
    }
}

/// One selectable option in [`Rail::select`] or [`Rail::multiselect`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Choice<T> {
    /// Selection returned when this option is picked.
    pub(crate) selection: T,
    /// Primary display label.
    pub(crate) label: String,
    /// Optional muted hint shown beside the label.
    pub(crate) hint: Option<String>,
    /// Whether this item starts checked in a multiselect prompt.
    pub(crate) selected: bool,
}

impl<T> Choice<T> {
    /// Construct an unchecked choice with no hint.
    #[must_use]
    pub(crate) fn new(selection: T, label: impl Into<String>) -> Self {
        Self {
            selection,
            label: label.into(),
            hint: None,
            selected: false,
        }
    }

    /// Attach a muted hint displayed next to the choice label.
    #[must_use]
    pub(crate) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    /// Mark this choice as initially checked for [`Rail::multiselect`].
    #[must_use]
    pub(crate) const fn checked(mut self) -> Self {
        self.selected = true;
        self
    }
}

/// Returns `true` when `stdin`, `stdout`, and `stderr` are attached to
/// terminals.
#[must_use]
pub(crate) fn is_interactive_tty() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal()
}

#[cfg(test)]
mod tests;
