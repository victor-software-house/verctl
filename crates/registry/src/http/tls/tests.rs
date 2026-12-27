use insta::assert_snapshot;
use rstest::rstest;

use super::*;
use crate::assets::PQ_TLS_HOSTS_TOML;

fn host_set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|host| (*host).to_owned()).collect()
}

#[test]
fn embedded_ledger_contains_verified_pq_and_legacy_hosts() {
    let ledger = PqHostLedger::embedded();
    assert_eq!(
        ledger.strict_pq,
        host_set(&[
            "crates.io",
            "fulcio.sigstage.dev",
            "fulcio.sigstore.dev",
            "index.crates.io",
            "raw.githubusercontent.com",
            "rekor.sigstage.dev",
            "rekor.sigstore.dev",
            "staging.crates.io",
        ])
    );
    assert_eq!(
        ledger.legacy_fallback,
        host_set(&[
            "api.github.com",
            "github.com",
            "npm.pkg.github.com",
            "registry.npmjs.org",
        ])
    );
    assert!(ledger.strict_pq.is_disjoint(&ledger.legacy_fallback));
}

#[test]
fn extra_strict_hosts_promotes_legacy_host() {
    let ledger = PqHostLedger::embedded().with_extra_strict(Some("registry.npmjs.org, custom.dev"));
    assert_eq!(
        ledger.legacy_fallback,
        host_set(&["api.github.com", "github.com", "npm.pkg.github.com"])
    );
    assert!(ledger.strict_pq.is_disjoint(&ledger.legacy_fallback));
    assert_eq!(
        classify_url(
            "https://registry.npmjs.org/@acme%2fpkg",
            PqPolicy::StrictForCapable,
            &ledger
        ),
        TlsDecision::StrictPq {
            host: "registry.npmjs.org".to_owned()
        }
    );
    assert_eq!(
        classify_url(
            "https://custom.dev/pkg",
            PqPolicy::StrictForCapable,
            &ledger
        ),
        TlsDecision::StrictPq {
            host: "custom.dev".to_owned()
        }
    );
}

#[rstest]
#[case::unset(None, PqPolicy::StrictForCapable, "strict-for-capable")]
#[case::canonical_default(
    Some("strict-for-capable"),
    PqPolicy::StrictForCapable,
    "strict-for-capable"
)]
#[case::canonical_strict_all(Some("strict-all"), PqPolicy::StrictAll, "strict-all")]
#[case::yes(Some("yes"), PqPolicy::StrictAll, "strict-all")]
#[case::strict(Some("  STRICT  "), PqPolicy::StrictAll, "strict-all")]
#[case::allow_legacy(Some("allow-legacy"), PqPolicy::AllowLegacy, "allow-legacy")]
#[case::no(Some("no"), PqPolicy::AllowLegacy, "allow-legacy")]
fn policy_parses_env(
    #[case] raw: Option<&str>,
    #[case] expected: PqPolicy,
    #[case] expected_display: &str,
) {
    assert_eq!(PqPolicy::parse_env(raw), expected);
    assert_eq!(expected.to_string(), expected_display);
    assert_eq!(expected.as_str(), expected_display);
}

#[rstest]
#[case::unset(None, PqWarnings::Default, "default")]
#[case::verbose(Some("  VERBOSE "), PqWarnings::Verbose, "verbose")]
#[case::silence(Some("silence"), PqWarnings::Silence, "silence")]
#[case::age_silence(Some("SILENCE_I_KNOW_ITS_NOT_SAFE"), PqWarnings::Silence, "silence")]
fn warnings_parse_env(
    #[case] raw: Option<&str>,
    #[case] expected: PqWarnings,
    #[case] expected_display: &str,
) {
    assert_eq!(PqWarnings::parse_env(raw), expected);
    assert_eq!(expected.to_string(), expected_display);
    assert_eq!(expected.as_str(), expected_display);
}

