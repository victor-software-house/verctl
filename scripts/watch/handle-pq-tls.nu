#!/usr/bin/env nu
#MISE description="Classify a post-quantum TLS probe report and write workflow outputs"
#USAGE include file="watch.usage.kdl"
#USAGE use "report"
#USAGE use "outage"
#USAGE flag "--probe-outcome <outcome>" env="WATCH_PROBE_OUTCOME" default="unknown" help="Outcome of the preceding probe step"

def write-output [key: string, value: string] {
    if ("GITHUB_OUTPUT" in $env) and not ($env.GITHUB_OUTPUT | is-empty) {
        $"($key)=($value)\n" | save --append $env.GITHUB_OUTPUT
    }
}

if not ($env.usage_report | path exists) {
    error make {
        msg: $"PQ TLS probe did not write ($env.usage_report) \(outcome: ($env.usage_probe_outcome)\)"
    }
}

let parsed = (open $env.usage_report)
let promoted = ($parsed.promoted? | default [])
let regressed = ($parsed.regressed? | default [])
let outages = ($parsed.outages? | default [])

let promoted_csv = ($promoted | str join ", ")
let regressed_csv = ($regressed | str join ", ")
let has_promoted = not ($promoted | is-empty)
let has_regressed = not ($regressed | is-empty)
let has_outages = not ($outages | is-empty)

let ledger = if ("tasks.yaml" | path exists) { open --raw tasks.yaml } else { "" }
let already_queued = $has_regressed and ($ledger | str contains $"PQ TLS regression: ($regressed_csv)")
let queue_regression = $has_regressed and (not $already_queued)

write-output "has_promoted" ($has_promoted | into string)
write-output "has_regressed" ($has_regressed | into string)
write-output "queue_regression" ($queue_regression | into string)
write-output "has_outages" ($has_outages | into string)
write-output "promoted_csv" $promoted_csv
write-output "regressed_csv" $regressed_csv

let outage_hosts = ($outages | each {|entry| $entry.host } | str join ", ")
let summary = ([
    "### Post-quantum TLS capability probe"
    ""
    $"- **Promoted to strict_pq:** (if $has_promoted { $promoted_csv } else { 'none' })"
    $"- **Strict PQ regressions:** (if $has_regressed { $regressed_csv } else { 'none' })"
    $"- **Transient outages \(ignored\):** (if $has_outages { $outage_hosts } else { 'none' })"
] | str join (char nl)) + (char nl)
if ("GITHUB_STEP_SUMMARY" in $env) and not ($env.GITHUB_STEP_SUMMARY | is-empty) {
    $summary | save --append $env.GITHUB_STEP_SUMMARY
}

if (not $has_regressed) and $has_outages and $env.usage_fail_on_outage == "true" {
    error make {
        msg: "Transient PQ TLS probe outage recorded and fail_on_outage was requested."
    }
}
