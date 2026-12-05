# verctl-specific workflow and composite-action invariants.
# Shared workflow/action checks (pins, permissions, macOS signing, mise_pins,
# jactionlint YAML/action syntax and shellcheck) live in actions/policy/ and
# templates; only verctl's own release.yml and actions/* contracts live here.
package verctl_policy

import data.workflow_lib as lib
import rego.v1

is_reusable_release_workflow if {
	lib.is_workflow
	is_object(lib.triggers)
	lib.triggers.workflow_call
	lib.jobs.plan
	lib.jobs.publish
}

has_crates_io_oidc_step if {
	some step in object.get(lib.jobs.publish, "steps", [])
	startswith(object.get(step, "uses", ""), "rust-lang/crates-io-auth-action@")
}

has_publish_step if {
	some step in object.get(lib.jobs.publish, "steps", [])
	object.get(step, "id", "") == "publish"
}

has_plan_crates_io_guard if {
	some step in object.get(lib.jobs.plan, "steps", [])
	object.get(step, "if", "") == "steps.plan.outputs.crates-io == ''"
}

finding contains {"msg": "release workflow must default crates-io-trusted-publishing to true"} if {
	is_reusable_release_workflow
	inputs := object.get(lib.triggers.workflow_call, "inputs", {})
	entry := object.get(inputs, "crates-io-trusted-publishing", {})
	object.get(entry, "default", null) != true
}

finding contains {"msg": "release workflow must default allow-static-registry-token to false"} if {
	is_reusable_release_workflow
	inputs := object.get(lib.triggers.workflow_call, "inputs", {})
	entry := object.get(inputs, "allow-static-registry-token", {})
	object.get(entry, "default", null) != false
}

finding contains {"msg": "release workflow plan job must export crates-io output"} if {
	is_reusable_release_workflow
	not object.get(object.get(lib.jobs.plan, "outputs", {}), "crates-io", null)
}

finding contains {"msg": "release workflow plan job must fail fast when steps.plan.outputs.crates-io is empty"} if {
	is_reusable_release_workflow
	not has_plan_crates_io_guard
}

finding contains {"msg": "release workflow publish job must include rust-lang/crates-io-auth-action"} if {
	is_reusable_release_workflow
	not has_crates_io_oidc_step
}

finding contains {"msg": "release workflow crates.io OIDC step must gate on inputs.crates-io-trusted-publishing && needs.plan.outputs.crates-io == 'true'"} if {
	is_reusable_release_workflow
	some step in object.get(lib.jobs.publish, "steps", [])
	startswith(object.get(step, "uses", ""), "rust-lang/crates-io-auth-action@")
	object.get(step, "if", "") != "inputs.crates-io-trusted-publishing && needs.plan.outputs.crates-io == 'true'"
}

finding contains {"msg": "release workflow crates.io OIDC step must set continue-on-error: true so all-new crates can still stage"} if {
	is_reusable_release_workflow
	some step in object.get(lib.jobs.publish, "steps", [])
	startswith(object.get(step, "uses", ""), "rust-lang/crates-io-auth-action@")
	object.get(step, "continue-on-error", false) != true
}

finding contains {"msg": "release workflow publish job must include a step with id: publish"} if {
	is_reusable_release_workflow
	not has_publish_step
}

finding contains {"msg": "release workflow Publish step must set VERCTL_STAGE_MISSING to \"true\""} if {
	is_reusable_release_workflow
	some step in object.get(lib.jobs.publish, "steps", [])
	object.get(step, "id", "") == "publish"
	step_env := object.get(step, "env", {})
	object.get(step_env, "VERCTL_STAGE_MISSING", "") != "true"
}

finding contains {"msg": "release workflow Publish step must forward VERCTL_ALLOW_STATIC_REGISTRY_TOKEN from inputs.allow-static-registry-token"} if {
	is_reusable_release_workflow
	some step in object.get(lib.jobs.publish, "steps", [])
	object.get(step, "id", "") == "publish"
	step_env := object.get(step, "env", {})
	object.get(step_env, "VERCTL_ALLOW_STATIC_REGISTRY_TOKEN", "") != "${{ inputs.allow-static-registry-token }}"
}

finding contains {"msg": "release workflow Publish step must forward VERCTL_REGISTRY_TOKEN from secrets.registry-token"} if {
	is_reusable_release_workflow
	some step in object.get(lib.jobs.publish, "steps", [])
	object.get(step, "id", "") == "publish"
	step_env := object.get(step, "env", {})
	object.get(step_env, "VERCTL_REGISTRY_TOKEN", "") != "${{ secrets.registry-token }}"
}

# Composite actions ship bare `exec ver <verb>` with settings in VERCTL_* env vars.
expected_action_verb := {
	"actions/version-pr/action.yml": "exec ver version --pr",
	"actions/publish/action.yml": "exec ver release",
	"actions/asset/action.yml": "exec ver release asset",
}

finding contains {"msg": msg} if {
	lib.is_composite_action
	verb := expected_action_verb[lib.file_path]
	object.get(lib.workflow, ["inputs", "config", "default"], null) != ""
	msg := sprintf("%s: inputs.config.default must be \"\" so ver owns config discovery (for %s)", [lib.file_path, verb])
}

finding contains {"msg": msg} if {
	lib.is_composite_action
	expected_action_verb[lib.file_path]
	count(lib.composite_steps) != 1
	msg := sprintf("%s: composite action must have exactly one step, got %d", [lib.file_path, count(lib.composite_steps)])
}

finding contains {"msg": msg} if {
	lib.is_composite_action
	verb := expected_action_verb[lib.file_path]
	count(lib.composite_steps) == 1
	actual := trim_space(object.get(lib.composite_steps[0], "run", ""))
	actual != verb
	msg := sprintf("%s: step run must be bare %q, got %q", [lib.file_path, verb, actual])
}

finding contains {"msg": msg} if {
	lib.is_composite_action
	expected_action_verb[lib.file_path]
	count(lib.composite_steps) == 1
	object.get(lib.composite_steps[0], ["env", "VERCTL_CONFIG"], "") != "${{ inputs.config }}"
	msg := sprintf("%s: step must pass VERCTL_CONFIG from inputs.config", [lib.file_path])
}

finding contains {"msg": "actions/publish/action.yml: step must pass VERCTL_DEFAULT_BRANCH"} if {
	lib.is_composite_action
	lib.file_path == "actions/publish/action.yml"
	count(lib.composite_steps) == 1
	object.get(lib.composite_steps[0], ["env", "VERCTL_DEFAULT_BRANCH"], "") == ""
}

finding contains {"msg": "actions/publish/action.yml: publish action must not run git fetch; ver release owns fetching"} if {
	lib.is_composite_action
	lib.file_path == "actions/publish/action.yml"
	some step in lib.composite_steps
	contains(object.get(step, "run", ""), "git fetch")
}

finding contains {"msg": "actions/publish/action.yml: GitHub git HTTPS does not accept Bearer auth"} if {
	lib.is_composite_action
	lib.file_path == "actions/publish/action.yml"
	some step in lib.composite_steps
	contains(lower(object.get(step, "run", "")), "bearer")
}

deny_verctl contains msg if some msg in lib.denied("verctl", finding)

warn_verctl contains msg if some msg in lib.warned("verctl", finding)
