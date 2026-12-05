#!/usr/bin/env nu
#MISE description="Classify a registry OpenAPI contract report and write workflow outputs"
#USAGE include file="watch.usage.kdl"
#USAGE use "report"
#USAGE use "outage"
#USAGE flag "--ecosystem <ecosystem>" required=#true env="WATCH_ECOSYSTEM" help="Registry ecosystem name (npm or crates-io)"
#USAGE flag "--verify-outcome <outcome>" env="WATCH_VERIFY_OUTCOME" default="unknown" help="Outcome of the preceding verify step"

def write-output [key: string, value: string] {
    if ("GITHUB_OUTPUT" in $env) and not ($env.GITHUB_OUTPUT | is-empty) {
        $"($key)=($value)\n" | save --append $env.GITHUB_OUTPUT
    }
}

if not ($env.usage_report | path exists) {
    error make {
        msg: $"($env.usage_ecosystem) contract check did not write ($env.usage_report) \(outcome: ($env.usage_verify_outcome)\)"
    }
}

let parsed = (open $env.usage_report)
let status = ($parsed.status? | default "unknown")
let detail = ($parsed.detail? | default "")
let title = $"Investigate ($env.usage_ecosystem) OpenAPI contract drift"
let ledger = if ("tasks.yaml" | path exists) { open --raw tasks.yaml } else { "" }
let already_queued = ($status == "drift") and ($ledger | str contains $title)
let queue_drift = ($status == "drift") and (not $already_queued)

write-output "status" $status
write-output "queue_drift" ($queue_drift | into string)

mut lines = [
    $"### ($env.usage_ecosystem) OpenAPI 3.1 contract"
    ""
    $"- **Status:** `($status)`"
]
if not ($detail | is-empty) {
    $lines = ($lines | append ["" "```text" $detail "```"])
}
let summary = (($lines | str join (char nl)) + (char nl))
if ("GITHUB_STEP_SUMMARY" in $env) and not ($env.GITHUB_STEP_SUMMARY | is-empty) {
    $summary | save --append $env.GITHUB_STEP_SUMMARY
}

if $status == "outage" and $env.usage_fail_on_outage == "true" {
    error make {
        msg: $"($env.usage_ecosystem) upstream outage recorded and fail_on_outage was requested."
    }
}
