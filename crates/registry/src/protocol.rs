//! Shared registry protocol primitives: typed [`RegistryError`], sans-IO
//! interactive retry/OTP state machine ([`InteractiveStepMachine`]), and
//! idempotent trusted-publisher reconciliation ([`plan_trust_step`]).
//!
//! Designed so every package registry (`crates.io`, `npm`, and future
//! ecosystems) shares one tested state machine and one error vocabulary while
//! keeping transport and wire-format details isolated per provider.

use std::error::Error;
use std::fmt;
use std::time::Duration;

use bok::With;

use crate::npm::WebAuthUrls;

/// Typed domain error returned by registry protocol helpers and state machines.
#[derive(Debug)]
pub enum RegistryError {
    /// Packed package manifest violated a publish invariant.
    InvalidPackage {
        /// Package coordinate or name.
        package: String,
        /// Short lowercase explanation of the violated invariant.
        reason: String,
        /// Concrete remediation step for the operator.
        hint: String,
    },
    /// Registry rejected a direct upload because package policy requires staged
    /// publishing (`403 E_STAGE_REQUIRED`).
    StageRequired {
        /// Package name.
        package: String,
        /// Package version.
        version: String,
        /// Registry upload URL that refused the request.
        url: String,
    },
    /// Registry demanded 2FA OTP (`401`) without returning browser challenge
    /// URLs.
    OtpChallengeMissingUrl {
        /// Registry operation (such as `"npm publish"`).
        operation: String,
        /// Package coordinate or name.
        package: String,
        /// Registry error detail, if any.
        detail: String,
    },
    /// Interactive browser 2FA OTP approvals were exhausted without acceptance.
    OtpAttemptsExhausted {
        /// Registry operation label.
        operation: String,
        /// Maximum attempts attempted.
        attempts: usize,
    },
    /// Registry returned `429 Too Many Requests` past the configured retry cap.
    RateLimitExhausted {
        /// Registry operation label.
        operation: String,
        /// Maximum retries attempted.
        attempts: usize,
    },
    /// Registry rejected a request with a non-retryable error status.
    Refused {
        /// Operation that failed.
        operation: String,
        /// Package coordinate or name.
        package: String,
        /// HTTP status code string.
        status: String,
        /// Registry error detail (may be empty).
        detail: String,
        /// Optional remediation hint.
        hint: Option<String>,
    },
    /// Keyless Sigstore provenance signing failed at one stage.
    Provenance {
        /// Stage that failed (`"oidc"`, `"key"`, `"fulcio"`, `"rekor"`,
        /// `"bundle"`).
        stage: &'static str,
        /// Lowercase explanation of what failed.
        detail: String,
    },
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPackage {
                package,
                reason,
                hint,
            } => write!(f, "package {package:?}: {reason}; {hint}"),
            Self::StageRequired {
                package,
                version,
                url,
            } => write!(
                f,
                "npm publish {package}@{version} to {url} refused (403 E_STAGE_REQUIRED): token or package policy requires staged publishing"
            ),
            Self::OtpChallengeMissingUrl {
                operation,
                package,
                detail,
            } if detail.is_empty() => write!(
                f,
                "{operation} for {package} requires 2FA OTP without a browser challenge URL"
            ),
            Self::OtpChallengeMissingUrl {
                operation,
                package,
                detail,
            } => write!(
                f,
                "{operation} for {package} requires 2FA OTP without a browser challenge URL: {detail}"
            ),
            Self::OtpAttemptsExhausted {
                operation,
                attempts,
            } => write!(
                f,
                "{operation}: still requires 2FA OTP after {attempts} approvals"
            ),
            Self::RateLimitExhausted {
                operation,
                attempts,
            } => write!(f, "{operation}: rate-limited after {attempts} retries"),
            Self::Refused {
                operation,
                package,
                status,
                detail,
                hint,
            } => {
                write!(f, "{operation} for {package} failed: {status}")?;
                if !detail.is_empty() {
                    write!(f, ": {detail}")?;
                }
                if let Some(hint) = hint {
                    write!(f, "; {hint}")?;
                }
                Ok(())
            }
            Self::Provenance { stage, detail } => {
                write!(f, "sigstore provenance ({stage}): {detail}")
            }
        }
    }
}

impl Error for RegistryError {}

