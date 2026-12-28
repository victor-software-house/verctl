//! Interactive npm session runner for local `release bootstrap` and
//! `release trust`: drives [`run_interactive_step`] over
//! browser web login, `401` 2FA OTP recovery, OTP-safe `429` retries, and
//! idempotent GitHub Actions trusted-publisher registration.

use std::{
    fmt, thread,
    time::{Duration, SystemTime},
};

use anyhow::Result;
use tokio::runtime::Handle;

use super::{
    client::{NpmPublishAuth, NpmPublishOutcome, npm_publish_with_auth},
    pack::PackedNpmPackage,
    trust::{
        GITHUB_TRUST_PUBLISH, GithubTrustedPublisher, NpmTrustOutcome, TrustEntry,
        npm_create_github_trust_checked, npm_list_trust_checked,
    },
    web_auth::{NpmTokenRevocation, poll_web_token, request_login_urls, revoke_web_token},
};
use crate::protocol::{
    EnforcementRequest, EntryMatch, InteractiveReply, ReconcileMode, SessionRetryConfig,
    TokenPublishState, TrustPlan, plan_trust_step, run_interactive_step,
};

/// Polling interval while waiting for interactive browser approval.
const POLL_INTERVAL: Duration = Duration::from_secs(1);

type BrowserOpener<'a> = Box<dyn FnMut(&str, &str) -> Result<()> + 'a>;
type WarningSink<'a> = Box<dyn FnMut(&str) + 'a>;

/// Interactive npm session storing a bearer session token and an in-flight
/// single-use 2FA OTP token (kept strictly distinct from the login session
/// token and cleared after every completed HTTP call, matching `npm/cli`'s
/// `otplease`).
///
/// Sessions created by [`Self::login`] revoke their temporary web-login token
/// best-effort on drop without failing the caller.
pub struct NpmWebSession<'a> {
    registry: &'a str,
    token: String,
    otp: Option<String>,
    revoke_on_drop: bool,
    retry: SessionRetryConfig,
    poll_interval: Duration,
    poll_timeout: Duration,
    rate_limit_sleep: Box<dyn FnMut(Duration) + 'a>,
    open_browser: BrowserOpener<'a>,
    on_warn: WarningSink<'a>,
}

impl fmt::Debug for NpmWebSession<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NpmWebSession")
            .field("registry", &self.registry)
            .field("token", &"<redacted>")
            .field("has_otp", &self.otp.is_some())
            .field("revoke_on_drop", &self.revoke_on_drop)
            .field("retry", &self.retry)
            .field("poll_interval", &self.poll_interval)
            .field("poll_timeout", &self.poll_timeout)
            .finish_non_exhaustive()
    }
}

/// Outcome of ensuring a GitHub Actions trusted publisher entry on npm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NpmTrustEnsure {
    /// Entry was created on this run.
    Created,
    /// Equivalent entry was already configured on npm.
    AlreadyConfigured,
}

