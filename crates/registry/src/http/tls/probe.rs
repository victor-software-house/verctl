//! Live post-quantum TLS capability probing and format-preserving
//! `hosts.toml` ledger updates via `toml_edit` for the daily `pq-tls-watch`
//! workflow.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;
use std::{env, fs, thread};

use anyhow::{Context as _, Result};
use serde::Serialize;
use toml_edit::{Array, DocumentMut, Item, Value};

use super::{PqHostLedger, hybrid_pq_tls_config, strict_pq_tls_config};
use crate::{block, user_agent};

/// Probe outcome for one HTTPS host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum HostPqProbe {
    /// Host completed a TLS 1.3 handshake using only `X25519MLKEM768` or
    /// `SECP256R1MLKEM768`.
    PqSupported,
    /// Strict PQ handshake failed while classical hybrid TLS succeeded.
    ClassicalOnly {
        /// Strict PQ handshake error detail.
        detail: String,
    },
    /// Both strict PQ and classical fallback failed (transient network outage).
    Outage {
        /// Transport error detail.
        detail: String,
    },
}

/// Aggregated diff between the declared [`PqHostLedger`] and live host probes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PqProbeReport {
    /// Hosts in `legacy_fallback` that now negotiate `X25519MLKEM768` and
    /// should be promoted to `strict_pq`.
    pub promoted: Vec<String>,
    /// Hosts in `strict_pq` that regressed to classical-only TLS.
    pub regressed: Vec<String>,
    /// Hosts unreachable across retries (transient outage; no ledger change).
    pub outages: Vec<OutageEntry>,
}

/// One transient outage recorded during a PQ probe run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OutageEntry {
    /// Hostname that failed to connect.
    pub host: String,
    /// Transport error detail.
    pub detail: String,
}

impl PqProbeReport {
    /// Pure sans-IO classification of probe outcomes against `ledger`, also
    /// returning the updated ledger with promoted hosts moved to `strict_pq`.
    #[must_use]
    pub fn classify<'a>(
        ledger: &PqHostLedger,
        probes: impl IntoIterator<Item = (&'a str, HostPqProbe)>,
    ) -> (Self, PqHostLedger) {
        let mut promoted = Vec::new();
        let mut regressed = Vec::new();
        let mut outages = Vec::new();
        let mut next = ledger.clone();

        for (host, probe) in probes {
            match probe {
                HostPqProbe::PqSupported => {
                    if ledger.legacy_fallback.contains(host) {
                        promoted.push(host.to_owned());
                        next.legacy_fallback.remove(host);
                        next.strict_pq.insert(host.to_owned());
                    }
                }
                HostPqProbe::ClassicalOnly { detail: _ } => {
                    if ledger.strict_pq.contains(host) {
                        regressed.push(host.to_owned());
                    }
                }
                HostPqProbe::Outage { detail } => {
                    outages.push(OutageEntry {
                        host: host.to_owned(),
                        detail,
                    });
                }
            }
        }
        promoted.sort();
        regressed.sort();
        (
            Self {
                promoted,
                regressed,
                outages,
            },
            next,
        )
    }

    /// Serialize this probe report as pretty JSON and write it to `path`,
    /// creating missing parent directories first.
    ///
    /// # Errors
    ///
    /// Returns an error if serialization, directory creation, or writing fails.
    pub fn write_json(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(self).context("serialize PQ probe report")?;
        fs::write(path, json).with_context(|| format!("write {}", path.display()))
    }
}

/// Rewrite `[strict_pq].hosts` and `[legacy_fallback].hosts` in `raw` via
/// `toml_edit`, preserving all comments, table ordering, and array formatting.
///
/// # Errors
///
/// Returns an error if `raw` is malformed TOML or missing either `hosts` array.
pub fn update_hosts_toml(raw: &str, ledger: &PqHostLedger) -> Result<String> {
    let mut doc: DocumentMut = raw.parse().context("parse tls/hosts.toml")?;
    replace_host_array(&mut doc, "strict_pq", &ledger.strict_pq)?;
    replace_host_array(&mut doc, "legacy_fallback", &ledger.legacy_fallback)?;
    Ok(doc.to_string())
}

fn replace_host_array(
    doc: &mut DocumentMut,
    section: &str,
    hosts: &BTreeSet<String>,
) -> Result<()> {
    let array = doc
        .get_mut(section)
        .and_then(Item::as_table_mut)
        .and_then(|table| table.get_mut("hosts"))
        .and_then(Item::as_array_mut)
        .with_context(|| format!("missing [{section}].hosts array in hosts.toml"))?;
    let item_decor = array.get(0).map_or_default(|first| first.decor().clone());
    let trailing = array.trailing().clone();
    let trailing_comma = array.trailing_comma();

    let mut replacement = Array::new();
    for host in hosts {
        let mut entry = Value::from(host.as_str());
        *entry.decor_mut() = item_decor.clone();
        replacement.push_formatted(entry);
    }
    replacement.set_trailing(trailing);
    replacement.set_trailing_comma(trailing_comma);
    *array = replacement;
    Ok(())
}

