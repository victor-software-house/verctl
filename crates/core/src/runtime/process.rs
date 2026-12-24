use std::cell::RefCell;
use std::error::Error;
use std::io::{self, PipeReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use std::{fmt, mem};

use anyhow::{Context, Result, anyhow, bail};

use crate::{env, registry_token};

mod wait;

use wait::{
    AbortSignal, ProcessGroup, WaitOutcome, configure_process_group, kill_and_reap, wait_child,
};

/// How long a driver command may run.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_mins(1);
/// How many bytes a driver command may print before it is killed.
pub const DEFAULT_OUTPUT_LIMIT: usize = 8 * 1024 * 1024;

/// Run an argv with stdin piped and stdout captured.
///
/// Dedicated threads stream stdin, stdout, and stderr over `std::io::pipe()`
/// so a streaming child cannot deadlock.
/// OS-native waiters (`kqueue` on macOS, `pidfd_open` and `poll` on Linux)
/// enforce `timeout` and `output_limit` with zero polling.
///
/// # Errors
///
/// Returns an error in the same cases as [`filter_limited`], called with the
/// default timeout and output limit.
pub fn filter(argv: &[String], stdin: &str, env: &[(&str, &str)]) -> Result<String> {
    filter_limited(argv, stdin, env, DEFAULT_TIMEOUT, DEFAULT_OUTPUT_LIMIT)
}

/// The captured stdout and stderr of a child command that exited successfully.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CapturedOutput {
    /// Standard output decoded as UTF-8.
    pub stdout: String,
    /// Standard error decoded as UTF-8.
    pub stderr: String,
}

/// Run an argv with no stdin, capturing both stdout and stderr.
///
/// # Errors
///
/// Returns an error in the same cases as [`filter_limited`], called with the
/// given `timeout` and the default output limit.
pub fn run_captured(
    argv: &[String],
    env: &[(&str, &str)],
    timeout: Duration,
) -> Result<CapturedOutput> {
    capture_streams(argv, "", env, None, timeout, DEFAULT_OUTPUT_LIMIT)
}

/// Run an argv with no stdin. Used by `release`.
///
/// # Errors
///
/// Returns an error in the same cases as [`filter_limited`], called with the
/// given `timeout` and the default output limit.
pub fn run_limited(argv: &[String], env: &[(&str, &str)], timeout: Duration) -> Result<String> {
    filter_limited(argv, "", env, timeout, DEFAULT_OUTPUT_LIMIT)
}

/// The most stderr [`run_inherit`] keeps for its error message.
const STDERR_TAIL: usize = 64 * 1024;

/// Stream the command's stdout and stderr to this process's stderr, keeping
/// the last 64 KiB for error diagnostics so JSON stdout stays parseable.
///
/// # Errors
///
/// Returns an error when `argv` is empty, the pipe or process fails, the
/// command times out, or it exits non-zero.
pub fn run_inherit(argv: &[String], timeout: Duration) -> Result<()> {
    run_inherit_in(argv, None, timeout)
}

/// [`run_inherit`] in `dir`, or in this process's working directory when
/// `dir` is `None`.
///
/// # Errors
///
/// Returns an error under the conditions of [`run_inherit`].
pub fn run_inherit_in(argv: &[String], dir: Option<&Path>, timeout: Duration) -> Result<()> {
    inherit(argv, dir, &[], timeout)
}

/// [`run_inherit`], plus `env` set on the command after the credentials
/// are removed, such as the registry token a publisher reads.
///
/// # Errors
///
/// Returns an error under the conditions of [`run_inherit`].
pub fn run_inherit_env(argv: &[String], env: &[(&str, &str)], timeout: Duration) -> Result<()> {
    inherit(argv, None, env, timeout)
}

/// [`run_inherit`] in `dir`, with `env` set on the command and credentials
/// stripped.
///
/// # Errors
///
/// Returns an error under the conditions of [`run_inherit`].
pub fn run_inherit_in_env(
    argv: &[String],
    dir: Option<&Path>,
    env: &[(&str, &str)],
    timeout: Duration,
) -> Result<()> {
    inherit(argv, dir, env, timeout)
}

/// The variables that carry GitHub credentials.
/// A publisher, a dependency build script, and an asset build all run as
/// children of a job that has a token able to write contents.
/// None of them inherits one.
const GITHUB_CREDENTIALS: [&str; 2] = ["GITHUB_TOKEN", "GH_TOKEN"];

