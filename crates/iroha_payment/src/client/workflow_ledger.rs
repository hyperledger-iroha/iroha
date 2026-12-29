//! Canonical account and transaction identities for every durable workflow adapter.
use crate::transaction_dispatch_error::TransactionDispatchOutcomeUnknownIdentity as DispatchIdentity;
use crate::workflow::{
    SignedStepTransaction, StepFailure, TransactionIdentityV1, WorkflowBindingV1, WorkflowError,
    WorkflowErrorCode, WorkflowStage, authority_binding_text, local_read_refusal, writer_exhausted,
};
use crate::{Error as SdkError, TransactionSigningError};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::transaction::signed::{EncodeRefusal, TransactionSignatureError};
use iroha_data_model::{
    NetworkId,
    account::{AccountId, address::AccountAddress},
    transaction::{SignedTransaction, TransactionPayload},
};
use iroha_version::codec::DecodeVersioned as _;
use norito::core::encode_work_refusal;

/// Bind an operation to its network and canonical authority independently of address display.
/// # Errors
/// Refuses an authority without a canonical address representation.
pub fn binding_for(
    network: &NetworkId,
    authority: &AccountId,
) -> Result<WorkflowBindingV1, WorkflowError> {
    let address = AccountAddress::from_account_id(authority)
        .and_then(|address| address.canonical_bytes())
        .map_err(|error| {
            WorkflowError::new(
                WorkflowErrorCode::InvalidInput,
                WorkflowStage::Plan,
                format!("the account authority has no canonical address payload: {error}"),
            )
        })?;
    let binding = WorkflowBindingV1 {
        network: network.to_string(),
        authority: authority_binding_text(&address),
    };
    Ok(binding)
}

/// Compute both identifiers of an already materialized transaction. Neither
/// identifier commits to its signature. Use [`verified_identity_of`] for
/// untrusted journal or submission bytes.
///
/// # Panics
/// Panics if the original intent cannot be encoded. Use [`try_identity_of`]
/// when computing the identifier under local resource limits.
#[must_use]
pub fn identity_of(transaction: &SignedTransaction) -> TransactionIdentityV1 {
    DispatchIdentity::for_transaction(transaction).into()
}

impl From<DispatchIdentity> for TransactionIdentityV1 {
    fn from(identity: DispatchIdentity) -> Self {
        Self {
            signed_transaction_hash: *Hash::from(identity.signed_transaction_hash).as_ref(),
            entrypoint_hash: *Hash::from(identity.entrypoint_hash).as_ref(),
        }
    }
}

/// Compute both intent identifiers without asserting authorization.
///
/// # Errors
/// Preserves local encode-work or allocation refusal separately from a
/// transaction with no canonical encoding.
pub fn try_identity_of(
    transaction: &SignedTransaction,
) -> Result<TransactionIdentityV1, StepFailure> {
    try_dispatch_identity(transaction).map(Into::into)
}

fn try_dispatch_identity(transaction: &SignedTransaction) -> Result<DispatchIdentity, StepFailure> {
    DispatchIdentity::try_for_transaction(transaction).map_err(|error| {
        let code = if error.is_local() {
            WorkflowErrorCode::LocalResourceUnavailable
        } else {
            WorkflowErrorCode::NonCanonicalEncoding
        };
        StepFailure::new(code, error.to_string())
    })
}

/// Verify the supplied authorization before deriving the two journal identifiers.
///
/// The signature is excluded from both hashes. Callers must separately bind
/// the transaction payload and resulting identity to their retained request.
///
/// # Errors
/// A local refusal to encode the signed message or its identifier authorizes
/// no dispatch and does not establish a bad signature.
pub fn verified_identity_of(
    transaction: &SignedTransaction,
) -> Result<TransactionIdentityV1, StepFailure> {
    verify_authorization(transaction)?;
    try_identity_of(transaction)
}

/// Verify canonical workflow bytes against the account bound to this adapter.
///
/// Both journal recovery and dispatch preflight must authenticate the witness.
/// The intent hashes alone cannot distinguish a substituted signature.
///
/// # Errors
/// Rejects a foreign network or authority, malformed bytes, or a bad signature.
/// Local decoder and writer refusals remain retryable.
pub fn verified_account_identity(
    bytes: &[u8],
    network: &NetworkId,
    authority: &AccountId,
) -> Result<DispatchIdentity, StepFailure> {
    verified_account_transaction(bytes, network, authority).map(|(_, identity)| identity)
}

