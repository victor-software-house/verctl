use insta::assert_snapshot;
use rstest::rstest;

use super::*;

fn sample_urls() -> WebAuthUrls {
    WebAuthUrls {
        login: "https://registry.example/auth".to_owned(),
        done: "https://registry.example/done".to_owned(),
    }
}

#[test]
fn interactive_step_machine_evicts_otp_on_rate_limit_and_401() {
    let config = SessionRetryConfig::default()
        .with_max_otp_attempts(2)
        .with_max_rate_limit_retries(2)
        .with_default_rate_limit_delay(Duration::from_secs(7));
    let mut machine = InteractiveStepMachine::new("npm publish @acme/web@1.0.0", config);
    let mut otp = Some("stale-otp".to_owned());

    let act1 = machine
        .on_reply(&mut otp, InteractiveReply::<()>::RateLimited(None))
        .expect("first 429 retries");
    assert_eq!(
        act1,
        InteractiveAction::WaitAndRetry(Duration::from_secs(7))
    );
    assert_eq!(otp, None, "429 must clear one-time OTP");

    otp = Some("old-otp".to_owned());
    let act2 = machine
        .on_reply(&mut otp, InteractiveReply::<()>::OtpRequired(sample_urls()))
        .expect("first 401 requests fresh OTP");
    assert_eq!(act2, InteractiveAction::ResolveOtp(sample_urls()));
    assert_eq!(otp, None, "401 must evict stale OTP before fresh prompt");

    otp = Some("fresh-otp".to_owned());
    let act3 = machine
        .on_reply(&mut otp, InteractiveReply::Ready("ok"))
        .expect("ready completes");
    assert_eq!(act3, InteractiveAction::Complete("ok"));
    assert_eq!(otp, None, "Ready must evict consumed single-use OTP");
}

#[test]
fn interactive_step_machine_reports_exhaustion_with_crisp_messages() {
    let config = SessionRetryConfig::default()
        .with_max_otp_attempts(1)
        .with_max_rate_limit_retries(1)
        .with_default_rate_limit_delay(Duration::from_secs(1));

    let mut otp_machine = InteractiveStepMachine::new("npm publish @acme/web@1.0.0", config);
    let mut otp = None;
    let _ = otp_machine
        .on_reply(&mut otp, InteractiveReply::<()>::OtpRequired(sample_urls()))
        .expect("attempt 1 allowed");
    let otp_err = otp_machine
        .on_reply(&mut otp, InteractiveReply::<()>::OtpRequired(sample_urls()))
        .expect_err("attempt 2 exhausts");
    assert_snapshot!(
        otp_err.to_string(),
        @"npm publish @acme/web@1.0.0: still requires 2FA OTP after 1 approvals"
    );

    let mut rl_machine = InteractiveStepMachine::new("npm trust @acme/web", config);
    let _ = rl_machine
        .on_reply(
            &mut otp,
            InteractiveReply::<()>::RateLimited(Some(Duration::from_secs(2))),
        )
        .expect("retry 1 allowed");
    let rl_err = rl_machine
        .on_reply(&mut otp, InteractiveReply::<()>::RateLimited(None))
        .expect_err("retry 2 exhausts");
    assert_snapshot!(
        rl_err.to_string(),
        @"npm trust @acme/web: rate-limited after 1 retries"
    );
}

#[test]
fn run_interactive_step_template_driver_chains_429_and_401_cleanly() {
    let mut cached_otp = Some("initial-otp".to_owned());
    let mut seen_otps: Vec<Option<String>> = Vec::new();
    let mut slept = Vec::new();
    let mut step = 0_u8;

    let result = run_interactive_step(
        "npm publish @acme/web@1.0.0",
        SessionRetryConfig::default(),
        &mut cached_otp,
        |otp| {
            seen_otps.push(otp.map(str::to_owned));
            step += 1;
            Ok(match step {
                1 => InteractiveReply::RateLimited(Some(Duration::from_secs(3))),
                2 => InteractiveReply::OtpRequired(sample_urls()),
                _ => InteractiveReply::Ready("published"),
            })
        },
        |_op, _urls| Ok("fresh-otp".to_owned()),
        |delay| slept.push(delay),
    )
    .expect("converges after 429 and 401");

    assert_eq!(result, "published");
    assert_eq!(
        seen_otps,
        vec![
            Some("initial-otp".to_owned()),
            None,
            Some("fresh-otp".to_owned()),
        ]
    );
    assert_eq!(slept, vec![Duration::from_secs(3)]);
    assert_eq!(
        cached_otp, None,
        "completed step must clear single-use OTP before the next operation"
    );

    let mut failing_otp = Some("spent-otp".to_owned());
    let err = run_interactive_step::<(), _, _, _>(
        "npm trust @acme/web",
        SessionRetryConfig::default(),
        &mut failing_otp,
        |_| anyhow::bail!("500 registry error"),
        |_op, _urls| panic!("error path does not prompt"),
        |_| panic!("error path does not sleep"),
    )
    .expect_err("propagates call error");
    assert_snapshot!(err.to_string(), @"500 registry error");
    assert_eq!(
        failing_otp, None,
        "failed call must also evict single-use OTP"
    );
}

