package main

import rego.v1

deny contains msg if {
	some name, job in input.jobs
	some step in job.steps
	run := step.run
	is_string(run)
	normalized := replace(run, "\r\n", "\n")
	joined := replace(normalized, "\\\n", "")
	some line in split(joined, "\n")
	regex.match(`(^|[[:space:]])mise[[:space:]][^;&|]*\brun[[:space:]][^;&|]*\bver[[:space:]]+--`, line)
	msg := sprintf("%s: mise run ver -- is mise's separator; use mise run ver <verb>", [name])
}

is_reusable_release_workflow if {
	input.on.workflow_call
	input.jobs.plan
	input.jobs.publish
}

has_crates_io_oidc_step if {
	some step in input.jobs.publish.steps
	startswith(object.get(step, "uses", ""), "rust-lang/crates-io-auth-action@")
}

has_publish_step if {
	some step in input.jobs.publish.steps
	object.get(step, "id", "") == "publish"
}

has_plan_crates_io_guard if {
	some step in input.jobs.plan.steps
	object.get(step, "if", "") == "steps.plan.outputs.crates-io == ''"
}

deny contains msg if {
	is_reusable_release_workflow
	inputs := object.get(input.on.workflow_call, "inputs", {})
	some removed in {"publish-new", "bootstrap"}
	object.get(inputs, removed, null) != null
	msg := sprintf("release workflow must not declare removed input %q", [removed])
}

deny contains msg if {
	is_reusable_release_workflow
	inputs := object.get(input.on.workflow_call, "inputs", {})
	entry := object.get(inputs, "crates-io-trusted-publishing", {})
	object.get(entry, "default", null) != true
	msg := "release workflow must default crates-io-trusted-publishing to true"
}

deny contains msg if {
	is_reusable_release_workflow
	inputs := object.get(input.on.workflow_call, "inputs", {})
	entry := object.get(inputs, "allow-static-registry-token", {})
	object.get(entry, "default", null) != false
	msg := "release workflow must default allow-static-registry-token to false"
}

deny contains msg if {
	is_reusable_release_workflow
	not object.get(object.get(input.jobs.plan, "outputs", {}), "crates-io", null)
	msg := "release workflow plan job must export crates-io output"
}

deny contains msg if {
	is_reusable_release_workflow
	not has_plan_crates_io_guard
	msg := "release workflow plan job must fail fast when steps.plan.outputs.crates-io is empty"
}

deny contains msg if {
	is_reusable_release_workflow
	not has_crates_io_oidc_step
	msg := "release workflow publish job must include rust-lang/crates-io-auth-action"
}

deny contains msg if {
	is_reusable_release_workflow
	some step in input.jobs.publish.steps
	startswith(object.get(step, "uses", ""), "rust-lang/crates-io-auth-action@")
	object.get(step, "if", "") != "inputs.crates-io-trusted-publishing && needs.plan.outputs.crates-io == 'true'"
	msg := "release workflow crates.io OIDC step must gate on inputs.crates-io-trusted-publishing && needs.plan.outputs.crates-io == 'true'"
}

deny contains msg if {
	is_reusable_release_workflow
	some step in input.jobs.publish.steps
	startswith(object.get(step, "uses", ""), "rust-lang/crates-io-auth-action@")
	object.get(step, "continue-on-error", false) != true
	msg := "release workflow crates.io OIDC step must set continue-on-error: true so all-new crates can still stage"
}

deny contains msg if {
	is_reusable_release_workflow
	not has_publish_step
	msg := "release workflow publish job must include a step with id: publish"
}

deny contains msg if {
	is_reusable_release_workflow
	some step in input.jobs.publish.steps
	object.get(step, "id", "") == "publish"
	step_env := object.get(step, "env", {})
	object.get(step_env, "VERCTL_STAGE_MISSING", "") != "true"
	msg := "release workflow Publish step must set VERCTL_STAGE_MISSING to \"true\""
}

deny contains msg if {
	is_reusable_release_workflow
	some step in input.jobs.publish.steps
	object.get(step, "id", "") == "publish"
	step_env := object.get(step, "env", {})
	some removed_env in {"VERCTL_NEW", "VERCTL_BOOTSTRAP"}
	object.get(step_env, removed_env, null) != null
	msg := sprintf("release workflow Publish step must not set %s", [removed_env])
}

deny contains msg if {
	is_reusable_release_workflow
	some step in input.jobs.publish.steps
	object.get(step, "id", "") == "publish"
	step_env := object.get(step, "env", {})
	object.get(step_env, "VERCTL_ALLOW_STATIC_REGISTRY_TOKEN", "") != "${{ inputs.allow-static-registry-token }}"
	msg := "release workflow Publish step must forward VERCTL_ALLOW_STATIC_REGISTRY_TOKEN from inputs.allow-static-registry-token"
}

deny contains msg if {
	is_reusable_release_workflow
	some step in input.jobs.publish.steps
	object.get(step, "id", "") == "publish"
	step_env := object.get(step, "env", {})
	object.get(step_env, "VERCTL_REGISTRY_TOKEN", "") != "${{ secrets.registry-token }}"
	msg := "release workflow Publish step must forward VERCTL_REGISTRY_TOKEN from secrets.registry-token"
}