/// Every variable a child command starts without.
fn credentials() -> impl Iterator<Item = &'static str> {
    registry_token::SOURCES
        .into_iter()
        .chain([registry_token::OWNER, env::PACKSLIP_KEY])
        .chain(GITHUB_CREDENTIALS)
}

/// Whether `name` is a credential variable that every child command starts
/// without, so a config can never set it on one.
#[must_use]
pub fn is_credential(name: &str) -> bool {
    credentials().any(|credential| credential == name)
}

thread_local! {
    /// The variables [`with_env`] sets on every command this thread starts.
    static SCOPED_ENV: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

/// Runs `work` with `env` set on every command this thread starts until
/// `work` returns, after the credential variables are removed and before a
/// call's own `env`.
///
/// `release asset` sets an asset target's `env` this way, so the variables
/// reach the signing, packaging, and verification tools as well as `prepare`
/// and `build`. The load refuses a credential name in that `env`.
#[must_use]
pub fn with_env<T>(env: &[(String, String)], work: impl FnOnce() -> T) -> T {
    let _restore = RestoreEnv(SCOPED_ENV.replace(env.to_vec()));
    work()
}

/// Puts back the variables of an outer [`with_env`] when `work` returns or
/// unwinds.
struct RestoreEnv(Vec<(String, String)>);

impl Drop for RestoreEnv {
    fn drop(&mut self) {
        SCOPED_ENV.set(mem::take(&mut self.0));
    }
}

/// Removes every credential variable from `cmd`, then applies the
/// [`with_env`] variables and the `env` overrides, so a command that
/// explicitly needs a token receives only that variable.
fn apply_env(cmd: &mut Command, env: &[(&str, &str)]) {
    for variable in credentials() {
        cmd.env_remove(variable);
    }
    SCOPED_ENV.with_borrow(|scoped| {
        for (key, value) in scoped {
            cmd.env(key, value);
        }
    });
    for (key, value) in env {
        cmd.env(key, value);
    }
}

/// Builds a [`Command`] for `program` and `args` in optional `dir` with
/// credentials stripped and `env` applied.
///
/// Only non-interactive capture commands isolate their child in a fresh process
/// group (`isolated = true`); inherited commands stay in the foreground group
/// so terminal `SIGINT` (Ctrl-C) reaches them directly.
fn build_command(
    program: &str,
    args: &[String],
    dir: Option<&Path>,
    env: &[(&str, &str)],
    group: ProcessGroup,
) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args);
    if let Some(dir) = dir {
        cmd.current_dir(dir);
    }
    apply_env(&mut cmd, env);
    configure_process_group(&mut cmd, group);
    cmd
}

fn inherit(
    argv: &[String],
    dir: Option<&Path>,
    env: &[(&str, &str)],
    timeout: Duration,
) -> Result<()> {
    let Some((program, rest)) = argv.split_first() else {
        bail!("driver argv is empty");
    };
    let (stderr_r, stderr_w) = io::pipe().context("command stderr pipe")?;
    let stdout_w = stderr_w.try_clone().context("clone command stderr pipe")?;
    let (abort, abort_reader) = AbortSignal::new().context("command abort pipe")?;
    let mut cmd = build_command(program, rest, dir, env, ProcessGroup::Inherited);
    cmd.stdin(Stdio::inherit())
        .stdout(Stdio::from(stdout_w))
        .stderr(Stdio::from(stderr_w));
    let mut guard = ChildGuard {
        child: cmd.spawn().context("spawn command")?,
        group: ProcessGroup::Inherited,
        reaped: false,
    };
    drop(cmd);

    let tail = thread::spawn(move || stream_tail(stderr_r));
    let outcome = match wait_child(
        &mut guard.child,
        timeout,
        &abort,
        abort_reader,
        ProcessGroup::Inherited,
    ) {
        Ok(outcome) => outcome,
        Err(error) => {
            kill_and_reap(&mut guard.child, ProcessGroup::Inherited);
            guard.reaped = true;
            let _ = tail.join();
            return Err(error).context("command");
        }
    };
    guard.reaped = true;

    let status = match outcome {
        WaitOutcome::Exited(status) => status,
        WaitOutcome::TimedOut | WaitOutcome::Exceeded => {
            let _ = tail.join();
            bail!("command timed out after {timeout:?}");
        }
    };

    #[expect(
        clippy::map_err_ignore,
        reason = "a thread join error is a panic payload (`Box<dyn Any>`), not an `Error`, so it cannot be a source"
    )]
    let stderr = tail.join().map_err(|_| anyhow!("stderr reader panicked"))?;
    if !status.success() {
        bail!(
            "command failed: {}: {}",
            argv.join(" "),
            String::from_utf8_lossy(&stderr).trim()
        );
    }
    Ok(())
}

