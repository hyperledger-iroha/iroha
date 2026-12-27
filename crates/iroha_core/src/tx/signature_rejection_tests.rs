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
/// A signed message with no canonical encoding is a malformed signature every node refuses;
/// this node's own refusal to encode it (a failed allocation or an exhausted encode-work
/// allowance) defers before any code is asked, at admission and in every owner that shares
/// `signature_deferral` (`specs/account_id_commitment.md` section 9.4, B5).
#[test]
fn an_unencoded_signed_message_defers_unless_it_has_no_canonical_encoding() {
    use iroha_data_model::transaction::signed::EncodeRefusal;
    let completed = TransactionSignatureError::MessageUnencoded(EncodeRefusal::NoCanonicalEncoding);
    assert_eq!(
        AcceptedTransaction::signature_rejection_code(&completed),
        Ok(SignatureRejectionCode::MalformedSignature),
    );
    assert_eq!(signature_deferral(&completed), None);
    let (authority, keypair) = gen_ed25519_account();
    let tx = TransactionBuilder::new(
        test_network_id(),
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "unencoded message".into())])
    .sign(keypair.private_key());
    match AcceptedTransaction::signature_admission_failure(&tx, &completed) {
        AcceptTransactionFail::SignatureVerification(failure) => {
            assert_eq!(failure.code(), SignatureRejectionCode::MalformedSignature);
        }
        other => ::std::panic!("no canonical encoding is a completed refusal: {other:?}"),
    }
    for (refusal, deferral) in [
        (
            EncodeRefusal::Allocation,
            ivm::error::ExecutionDeferral::AllocationUnavailable,
        ),
        (
            EncodeRefusal::EncodeWork,
            ivm::error::ExecutionDeferral::ActiveMemoryCapacity,
        ),
    ] {
        let local = TransactionSignatureError::MessageUnencoded(refusal);
        assert_eq!(signature_deferral(&local), Some(deferral), "{refusal:?}");
        let failure = AcceptedTransaction::signature_admission_failure(&tx, &local);
        assert_eq!(
            failure,
            AcceptTransactionFail::MessageUnencoded(deferral),
            "{refusal:?}"
        );
        match execution_attempt_from_admission_failure(failure) {
            ExecutionAttemptError::Deferred(cause) => assert_eq!(cause.reason(), deferral),
            ExecutionAttemptError::Rejected(reason) => {
                ::std::panic!("{refusal:?} is this node's refusal: {reason:?}")
            }
        }
    }
}