/// Authenticate the canonical wire once and return that transaction and its
/// exact identifiers. A caller inspecting signed terms must also check its
/// expected operation and its authority to perform any new dispatch.
///
/// # Errors
/// Returns the original reader, binding, signature or identity failure.
/// Exhaustion of local work does not classify the persisted bytes as corrupt.
pub fn verified_account_transaction(
    bytes: &[u8],
    network: &NetworkId,
    authority: &AccountId,
) -> Result<(SignedTransaction, DispatchIdentity), StepFailure> {
    let transaction = decode_signed(bytes)?;
    if transaction.network_id() != Some(network) || transaction.authority() != authority {
        return Err(StepFailure::new(
            WorkflowErrorCode::BindingMismatch,
            "signed workflow transaction differs from the bound network or authority",
        ));
    }
    verify_authorization(&transaction)?;
    let identity = try_dispatch_identity(&transaction)?;
    Ok((transaction, identity))
}

/// Authenticate a workflow carrier and match both digests before a transport probe.
///
/// # Errors
/// Preserves the canonical reader's refusal. A valid signed transaction bound
/// to a different account, network or journal identity is a binding mismatch.
pub fn verified_dispatch_identity(
    bytes: &[u8],
    network: &NetworkId,
    authority: &AccountId,
    journal: &TransactionIdentityV1,
) -> Result<DispatchIdentity, StepFailure> {
    let expected = verified_account_identity(bytes, network, authority)?;
    // Compare raw journal bytes. Constructing a typed hash from them first
    // would normalize the marker bit and conceal a changed digest.
    if TransactionIdentityV1::from(expected) != *journal {
        return Err(StepFailure::new(
            WorkflowErrorCode::BindingMismatch,
            "workflow identity differs from the signed transaction",
        ));
    }
    Ok(expected)
}

fn verify_authorization(transaction: &SignedTransaction) -> Result<(), StepFailure> {
    transaction
        .verify_signature()
        .map_err(authorization_failure)
}

fn authorization_failure(error: TransactionSignatureError) -> StepFailure {
    let code = match error {
        TransactionSignatureError::UnsupportedImplementation(_) => {
            WorkflowErrorCode::LocalResourceUnavailable
        }
        TransactionSignatureError::MessageUnencoded(refusal) if refusal.is_local() => {
            WorkflowErrorCode::LocalResourceUnavailable
        }
        _ => WorkflowErrorCode::BindingMismatch,
    };
    StepFailure::new(code, "transaction authorization could not be verified")
}

/// Recover the signed hash for dispatch and global lookup.
pub fn signed_hash(identity: &TransactionIdentityV1) -> HashOf<SignedTransaction> {
    HashOf::from_untyped_unchecked(Hash::prehashed(identity.signed_transaction_hash))
}

/// Decode one canonical signed transaction, preserving local resource errors.
/// # Errors
/// Returns the typed bounds, allocator or encoding failure.
pub fn decode_signed(signed_transaction: &[u8]) -> Result<SignedTransaction, StepFailure> {
    let non_canonical = || {
        StepFailure::new(
            WorkflowErrorCode::NonCanonicalEncoding,
            "bytes are not one canonical versioned signed transaction",
        )
    };
    let before = encode_work_refusal();
    let transaction =
        SignedTransaction::decode_all_versioned(signed_transaction).map_err(|error| {
            if error.is_local_resource_refusal()
                || matches!(&error, iroha_version::error::Error::NoritoCodec(source)
                    if writer_exhausted(before, source))
            {
                StepFailure::new(
                    WorkflowErrorCode::LocalResourceUnavailable,
                    "the original signed-transaction read could not finish within local resources",
                )
            } else {
                non_canonical()
            }
        })?;
    // The canonical reader already compares the exact fallible V1 encoding.
    Ok(transaction)
}

/// Decode one canonical unsigned transaction payload.
/// # Errors
/// Returns the typed bounds, allocator or encoding failure.
pub fn decode_unsigned(unsigned_payload: &[u8]) -> Result<TransactionPayload, StepFailure> {
    let before = encode_work_refusal();
    norito::core::classify_decode_attempt(|| norito::decode_canonical(unsigned_payload)).map_err(
        |error| {
            if local_read_refusal(before, &error) {
                StepFailure::new(
                    WorkflowErrorCode::LocalResourceUnavailable,
                    "the original unsigned-payload decoder could not finish within local resources",
                )
            } else {
                StepFailure::new(
                    WorkflowErrorCode::NonCanonicalEncoding,
                    format!("unsigned payload is not a canonical transaction payload: {error}"),
                )
            }
        },
    )
}

