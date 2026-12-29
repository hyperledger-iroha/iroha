use super::adaptive_faucet_pow_extra_bits;
#[test]
fn adaptive_faucet_pow_extra_bits_scales_and_caps() {
    assert_eq!(adaptive_faucet_pow_extra_bits(0, 4, 6), 0);
    assert_eq!(adaptive_faucet_pow_extra_bits(3, 4, 6), 0);
    assert_eq!(adaptive_faucet_pow_extra_bits(4, 4, 6), 1);
    assert_eq!(adaptive_faucet_pow_extra_bits(12, 4, 6), 3);
    assert_eq!(adaptive_faucet_pow_extra_bits(999, 4, 6), 6);
    assert_eq!(adaptive_faucet_pow_extra_bits(10, 0, 6), 0);
    assert_eq!(adaptive_faucet_pow_extra_bits(10, 4, 0), 0);
}
#[test]
fn faucet_invalid_request_returns_specific_app_error() {
    let err = super::faucet_invalid_request("invalid account id literal");
    match err {
        crate::Error::AppQueryValidation { code, message } => {
            assert_eq!(code, "invalid_account_id");
            assert_eq!(message, "invalid account id literal");
        }
        other => panic!("unexpected error variant: {other:?}"),
    }
}
#[test]
fn onboarding_error_metadata_classifies_noncanonical_account_id() {
    let (code, hint) = super::onboarding_error_metadata(
        "account_id must use the canonical domainless representation",
    );
    assert_eq!(code, "noncanonical_account_id");
    assert!(hint.is_some());
}
#[test]
fn onboarding_error_metadata_classifies_disallowed_permission() {
    let (code, hint) = super::onboarding_error_metadata(
        "requested permission is not in account_onboarding.additional_permissions",
    );
    assert_eq!(code, "requested_permission_not_allowed");
    assert!(hint.is_some());
}
#[test]
fn onboarding_invalid_request_preserves_structured_code() {
    let err = super::onboarding_invalid_request("invalid canonical account_id");
    match err {
        crate::Error::AccountOnboardingValidation { code, hint, .. } => {
            assert_eq!(code, "invalid_account_id");
            assert!(hint.is_some());
        }
        other => panic!("unexpected error variant: {other:?}"),
    }
}