/// Copies `reader` to this process's stderr and returns its last
/// [`STDERR_TAIL`] bytes.
fn stream_tail(mut reader: impl Read) -> Vec<u8> {
    let mut tail = Vec::new();
    let mut chunk = [0_u8; 8192];
    let mut stderr = io::stderr();
    loop {
        match reader.read(&mut chunk) {
            Ok(0) | Err(_) => return tail,
            Ok(read) => {
                if let Some(bytes) = chunk.get(..read) {
                    let _ = stderr.write_all(bytes);
                    tail.extend_from_slice(bytes);
                }
                if tail.len() > STDERR_TAIL {
                    tail.drain(..tail.len() - STDERR_TAIL);
                }
            }
        }
    }
}

/// `["cargo", "publish"]` without a `.into()` on every word.
#[must_use]
pub fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

/// [`filter`] with an explicit timeout and output limit.
///
/// # Errors
///
/// Returns an error when:
///
/// - `argv` is empty.
/// - The pipes cannot be created.
/// - The command cannot be spawned or waited on.
/// - The command runs longer than `timeout`.
/// - The command prints more than `output_limit` bytes on either stream.
/// - The command exits unsuccessfully.
/// - Its stdout is not UTF-8.
///
/// An unsuccessful exit puts the argv, status, and trimmed stderr in the
/// error.
pub fn filter_limited(
    argv: &[String],
    stdin: &str,
    env: &[(&str, &str)],
    timeout: Duration,
    output_limit: usize,
) -> Result<String> {
    capture(argv, stdin, env, None, timeout, output_limit)
}

/// Run an argv in `dir` with `env` set, no stdin, and stdout captured.
/// A registry `query` runs this way in the package directory, where the
/// registry config of the publisher is in effect.
///
/// # Errors
///
/// Returns an error when:
///
/// - `argv` is empty.
/// - The command cannot be spawned.
/// - The command runs longer than `timeout`, which returns a [`TimedOut`].
/// - Its output passes [`DEFAULT_OUTPUT_LIMIT`].
/// - Its stdout is not UTF-8.
/// - The command exits unsuccessfully, which returns an [`ExitFailure`].
///
/// A caller can downcast an [`ExitFailure`] to tell an answer apart from a
/// failure to run.
pub fn run_in(
    argv: &[String],
    dir: &Path,
    env: &[(&str, &str)],
    timeout: Duration,
) -> Result<String> {
    capture(argv, "", env, Some(dir), timeout, DEFAULT_OUTPUT_LIMIT)
}

/// A command that ran to completion and exited unsuccessfully.
#[derive(Debug)]
pub struct ExitFailure {
    /// The argv, joined with spaces.
    pub command: String,
    /// How it exited.
    pub status: ExitStatus,
    /// Its stderr, trimmed.
    pub stderr: String,
}

impl fmt::Display for ExitFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            command,
            status,
            stderr,
        } = self;
        if stderr.is_empty() {
            write!(f, "driver command failed: {command}: {status}")
        } else {
            write!(f, "driver command failed: {command}: {status}: {stderr}")
        }
    }
}

impl Error for ExitFailure {}

/// A command that ran longer than its timeout and was killed.
#[derive(Debug)]
pub struct TimedOut {
    /// How long it was allowed to run.
    pub timeout: Duration,
}

impl fmt::Display for TimedOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "driver command timed out after {:?}", self.timeout)
    }
}

impl Error for TimedOut {}

fn capture(
    argv: &[String],
    stdin: &str,
    env: &[(&str, &str)],
    dir: Option<&Path>,
    timeout: Duration,
    output_limit: usize,
) -> Result<String> {
    Ok(capture_streams(argv, stdin, env, dir, timeout, output_limit)?.stdout)
}

