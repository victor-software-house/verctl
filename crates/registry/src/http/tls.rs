//! Post-quantum TLS 1.3 (`X25519MLKEM768` / `SECP256R1MLKEM768`) policy and
//! shared `reqwest` client factory for `verctl-registry`.
//!
//! Enforces strict PQ-only TLS 1.3 by default for every host listed under
//! `[strict_pq]` in `tls/hosts.toml`.
//! Hosts in `[legacy_fallback]` (GitHub and npmjs) allow PQ-first classical
//! fallback with a once-per-host `age`-style stderr warning until they enable
//! post-quantum key exchange.
//!
//! Runtime customization mirrors `age-encryption.org/pq-warning`:
//! - `VERCTL_PQC_REQUIRED=yes` (`strict` | `true` | `1`): enforce strict
//!   PQ-only TLS 1.3 on every HTTPS host (zero classical fallback).
//! - `VERCTL_PQC_REQUIRED=allow-legacy` (`no` | `false` | `0`): allow classical
//!   fallback even on `[strict_pq]` hosts (with warnings).
//! - `VERCTL_PQC_WARNINGS=silence` (`silence_i_know_its_not_safe`): hide
//!   classical-fallback warnings.
//! - `VERCTL_PQC_WARNINGS=verbose`: include remediation detail in each warning.
//! - `VERCTL_PQC_STRICT_HOSTS`: optional comma-separated extra hostnames to
//!   enforce strict PQ-only TLS on.

/// Live PQ capability probing and deterministic `hosts.toml` ledger updater.
pub mod probe;

use std::collections::BTreeSet;
use std::io::{self, Write as _};
use std::net::IpAddr;
use std::result::Result as StdResult;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use std::{env, fmt};

use anyhow::{Context, Result, anyhow};
use reqwest::Url;
use rustls::ClientConfig;
use rustls::crypto::aws_lc_rs::{default_provider, kx_group};
use rustls::version::TLS13;
use rustls_platform_verifier::BuilderVerifierExt as _;
use toml_edit::DocumentMut;

use crate::assets::PQ_TLS_HOSTS_TOML;
use crate::user_agent;

/// Environment variable controlling strict PQ enforcement.
pub const PQC_REQUIRED_ENV: &str = "VERCTL_PQC_REQUIRED";

/// Environment variable controlling non-PQ fallback warnings.
pub const PQC_WARNINGS_ENV: &str = "VERCTL_PQC_WARNINGS";

/// Environment variable adding extra comma-separated strict PQ hostnames.
pub const PQC_STRICT_HOSTS_ENV: &str = "VERCTL_PQC_STRICT_HOSTS";

/// Post-quantum TLS enforcement mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PqPolicy {
    /// Enforce strict PQ-only TLS 1.3 on declared PQ-capable hosts and allow
    /// PQ-first classical fallback with stderr warnings on legacy hosts.
    #[default]
    StrictForCapable,
    /// Enforce strict PQ-only TLS 1.3 on every HTTPS host
    /// (`VERCTL_PQC_REQUIRED=yes`).
    StrictAll,
    /// Allow PQ-first classical fallback on every HTTPS host with warnings
    /// (`VERCTL_PQC_REQUIRED=allow-legacy`).
    AllowLegacy,
}

impl PqPolicy {
    /// Parse [`PQC_REQUIRED_ENV`] setting, defaulting to
    /// [`Self::StrictForCapable`].
    #[must_use]
    pub fn parse_env(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("yes" | "strict" | "true" | "1") => Self::StrictAll,
            Some("allow-legacy" | "allow_insecure" | "no" | "false" | "0") => Self::AllowLegacy,
            _ => Self::StrictForCapable,
        }
    }
}

/// Warning verbosity when a connection uses classical TLS fallback.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PqWarnings {
    /// Emit one concise stderr warning per non-PQ host.
    #[default]
    Default,
    /// Emit expanded remediation guidance per non-PQ host.
    Verbose,
    /// Suppress non-PQ fallback warnings (`VERCTL_PQC_WARNINGS=silence`).
    Silence,
}

impl PqWarnings {
    /// Parse [`PQC_WARNINGS_ENV`] setting, defaulting to [`Self::Default`].
    #[must_use]
    pub fn parse_env(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("silence" | "silence_i_know_its_not_safe" | "off" | "0") => Self::Silence,
            Some("verbose") => Self::Verbose,
            _ => Self::Default,
        }
    }
}

/// Parsed declarative host sets from `tls/hosts.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PqHostLedger {
    /// Hostnames verified to negotiate `X25519MLKEM768` and enforced strict.
    pub strict_pq: BTreeSet<String>,
    /// Hostnames known to still require classical TLS fallback.
    pub legacy_fallback: BTreeSet<String>,
}

