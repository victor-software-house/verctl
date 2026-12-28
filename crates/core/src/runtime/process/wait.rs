//! OS-native child process timeout and abort waiting (`kqueue` on macOS,
//! `pidfd_open` + `poll` on Linux, polling fallback elsewhere).

#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::cmp::Ordering as CmpOrdering;
#[cfg(target_os = "linux")]
use std::os::fd::RawFd;
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
#[cfg(unix)]
use std::os::unix::process::CommandExt as _;
#[cfg(not(target_os = "macos"))]
use std::thread;
use std::{
    io::{self, ErrorKind, PipeReader, PipeWriter},
    process::{Child, Command, ExitStatus},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[cfg(unix)]
use libc::pid_t;

/// Whether a child inherits the caller's process group (for interactive
/// commands that need terminal `SIGINT`) or runs in its own isolated group
/// (for non-interactive commands whose descendants must be killed on timeout).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProcessGroup {
    Inherited,
    Isolated,
}

/// Applies `group` isolation to `cmd` on Unix.
pub(super) fn configure_process_group(cmd: &mut Command, group: ProcessGroup) {
    #[cfg(unix)]
    if group == ProcessGroup::Isolated {
        cmd.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = (cmd, group);
}

/// Kills `child` (and its isolated process group when `group` is
/// [`ProcessGroup::Isolated`]), then reaps `child`.
pub(super) fn kill_and_reap(child: &mut Child, group: ProcessGroup) {
    #[cfg(unix)]
    if group == ProcessGroup::Isolated
        && let Ok(pid) = pid_t::try_from(child.id())
        && pid > 0
    {
        #[expect(
            unsafe_code,
            reason = "send SIGKILL to the isolated child process group on timeout or output overflow"
        )]
        // SAFETY: `child` was spawned with `process_group(0)` and has not been reaped yet,
        // so `-pid` targets only this child and its descendants.
        let _ = unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
    #[cfg(not(unix))]
    let _ = group;
    let _ = child.kill();
    let _ = child.wait();
}

/// Wakeup signal triggered when a reader exceeds the output cap.
///
/// Dropping the write end of the internal pipe immediately wakes `kqueue`
/// (`EVFILT_READ` / `EV_EOF`) on macOS and `poll` (`POLLHUP`) on Linux with
/// zero polling and zero blocking writes.
pub(super) struct AbortSignal {
    exceeded: AtomicBool,
    writer: Mutex<Option<PipeWriter>>,
}

impl AbortSignal {
    pub(super) fn new() -> io::Result<(Arc<Self>, PipeReader)> {
        let (reader, writer) = io::pipe()?;
        let signal = Arc::new(Self {
            exceeded: AtomicBool::new(false),
            writer: Mutex::new(Some(writer)),
        });
        Ok((signal, reader))
    }

    pub(super) fn trigger_exceeded(&self) {
        self.exceeded.store(true, Ordering::Release);
        if let Ok(mut guard) = self.writer.lock() {
            let _ = guard.take();
        }
    }

    pub(super) fn is_exceeded(&self) -> bool {
        self.exceeded.load(Ordering::Acquire)
    }
}

pub(super) enum WaitOutcome {
    Exited(ExitStatus),
    TimedOut,
    Exceeded,
}

/// Waits for `child` to exit, time out, or be aborted by `abort`.
///
/// On timeout or abort, kills `child` (and its process group when isolated)
/// and reaps `child` before returning.
pub(super) fn wait_child(
    child: &mut Child,
    timeout: Duration,
    abort: &AbortSignal,
    abort_reader: PipeReader,
    group: ProcessGroup,
) -> io::Result<WaitOutcome> {
    let outcome = wait_os(child, timeout, abort, &abort_reader)?;
    drop(abort_reader);
    match outcome {
        WaitOutcome::Exited(status) => Ok(WaitOutcome::Exited(status)),
        WaitOutcome::TimedOut => {
            kill_and_reap(child, group);
            Ok(WaitOutcome::TimedOut)
        }
        WaitOutcome::Exceeded => {
            kill_and_reap(child, group);
            Ok(WaitOutcome::Exceeded)
        }
    }
}

/// Result of checking abort, child exit, and timeout deadline before blocking.
enum PollStep {
    Ready(WaitOutcome),
    Remaining(Duration),
}