/// Return the exact signed wire and both corresponding transaction identities.
/// # Errors
/// Distinguishes local resource exhaustion from invalid transaction input.
pub fn signed_step(transaction: &SignedTransaction) -> Result<SignedStepTransaction, StepFailure> {
    Ok(SignedStepTransaction {
        signed_transaction: norito::core::classify_decode_attempt(|| transaction.encode_wire_v1())
            .map_err(|error| {
                let code = match error.kind() {
                    norito::core::DecodeAttemptErrorKind::Allocator
                    | norito::core::DecodeAttemptErrorKind::EnclosingLimit => {
                        WorkflowErrorCode::LocalResourceUnavailable
                    }
                    norito::core::DecodeAttemptErrorKind::Invalid
                        if EncodeRefusal::classify(error.error()).is_local() =>
                    {
                        WorkflowErrorCode::LocalResourceUnavailable
                    }
                    norito::core::DecodeAttemptErrorKind::Invalid => {
                        WorkflowErrorCode::InvalidInput
                    }
                };
                StepFailure::new(code, format!("signed transaction encoding failed: {error}"))
            })?,
        identity: try_identity_of(transaction)?,
    })
}

/// Classify signing failures consistently for all workflow adapters.
pub fn signing_failure(error: &SdkError) -> StepFailure {
    let code = match error {
        SdkError::TransactionSigning(
            TransactionSigningError::NetworkMismatch { .. }
            | TransactionSigningError::AuthorityMismatch { .. }
            | TransactionSigningError::KeyMismatch { .. },
        ) => WorkflowErrorCode::BindingMismatch,
        // TODO: Sign workflow steps of a multisignature authority through the external
        // threshold-signing form of the prepared operation once S.1 provides it.
        SdkError::TransactionSigning(
            TransactionSigningError::DirectSigningUnavailable { .. }
            | TransactionSigningError::AuthorityNotDirect { .. },
        ) => WorkflowErrorCode::UnsupportedOperation,
        SdkError::TransactionSigning(TransactionSigningError::InvalidPayload { .. }) => {
            WorkflowErrorCode::InvalidInput
        }
        _ => WorkflowErrorCode::LocalResourceUnavailable,
    };
    StepFailure::new(code, error.to_string())
}