impl PqHostLedger {
    /// Parse a host capability TOML document (`[strict_pq]` and
    /// `[legacy_fallback]` `hosts` arrays).
    ///
    /// # Errors
    ///
    /// Returns an error if the TOML document is malformed.
    pub fn parse(raw: &str) -> Result<Self> {
        let doc: DocumentMut = raw.parse().context("parse tls/hosts.toml")?;
        let read_section = |section: &str| -> BTreeSet<String> {
            doc.get(section)
                .and_then(|table| table.get("hosts"))
                .and_then(toml_edit::Item::as_array)
                .into_iter()
                .flatten()
                .filter_map(toml_edit::Value::as_str)
                .map(|host| host.trim().to_ascii_lowercase())
                .filter(|host| !host.is_empty())
                .collect()
        };
        Ok(Self {
            strict_pq: read_section("strict_pq"),
            legacy_fallback: read_section("legacy_fallback"),
        })
    }

    /// Return the embedded compiled-in host capability ledger, failing closed
    /// with an error if the embedded TOML is ever malformed.
    ///
    /// # Errors
    ///
    /// Returns an error if the embedded `tls/hosts.toml` fails to parse.
    pub fn try_embedded() -> Result<&'static Self> {
        static LEDGER: OnceLock<StdResult<PqHostLedger, String>> = OnceLock::new();
        LEDGER
            .get_or_init(|| Self::parse(PQ_TLS_HOSTS_TOML).map_err(|err| format!("{err:#}")))
            .as_ref()
            .map_err(|msg| anyhow!("embedded tls/hosts.toml failed to parse: {msg}"))
    }

    /// Return the embedded compiled-in host capability ledger.
    ///
    /// # Panics
    ///
    /// Panics only if the compiled-in `tls/hosts.toml` asset is malformed,
    /// which unit tests catch at build time.
    #[must_use]
    pub fn embedded() -> &'static Self {
        #[expect(
            clippy::expect_used,
            reason = "embedded hosts.toml is validated by unit tests; refusing to downgrade silently on corruption"
        )]
        Self::try_embedded().expect("embedded tls/hosts.toml must be valid TOML")
    }

    /// Merge comma-separated hostnames from `VERCTL_PQC_STRICT_HOSTS` into a
    /// cloned ledger.
    #[must_use]
    pub fn with_extra_strict(&self, raw: Option<&str>) -> Self {
        let mut next = self.clone();
        if let Some(csv) = raw {
            for host in csv
                .split(',')
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .map(str::to_ascii_lowercase)
            {
                next.legacy_fallback.remove(&host);
                next.strict_pq.insert(host);
            }
        }
        next
    }
}

/// Whether an HTTPS host allowing classical TLS fallback is explicitly tracked
/// in `[legacy_fallback]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOrigin {
    /// Listed in `[legacy_fallback]` and probed daily for `X25519MLKEM768`.
    KnownLegacy,
    /// Custom or third-party host not listed in `tls/hosts.toml`.
    Unlisted,
}

/// Sans-IO TLS selection decision for one outbound URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TlsDecision {
    /// Non-HTTPS or loopback test endpoint; no PQ TLS restriction applies.
    PlainHttp,
    /// Enforce strict PQ-only TLS 1.3 (`X25519MLKEM768` / `SECP256R1MLKEM768`).
    StrictPq {
        /// Target hostname.
        host: String,
    },
    /// Prefer PQ hybrid TLS 1.3, allow classical fallback, and warn per
    /// [`PqWarnings`].
    HybridWithFallback {
        /// Target hostname.
        host: String,
        /// Whether `host` is explicitly tracked in `[legacy_fallback]`.
        origin: HostOrigin,
    },
}

/// Classify the exact TLS policy for `url` under `policy` and `ledger` with
/// zero I/O.
#[must_use]
pub fn classify_url(url: &str, policy: PqPolicy, ledger: &PqHostLedger) -> TlsDecision {
    let Ok(parsed) = Url::parse(url) else {
        return TlsDecision::PlainHttp;
    };
    if parsed.scheme() != "https" {
        return TlsDecision::PlainHttp;
    }
    let Some(host) = parsed.host_str().map(str::to_ascii_lowercase) else {
        return TlsDecision::PlainHttp;
    };
    if is_loopback_host(&host) {
        return TlsDecision::PlainHttp;
    }
    let origin = if ledger.legacy_fallback.contains(&host) {
        HostOrigin::KnownLegacy
    } else {
        HostOrigin::Unlisted
    };
    match policy {
        PqPolicy::StrictAll => TlsDecision::StrictPq { host },
        PqPolicy::StrictForCapable if ledger.strict_pq.contains(&host) => {
            TlsDecision::StrictPq { host }
        }
        PqPolicy::AllowLegacy | PqPolicy::StrictForCapable => {
            TlsDecision::HybridWithFallback { host, origin }
        }
    }
}

/// Whether `host` is `localhost` or an IPv4/IPv6 loopback address.
fn is_loopback_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let bare = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(host);
    bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Format an `age`-style stderr warning when `host` permits classical non-PQ