#[test]
fn classify_url_enforces_strict_pq_on_capable_hosts_and_warns_on_legacy() {
    let ledger = PqHostLedger::embedded();
    assert_eq!(
        classify_url("http://127.0.0.1:8080/pkg", PqPolicy::StrictAll, ledger),
        TlsDecision::PlainHttp
    );
    assert_eq!(
        classify_url("https://localhost:8443/pkg", PqPolicy::StrictAll, ledger),
        TlsDecision::PlainHttp
    );
    assert_eq!(
        classify_url("https://[::1]:8443/pkg", PqPolicy::StrictAll, ledger),
        TlsDecision::PlainHttp
    );
    assert_eq!(
        classify_url(
            "https://127.registry.example/pkg",
            PqPolicy::StrictAll,
            ledger
        ),
        TlsDecision::StrictPq {
            host: "127.registry.example".to_owned()
        }
    );
    assert_eq!(
        classify_url("not a valid url", PqPolicy::StrictAll, ledger),
        TlsDecision::PlainHttp
    );
    assert_eq!(
        classify_url(
            "https://crates.io/api/v1/crates",
            PqPolicy::StrictForCapable,
            ledger
        ),
        TlsDecision::StrictPq {
            host: "crates.io".to_owned()
        }
    );
    assert_eq!(
        classify_url(
            "https://registry.npmjs.org/@acme%2fpkg",
            PqPolicy::StrictForCapable,
            ledger
        ),
        TlsDecision::HybridWithFallback {
            host: "registry.npmjs.org".to_owned(),
            origin: HostOrigin::KnownLegacy,
        }
    );
    assert_eq!(
        classify_url(
            "https://registry.npmjs.org/@acme%2fpkg",
            PqPolicy::StrictAll,
            ledger
        ),
        TlsDecision::StrictPq {
            host: "registry.npmjs.org".to_owned()
        }
    );
    assert_eq!(
        classify_url(
            "https://crates.io/api/v1/crates",
            PqPolicy::AllowLegacy,
            ledger
        ),
        TlsDecision::HybridWithFallback {
            host: "crates.io".to_owned(),
            origin: HostOrigin::Unlisted,
        }
    );
}

#[test]
fn fallback_warnings_match_age_style_snapshots() {
    assert_eq!(
        format_fallback_warning(
            "registry.npmjs.org",
            HostOrigin::KnownLegacy,
            PqWarnings::Silence
        ),
        None
    );
    let default_msg = format_fallback_warning(
        "registry.npmjs.org",
        HostOrigin::KnownLegacy,
        PqWarnings::Default,
    )
    .expect("default warning");
    assert_snapshot!(
        default_msg,
        @"verctl: warning: registry.npmjs.org may negotiate non-post-quantum TLS fallback; set VERCTL_PQC_REQUIRED=yes to block or VERCTL_PQC_WARNINGS=silence to hide"
    );
    let verbose_msg = format_fallback_warning(
        "registry.npmjs.org",
        HostOrigin::KnownLegacy,
        PqWarnings::Verbose,
    )
    .expect("verbose warning");
    assert_snapshot!("fallback_warning_known_legacy_verbose", verbose_msg);
    let unlisted_msg = format_fallback_warning(
        "custom.registry.example",
        HostOrigin::Unlisted,
        PqWarnings::Verbose,
    )
    .expect("unlisted warning");
    assert_snapshot!("fallback_warning_unlisted_verbose", unlisted_msg);
}

#[test]
fn tls_client_configs_and_factory_build_cleanly() {
    let _embedded = PqHostLedger::try_embedded().expect("embedded hosts.toml parses");
    let _strict = strict_pq_tls_config().expect("strict PQ rustls config");
    let _hybrid = hybrid_pq_tls_config().expect("hybrid PQ rustls config");
    let _http = http_client_for_url("http://127.0.0.1:9999", Duration::from_secs(5))
        .expect("plain http client");
    let _pq = http_client_for_url("https://crates.io/api/v1", Duration::from_secs(5))
        .expect("strict pq https client");
    let _legacy = http_client_for_url("https://registry.npmjs.org/pkg", Duration::from_secs(5))
        .expect("hybrid pq https client");

    let bad_toml = PqHostLedger::parse("[strict_pq").unwrap_err();
    assert_ne!(format!("{bad_toml:#}"), "");
    let missing_section =
        probe::update_hosts_toml("[other]\n", PqHostLedger::embedded()).unwrap_err();
    assert_snapshot!(
        format!("{missing_section:#}"),
        @"missing [strict_pq].hosts array in hosts.toml"
    );
}

#[test]
fn probe_report_classifies_promotions_regressions_and_outages_and_updates_toml() {
    use super::probe::{HostPqProbe, OutageEntry, PqProbeReport, update_hosts_toml};

    let ledger = PqHostLedger::embedded();
    let (report, next) = PqProbeReport::classify(
        ledger,
        [
            ("registry.npmjs.org", HostPqProbe::PqSupported),
            (
                "crates.io",
                HostPqProbe::ClassicalOnly {
                    detail: "alert 40".to_owned(),
                },
            ),
            (
                "api.github.com",
                HostPqProbe::Outage {
                    detail: "timed out".to_owned(),
                },
            ),
        ],
    );
    assert_eq!(report.promoted, vec!["registry.npmjs.org"]);
    assert_eq!(report.regressed, vec!["crates.io"]);
    assert_eq!(
        report.outages,
        vec![OutageEntry {
            host: "api.github.com".to_owned(),
            detail: "timed out".to_owned(),
        }]
    );
    assert_eq!(
        next.legacy_fallback,
        host_set(&["api.github.com", "github.com", "npm.pkg.github.com"])
    );
    assert!(next.strict_pq.is_disjoint(&next.legacy_fallback));

    let updated = update_hosts_toml(PQ_TLS_HOSTS_TOML, &next).expect("update hosts.toml");
    let reparsed = PqHostLedger::parse(&updated).expect("reparse updated hosts.toml");
    assert_eq!(reparsed, next);
    assert_eq!(
        update_hosts_toml(PQ_TLS_HOSTS_TOML, ledger).expect("round-trip hosts.toml"),
        PQ_TLS_HOSTS_TOML
    );
}