#[cfg(test)]
mod tests {
    use iroha_crypto::Signature;
    use iroha_data_model::transaction::{FeePaymentIntent, TransactionBuilder};
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};
    use norito::core::{
        BoundedEncodeWorkError, EncodeWorkLimits, EncodeWorkRefusal, with_bounded_encode_work,
    };

    use super::*;

    #[test]
    fn unavailable_verification_is_distinct_from_an_invalid_authority() {
        use iroha_crypto::{Algorithm, CryptoOperation, UnsupportedImplementation};

        let missing =
            TransactionSignatureError::UnsupportedImplementation(UnsupportedImplementation {
                algorithm: Algorithm::MlDsa,
                operation: CryptoOperation::VerifySignature,
            });
        assert_eq!(
            authorization_failure(missing).code,
            WorkflowErrorCode::LocalResourceUnavailable
        );
        assert_eq!(
            authorization_failure(TransactionSignatureError::AuthorityWitnessMismatch).code,
            WorkflowErrorCode::BindingMismatch
        );
    }

    fn transaction() -> SignedTransaction {
        let network = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
            b"workflow-identity",
        )));
        TransactionBuilder::new(
            network,
            ALICE_ID.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .try_sign(ALICE_KEYPAIR.private_key())
        .unwrap()
    }

    fn assert_local_refusal<T>(operation: impl FnOnce() -> Result<T, StepFailure>) {
        let limits = EncodeWorkLimits {
            max_operations: 0,
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_depth: usize::MAX,
        };
        let result = with_bounded_encode_work(limits, || {
            let Err(failure) = operation() else {
                panic!("the original budget granted no encode operations");
            };
            assert_eq!(failure.code, WorkflowErrorCode::LocalResourceUnavailable);
            Ok(())
        });
        assert!(matches!(
            result,
            Err(BoundedEncodeWorkError::Refused(
                EncodeWorkRefusal::Operations
            ))
        ));
    }

    #[test]
    fn identity_authorization_and_wire_encoding_preserve_local_refusal_and_retry() {
        let tx = transaction();
        // The first hash computation is fallible. A retry must see the same
        // transaction with its original signature and an unmodified identity.
        assert_local_refusal(|| try_identity_of(&tx));
        assert_local_refusal(|| verified_identity_of(&tx));
        assert_local_refusal(|| signed_step(&tx));
        let identity = verified_identity_of(&tx).unwrap();
        assert_eq!(identity, identity_of(&tx));
        assert_eq!(identity, try_identity_of(&tx).unwrap());
        let signed = signed_step(&tx).unwrap();
        assert_eq!(signed.identity, identity);
        assert_eq!(signed.signed_transaction, tx.encode_wire_v1().unwrap());
        let bound = || {
            verified_account_identity(
                &signed.signed_transaction,
                tx.network_id().unwrap(),
                &ALICE_ID,
            )
        };
        assert_local_refusal(bound);
        assert_eq!(TransactionIdentityV1::from(bound().unwrap()), identity);
        let inspect = || {
            verified_account_transaction(
                &signed.signed_transaction,
                tx.network_id().unwrap(),
                &ALICE_ID,
            )
        };
        assert_local_refusal(inspect);
        let (verified, actual) = inspect().unwrap();
        assert_eq!(verified, tx);
        assert_eq!(TransactionIdentityV1::from(actual), identity);
        // A warm intent hash must never bypass signature verification.
        assert_local_refusal(|| verified_identity_of(&tx));
    }

    #[test]
    fn canonical_reads_distinguish_fresh_writer_exhaustion_from_bad_input() {
        let tx = transaction();
        let unsigned = norito::encode_canonical(tx.payload()).unwrap();
        let signed = tx.encode_wire_v1().unwrap();
        assert_local_refusal(|| decode_unsigned(&unsigned));
        assert_local_refusal(|| decode_signed(&signed));
        assert_eq!(decode_unsigned(&unsigned).unwrap(), *tx.payload());
        assert_eq!(decode_signed(&signed).unwrap(), tx);

        // An unrelated sticky refusal cannot reclassify malformed bytes.
        assert_local_refusal(|| {
            let original = decode_unsigned(&unsigned);
            assert_eq!(
                decode_signed(&[]).unwrap_err().code,
                WorkflowErrorCode::NonCanonicalEncoding
            );
            assert_eq!(
                decode_unsigned(&[]).unwrap_err().code,
                WorkflowErrorCode::NonCanonicalEncoding
            );
            original
        });
    }

    #[test]
    fn dispatch_matches_both_raw_journal_digests_before_returning_typed_hashes() {
        let tx = transaction();
        let bytes = tx.encode_wire_v1().unwrap();
        let check = |journal: &TransactionIdentityV1| {
            verified_dispatch_identity(&bytes, tx.network_id().unwrap(), tx.authority(), journal)
        };
        let identity = identity_of(&tx);
        assert_eq!(
            check(&identity).unwrap(),
            DispatchIdentity::for_transaction(&tx)
        );
        for index in [0, 31] {
            let mut wrong = identity;
            wrong.signed_transaction_hash[index] ^= 1;
            assert_eq!(
                check(&wrong).unwrap_err().code,
                WorkflowErrorCode::BindingMismatch
            );
            let mut wrong = identity;
            wrong.entrypoint_hash[index] ^= 1;
            assert_eq!(
                check(&wrong).unwrap_err().code,
                WorkflowErrorCode::BindingMismatch
            );
        }
    }

    #[test]
    fn matching_intent_hashes_do_not_authorize_a_replaced_proof() {
        let tx = transaction();
        let identity = verified_identity_of(&tx).unwrap();
        let substituted = TransactionBuilder::from_payload(tx.payload().clone())
            .unwrap()
            .try_build_with_signature(
                Signature::try_from_bytes(&[0x31; 64]).unwrap(),
                ALICE_KEYPAIR.public_key(),
            )
            .unwrap();
        let bytes = substituted.encode_wire_v1().unwrap();
        let decoded = decode_signed(&bytes).unwrap();
        assert_eq!(try_identity_of(&decoded).unwrap(), identity);
        assert_eq!(
            verified_identity_of(&decoded).unwrap_err().code,
            WorkflowErrorCode::BindingMismatch
        );
    }
}