/// TLS fallback, returning `None` when warnings are silenced.
#[must_use]
pub fn format_fallback_warning(
    host: &str,
    origin: HostOrigin,
    warnings: PqWarnings,
) -> Option<String> {
    match warnings {
        PqWarnings::Silence => None,
        PqWarnings::Default => Some(format!(
            "verctl: warning: {host} may negotiate non-post-quantum TLS fallback; set {PQC_REQUIRED_ENV}=yes to block or {PQC_WARNINGS_ENV}=silence to hide"
        )),
        PqWarnings::Verbose => {
            let status = match origin {
                HostOrigin::KnownLegacy => {
                    "tracked as classical-only in verctl-registry http/tls/hosts.toml (probed daily for X25519MLKEM768)"
                }
                HostOrigin::Unlisted => {
                    "not in the verified post-quantum host list (add via VERCTL_PQC_STRICT_HOSTS to require X25519MLKEM768)"
                }
            };
            Some(format!(
                "verctl: warning: {host} may negotiate non-post-quantum TLS fallback ({status}); set {PQC_REQUIRED_ENV}=yes to block or {PQC_WARNINGS_ENV}=silence to hide"
            ))
        }
    }
}

/// Build a `reqwest::Client` for `url` with `timeout`, applying the active
/// post-quantum TLS policy (`StrictPq` vs `HybridWithFallback`) and emitting
/// at most one warning per non-PQ host per process.
///
/// # Errors
///
/// Returns an error if the TLS configuration or HTTP client fails to build.
pub(crate) fn http_client_for_url(url: &str, timeout: Duration) -> Result<reqwest::Client> {
    let policy = PqPolicy::parse_env(env::var(PQC_REQUIRED_ENV).ok().as_deref());
    let warnings = PqWarnings::parse_env(env::var(PQC_WARNINGS_ENV).ok().as_deref());
    let extra = env::var(PQC_STRICT_HOSTS_ENV).ok();
    let ledger = PqHostLedger::try_embedded()?.with_extra_strict(extra.as_deref());
    let decision = classify_url(url, policy, &ledger);
    let mut builder = reqwest::Client::builder()
        .user_agent(user_agent())
        .timeout(timeout);
    match decision {
        TlsDecision::PlainHttp => {}
        TlsDecision::StrictPq { host: _ } => {
            builder = builder.use_preconfigured_tls(cached_strict_pq_tls_config()?);
        }
        TlsDecision::HybridWithFallback { host, origin } => {
            warn_once(&host, origin, warnings);
            builder = builder.use_preconfigured_tls(cached_hybrid_pq_tls_config()?);
        }
    }
    builder.build().context("HTTP client")
}

fn cached_strict_pq_tls_config() -> Result<ClientConfig> {
    static STRICT: OnceLock<StdResult<ClientConfig, String>> = OnceLock::new();
    STRICT
        .get_or_init(|| strict_pq_tls_config().map_err(|err| format!("{err:#}")))
        .as_ref()
        .cloned()
        .map_err(|msg| anyhow!("{msg}"))
}

fn cached_hybrid_pq_tls_config() -> Result<ClientConfig> {
    static HYBRID: OnceLock<StdResult<ClientConfig, String>> = OnceLock::new();
    HYBRID
        .get_or_init(|| hybrid_pq_tls_config().map_err(|err| format!("{err:#}")))
        .as_ref()
        .cloned()
        .map_err(|msg| anyhow!("{msg}"))
}

/// Build a strict PQ-only TLS 1.3 `rustls::ClientConfig` (`X25519MLKEM768` and
/// `SECP256R1MLKEM768` only, zero classical fallback).
///
/// # Errors
///
/// Returns an error if platform root verification or protocol setup fails.
pub fn strict_pq_tls_config() -> Result<ClientConfig> {
    let mut provider = default_provider();
    provider.kx_groups = vec![kx_group::X25519MLKEM768, kx_group::SECP256R1MLKEM768];
    let config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_protocol_versions(&[&TLS13])
        .context("configure strict PQ TLS 1.3")?
        .with_platform_verifier()
        .context("initialize platform TLS verifier for strict PQ")?
        .with_no_client_auth();
    Ok(config)
}

/// Build a hybrid PQ-first `rustls::ClientConfig` (offers `X25519MLKEM768`
/// first, falling back to classical groups only when the peer lacks PQ).
///
/// # Errors
///
/// Returns an error if platform root verification fails.
pub fn hybrid_pq_tls_config() -> Result<ClientConfig> {
    let provider = default_provider();
    let config = ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .context("configure hybrid PQ TLS")?
        .with_platform_verifier()
        .context("initialize platform TLS verifier for hybrid PQ")?
        .with_no_client_auth();
    Ok(config)
}

fn warn_once(host: &str, origin: HostOrigin, warnings: PqWarnings) {
    static WARNED: OnceLock<Mutex<BTreeSet<String>>> = OnceLock::new();
    let Some(line) = format_fallback_warning(host, origin, warnings) else {
        return;
    };
    let seen = WARNED.get_or_init(|| Mutex::new(BTreeSet::new()));
    let should_emit = seen.lock().is_ok_and(|mut set| set.insert(host.to_owned()));
    if should_emit {
        let _ = writeln!(io::stderr(), "{line}");
    }
}

impl fmt::Display for PqPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::StrictForCapable => "strict-for-capable",
            Self::StrictAll => "strict-all",
            Self::AllowLegacy => "allow-legacy",
        })
    }
}

#[cfg(test)]
mod tests;
