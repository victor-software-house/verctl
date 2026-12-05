#!/usr/bin/env nu
#MISE description="Select registry contract matrix entries for the active GitHub event"
#USAGE flag "--event <event>" env="WATCH_EVENT" default="" help="GitHub event name (schedule or workflow_dispatch)"
#USAGE flag "--schedule <cron>" env="WATCH_SCHEDULE" default="" help="Triggered cron expression for schedule events"
#USAGE flag "--ecosystem <ecosystem>" env="WATCH_ECOSYSTEM" default="all" help="Requested ecosystem for manual dispatch (all, npm, crates-io)"

let all = [
    { ecosystem: "npm", task: "npm:contract", cron: "23 7 * * *" }
    { ecosystem: "crates-io", task: "crates-io:contract", cron: "17 7 * * 1" }
]

let selected = if $env.usage_event == "schedule" {
    $all | where cron == $env.usage_schedule
} else if $env.usage_ecosystem != "" and $env.usage_ecosystem != "all" {
    $all | where ecosystem == $env.usage_ecosystem
} else {
    $all
}

let matrix = ({ include: $selected } | to json --raw)
if ("GITHUB_OUTPUT" in $env) and not ($env.GITHUB_OUTPUT | is-empty) {
    $"matrix=($matrix)\n" | save --append $env.GITHUB_OUTPUT
} else {
    print $matrix
}