/// Retry bounds and fallback delay for interactive registry sessions (publish
/// and trust API calls that may encounter `401` 2FA OTP challenges or `429`
/// rate limits).
#[derive(Debug, Clone, Copy, PartialEq, Eq, With)]
#[bok(const_fn)]
pub struct SessionRetryConfig {
    /// Maximum `401` interactive OTP approvals before failing.
    pub max_otp_attempts: usize,
    /// Maximum `429` rate-limit retries before failing.
    pub max_rate_limit_retries: usize,
    /// Backoff when a `429` omits a parseable `Retry-After` header.
    pub default_rate_limit_delay: Duration,
}

impl Default for SessionRetryConfig {
    fn default() -> Self {
        Self {
            max_otp_attempts: 3,
            max_rate_limit_retries: 4,
            default_rate_limit_delay: Duration::from_secs(5),
        }
    }
}

/// Unified outcome returned by one attempt of an interactive registry call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InteractiveReply<T> {
    /// Registry accepted the call with payload `T`.
    Ready(T),
    /// Registry requested interactive browser 2FA OTP approval (`401`).
    OtpRequired(WebAuthUrls),
    /// Registry rate-limited the request (`429`).
    RateLimited(Option<Duration>),
}

/// Next transition emitted by [`InteractiveStepMachine::on_reply`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InteractiveAction<T> {
    /// Step succeeded and produces `T`.
    Complete(T),
    /// Open `urls` for browser 2FA approval, store the fresh OTP, and retry.
    ResolveOtp(WebAuthUrls),
    /// Sleep `Duration` without any cached one-time OTP, then retry.
    WaitAndRetry(Duration),
}

/// Pure sans-IO state machine governing one interactive registry step across
/// `401` OTP challenges and `429` rate limits.
///
/// Enforces three safety invariants verified against live npm:
/// 1. A `429` response clears any cached `npm-otp` so a one-time token is never
///    replayed blindly after a rate-limit sleep.
/// 2. A `401` OTP challenge clears any stale cached OTP before requesting fresh
///    browser approval.
/// 3. A `Ready` completion clears any cached `npm-otp` so a single-use token
///    consumed by one HTTP call (such as `GET /trust`) never leaks into the
///    next call (such as `POST /trust`). npm rejects a spent `npm-otp` with
///    `401` and no challenge URLs.
#[derive(Debug, Clone)]
pub struct InteractiveStepMachine {
    operation: String,
    config: SessionRetryConfig,
    otp_attempts: usize,
    rate_limits: usize,
}

impl InteractiveStepMachine {
    /// Start a new step state machine for `operation`.
    #[must_use]
    pub fn new(operation: impl Into<String>, config: SessionRetryConfig) -> Self {
        Self {
            operation: operation.into(),
            config,
            otp_attempts: 0,
            rate_limits: 0,
        }
    }

    /// Advance the state machine given one attempt's [`InteractiveReply`],
    /// updating `cached_otp` according to protocol invariants.
    ///
    /// # Errors
    ///
    /// Returns [`RegistryError::OtpAttemptsExhausted`] or
    /// [`RegistryError::RateLimitExhausted`] when retry bounds are exceeded.
    pub fn on_reply<T>(
        &mut self,
        cached_otp: &mut Option<String>,
        reply: InteractiveReply<T>,
    ) -> Result<InteractiveAction<T>, RegistryError> {
        match reply {
            InteractiveReply::Ready(value) => {
                *cached_otp = None;
                Ok(InteractiveAction::Complete(value))
            }
            InteractiveReply::RateLimited(delay) => {
                *cached_otp = None;
                self.rate_limits += 1;
                if self.rate_limits > self.config.max_rate_limit_retries {
                    return Err(RegistryError::RateLimitExhausted {
                        operation: self.operation.clone(),
                        attempts: self.config.max_rate_limit_retries,
                    });
                }
                Ok(InteractiveAction::WaitAndRetry(
                    delay.unwrap_or(self.config.default_rate_limit_delay),
                ))
            }
            InteractiveReply::OtpRequired(urls) => {
                *cached_otp = None;
                self.otp_attempts += 1;
                if self.otp_attempts > self.config.max_otp_attempts {
                    return Err(RegistryError::OtpAttemptsExhausted {
                        operation: self.operation.clone(),
                        attempts: self.config.max_otp_attempts,
                    });
                }
                Ok(InteractiveAction::ResolveOtp(urls))
            }
        }
    }
}

