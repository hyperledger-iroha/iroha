use super::*;
#[test]
fn unsigned_scaffold_rejects_alias_even_when_body_asserts_a_signer() {
    let selector = MultisigAccountSelectorDto {
        multisig_account_id: None,
        multisig_account_alias: Some("treasury@universal".to_owned()),
    };
    let error = reject_unverified_multisig_alias_selector(&selector).unwrap_err();
    assert!(matches!(
        error,
        Error::AppForbidden {
            code: "multisig_alias_signature_required",
            ..
        }
    ));
}