#[test]
fn probe_ledger_with_retries_non_pq_and_write_probe_outputs_updates_files() {
    use std::collections::BTreeMap;

    use serde_json::{Value, json};
    use verctl_test_support::Suite;

    use super::probe::{HostPqProbe, probe_ledger_with};

    let ledger = PqHostLedger::embedded();
    let mut attempts: BTreeMap<String, usize> = BTreeMap::new();
    let mut sleeps = 0_usize;
    let (report, updated) = probe_ledger_with(
        ledger,
        |_| sleeps += 1,
        |host| {
            let count = attempts.entry(host.to_owned()).or_insert(0);
            *count += 1;
            if host == "crates.io" && *count == 1 {
                return Ok(HostPqProbe::ClassicalOnly {
                    detail: "transient blip".to_owned(),
                });
            }
            if host == "registry.npmjs.org" {
                return Ok(HostPqProbe::PqSupported);
            }
            if ledger.strict_pq.contains(host) {
                Ok(HostPqProbe::PqSupported)
            } else {
                Ok(HostPqProbe::ClassicalOnly {
                    detail: "classical".to_owned(),
                })
            }
        },
    )
    .expect("probe ledger");

    assert_eq!(report.promoted, vec!["registry.npmjs.org"]);
    assert_eq!(report.regressed, Vec::<String>::new());
    assert_eq!(attempts["crates.io"], 2);
    assert!(sleeps >= 1);

    let suite = Suite::new("pq-tls-probe-outputs");
    let dir = suite.scenario("apply");
    let hosts_file = dir.file("hosts.toml", PQ_TLS_HOSTS_TOML);
    let report_file = dir.path().join("nested/report.json");
    report.write_json(&report_file).expect("write probe report");
    updated.update_file(&hosts_file).expect("update hosts.toml");
    let persisted = dir.read("hosts.toml");
    assert_eq!(PqHostLedger::parse(&persisted).expect("reparse"), updated);
    let saved_json = dir.read("nested/report.json");
    let parsed_json: Value = serde_json::from_str(&saved_json).expect("json");
    assert_eq!(parsed_json["promoted"], json!(["registry.npmjs.org"]));
}

#[tokio::test]
async fn probe_url_with_classifies_supported_and_outage_against_local_mock() {
    use tokio::task::spawn_blocking;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::probe::{HostPqProbe, probe_url_with};

    let server = MockServer::start().await;
    Mock::given(method("HEAD"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&server)
        .await;

    let ok_url = format!("{}/", server.uri());
    let plain = Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .expect("client");
    let ok_client = plain.clone();
    let supported = spawn_blocking(move || probe_url_with(&ok_url, &ok_client, &ok_client))
        .await
        .expect("join")
        .expect("probe supported");
    assert_eq!(supported, HostPqProbe::PqSupported);

    let bad_client = plain.clone();
    let outage =
        spawn_blocking(move || probe_url_with("http://127.0.0.1:1/", &bad_client, &bad_client))
            .await
            .expect("join")
            .expect("probe outage");
    assert!(
        matches!(outage, HostPqProbe::Outage { detail: _ }),
        "expected Outage, got {outage:?}"
    );
}

#[test]
#[ignore = "probes live HTTPS endpoints for TLS 1.3 X25519MLKEM768 support"]
fn live_pq_tls_host_ledger_check() {
    use std::env;
    use std::path::PathBuf;

    use super::probe::run_probe_from_env;

    let hosts_path = env::var_os("VERCTL_PQ_HOSTS_PATH")
        .map_or_else(|| PathBuf::from("src/http/tls/hosts.toml"), PathBuf::from);
    let report = run_probe_from_env(&hosts_path).expect("probe PQ host ledger");
    let json = serde_json::to_string_pretty(&report).expect("serialize report");
    assert!(
        report.regressed.is_empty(),
        "strict PQ host regression detected: {json}"
    );
}

#[test]
fn cached_tls_configs_reuse_initialized_values() {
    let first_strict = cached_strict_pq_tls_config().expect("first strict config");
    let second_strict = cached_strict_pq_tls_config().expect("cached strict config");
    assert!(
        Arc::ptr_eq(
            first_strict.crypto_provider(),
            second_strict.crypto_provider(),
        ),
        "strict PQ TLS config must reuse cached CryptoProvider Arc"
    );

    let first_hybrid = cached_hybrid_pq_tls_config().expect("first hybrid config");
    let second_hybrid = cached_hybrid_pq_tls_config().expect("cached hybrid config");
    assert!(
        Arc::ptr_eq(
            first_hybrid.crypto_provider(),
            second_hybrid.crypto_provider(),
        ),
        "hybrid PQ TLS config must reuse cached CryptoProvider Arc"
    );
}