fn capture_streams(
    argv: &[String],
    stdin: &str,
    env: &[(&str, &str)],
    dir: Option<&Path>,
    timeout: Duration,
    output_limit: usize,
) -> Result<CapturedOutput> {
    let Some((program, rest)) = argv.split_first() else {
        bail!("driver argv is empty");
    };
    let (stdout_r, stdout_w) = io::pipe().context("driver stdout pipe")?;
    let (stderr_r, stderr_w) = io::pipe().context("driver stderr pipe")?;
    let (abort, abort_reader) = AbortSignal::new().context("driver abort pipe")?;
    let mut cmd = build_command(program, rest, dir, env, ProcessGroup::Isolated);
    cmd.stdin(if stdin.is_empty() { Stdio::null() } else { Stdio::piped() })
        .stdout(Stdio::from(stdout_w))
        .stderr(Stdio::from(stderr_w));
    let mut guard = ChildGuard {
        child: cmd.spawn().context("spawn driver command")?,
        group: ProcessGroup::Isolated,
        reaped: false,
    };
    drop(cmd);

    let stdin_h = guard.child.stdin.take().map(|mut child_stdin| {
        let payload = stdin.as_bytes().to_vec();
        thread::spawn(move || {
            let _ = child_stdin.write_all(&payload);
        })
    });

    let stdout_h = spawn_capped(stdout_r, output_limit, Arc::clone(&abort));
    let stderr_h = spawn_capped(stderr_r, output_limit, Arc::clone(&abort));

    let outcome = match wait_child(
        &mut guard.child,
        timeout,
        &abort,
        abort_reader,
        ProcessGroup::Isolated,
    ) {
        Ok(outcome) => outcome,
        Err(error) => {
            kill_and_reap(&mut guard.child, ProcessGroup::Isolated);
            guard.reaped = true;
            if let Some(handle) = stdin_h {
                let _ = handle.join();
            }
            let _ = take_capped(stdout_h);
            let _ = take_capped(stderr_h);
            return Err(error).context("driver command");
        }
    };
    guard.reaped = true;

    if let Some(handle) = stdin_h {
        let _ = handle.join();
    }

    match outcome {
        WaitOutcome::TimedOut => {
            let _ = take_capped(stdout_h);
            let _ = take_capped(stderr_h);
            Err(TimedOut { timeout }.into())
        }
        WaitOutcome::Exceeded => {
            let _ = take_capped(stdout_h);
            let _ = take_capped(stderr_h);
            bail!("driver command output exceeded {output_limit} bytes");
        }
        WaitOutcome::Exited(status) => {
            let stdout = take_capped(stdout_h)?;
            let stderr = take_capped(stderr_h)?;
            if abort.is_exceeded() {
                bail!("driver command output exceeded {output_limit} bytes");
            }
            if !status.success() {
                return Err(ExitFailure {
                    command: argv.join(" "),
                    status,
                    stderr: String::from_utf8_lossy(&stderr).trim().to_owned(),
                }
                .into());
            }
            let stdout = String::from_utf8(stdout).context("driver stdout is not UTF-8")?;
            let stderr = String::from_utf8_lossy(&stderr).into_owned();
            Ok(CapturedOutput { stdout, stderr })
        }
    }
}

struct ChildGuard {
    child: Child,
    group: ProcessGroup,
    reaped: bool,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if !self.reaped {
            kill_and_reap(&mut self.child, self.group);
        }
    }
}

enum CapRead {
    Bytes(Vec<u8>),
    Exceeded,
}

fn spawn_capped(
    reader: PipeReader,
    limit: usize,
    abort: Arc<AbortSignal>,
) -> JoinHandle<io::Result<CapRead>> {
    thread::spawn(move || {
        let result = read_capped(reader, limit);
        if matches!(result, Ok(CapRead::Exceeded)) {
            abort.trigger_exceeded();
        }
        result
    })
}

fn read_capped(mut reader: PipeReader, limit: usize) -> io::Result<CapRead> {
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 8192];
    loop {
        let n = reader.read(&mut chunk)?;
        if n == 0 {
            return Ok(CapRead::Bytes(buf));
        }
        if buf.len().saturating_add(n) > limit {
            drop(reader);
            return Ok(CapRead::Exceeded);
        }
        if let Some(bytes) = chunk.get(..n) {
            buf.extend_from_slice(bytes);
        }
    }
}

fn take_capped(handle: JoinHandle<io::Result<CapRead>>) -> Result<Vec<u8>> {
    match handle.join() {
        Ok(Ok(CapRead::Bytes(bytes))) => Ok(bytes),
        Ok(Ok(CapRead::Exceeded)) => bail!("driver command output exceeded the cap"),
        Ok(Err(error)) => Err(error).context("read driver output"),
        Err(_) => bail!("driver output reader panicked"),
    }
}

#[cfg(test)]
mod tests;
