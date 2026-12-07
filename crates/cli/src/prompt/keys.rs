use std::io::{self, Read};
use std::str;

/// Decoded terminal keypress consumed by the prompt rail.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Key {
    /// Up arrow (`\x1b[A` or `\x1bOA`).
    Up,
    /// Down arrow (`\x1b[B` or `\x1bOB`).
    Down,
    /// Left arrow (`\x1b[D` or `\x1bOD`).
    Left,
    /// Right arrow (`\x1b[C` or `\x1bOC`).
    Right,
    /// Enter / Return (`\r` or `\n`).
    Enter,
    /// Space bar.
    Space,
    /// Backspace (`0x7f` or `0x08`).
    Backspace,
    /// Tab (`\t`).
    Tab,
    /// Bare Escape key (`0x1b`).
    Escape,
    /// Abort key (`Ctrl+C` or `Ctrl+D`).
    Cancel,
    /// Printable character.
    Char(char),
    /// Unrecognized control byte, escape sequence, or invalid UTF-8 byte that
    /// widgets ignore instead of cancelling.
    Unknown,
    /// End of input stream.
    Eof,
}

/// How [`KeyReader`] checks whether a trailing escape-sequence byte is ready.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EscapeProbe {
    /// Poll Unix `stdin` briefly so a bare human `Esc` tap does not block.
    #[cfg(unix)]
    StdinPoll,
    /// Read directly from the underlying stream (deterministic for byte
    /// slices).
    #[cfg(any(test, not(unix)))]
    Direct,
}

/// Stateful key decoder over any `Read` byte stream.
#[derive(Debug)]
pub(crate) struct KeyReader<R> {
    inner: R,
    probe: EscapeProbe,
}

impl<R: Read> KeyReader<R> {
    /// Construct a deterministic key reader over an arbitrary byte stream.
    #[cfg(test)]
    pub(crate) const fn new(inner: R) -> Self {
        Self {
            inner,
            probe: EscapeProbe::Direct,
        }
    }

    /// Construct a key reader backed by interactive `stdin`.
    pub(crate) const fn for_stdin(inner: R) -> Self {
        Self {
            inner,
            #[cfg(unix)]
            probe: EscapeProbe::StdinPoll,
            #[cfg(not(unix))]
            probe: EscapeProbe::Direct,
        }
    }

    /// Decode the next keypress from the stream.
    pub(crate) fn next_key(&mut self) -> io::Result<Key> {
        let Some(first) = self.read_byte()? else {
            return Ok(Key::Eof);
        };
        match first {
            0x03 | 0x04 => Ok(Key::Cancel),
            b'\r' | b'\n' => Ok(Key::Enter),
            b' ' => Ok(Key::Space),
            b'\t' => Ok(Key::Tab),
            0x7f | 0x08 => Ok(Key::Backspace),
            0x1b => self.decode_escape(),
            0x21..=0x7e => Ok(Key::Char(char::from(first))),
            0x80..=0xff => self.decode_utf8(first),
            _ => Ok(Key::Unknown),
        }
    }

    fn read_byte(&mut self) -> io::Result<Option<u8>> {
        let mut buf = [0_u8; 1];
        let count = self.inner.read(&mut buf)?;
        Ok((count > 0).then_some(buf[0]))
    }

    fn escape_byte_ready(&self) -> bool {
        match self.probe {
            #[cfg(any(test, not(unix)))]
            EscapeProbe::Direct => true,
            #[cfg(unix)]
            EscapeProbe::StdinPoll => poll_stdin_escape_byte(),
        }
    }

    fn decode_escape(&mut self) -> io::Result<Key> {
        if !self.escape_byte_ready() {
            return Ok(Key::Escape);
        }
        let Some(second) = self.read_byte()? else {
            return Ok(Key::Escape);
        };
        if second != b'[' && second != b'O' {
            return Ok(Key::Unknown);
        }
        let Some(third) = self.read_byte()? else {
            return Ok(Key::Unknown);
        };
        match third {
            b'A' => Ok(Key::Up),
            b'B' => Ok(Key::Down),
            b'C' => Ok(Key::Right),
            b'D' => Ok(Key::Left),
            b'0'..=b'9' | b';' | b'?' => {
                self.drain_csi_tail()?;
                Ok(Key::Unknown)
            }
            _ => Ok(Key::Unknown),
        }
    }

    fn drain_csi_tail(&mut self) -> io::Result<()> {
        for _ in 0..8 {
            if !self.escape_byte_ready() {
                break;
            }
            let Some(byte) = self.read_byte()? else {
                break;
            };
            if (0x40..=0x7e).contains(&byte) {
                break;
            }
        }
        Ok(())
    }

    fn decode_utf8(&mut self, first: u8) -> io::Result<Key> {
        let width = if first & 0b1110_0000 == 0b1100_0000 {
            2
        } else if first & 0b1111_0000 == 0b1110_0000 {
            3
        } else if first & 0b1111_1000 == 0b1111_0000 {
            4
        } else {
            return Ok(Key::Unknown);
        };
        let mut bytes = [first, 0, 0, 0];
        for slot in bytes.iter_mut().take(width).skip(1) {
            let Some(next) = self.read_byte()? else {
                return Ok(Key::Eof);
            };
            *slot = next;
        }
        Ok(str::from_utf8(&bytes[..width])
            .ok()
            .and_then(|text| text.chars().next())
            .map_or(Key::Unknown, Key::Char))
    }
}

#[cfg(unix)]
fn poll_stdin_escape_byte() -> bool {
    let mut pfd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    #[expect(
        unsafe_code,
        reason = "poll stdin with a short timeout to tell bare Esc apart from an ANSI arrow sequence"
    )]
    // SAFETY: `pfd` is a valid stack-allocated `libc::pollfd` entry with count `1`.
    let ready = unsafe { libc::poll(&raw mut pfd, 1, 25) };
    ready > 0 && (pfd.revents & libc::POLLIN) != 0
}
