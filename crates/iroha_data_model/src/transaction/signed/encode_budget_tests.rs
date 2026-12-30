//! Verification under an exhausted encode-work budget defers instead of
//! panicking (review round 3A, finding 7; `specs/account_id_commitment.md`
//! section 9.4, unit B5).

use super::wire_v1_test_support as support;
use super::{
    EncodeRefusal, SealedTransactionCommitmentPayload, SignedSealedTransactionCommitment,
    TransactionSignatureError, compute_sealed_transaction_commitment,
    try_compute_sealed_transaction_commitment,
};
use iroha_crypto::{Algorithm, KeyPair};

/// Run `verify` inside a bounded encode-work scope that refuses its first
/// codec operation, as Core's metered block preparation can, and return what
/// it returned.
fn under_an_exhausted_budget<T>(verify: impl FnOnce() -> T) -> T {
    let exhausted = norito::core::EncodeWorkLimits {
        max_frame_bytes: usize::MAX,
        max_byte_visits: usize::MAX,
        max_operations: 0,
        max_depth: usize::MAX,
    };
    let mut outcome = None;
    let _ = norito::core::with_bounded_encode_work(exhausted, || {
        outcome = Some(verify());
        Ok(())
    });
    outcome.expect("the verifier ran inside the scope")
}

#[test]
fn single_and_multisig_verification_defer_when_the_message_cannot_be_encoded() {
    for profile in ["advance", "multisig-a"] {
        let signed = support::signed(profile);
        signed
            .verify_signature()
            .expect("the fixture verifies with an allowance");
        assert_eq!(
            under_an_exhausted_budget(|| signed.verify_signature()),
            Err(TransactionSignatureError::MessageUnencoded(
                EncodeRefusal::EncodeWork
            )),
            "{profile}"
        );
    }
}

#[test]
fn a_sealed_commitment_and_its_recomputation_defer_under_an_exhausted_budget() {
    let signed = support::signed("advance");
    let keypair = KeyPair::from_seed(vec![0x91; 32], Algorithm::Ed25519);
    let network = *signed.network_id().unwrap();
    let salt = [0xA5; 32];
    let commitment = compute_sealed_transaction_commitment(&network, &signed, salt, 42);
    assert_eq!(
        try_compute_sealed_transaction_commitment(&network, &signed, salt, 42),
        Ok(commitment)
    );
    assert_eq!(
        under_an_exhausted_budget(|| {
            try_compute_sealed_transaction_commitment(&network, &signed, salt, 42)
        }),
        Err(EncodeRefusal::EncodeWork)
    );
    let sealed = SignedSealedTransactionCommitment::sign(
        SealedTransactionCommitmentPayload::new(
            network,
            signed.authority().clone(),
            commitment,
            10,
            42,
            None,
        ),
        keypair.private_key(),
    );
    sealed
        .verify_signature()
        .expect("the commitment verifies with an allowance");
    assert_eq!(
        under_an_exhausted_budget(|| sealed.verify_signature()),
        Err(TransactionSignatureError::MessageUnencoded(
            EncodeRefusal::EncodeWork
        ))
    );
}

#[test]
fn an_encode_refusal_is_local_only_for_exhausted_work_or_memory() {
    let other = || norito::Error::LengthMismatch;
    // Outside a scope nothing is metered, so an error is the value's.
    assert_eq!(
        EncodeRefusal::classify(&other()),
        EncodeRefusal::NoCanonicalEncoding
    );
    assert_eq!(
        under_an_exhausted_budget(|| EncodeRefusal::classify(&other())),
        EncodeRefusal::EncodeWork
    );
    // An audited source refuses with `NonCanonicalEncoding` under a scope too.
    assert_eq!(
        under_an_exhausted_budget(|| {
            EncodeRefusal::classify(&norito::Error::NonCanonicalEncoding)
        }),
        EncodeRefusal::NoCanonicalEncoding
    );
    assert_eq!(
        EncodeRefusal::classify(&norito::Error::AllocationFailed { bytes: 64 }),
        EncodeRefusal::Allocation
    );
    assert!(EncodeRefusal::Allocation.is_local());
    assert!(EncodeRefusal::EncodeWork.is_local());
    assert!(!EncodeRefusal::NoCanonicalEncoding.is_local());
}
