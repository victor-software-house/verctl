use std::io;
#[cfg(unix)]
use std::io::Write;
#[cfg(unix)]
use std::mem::MaybeUninit;

/// Unbuffered reader over `stdin` (`fd 0` on Unix) so `libc::poll` on
/// `STDIN_FILENO` sees trailing bytes of multi-byte ANSI escape sequences
/// instead of having `std::io::Stdin` swallow them into a userspace buffer.
#[derive(Debug, Default)]
pub(crate) struct RawStdin;

impl io::Read for RawStdin {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(unix)]
        {
            read_stdin_unix(buf)
        }
        #[cfg(not(unix))]
        {
            io::stdin().read(buf)
        }
    }
}

#[cfg(unix)]
fn read_stdin_unix(buf: &mut [u8]) -> io::Result<usize> {
    if buf.is_empty() {
        return Ok(0);
    }
    loop {
        #[expect(
            unsafe_code,
            reason = "read directly from STDIN_FILENO without userspace buffering so poll sees trailing escape bytes"
        )]
        // SAFETY: `buf.as_mut_ptr()` is valid for `buf.len()` writable bytes for the duration of
        // the call.
        let count = unsafe { libc::read(libc::STDIN_FILENO, buf.as_mut_ptr().cast(), buf.len()) };
        if count >= 0 {
            return usize::try_from(count).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidData, "negative byte count from read")
            });
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

/// RAII guard that switches `stdin` into Unix raw mode (`ICANON`, `ECHO`, and
/// `ISIG` disabled while keeping `OPOST`) and restores the previous terminal
/// attributes and cursor visibility when dropped.
#[derive(Debug)]
pub(crate) struct RawGuard {
    #[cfg(unix)]
    fd: libc::c_int,
    #[cfg(unix)]
    original: libc::termios,
}

impl RawGuard {
    /// Enter raw mode on `stdin`.
    pub(crate) fn enter() -> io::Result<Self> {
        #[cfg(unix)]
        {
            enter_unix()
        }
        #[cfg(not(unix))]
        {
            Ok(Self {})
        }
    }
}

#[cfg(unix)]
fn enter_unix() -> io::Result<RawGuard> {
    let fd = libc::STDIN_FILENO;
    let mut slot = MaybeUninit::<libc::termios>::zeroed();
    #[expect(
        unsafe_code,
        reason = "read current POSIX terminal attributes for stdin before entering raw mode"
    )]
    // SAFETY: `slot.as_mut_ptr()` points to valid writable storage for a `libc::termios` value.
    let status = unsafe { libc::tcgetattr(fd, slot.as_mut_ptr()) };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    #[expect(
        unsafe_code,
        reason = "tcgetattr succeeded and initialized the termios struct"
    )]
    // SAFETY: `libc::tcgetattr` returned 0, so `slot` is fully initialized.
    let original = unsafe { slot.assume_init() };

    let mut raw = original;
    raw.c_iflag &= !(libc::IXON | libc::ICRNL);
    raw.c_lflag &= !(libc::ICANON | libc::ECHO | libc::ISIG | libc::IEXTEN);
    raw.c_cc[libc::VMIN] = 1;
    raw.c_cc[libc::VTIME] = 0;

    #[expect(
        unsafe_code,
        reason = "apply non-canonical, no-echo terminal mode to stdin for interactive prompt keys"
    )]
    // SAFETY: `raw` is a valid initialized `libc::termios` derived from `tcgetattr`.
    let applied = unsafe { libc::tcsetattr(fd, libc::TCSANOW, &raw) };
    if applied != 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(RawGuard { fd, original })
}

#[cfg(unix)]
impl Drop for RawGuard {
    fn drop(&mut self) {
        #[expect(
            unsafe_code,
            reason = "restore original POSIX terminal attributes when the prompt rail exits"
        )]
        // SAFETY: `self.original` was populated by a successful `tcgetattr` call on `self.fd`.
        let _ = unsafe { libc::tcsetattr(self.fd, libc::TCSANOW, &self.original) };
        let mut stderr = io::stderr();
        let _ = stderr.write_all(b"\x1b[?25h");
        let _ = stderr.flush();
    }
}