impl<'a> NpmWebSession<'a> {
    /// Create a session from an existing bearer token and browser-prompt
    /// callback (`open_browser(purpose, auth_url)`).
    ///
    /// Caller-supplied tokens are never revoked on drop.
    pub fn with_token<F>(registry: &'a str, token: String, open_browser: F) -> Self
    where
        F: FnMut(&str, &str) -> Result<()> + 'a,
    {
        Self {
            registry,
            token,
            otp: None,
            revoke_on_drop: false,
            retry: SessionRetryConfig::default(),
            poll_interval: POLL_INTERVAL,
            poll_timeout: Duration::from_mins(5),
            rate_limit_sleep: Box::new(thread::sleep),
            open_browser: Box::new(open_browser),
            on_warn: Box::new(|_| {}),
        }
    }

    /// Authenticate interactively through npm's web login endpoint
    /// (`POST /-/v1/login`), invoking `open_browser("npm login", login_url)`
    /// and polling `done` until approved.
    ///
    /// The minted session token is revoked best-effort on drop.
    ///
    /// # Errors
    ///
    /// Returns an error when login URL creation, browser opening, or polling
    /// fails.
    pub fn login<F>(registry: &'a str, hostname: &str, mut open_browser: F) -> Result<Self>
    where
        F: FnMut(&str, &str) -> Result<()> + 'a,
    {
        let urls = request_login_urls(registry, hostname)?;
        open_browser("npm login", &urls.login)?;
        let token = poll_web_token(&urls.done, POLL_INTERVAL, Duration::from_mins(5))?;
        let mut session = Self::with_token(registry, token, open_browser);
        session.revoke_on_drop = true;
        Ok(session)
    }

    /// Attach a warning sink invoked if best-effort session token revocation
    /// fails on teardown.
    #[must_use]
    pub fn with_warning_sink<W>(mut self, on_warn: W) -> Self
    where
        W: FnMut(&str) + 'a,
    {
        self.on_warn = Box::new(on_warn);
        self
    }

    /// Explicitly close the session, revoking the web-login token when minted
    /// by [`Self::login`] and returning the revocation outcome.
    #[must_use]
    pub fn close(mut self) -> NpmTokenRevocation {
        self.revoke_if_owned()
    }

    fn revoke_if_owned(&mut self) -> NpmTokenRevocation {
        if !self.revoke_on_drop {
            return NpmTokenRevocation::AlreadyInvalid;
        }
        self.revoke_on_drop = false;
        let outcome = if Handle::try_current().is_ok() {
            let registry = self.registry.to_owned();
            let token = self.token.clone();
            thread::spawn(move || revoke_web_token(&registry, &token))
                .join()
                .unwrap_or_else(|_| NpmTokenRevocation::Failed {
                    status: None,
                    reason: "revocation worker thread panicked".to_owned(),
                })
        } else {
            revoke_web_token(self.registry, &self.token)
        };
        if let NpmTokenRevocation::Failed { status: _, reason } = &outcome {
            let message = format!("could not revoke temporary npm web-login token: {reason}");
            (self.on_warn)(&message);
        }
        outcome
    }

    /// Override retry limits, poll timing, and rate-limit sleep callback.
    #[must_use]
    pub fn with_timing<S>(
        mut self,
        poll_interval: Duration,
        poll_timeout: Duration,
        sleep: S,
    ) -> Self
    where
        S: FnMut(Duration) + 'a,
    {
        self.poll_interval = poll_interval;
        self.poll_timeout = poll_timeout;
        self.rate_limit_sleep = Box::new(sleep);
        self
    }

    /// Override the session's OTP and rate-limit retry policy.
    #[must_use]
    pub const fn with_retry_config(mut self, retry: SessionRetryConfig) -> Self {
        self.retry = retry;
        self
    }

    /// The bearer session token held by this session.
    #[must_use]
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Upload `packed`, transparently resolving `401` browser 2FA OTP
    /// challenges and retrying `429` rate limits through
    /// [`run_interactive_step`].
    ///
    /// # Errors
    ///
    /// Returns an error when the registry refuses the upload or exhausts OTP
    /// or rate-limit retries.
    pub fn publish(&mut self, packed: &PackedNpmPackage) -> Result<NpmPublishOutcome> {
        let operation = format!("npm publish {}@{}", packed.name, packed.version);
        let registry = self.registry;
        let token = &self.token;
        let poll_interval = self.poll_interval;
        let poll_timeout = self.poll_timeout;
        let open_browser = &mut self.open_browser;
        let sleep = &mut self.rate_limit_sleep;
        run_interactive_step(
            &operation,
            self.retry,
            &mut self.otp,
            |otp| match npm_publish_with_auth(
                registry,
                token,
                packed,
                otp,
                NpmPublishAuth::InteractiveWeb,
            )? {
                outcome @ (NpmPublishOutcome::Published | NpmPublishOutcome::AlreadyPublished) => {
                    Ok(InteractiveReply::Ready(outcome))
                }
                NpmPublishOutcome::OtpRequired(urls) => Ok(InteractiveReply::OtpRequired(urls)),
                NpmPublishOutcome::RateLimited {
                    retry_after: _,
                    retry_at,
                    detail: _,
                } => {
                    let wait = retry_at.and_then(|at| at.duration_since(SystemTime::now()).ok());
                    Ok(InteractiveReply::RateLimited(wait))
                }
            },
            |purpose, urls| {
                open_browser(purpose, &urls.login)?;
                poll_web_token(&urls.done, poll_interval, poll_timeout)
            },
            sleep,
        )
    }

    /// List existing trusted-publisher entries for `package_name`, handling
    /// `401` OTP challenges and `429` rate limits transparently.
    ///
    /// # Errors
    ///
    /// Returns an error if the registry call fails or retries are exhausted.
    pub fn list_trust(&mut self, package_name: &str) -> Result<Vec<TrustEntry>> {
        self.run_trust_op(
            &format!("npm 2FA trust list for {package_name}"),
            |registry, token, otp| npm_list_trust_checked(registry, package_name, token, otp),
        )
    }

    /// Ensure `target` is registered as a GitHub Actions trusted publisher for
    /// `package_name` (idempotent: skips `POST` when already present).
    ///
    /// # Errors
    ///
    /// Returns an error when listing or creating the trust entry fails.
    pub fn ensure_github_trust(
        &mut self,
        package_name: &str,
        target: &GithubTrustedPublisher,
    ) -> Result<NpmTrustEnsure> {
        let existing = self.list_trust(package_name)?;
        let matched = if existing
            .iter()
            .any(|entry| matches_github_target(entry, target))
        {
            EntryMatch::Present
        } else {
            EntryMatch::Missing
        };
        match plan_trust_step()
            .matched(matched)
            .existing_count(existing.len())
            .token_state(TokenPublishState::TrustedOnlyOrUnsupported)
            .enforcement(EnforcementRequest::Skip)
            .mode(ReconcileMode::Apply)
            .call()
        {
            TrustPlan::AlreadySet
            | TrustPlan::WouldAdd
            | TrustPlan::WouldEnforce
            | TrustPlan::AtLimit { count: _, limit: _ }
            | TrustPlan::EnforceOnly => Ok(NpmTrustEnsure::AlreadyConfigured),
            TrustPlan::Create { then_enforce: _ } => {
                self.run_trust_op(
                    &format!("npm 2FA trust setup for {package_name}"),
                    |registry, token, otp| {
                        npm_create_github_trust_checked(registry, package_name, token, target, otp)
                    },
                )?;
                Ok(NpmTrustEnsure::Created)
            }
        }
    }

    fn run_trust_op<T, F>(&mut self, purpose: &str, mut op: F) -> Result<T>
    where
        F: FnMut(&str, &str, Option<&str>) -> Result<NpmTrustOutcome<T>>,
    {
        let registry = self.registry;
        let token = &self.token;
        let poll_interval = self.poll_interval;
        let poll_timeout = self.poll_timeout;
        let open_browser = &mut self.open_browser;
        let sleep = &mut self.rate_limit_sleep;
        run_interactive_step(
            purpose,
            self.retry,
            &mut self.otp,
            |otp| match op(registry, token, otp)? {
                NpmTrustOutcome::Ready(val) => Ok(InteractiveReply::Ready(val)),
                NpmTrustOutcome::OtpRequired(urls) => Ok(InteractiveReply::OtpRequired(urls)),
                NpmTrustOutcome::RateLimited(delay) => Ok(InteractiveReply::RateLimited(delay)),
            },
            |label, urls| {
                open_browser(label, &urls.login)?;
                poll_web_token(&urls.done, poll_interval, poll_timeout)
            },
            sleep,
        )
    }
}

impl Drop for NpmWebSession<'_> {
    fn drop(&mut self) {
        if !self.revoke_on_drop {
            return;
        }
        if thread::panicking() {
            self.revoke_on_drop = false;
            (self.on_warn)("skipped revoking temporary npm web-login token while unwinding");
            return;
        }
        let _ = self.revoke_if_owned();
    }
}

/// Whether `entry` grants GitHub Actions OIDC publish permission matching
/// `target`.
#[must_use]
pub fn matches_github_target(entry: &TrustEntry, target: &GithubTrustedPublisher) -> bool {
    entry.kind.eq_ignore_ascii_case("github")
        && entry.repository.eq_ignore_ascii_case(&target.repository)
        && entry.workflow == target.workflow
        && entry.environment == target.environment
        && (entry.permissions.is_empty()
            || entry
                .permissions
                .iter()
                .any(|perm| perm == GITHUB_TRUST_PUBLISH))
}
