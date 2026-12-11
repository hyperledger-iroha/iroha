#[test]
fn malformed_multisig_bundle_shapes_have_stable_rejection_code() {
    for error in [
        TransactionSignatureError::UnexpectedMultisigSignatures,
        TransactionSignatureError::NonCanonicalMultisigSignatures,
    ] {
        assert_eq!(
            AcceptedTransaction::signature_rejection_code(&error),
            Ok(SignatureRejectionCode::MalformedSignature),
        );
    }
}
#[test]
fn authority_witness_errors_have_the_codes_of_the_account_id_spec() {
    // `specs/account_id_commitment.md` section 4, code table.
    for (error, code) in [
        (
            TransactionSignatureError::ProtocolAuthority,
            SignatureRejectionCode::UnsupportedAuthority,
        ),
        (
            TransactionSignatureError::AuthorityWitnessMismatch,
            SignatureRejectionCode::AuthorityWitnessMismatch,
        ),
        (
            TransactionSignatureError::MalformedAuthorityWitness("diagnostic".to_owned()),
            SignatureRejectionCode::MalformedSignature,
        ),
        (
            TransactionSignatureError::AuthorityPolicyMismatch,
            SignatureRejectionCode::AuthorityWitnessMismatch,
        ),
    ] {
        assert_eq!(
            AcceptedTransaction::signature_rejection_code(&error),
            Ok(code),
            "{error:?}"
        );
    }
    assert_eq!(
        SignatureRejectionCode::AuthorityWitnessMismatch.as_str(),
        "PRTRY:TX_AUTHORITY_WITNESS_MISMATCH"
    );
    assert_eq!(
        SignatureRejectionCode::UnsupportedAuthority.as_str(),
        "PRTRY:TX_UNSUPPORTED_AUTHORITY"
    );
}
#[test]
fn malformed_domain_shape_errors_have_stable_rejection_code() {
    for error in [
        TransactionSignatureError::GenesisDomainNotAllowed,
        TransactionSignatureError::GenesisDomainRequired,
    ] {
        assert_eq!(
            AcceptedTransaction::signature_rejection_code(&error),
            Ok(SignatureRejectionCode::MalformedSignature),
        );
    }
}