fn poll_step(child: &mut Child, deadline: Instant, abort: &AbortSignal) -> io::Result<PollStep> {
    if abort.is_exceeded() {
        Ok(PollStep::Ready(WaitOutcome::Exceeded))
    } else if let Some(status) = child.try_wait()? {
        Ok(PollStep::Ready(WaitOutcome::Exited(status)))
    } else {
        let remaining = deadline.saturating_duration_since(Instant::now());
        Ok(if remaining.is_zero() {
            PollStep::Ready(WaitOutcome::TimedOut)
        } else {
            PollStep::Remaining(remaining)
        })
    }
}

#[cfg(target_os = "macos")]
fn wait_os(
    child: &mut Child,
    timeout: Duration,
    abort: &AbortSignal,
    abort_reader: &PipeReader,
) -> io::Result<WaitOutcome> {
    use std::{io::Error, ptr};

    use libc::{c_long, time_t};

    let kq_raw = {
        #[expect(
            unsafe_code,
            reason = "create a kqueue descriptor to wait on child exit and abort pipe with deadline"
        )]
        // SAFETY: `kqueue()` takes no arguments and returns a new fd or -1 on error.
        unsafe {
            libc::kqueue()
        }
    };
    if kq_raw < 0 {
        return Err(Error::last_os_error());
    }
    let kq = {
        #[expect(
            unsafe_code,
            reason = "wrap newly created kqueue descriptor in OwnedFd for RAII cleanup"
        )]
        // SAFETY: `kq_raw` is a valid, owned file descriptor returned by `kqueue()`.
        unsafe {
            OwnedFd::from_raw_fd(kq_raw)
        }
    };

    let pid_ident =
        usize::try_from(child.id()).map_err(|error| Error::new(ErrorKind::InvalidInput, error))?;
    let abort_ident = usize::try_from(abort_reader.as_raw_fd())
        .map_err(|error| Error::new(ErrorKind::InvalidInput, error))?;

    let changes = [
        libc::kevent {
            ident: pid_ident,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: ptr::null_mut(),
        },
        libc::kevent {
            ident: abort_ident,
            filter: libc::EVFILT_READ,
            flags: libc::EV_ADD | libc::EV_ONESHOT,
            fflags: 0,
            data: 0,
            udata: ptr::null_mut(),
        },
    ];
    let mut events = [libc::kevent {
        ident: 0,
        filter: 0,
        flags: 0,
        fflags: 0,
        data: 0,
        udata: ptr::null_mut(),
    }; 2];

    let deadline = Instant::now() + timeout;
    let mut registered = false;
    loop {
        let remaining = match poll_step(child, deadline, abort)? {
            PollStep::Ready(outcome) => return Ok(outcome),
            PollStep::Remaining(remaining) => remaining,
        };
        let ts = libc::timespec {
            tv_sec: time_t::try_from(remaining.as_secs()).unwrap_or(time_t::MAX),
            tv_nsec: c_long::from(remaining.subsec_nanos()),
        };
        let (changelist, nchanges) =
            if registered { (ptr::null(), 0) } else { (changes.as_ptr(), 2) };
        let count = {
            #[expect(
                unsafe_code,
                reason = "wait for child exit or abort pipe readiness via macOS kevent"
            )]
            // SAFETY: `kq` is a valid kqueue fd; `changelist` (when non-null) has 2 initialized
            // entries, `events` has capacity 2, and `ts` is a valid `timespec` pointer.
            unsafe {
                libc::kevent(
                    kq.as_raw_fd(),
                    changelist,
                    nchanges,
                    events.as_mut_ptr(),
                    2,
                    &raw const ts,
                )
            }
        };
        registered = true;
        match count.cmp(&0) {
            CmpOrdering::Less => {
                let err = Error::last_os_error();
                match (err.kind(), err.raw_os_error()) {
                    (ErrorKind::Interrupted, _) => {}
                    (_, Some(libc::ESRCH)) => return Ok(WaitOutcome::Exited(child.wait()?)),
                    _ => return Err(err),
                }
            }
            CmpOrdering::Equal => return Ok(WaitOutcome::TimedOut),
            CmpOrdering::Greater => {
                let ready = usize::try_from(count).unwrap_or(0).min(events.len());
                let outcome = if abort.is_exceeded() {
                    Some(WaitOutcome::Exceeded)
                } else if events
                    .iter()
                    .take(ready)
                    .any(|event| event.filter == libc::EVFILT_PROC)
                {
                    Some(WaitOutcome::Exited(child.wait()?))
                } else {
                    None
                };
                if let Some(outcome) = outcome {
                    return Ok(outcome);
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn wait_os(
    child: &mut Child,
    timeout: Duration,
    abort: &AbortSignal,
    abort_reader: &PipeReader,
) -> io::Result<WaitOutcome> {
    use std::io::Error;

    let pid =
        pid_t::try_from(child.id()).map_err(|error| Error::new(ErrorKind::InvalidInput, error))?;
    let raw_pidfd = {
        #[expect(
            unsafe_code,
            reason = "open a pidfd for the child process to poll its exit without polling loops"
        )]
        // SAFETY: `SYS_pidfd_open` takes `(pid_t, c_uint)` and returns a new fd or -1 on error.
        unsafe {
            libc::syscall(libc::SYS_pidfd_open, pid, 0_u32)
        }
    };
    if raw_pidfd < 0 {
        let err = Error::last_os_error();
        return match err.raw_os_error() {
            Some(libc::ESRCH) => Ok(WaitOutcome::Exited(child.wait()?)),
            Some(libc::ENOSYS | libc::EPERM) => wait_polling(child, timeout, abort),
            Some(_) | None => Err(err),
        };
    }
    let pidfd_raw = RawFd::try_from(raw_pidfd).map_err(Error::other)?;
    let pidfd = {
        #[expect(
            unsafe_code,
            reason = "wrap newly opened pidfd in OwnedFd for RAII cleanup"
        )]
        // SAFETY: `pidfd_raw` is a valid, owned file descriptor returned by `pidfd_open`.
        unsafe {
            OwnedFd::from_raw_fd(pidfd_raw)
        }
    };

    let deadline = Instant::now() + timeout;
    loop {
        let remaining = match poll_step(child, deadline, abort)? {
            PollStep::Ready(outcome) => return Ok(outcome),
            PollStep::Remaining(remaining) => remaining,
        };
        let max_ms = u128::from(i32::MAX.unsigned_abs());
        let timeout_ms = i32::try_from(remaining.as_millis().min(max_ms)).unwrap_or(i32::MAX);
        let mut fds = [
            libc::pollfd {
                fd: pidfd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: abort_reader.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let count = {
            #[expect(
                unsafe_code,
                reason = "poll child pidfd and abort pipe until exit, abort, or timeout"
            )]
            // SAFETY: `fds` points to 2 valid `pollfd` entries with live file descriptors.
            unsafe {
                libc::poll(fds.as_mut_ptr(), 2, timeout_ms)
            }
        };
        match count.cmp(&0) {
            CmpOrdering::Less => {
                let err = Error::last_os_error();
                if err.kind() != ErrorKind::Interrupted {
                    return Err(err);
                }
            }
            CmpOrdering::Equal => return Ok(WaitOutcome::TimedOut),
            CmpOrdering::Greater => {
                let outcome = if abort.is_exceeded() || fds[1].revents != 0 {
                    Some(WaitOutcome::Exceeded)
                } else if fds[0].revents != 0 {
                    Some(WaitOutcome::Exited(child.wait()?))
                } else {
                    None
                };
                if let Some(outcome) = outcome {
                    return Ok(outcome);
                }
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn wait_os(
    child: &mut Child,
    timeout: Duration,
    abort: &AbortSignal,
    _abort_reader: &PipeReader,
) -> io::Result<WaitOutcome> {
    wait_polling(child, timeout, abort)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn wait_polling(
    child: &mut Child,
    timeout: Duration,
    abort: &AbortSignal,
) -> io::Result<WaitOutcome> {
    let deadline = Instant::now() + timeout;
    loop {
        match poll_step(child, deadline, abort)? {
            PollStep::Ready(outcome) => return Ok(outcome),
            PollStep::Remaining(remaining) => {
                thread::sleep(remaining.min(Duration::from_millis(10)));
            }
        }
    }
}
