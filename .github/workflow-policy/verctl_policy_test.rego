package verctl_policy_test

import data.verctl_policy
import rego.v1

valid_release_workflow := {
	"on": {
		"workflow_call": {
			"inputs": {
				"crates-io-trusted-publishing": {"type": "boolean", "default": true},
				"allow-static-registry-token": {"type": "boolean", "default": false},
			},
		},
	},
	"jobs": {
		"plan": {
			"outputs": {"crates-io": "${{ steps.plan.outputs.crates-io }}"},
			"steps": [
				{"id": "plan", "run": "ver status --github-output \"$GITHUB_OUTPUT\""},
				{"if": "steps.plan.outputs.crates-io == ''", "run": "exit 1"},
			],
		},
		"publish": {
			"steps": [
				{
					"id": "crates-io",
					"if": "inputs.crates-io-trusted-publishing && needs.plan.outputs.crates-io == 'true'",
					"continue-on-error": true,
					"uses": "rust-lang/crates-io-auth-action@3268eb413133e2960fa4ae0e963ca76380c54cd9",
				},
				{
					"id": "publish",
					"env": {
						"VERCTL_STAGE_MISSING": "true",
						"VERCTL_ALLOW_STATIC_REGISTRY_TOKEN": "${{ inputs.allow-static-registry-token }}",
						"VERCTL_REGISTRY_TOKEN": "${{ secrets.registry-token }}",
					},
					"run": "ver release",
				},
			],
		},
	},
}

valid_publish_action := {
	"name": "verctl release",
	"inputs": {"config": {"default": ""}},
	"runs": {
		"using": "composite",
		"steps": [{
			"shell": "bash",
			"env": {
				"VERCTL_CONFIG": "${{ inputs.config }}",
				"VERCTL_DEFAULT_BRANCH": "${{ github.event.repository.default_branch }}",
			},
			"run": "exec ver release",
		}],
	},
}

deny_release(wf) := result if {
	result := verctl_policy.deny_verctl with input as wf
		with data.workflow_roots as ["/repo"]
		with data.conftest.file as {"dir": "/repo/.github/workflows", "name": "release.yml"}
}

deny_action(path_dir, doc) := result if {
	result := verctl_policy.deny_verctl with input as doc
		with data.workflow_roots as ["/repo"]
		with data.conftest.file as {"dir": path_dir, "name": "action.yml"}
}

test_valid_release_workflow_passes if {
	count(deny_release(valid_release_workflow)) == 0
}

test_oidc_step_without_continue_on_error_is_denied if {
	bad := json.patch(valid_release_workflow, [
		{"op": "remove", "path": "/jobs/publish/steps/0/continue-on-error"},
	])
	"release workflow crates.io OIDC step must set continue-on-error: true so all-new crates can still stage" in deny_release(bad)
}

test_publish_step_without_stage_missing_is_denied if {
	bad := json.patch(valid_release_workflow, [
		{"op": "replace", "path": "/jobs/publish/steps/1/env/VERCTL_STAGE_MISSING", "value": "false"},
	])
	"release workflow Publish step must set VERCTL_STAGE_MISSING to \"true\"" in deny_release(bad)
}

test_allow_static_registry_token_default_true_is_denied if {
	bad := json.patch(valid_release_workflow, [
		{"op": "replace", "path": "/on/workflow_call/inputs/allow-static-registry-token/default", "value": true},
	])
	"release workflow must default allow-static-registry-token to false" in deny_release(bad)
}

test_missing_plan_crates_io_guard_is_denied if {
	bad := json.patch(valid_release_workflow, [
		{"op": "remove", "path": "/jobs/plan/steps/1"},
	])
	"release workflow plan job must fail fast when steps.plan.outputs.crates-io is empty" in deny_release(bad)
}

test_valid_publish_action_passes if {
	count(deny_action("/repo/actions/publish", valid_publish_action)) == 0
}

test_publish_action_with_git_fetch_or_wrong_verb_is_denied if {
	bad := json.patch(valid_publish_action, [
		{"op": "replace", "path": "/runs/steps/0/run", "value": "git fetch && exec ver release"},
	])
	"actions/publish/action.yml: publish action must not run git fetch; ver release owns fetching" in deny_action("/repo/actions/publish", bad)
	"actions/publish/action.yml: step run must be bare \"exec ver release\", got \"git fetch && exec ver release\"" in deny_action("/repo/actions/publish", bad)
}

test_publish_action_missing_default_branch_is_denied if {
	bad := json.patch(valid_publish_action, [
		{"op": "remove", "path": "/runs/steps/0/env/VERCTL_DEFAULT_BRANCH"},
	])
	"actions/publish/action.yml: step must pass VERCTL_DEFAULT_BRANCH" in deny_action("/repo/actions/publish", bad)
}

test_action_with_non_empty_config_default_is_denied if {
	bad := json.patch(valid_publish_action, [
		{"op": "replace", "path": "/inputs/config/default", "value": ".config/ver.toml"},
	])
	"actions/publish/action.yml: inputs.config.default must be \"\" so ver owns config discovery (for exec ver release)" in deny_action("/repo/actions/publish", bad)
}