/// Probe a single HTTPS host with `strict_pq_tls_config()`, falling back to
/// `hybrid_pq_tls_config()` only to distinguish classical-only peers from
/// transient network outages.
///
/// # Errors
///
/// Returns an error if local TLS client initialization fails.
pub fn probe_host_pq(host: &str, timeout: Duration) -> Result<HostPqProbe> {
    let url = format!("https://{host}/");
    let strict_client = reqwest::Client::builder()
        .user_agent(user_agent())
        .timeout(timeout)
        .use_preconfigured_tls(strict_pq_tls_config()?)
        .build()?;
    let hybrid_client = reqwest::Client::builder()
        .user_agent(user_agent())
        .timeout(timeout)
        .use_preconfigured_tls(hybrid_pq_tls_config()?)
        .build()?;
    probe_url_with(&url, &strict_client, &hybrid_client)
}

pub(crate) fn probe_url_with(
    url: &str,
    strict_client: &reqwest::Client,
    hybrid_client: &reqwest::Client,
) -> Result<HostPqProbe> {
    let url = url.to_owned();
    let strict = strict_client.clone();
    let hybrid = hybrid_client.clone();
    block(async move {
        match strict.head(&url).send().await {
            Ok(_) => Ok(HostPqProbe::PqSupported),
            Err(strict_err) if strict_err.is_timeout() => Ok(HostPqProbe::Outage {
                detail: strict_err.to_string(),
            }),
            Err(strict_err) => match hybrid.head(&url).send().await {
                Ok(_) => Ok(HostPqProbe::ClassicalOnly {
                    detail: strict_err.to_string(),
                }),
                Err(hybrid_err) => Ok(HostPqProbe::Outage {
                    detail: format!("{strict_err}; classical fallback also failed: {hybrid_err}"),
                }),
            },
        }
    })
}

/// Probe every host declared in `ledger` with up to 3 bounded attempts on
/// transient outages or single-attempt handshake blips, returning the
/// classified [`PqProbeReport`] and updated [`PqHostLedger`].
///
/// # Errors
///
/// Returns an error if local TLS client initialization fails.
pub fn probe_ledger(
    ledger: &PqHostLedger,
    timeout: Duration,
) -> Result<(PqProbeReport, PqHostLedger)> {
    probe_ledger_with(
        ledger,
        |attempt| {
            thread::sleep(Duration::from_secs(
                2_u64.pow(u32::try_from(attempt).unwrap_or(0)),
            ));
        },
        |host| probe_host_pq(host, timeout),
    )
}

pub(crate) fn probe_ledger_with<S, P>(
    ledger: &PqHostLedger,
    mut sleep_on_attempt: S,
    mut probe_host: P,
) -> Result<(PqProbeReport, PqHostLedger)>
where
    S: FnMut(u64),
    P: FnMut(&str) -> Result<HostPqProbe>,
{
    let all_hosts: Vec<&str> = ledger
        .strict_pq
        .iter()
        .chain(ledger.legacy_fallback.iter())
        .map(String::as_str)
        .collect();
    let mut results = Vec::with_capacity(all_hosts.len());
    for host in all_hosts {
        let mut last = HostPqProbe::Outage {
            detail: "not attempted".to_owned(),
        };
        for attempt in 0..3_u64 {
            last = probe_host(host)?;
            if matches!(last, HostPqProbe::PqSupported) {
                break;
            }
            if attempt < 2 {
                sleep_on_attempt(attempt);
            }
        }
        results.push((host, last));
    }
    Ok(PqProbeReport::classify(ledger, results))
}

impl PqHostLedger {
    /// Rewrite an existing `hosts.toml` file at `path` in place using
    /// `toml_edit`, preserving comments and formatting.
    ///
    /// # Errors
    ///
    /// Returns an error if reading, updating, or writing `path` fails.
    pub fn update_file(&self, path: &Path) -> Result<()> {
        let current =
            fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
        let rendered = update_hosts_toml(&current, self)?;
        fs::write(path, rendered).with_context(|| format!("update {}", path.display()))
    }
}

/// Run [`run_probe_from_env`] against this crate's checked-in
/// `src/http/tls/hosts.toml` ledger.
///
/// # Errors
///
/// Returns the same errors as [`run_probe_from_env`].
#[cfg(test)]
pub(crate) fn run_embedded_probe_from_env() -> Result<PqProbeReport> {
    let hosts_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/http/tls/hosts.toml");
    run_probe_from_env(&hosts_path)
}

/// Persist a JSON probe report when `VERCTL_PQ_REPORT_PATH` is set and rewrite
/// `hosts_path` in place via `toml_edit` when `VERCTL_PQ_APPLY=1` and
/// promotions were discovered.
///
/// # Errors
///
/// Returns an error if probing, serializing, or writing files fails.
pub fn run_probe_from_env(hosts_path: &Path) -> Result<PqProbeReport> {
    let ledger = PqHostLedger::try_embedded()?;
    let (report, updated) = probe_ledger(ledger, Duration::from_secs(10))?;
    if let Ok(path) = env::var("VERCTL_PQ_REPORT_PATH")
        && !path.is_empty()
    {
        report.write_json(Path::new(&path))?;
    }
    if env::var("VERCTL_PQ_APPLY").as_deref() == Ok("1") && !report.promoted.is_empty() {
        updated.update_file(hosts_path)?;
    }
    Ok(report)
}