#[rstest]
#[case::present_and_enforced(
    EntryMatch::Present,
    1,
    Some(5),
    TokenPublishState::TrustedOnlyOrUnsupported,
    EnforcementRequest::Enforce,
    ReconcileMode::Apply,
    TrustPlan::AlreadySet
)]
#[case::present_dry_run_needs_enforce(
    EntryMatch::Present,
    1,
    Some(5),
    TokenPublishState::TokensAllowed,
    EnforcementRequest::Enforce,
    ReconcileMode::DryRun,
    TrustPlan::WouldEnforce
)]
#[case::present_apply_needs_enforce(
    EntryMatch::Present,
    1,
    Some(5),
    TokenPublishState::TokensAllowed,
    EnforcementRequest::Enforce,
    ReconcileMode::Apply,
    TrustPlan::EnforceOnly
)]
#[case::missing_at_limit(
    EntryMatch::Missing,
    5,
    Some(5),
    TokenPublishState::TokensAllowed,
    EnforcementRequest::Enforce,
    ReconcileMode::Apply,
    TrustPlan::AtLimit { count: 5, limit: 5 }
)]
#[case::missing_dry_run(
    EntryMatch::Missing,
    0,
    None,
    TokenPublishState::TrustedOnlyOrUnsupported,
    EnforcementRequest::Skip,
    ReconcileMode::DryRun,
    TrustPlan::WouldAdd
)]
#[case::missing_apply_with_enforce(
    EntryMatch::Missing,
    2,
    Some(5),
    TokenPublishState::TokensAllowed,
    EnforcementRequest::Enforce,
    ReconcileMode::Apply,
    TrustPlan::Create { then_enforce: EnforcementRequest::Enforce }
)]
fn plan_trust_step_covers_crates_io_and_npm_transitions(
    #[case] matched: EntryMatch,
    #[case] count: usize,
    #[case] limit: Option<usize>,
    #[case] token_state: TokenPublishState,
    #[case] enforcement: EnforcementRequest,
    #[case] mode: ReconcileMode,
    #[case] expected: TrustPlan,
) {
    assert_eq!(
        plan_trust_step()
            .matched(matched)
            .existing_count(count)
            .maybe_entry_limit(limit)
            .token_state(token_state)
            .enforcement(enforcement)
            .mode(mode)
            .call(),
        expected
    );
}

#[test]
fn registry_error_messages_are_actionable_and_consistent() {
    let invalid = RegistryError::InvalidPackage {
        package: "@acme/web".to_owned(),
        reason: "marked private: true".to_owned(),
        hint: r#"remove private or set publisher = "none""#.to_owned(),
    };
    assert_snapshot!(
        invalid.to_string(),
        @r#"package "@acme/web": marked private: true; remove private or set publisher = "none""#
    );

    let staged = RegistryError::StageRequired {
        package: "@acme/web".to_owned(),
        version: "1.0.0".to_owned(),
        url: "https://registry.npmjs.org/@acme%2fweb".to_owned(),
    };
    assert_snapshot!(
        staged.to_string(),
        @"npm publish @acme/web@1.0.0 to https://registry.npmjs.org/@acme%2fweb refused (403 E_STAGE_REQUIRED): token or package policy requires staged publishing"
    );

    let refused = RegistryError::Refused {
        operation: "npm trust create".to_owned(),
        package: "@acme/web".to_owned(),
        status: "403 Forbidden".to_owned(),
        detail: "bypass_2fa token refused".to_owned(),
        hint: Some("authenticate interactively with `verctl release trust`".to_owned()),
    };
    assert_snapshot!(
        refused.to_string(),
        @"npm trust create for @acme/web failed: 403 Forbidden: bypass_2fa token refused; authenticate interactively with `verctl release trust`"
    );
}
