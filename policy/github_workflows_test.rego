package main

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
				{"id": "plan", "run": "mise run ver status --github-output \"$GITHUB_OUTPUT\""},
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
					"run": "verctl release",
				},
			],
		},
	},
}

test_valid_release_workflow_passes if {
	count(deny) == 0 with input as valid_release_workflow
}

test_removed_publish_new_input_is_denied if {
	bad := object.union(valid_release_workflow, {
		"on": {"workflow_call": {"inputs": {"publish-new": {"type": "boolean", "default": false}}}},
	})
	"release workflow must not declare removed input \"publish-new\"" in deny with input as bad
}

test_removed_bootstrap_input_is_denied if {
	bad := object.union(valid_release_workflow, {
		"on": {"workflow_call": {"inputs": {"bootstrap": {"type": "boolean", "default": false}}}},
	})
	"release workflow must not declare removed input \"bootstrap\"" in deny with input as bad
}

test_oidc_step_without_continue_on_error_is_denied if {
	bad := json.patch(valid_release_workflow, [
		{"op": "remove", "path": "/jobs/publish/steps/0/continue-on-error"},
	])
	"release workflow crates.io OIDC step must set continue-on-error: true so all-new crates can still stage" in deny with input as bad
}

test_publish_step_without_stage_missing_is_denied if {
	bad := json.patch(valid_release_workflow, [
		{"op": "replace", "path": "/jobs/publish/steps/1/env/VERCTL_STAGE_MISSING", "value": "false"},
	])
	"release workflow Publish step must set VERCTL_STAGE_MISSING to \"true\"" in deny with input as bad
}

test_publish_step_setting_verctl_new_is_denied if {
	bad := json.patch(valid_release_workflow, [
		{"op": "add", "path": "/jobs/publish/steps/1/env/VERCTL_NEW", "value": "true"},
	])
	"release workflow Publish step must not set VERCTL_NEW" in deny with input as bad
}

test_allow_static_registry_token_default_true_is_denied if {
	bad := json.patch(valid_release_workflow, [
		{"op": "replace", "path": "/on/workflow_call/inputs/allow-static-registry-token/default", "value": true},
	])
	"release workflow must default allow-static-registry-token to false" in deny with input as bad
}

test_missing_plan_crates_io_guard_is_denied if {
	bad := json.patch(valid_release_workflow, [
		{"op": "remove", "path": "/jobs/plan/steps/1"},
	])
	"release workflow plan job must fail fast when steps.plan.outputs.crates-io is empty" in deny with input as bad
}