/// Template-method driver that executes one interactive registry operation
/// through [`InteractiveStepMachine`], delegating transport (`call`), browser
/// OTP resolution (`resolve_otp`), and rate-limit waiting (`sleep`) to the
/// caller.
///
/// # Errors
///
/// Propagates errors from `call`, `resolve_otp`, or retry exhaustion.
pub fn run_interactive_step<T, Call, ResolveOtp, Sleep>(
    operation: &str,
    config: SessionRetryConfig,
    cached_otp: &mut Option<String>,
    mut call: Call,
    mut resolve_otp: ResolveOtp,
    mut sleep: Sleep,
) -> anyhow::Result<T>
where
    Call: FnMut(Option<&str>) -> anyhow::Result<InteractiveReply<T>>,
    ResolveOtp: FnMut(&str, &WebAuthUrls) -> anyhow::Result<String>,
    Sleep: FnMut(Duration),
{
    let mut machine = InteractiveStepMachine::new(operation, config);
    loop {
        let otp = cached_otp.take();
        let reply = call(otp.as_deref())?;
        match machine.on_reply(cached_otp, reply)? {
            InteractiveAction::Complete(value) => return Ok(value),
            InteractiveAction::WaitAndRetry(delay) => sleep(delay),
            InteractiveAction::ResolveOtp(urls) => {
                let fresh = resolve_otp(operation, &urls)?;
                *cached_otp = Some(fresh);
            }
        }
    }
}

/// Whether a matching trusted-publisher entry already exists on the registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryMatch {
    /// An entry for this repository and workflow already exists.
    Present,
    /// No matching entry exists yet.
    Missing,
}

/// Whether the package currently enforces trusted-publishing-only mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenPublishState {
    /// Registry allows static token publishes.
    TokensAllowed,
    /// Registry already restricts publishing to trusted OIDC or does not
    /// expose a separate toggle.
    TrustedOnlyOrUnsupported,
}

/// Requested trusted-only enforcement policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnforcementRequest {
    /// Enable trusted-publishing-only when supported and currently off.
    Enforce,
    /// Leave the trusted-publishing-only flag unchanged.
    Skip,
}

/// Whether reconciliation executes writes or previews only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconcileMode {
    /// Preview only; send no `POST` or `PATCH`.
    DryRun,
    /// Apply mutations to the registry.
    Apply,
}

/// Pure sans-IO decision produced by [`plan_trust_step`] for any registry
/// (`crates.io` or `npm`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustPlan {
    /// Matching entry and enforcement policy already satisfy target state.
    AlreadySet,
    /// Dry-run preview: would create the entry (and enforce if needed).
    WouldAdd,
    /// Dry-run preview: entry exists, would enable trusted-only enforcement.
    WouldEnforce,
    /// Existing entries already reached the registry's hard limit.
    AtLimit {
        /// Number of existing entries.
        count: usize,
        /// Registry entry cap.
        limit: usize,
    },
    /// Create the missing entry, then enforce trusted-only when requested.
    Create {
        /// Whether to enforce trusted-only right after creation.
        then_enforce: EnforcementRequest,
    },
    /// Matching entry already exists; only enable trusted-only enforcement.
    EnforceOnly,
}

/// Decide the exact next trust reconciliation action from pure registry state
/// with zero I/O, shared by both crates.io and npm.
#[must_use]
#[bok::builder(const)]
pub const fn plan_trust_step(
    matched: EntryMatch,
    existing_count: usize,
    entry_limit: Option<usize>,
    token_state: TokenPublishState,
    enforcement: EnforcementRequest,
    mode: ReconcileMode,
) -> TrustPlan {
    let needs_enforce = matches!(
        (enforcement, token_state),
        (
            EnforcementRequest::Enforce,
            TokenPublishState::TokensAllowed
        )
    );
    match matched {
        EntryMatch::Present => {
            if !needs_enforce {
                TrustPlan::AlreadySet
            } else if matches!(mode, ReconcileMode::DryRun) {
                TrustPlan::WouldEnforce
            } else {
                TrustPlan::EnforceOnly
            }
        }
        EntryMatch::Missing => {
            if let Some(limit) = entry_limit
                && existing_count >= limit
            {
                return TrustPlan::AtLimit {
                    count: existing_count,
                    limit,
                };
            }
            if matches!(mode, ReconcileMode::DryRun) {
                TrustPlan::WouldAdd
            } else {
                let then_enforce = if needs_enforce {
                    EnforcementRequest::Enforce
                } else {
                    EnforcementRequest::Skip
                };
                TrustPlan::Create { then_enforce }
            }
        }
    }
}

#[cfg(test)]
mod tests;
