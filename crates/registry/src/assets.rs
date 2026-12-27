//! Embedded static assets for `verctl-registry`.

/// Post-quantum TLS 1.3 (`X25519MLKEM768`) host capability ledger kept current
/// by `.github/workflows/pq-tls-watch.yml`.
#[cfg(test)]
pub(crate) const PQ_TLS_HOSTS_TOML: &str = include_str!("http/tls/hosts.toml");
