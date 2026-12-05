#!/usr/bin/env nu
#MISE description="Create or update one deduplicated operator-assigned GitHub Issue"
#USAGE flag "--repo <repo>" required=#true env="WATCH_REPO" help="GitHub repository in owner/name form"
#USAGE flag "--marker <marker>" required=#true env="WATCH_MARKER" help="HTML comment marker used to deduplicate open issues"
#USAGE flag "--title <title>" required=#true env="WATCH_TITLE" help="Issue title"
#USAGE flag "--intro <intro>" required=#true env="WATCH_INTRO" help="Opening summary line for the issue body"
#USAGE flag "--report <path>" env="WATCH_REPORT_PATH" default="" help="Optional path to a JSON report embedded in the issue body"
#USAGE flag "--run-url <url>" required=#true env="WATCH_RUN_URL" help="Workflow run URL linked in the issue body"
#USAGE flag "--assignee <login>" env="WATCH_ASSIGNEE" default="any-victor" help="GitHub login assigned to receive native email notifications"
#USAGE flag "--fail-message <msg>" env="WATCH_FAIL_MESSAGE" default="" help="If non-empty, exit non-zero with this message after upserting the issue"

mut sections = [
    $env.usage_marker
    $env.usage_intro
    ""
    $"- **Workflow run:** ($env.usage_run_url)"
]
if not ($env.usage_report | is-empty) and ($env.usage_report | path exists) {
    let report_body = (open --raw $env.usage_report | str trim)
    $sections = ($sections | append ["" "```json" $report_body "```"])
}
let body = ($sections | str join (char nl))

let open_issues = (
    ^gh api --paginate --slurp $"repos/($env.usage_repo)/issues?state=open&per_page=100"
    | from json
    | flatten
    | where {|item| ($item.pull_request? == null) and (($item.body? | default "") | str contains $env.usage_marker) }
)

let payload = ({
    title: $env.usage_title
    body: $body
    assignees: [$env.usage_assignee]
} | to json --raw)

if ($open_issues | is-empty) {
    $payload | ^gh api --method POST $"repos/($env.usage_repo)/issues" --input - | ignore
} else {
    let number = ($open_issues | first | get number)
    $payload | ^gh api --method PATCH $"repos/($env.usage_repo)/issues/($number)" --input - | ignore
}

if not ($env.usage_fail_message | is-empty) {
    error make { msg: $env.usage_fail_message }
}
