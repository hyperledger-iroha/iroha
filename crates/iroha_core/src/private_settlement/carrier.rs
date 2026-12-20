//! Exact signed-transaction binding for the global private-settlement carrier.
//!
//! A receipt instruction reached through a trigger, contract, custom executor,
//! proved overlay, or mixed batch must not finalize state. Admission derives a
//! one-shot binding only for one exact direct instruction whose signer and fee
//! intent match the certified manifest.

use crate::execution_attempt::{ExecutionAttemptError, canonical_decode_attempt_error};
use iroha_crypto::Hash;
use iroha_data_model::{
    ValidationFail,
    isi::private_settlement::{
        AbortAtomicPrivateSettlementV1, FinalizeAtomicPrivateSettlementV1,
        RegisterAtomicPrivateSettlementPrepareV1,
    },
    nexus::PrivateSettlementCommitBundleV1,
    transaction::{Executable, SignedTransaction, signed::EncodeRefusal},
};
use thiserror::Error;

const COMMIT_BUNDLE_DIGEST_DOMAIN_V1: &[u8] = b"iroha:nexus:private-settlement:commit-bundle:v1\0";
const CARRIER_INSTRUCTION_DIGEST_DOMAIN_V1: &[u8] =
    b"iroha:nexus:private-settlement:carrier-instruction:v1\0";
const ABORT_CARRIER_INSTRUCTION_DIGEST_DOMAIN_V1: &[u8] =
    b"iroha:nexus:private-settlement:abort-carrier-instruction:v1\0";
const PREPARE_LOCK_CARRIER_INSTRUCTION_DIGEST_DOMAIN_V1: &[u8] =
    b"iroha:nexus:private-settlement:prepare-lock-carrier-instruction:v1\0";

fn canonical_digest_v1<T: norito::NoritoSerialize>(
    domain: &[u8],
    value: &T,
) -> Result<Hash, norito::Error> {
    let encoded = norito::encode_canonical(value)?;
    let encoded_len = u64::try_from(encoded.len())
        .map_err(|_| norito::Error::Io(std::io::Error::other("canonical value is too large")))?;
    Ok(Hash::new_from_chunks(&[
        domain,
        &encoded_len.to_le_bytes(),
        encoded.as_slice(),
    ]))
}

/// Hash one exact pre-finality committee-certified bundle.
pub fn private_settlement_commit_bundle_digest_v1(
    bundle: &PrivateSettlementCommitBundleV1,
) -> Result<Hash, norito::Error> {
    canonical_digest_v1(COMMIT_BUNDLE_DIGEST_DOMAIN_V1, bundle)
}

/// Hash the exact direct carrier instruction authorized by the sponsor.
pub fn private_settlement_carrier_instruction_digest_v1(
    instruction: &FinalizeAtomicPrivateSettlementV1,
) -> Result<Hash, norito::Error> {
    canonical_digest_v1(CARRIER_INSTRUCTION_DIGEST_DOMAIN_V1, instruction)
}

/// Hash the exact direct abort carrier instruction authorized by the sponsor.
pub fn private_settlement_abort_carrier_instruction_digest_v1(
    instruction: &AbortAtomicPrivateSettlementV1,
) -> Result<Hash, norito::Error> {
    canonical_digest_v1(ABORT_CARRIER_INSTRUCTION_DIGEST_DOMAIN_V1, instruction)
}

/// Hash the exact direct all-Prepare control-lock carrier instruction.
pub fn private_settlement_prepare_lock_carrier_instruction_digest_v1(
    instruction: &RegisterAtomicPrivateSettlementPrepareV1,
) -> Result<Hash, norito::Error> {
    canonical_digest_v1(
        PREPARE_LOCK_CARRIER_INSTRUCTION_DIGEST_DOMAIN_V1,
        instruction,
    )
}

/// One-shot identity installed from an exact signed carrier transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSettlementCarrierBindingV1 {
    payload_digest: Hash,
    instruction_digest: Hash,
    signed_transaction_bytes: u64,
    required_continuation_bytes: u64,
    continuation: bool,
    consumed: bool,
}

impl PrivateSettlementCarrierBindingV1 {
    fn new(payload_digest: Hash, instruction_digest: Hash, signed_transaction_bytes: u64) -> Self {
        Self {
            payload_digest,
            instruction_digest,
            signed_transaction_bytes,
            required_continuation_bytes: 0,
            continuation: false,
            consumed: false,
        }
    }

    /// Continuations consume the original admission reservation, including after policy drain.
    pub(crate) fn is_continuation(&self) -> bool {
        self.continuation
    }

    /// Check the signed frame and its reservation without consuming execution authority.
    pub(crate) fn check_size(
        &self,
        max_signed_transaction_bytes: u64,
    ) -> Result<(), PrivateSettlementCarrierBindingErrorV1> {
        if max_signed_transaction_bytes == 0
            || self
                .signed_transaction_bytes
                .max(self.required_continuation_bytes)
                > max_signed_transaction_bytes
        {
            return Err(PrivateSettlementCarrierBindingErrorV1::CarrierTooLarge);
        }
        Ok(())
    }

    /// Consume the exact carrier once after all comparisons succeed.
    pub(crate) fn consume(
        &mut self,
        payload_digest: Hash,
        instruction_digest: Hash,
        max_signed_transaction_bytes: u64,
    ) -> Result<(), PrivateSettlementCarrierBindingErrorV1> {
        if self.payload_digest != payload_digest {
            return Err(PrivateSettlementCarrierBindingErrorV1::PayloadMismatch);
        }
        if self.instruction_digest != instruction_digest {
            return Err(PrivateSettlementCarrierBindingErrorV1::InstructionMismatch);
        }
        self.check_size(max_signed_transaction_bytes)?;
        if self.consumed {
            return Err(PrivateSettlementCarrierBindingErrorV1::AlreadyConsumed);
        }
        self.consumed = true;
        Ok(())
    }
}

/// Classify while the caller's encode-work scope is still active, as in transaction admission.
fn carrier_encoding_error(
    part: &str,
    error: norito::Error,
) -> ExecutionAttemptError<ValidationFail> {
    if let Some(reason) = crate::tx::encode_refusal_deferral(EncodeRefusal::classify(&error)) {
        return ExecutionAttemptError::Deferred(reason.into());
    }
    ValidationFail::InternalError(format!(
        "failed to encode private-settlement {part}: {error}"
    ))
    .into()
}

/// Count the complete canonical signed frame for a private-settlement carrier.
///
/// This measures the original transaction without granting a binding or checking its authority.
///
/// # Errors
/// Local resource refusals defer admission. An unencodable frame or overflow fails closed.
pub fn private_settlement_carrier_frame_bytes_v1(
    transaction: &SignedTransaction,
) -> Result<u64, ExecutionAttemptError<ValidationFail>> {
    let wire = transaction
        .wire_plan_v1()
        .map_err(|error| carrier_encoding_error("carrier transaction", error))?;
    SignedTransaction::canonical_frame_len_from_wire_len_v1(wire.wire_length())
        .and_then(|bytes| u64::try_from(bytes).ok())
        .ok_or_else(|| {
            ValidationFail::InternalError("private carrier frame length overflows".into()).into()
        })
}

/// Derive the optional one-shot carrier identity from a signed transaction.
///
/// Ordinary transactions return `Ok(None)`. If a carrier is present, the
/// executable must contain that carrier and nothing else, the signed authority
/// must be the manifest sponsor, and the signed fee intent must be byte-for-byte
/// equal to the manifest fee intent.
///
/// # Errors
/// Invalid carriers are rejected. A local allocation refusal while sizing
/// the continuation defers the attempt with the original refusal.
pub fn signed_private_settlement_carrier_binding_v1(
    transaction: &SignedTransaction,
) -> Result<Option<PrivateSettlementCarrierBindingV1>, ExecutionAttemptError<ValidationFail>> {
    let explicit_carrier_count = transaction
        .instructions()
        .explicit_instructions()
        .filter(|instruction| {
            let instruction = instruction.as_any();
            instruction
                .downcast_ref::<FinalizeAtomicPrivateSettlementV1>()
                .is_some()
                || instruction
                    .downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>()
                    .is_some()
                || instruction
                    .downcast_ref::<AbortAtomicPrivateSettlementV1>()
                    .is_some()
        })
        .count();
    if explicit_carrier_count == 0 {
        return Ok(None);
    }

    let Executable::Instructions(instructions) = transaction.instructions() else {
        return Err(not_permitted());
    };
    if instructions.len() != 1 || explicit_carrier_count != 1 {
        return Err(not_permitted());
    }
    let instruction = instructions[0].as_any();
    let (manifest, payload_digest, instruction_digest) = if let Some(carrier) =
        instruction.downcast_ref::<FinalizeAtomicPrivateSettlementV1>()
    {
        let manifest = &carrier.commit_bundle.manifest;
        let structural_receipt = carrier
            .commit_bundle
            .clone()
            .into_receipt(manifest.authority_context_height);
        structural_receipt
            .validate_shape()
            .map_err(|_| not_permitted())?;
        let payload_digest = private_settlement_commit_bundle_digest_v1(&carrier.commit_bundle)
            .map_err(|error| carrier_encoding_error("commit bundle", error))?;
        let instruction_digest = private_settlement_carrier_instruction_digest_v1(carrier)
            .map_err(|error| carrier_encoding_error("carrier", error))?;
        (manifest, payload_digest, instruction_digest)
    } else if let Some(carrier) =
        instruction.downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>()
    {
        carrier
            .barrier
            .validate_shape()
            .map_err(|_| not_permitted())?;
        // A foreign network or a plan the prepared deltas do not authorize is the caller's
        // error. Refuse it here, so that the reservation sizing below fails only internally.
        if transaction.network_id() != Some(&carrier.barrier.manifest.network_id)
            || carrier.account_authorization().is_err()
        {
            return Err(not_permitted());
        }
        let instruction_digest =
            private_settlement_prepare_lock_carrier_instruction_digest_v1(carrier)
                .map_err(|error| carrier_encoding_error("Prepare-lock carrier", error))?;
        (
            &carrier.barrier.manifest,
            carrier.barrier.prepared_bundle_digest,
            instruction_digest,
        )
    } else if let Some(carrier) = instruction.downcast_ref::<AbortAtomicPrivateSettlementV1>() {
        carrier.manifest.validate().map_err(|_| not_permitted())?;
        let payload_digest = carrier
            .manifest
            .manifest_digest()
            .map_err(|error| carrier_encoding_error("abort manifest", error))?;
        let instruction_digest = private_settlement_abort_carrier_instruction_digest_v1(carrier)
            .map_err(|error| carrier_encoding_error("abort carrier", error))?;
        (&carrier.manifest, payload_digest, instruction_digest)
    } else {
        return Err(not_permitted());
    };
    if transaction.signature_count()
        > iroha_data_model::privacy::PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1
        || manifest.validate_sponsor().is_err()
        || transaction.authority() != manifest.sponsor()
        || transaction.fee_payment_intent() != &manifest.public_fee_intent
    {
        return Err(not_permitted());
    }
    let signed_transaction_bytes = private_settlement_carrier_frame_bytes_v1(transaction)?;
    let mut binding = PrivateSettlementCarrierBindingV1::new(
        payload_digest,
        instruction_digest,
        signed_transaction_bytes,
    );
    if let Some(carrier) = instruction.downcast_ref::<RegisterAtomicPrivateSettlementPrepareV1>() {
        binding.required_continuation_bytes = norito::core::classify_decode_attempt(|| {
            iroha_data_model::nexus::private_settlement_required_continuation_bytes_v1(
                transaction,
                carrier,
            )
        })
        .map_err(|error| {
            canonical_decode_attempt_error(error, |error| {
                ValidationFail::InternalError(format!(
                    "failed to size private-settlement continuation: {error}"
                ))
            })
        })?;
    } else {
        binding.continuation = true;
    }
    Ok(Some(binding))
}

fn not_permitted() -> ExecutionAttemptError<ValidationFail> {
    ValidationFail::NotPermitted(
        "private-settlement control/finality requires one exact sponsor-signed direct carrier with the committed fee intent"
            .to_owned(),
    )
    .into()
}

/// Closed failure while consuming a transaction-scoped carrier binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PrivateSettlementCarrierBindingErrorV1 {
    /// The committed private-settlement extension or its original read is unavailable.
    #[error("private-settlement committed policy is unavailable")]
    Policy,
    /// Signed genesis configures the initial policy and pools before monetary obligations.
    #[error("private-settlement monetary carriers are forbidden in genesis")]
    GenesisCarrier,
    /// No exact direct carrier was installed from the current signed payload.
    #[error("the current signed transaction has no bound private-settlement carrier")]
    MissingBinding,
    /// The certified bundle or abort manifest differs from the exact signed carrier.
    #[error("private-settlement payload differs from the signed carrier")]
    PayloadMismatch,
    /// The complete instruction differs from the exact signed carrier.
    #[error("private-settlement instruction differs from the signed carrier")]
    InstructionMismatch,
    /// The complete sponsor-signed transaction exceeds the governed carrier limit.
    #[error("private-settlement signed carrier exceeds the governed byte limit")]
    CarrierTooLarge,
    /// A nested or repeated execution attempted to replay the carrier.
    #[error("private-settlement carrier was already consumed")]
    AlreadyConsumed,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::private_settlement::coordinator::tests::certified_commit_bundle_fixture;
    use iroha_crypto::{Algorithm, HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId,
        account::{AccountId, MultisigPolicy},
        block::BlockHeader,
        nexus::AtomicPrivateSettlementV1,
        transaction::TransactionBuilder,
    };
    use std::num::{NonZeroU32, NonZeroU64};

    /// `manifest` with another sponsor and carried policy. `AtomicPrivateSettlementV1::new` is
    /// the only way to set the pair, always together (`specs/account_id_commitment.md` section
    /// 6.2); the caller recomputes the bundle ID.
    fn with_sponsor(
        manifest: &AtomicPrivateSettlementV1,
        sponsor: AccountId,
        sponsor_policy: Option<MultisigPolicy>,
    ) -> AtomicPrivateSettlementV1 {
        AtomicPrivateSettlementV1::new(
            manifest.version,
            manifest.network_id,
            manifest.bundle_id,
            manifest.authority_context_height,
            manifest.expiry_height,
            sponsor,
            sponsor_policy,
            manifest.public_fee_intent.clone(),
            manifest.fee_intent_digest,
            manifest.reimbursement_terms_commitment,
            manifest.reimbursement_leg_ordinal,
            manifest.legs.clone(),
        )
    }

    pub(crate) fn original_carrier_instructions(
        bundle: &PrivateSettlementCommitBundleV1,
    ) -> [iroha_data_model::isi::InstructionBox; 3] {
        use iroha_data_model::nexus::{
            PrivateSettlementAbortReasonV1, PrivateSettlementPrepareBarrierV1,
        };
        [
            RegisterAtomicPrivateSettlementPrepareV1::new(PrivateSettlementPrepareBarrierV1 {
                version: bundle.version,
                manifest: bundle.manifest.clone(),
                authority_catalog: bundle.authority_catalog.clone(),
                deltas: bundle.legs.iter().map(|leg| leg.delta.clone()).collect(),
                prepare_certificates: bundle.legs.iter().map(|leg| leg.prepare.clone()).collect(),
                prepared_bundle_digest: bundle.legs[0].commit.body.prepared_bundle_digest,
            })
            .into(),
            FinalizeAtomicPrivateSettlementV1::new(bundle.clone()).into(),
            AbortAtomicPrivateSettlementV1::new(
                bundle.manifest.clone(),
                PrivateSettlementAbortReasonV1::Expired,
            )
            .into(),
        ]
    }

    #[test]
    fn genesis_cannot_consume_any_original_native_monetary_carrier_binding() {
        use crate::{
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        let (bundle, sponsor) = certified_commit_bundle_fixture();
        for instruction in original_carrier_instructions(&bundle) {
            let signed = TransactionBuilder::new(
                bundle.manifest.network_id,
                bundle.manifest.sponsor().clone(),
                bundle.manifest.public_fee_intent.clone(),
            )
            .with_instructions([instruction])
            .sign(sponsor.private_key());
            signed.verify_signature().unwrap();
            let binding = signed_private_settlement_carrier_binding_v1(&signed)
                .unwrap()
                .unwrap();
            let state = State::new_for_testing(
                World::default(),
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
            );
            let mut block = state.block(BlockHeader::new(
                NonZeroU64::new(1).unwrap(),
                None,
                None,
                0,
                0,
            ));
            let mut transaction = block.transaction();
            transaction.bind_private_settlement_carrier_v1(Some(binding));
            assert_eq!(
                transaction.consume_private_settlement_carrier_binding_v1(
                    binding.payload_digest,
                    binding.instruction_digest
                ),
                Err(PrivateSettlementCarrierBindingErrorV1::GenesisCarrier),
                "genesis cannot admit an original native monetary obligation"
            );
        }
    }

    #[test]
    fn signed_genesis_refuses_each_native_monetary_carrier() {
        use crate::{
            state::World,
            sumeragi::test_chain::{CertifiedTestChain, TestChainConfig},
        };
        use iroha_data_model::{Registrable as _, account::Account};
        let (bundle, sponsor) = certified_commit_bundle_fixture();
        for instruction in original_carrier_instructions(&bundle) {
            let authority = bundle.manifest.sponsor().clone();
            let world = World::with([], [Account::new(authority.clone()).build(&authority)], []);
            let mut config = TestChainConfig::new(world, 0);
            config.genesis_key = sponsor.clone();
            config.genesis_instructions.push(instruction);
            let refused = CertifiedTestChain::start(config)
                .expect_err("signed genesis cannot publish a private monetary carrier");
            assert_eq!(
                crate::state::StateReadOnly::height(&refused.state.view()),
                0
            );
        }
    }

    #[test]
    fn original_multisig_roster_keeps_sixteen_signer_boundary_and_refuses_seventeen() {
        use iroha_data_model::{
            account::MultisigMember, nexus::PrivateSettlementAbortReasonV1,
            privacy::PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1,
        };
        let (bundle, _) = certified_commit_bundle_fixture();
        let keys: Vec<_> = (0..=PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1)
            .map(|i| {
                KeyPair::from_seed(
                    vec![0x91 + u8::try_from(i).unwrap(); 32],
                    Algorithm::Ed25519,
                )
            })
            .collect();
        let policy = MultisigPolicy::new(
            u16::try_from(PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1).unwrap(),
            keys.iter()
                .map(|key| MultisigMember::new(key.public_key().clone(), 1).unwrap())
                .collect(),
        )
        .unwrap();
        let sponsor = AccountId::new_multisig(policy.clone());
        let mut manifest = with_sponsor(&bundle.manifest, sponsor.clone(), Some(policy.clone()));
        manifest.bundle_id = manifest.computed_bundle_id().unwrap();
        // The manifest's carried policy must bind the sponsor before any signature counts.
        let mut unbound = with_sponsor(&manifest, sponsor.clone(), None);
        unbound.bundle_id = unbound.computed_bundle_id().unwrap();
        let unbound_carrier = TransactionBuilder::new(
            unbound.network_id,
            sponsor.clone(),
            unbound.public_fee_intent.clone(),
        )
        .with_instructions([AbortAtomicPrivateSettlementV1::new(
            unbound,
            PrivateSettlementAbortReasonV1::Expired,
        )])
        .sign_multisig_with_policy(
            &policy,
            keys[..PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1]
                .iter()
                .map(iroha_crypto::KeyPair::private_key),
        );
        unbound_carrier.verify_signature().unwrap();
        assert!(matches!(
            signed_private_settlement_carrier_binding_v1(&unbound_carrier),
            Err(ExecutionAttemptError::Rejected(
                ValidationFail::NotPermitted(_)
            ))
        ));
        for count in [
            PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1,
            PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1 + 1,
        ] {
            let signed = TransactionBuilder::new(
                manifest.network_id,
                sponsor.clone(),
                manifest.public_fee_intent.clone(),
            )
            .with_instructions([AbortAtomicPrivateSettlementV1::new(
                manifest.clone(),
                PrivateSettlementAbortReasonV1::Expired,
            )])
            .sign_multisig_with_policy(
                &policy,
                keys[..count].iter().map(iroha_crypto::KeyPair::private_key),
            );
            signed.verify_signature().unwrap();
            assert_eq!(signed.signature_count(), count);
            assert_eq!(
                signed_private_settlement_carrier_binding_v1(&signed).is_ok(),
                count == PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1
            );
        }
    }

    #[test]
    fn one_shot_binding_rejects_substitution_and_replay() {
        let bundle_digest = Hash::new(b"bundle-a");
        let instruction_digest = Hash::new(b"instruction-a");
        let mut binding =
            PrivateSettlementCarrierBindingV1::new(bundle_digest, instruction_digest, 1024);

        assert_eq!(
            binding.consume(Hash::new(b"bundle-b"), instruction_digest, 1024),
            Err(PrivateSettlementCarrierBindingErrorV1::PayloadMismatch)
        );
        assert_eq!(
            binding.consume(bundle_digest, Hash::new(b"instruction-b"), 1024),
            Err(PrivateSettlementCarrierBindingErrorV1::InstructionMismatch)
        );
        assert_eq!(
            binding.consume(bundle_digest, instruction_digest, 1023),
            Err(PrivateSettlementCarrierBindingErrorV1::CarrierTooLarge)
        );
        assert_eq!(
            binding.consume(bundle_digest, instruction_digest, 1024),
            Ok(())
        );
        assert_eq!(
            binding.consume(bundle_digest, instruction_digest, 1024),
            Err(PrivateSettlementCarrierBindingErrorV1::AlreadyConsumed)
        );
    }

    #[test]
    fn carrier_frame_measurement_defers_local_work_and_rejects_unencodable_values() {
        use ivm::error::ExecutionDeferral;
        use norito::core::{EncodeWorkLimits, with_bounded_encode_work};

        let (bundle, sponsor) = certified_commit_bundle_fixture();
        let transaction = TransactionBuilder::new(
            bundle.manifest.network_id,
            bundle.manifest.sponsor().clone(),
            bundle.manifest.public_fee_intent.clone(),
        )
        .with_instructions([FinalizeAtomicPrivateSettlementV1::new(bundle)])
        .sign(sponsor.private_key());
        let exhausted = EncodeWorkLimits {
            max_frame_bytes: usize::MAX,
            max_byte_visits: usize::MAX,
            max_operations: 0,
            max_depth: usize::MAX,
        };
        let mut failure = None;
        let result = with_bounded_encode_work(exhausted, || {
            failure = private_settlement_carrier_frame_bytes_v1(&transaction).err();
            assert!(matches!(
                carrier_encoding_error("carrier", norito::Error::NonCanonicalEncoding),
                ExecutionAttemptError::Rejected(ValidationFail::InternalError(_))
            ));
            Ok(())
        });
        assert!(result.is_err());
        assert!(matches!(
            failure,
            Some(ExecutionAttemptError::Deferred(original))
                if original.reason() == ExecutionDeferral::ActiveMemoryCapacity
        ));
        assert!(matches!(
            carrier_encoding_error("carrier", norito::Error::AllocationFailed { bytes: 64 }),
            ExecutionAttemptError::Deferred(original)
                if original.reason() == ExecutionDeferral::AllocationUnavailable
        ));
        assert_eq!(
            private_settlement_carrier_frame_bytes_v1(&transaction).unwrap(),
            transaction.canonical_frame_len().unwrap() as u64,
        );
    }

    #[test]
    fn signed_carrier_limit_uses_the_complete_fixed_v1_transaction_wire() {
        let (bundle, sponsor_key) = certified_commit_bundle_fixture();
        let instruction = FinalizeAtomicPrivateSettlementV1::new(bundle.clone());
        let direct_instruction_bytes = u64::try_from(
            bundle
                .canonical_carrier_bytes_len()
                .expect("carrier instruction encodes"),
        )
        .expect("fixture instruction length fits u64");
        let mut builder = TransactionBuilder::new(
            bundle.manifest.network_id,
            bundle.manifest.sponsor().clone(),
            bundle.manifest.public_fee_intent.clone(),
        )
        .with_instructions([instruction.clone()]);
        builder.set_nonce(NonZeroU32::new(7).expect("non-zero fixture nonce"));
        let transaction = builder.sign(sponsor_key.private_key());
        let exact_signed_bytes = u64::try_from(
            SignedTransaction::canonical_frame_len_from_wire_len_v1(
                transaction
                    .encode_wire_v1()
                    .expect("fixed V1 signed transaction encodes")
                    .len(),
            )
            .unwrap(),
        )
        .expect("fixture signed transaction length fits u64");
        assert!(
            exact_signed_bytes > direct_instruction_bytes,
            "the signed envelope and authorization proof must contribute to the limit"
        );

        let mut binding = signed_private_settlement_carrier_binding_v1(&transaction)
            .expect("carrier binding derives")
            .expect("fixture contains one direct carrier");
        assert_eq!(binding.signed_transaction_bytes, exact_signed_bytes);
        let bundle_digest = private_settlement_commit_bundle_digest_v1(&bundle)
            .expect("fixture bundle digest encodes");
        let instruction_digest = private_settlement_carrier_instruction_digest_v1(&instruction)
            .expect("fixture instruction digest encodes");
        assert_eq!(
            binding.consume(bundle_digest, instruction_digest, exact_signed_bytes - 1,),
            Err(PrivateSettlementCarrierBindingErrorV1::CarrierTooLarge)
        );
        assert_eq!(
            binding.consume(bundle_digest, instruction_digest, exact_signed_bytes),
            Ok(())
        );
    }

    #[test]
    fn signed_prepare_registration_binds_barrier_fee_and_complete_transaction() {
        use iroha_data_model::nexus::PrivateSettlementPrepareBarrierV1;

        let (bundle, sponsor_key) = certified_commit_bundle_fixture();
        let barrier = PrivateSettlementPrepareBarrierV1 {
            version: bundle.version,
            manifest: bundle.manifest.clone(),
            authority_catalog: bundle.authority_catalog.clone(),
            deltas: bundle.legs.iter().map(|leg| leg.delta.clone()).collect(),
            prepare_certificates: bundle.legs.iter().map(|leg| leg.prepare.clone()).collect(),
            prepared_bundle_digest: bundle.legs[0].commit.body.prepared_bundle_digest,
        };
        barrier.validate_shape().expect("fixture Prepare barrier");
        let instruction = RegisterAtomicPrivateSettlementPrepareV1::new(barrier.clone());
        let transaction = TransactionBuilder::new(
            barrier.manifest.network_id,
            barrier.manifest.sponsor().clone(),
            barrier.manifest.public_fee_intent.clone(),
        )
        .with_instructions([instruction.clone()])
        .sign(sponsor_key.private_key());
        let exact_signed_bytes = u64::try_from(
            SignedTransaction::canonical_frame_len_from_wire_len_v1(
                transaction
                    .encode_wire_v1()
                    .expect("fixed V1 signed registration transaction encodes")
                    .len(),
            )
            .unwrap(),
        )
        .expect("fixture signed transaction length fits u64");
        let mut binding = signed_private_settlement_carrier_binding_v1(&transaction)
            .expect("registration binding derives")
            .expect("fixture contains one direct registration carrier");
        let instruction_digest =
            private_settlement_prepare_lock_carrier_instruction_digest_v1(&instruction)
                .expect("registration instruction digest encodes");
        assert_eq!(binding.signed_transaction_bytes, exact_signed_bytes);
        let required = binding.required_continuation_bytes;
        assert!(
            required > exact_signed_bytes,
            "Register must reserve its future Finalize envelope"
        );
        // Match the projected context with a genuinely signed single-key Finalize.
        // Its frame already includes the primary signature and complete authority.
        let mut metadata = transaction.metadata().clone();
        for key in ["tx_sequence", "expires_at_height"] {
            metadata.insert(
                key.parse().unwrap(),
                iroha_primitives::json::Json::new(u64::MAX),
            );
        }
        let mut finalize = TransactionBuilder::new(
            bundle.manifest.network_id,
            bundle.manifest.sponsor().clone(),
            bundle.manifest.public_fee_intent.clone(),
        )
        .with_metadata(metadata)
        .with_instructions([FinalizeAtomicPrivateSettlementV1::new(bundle)]);
        finalize.set_nonce(NonZeroU32::MAX);
        finalize.set_ttl(std::time::Duration::from_millis(1));
        let actual_finalize = finalize.sign(sponsor_key.private_key());
        actual_finalize.verify_signature().unwrap();
        assert_eq!(
            required,
            norito::encode_canonical(&actual_finalize).unwrap().len() as u64
                + 16 * iroha_data_model::parameter::system::resource_coherence::MAX_TRANSACTION_SIGNER_BYTES,
            "reserve all ML-DSA-87 signer slots exactly once"
        );
        assert_eq!(
            binding.check_size(required - 1),
            Err(PrivateSettlementCarrierBindingErrorV1::CarrierTooLarge)
        );
        assert_eq!(binding.check_size(required), Ok(()));
        assert!(!binding.consumed);
        assert_eq!(
            binding.consume(
                barrier.prepared_bundle_digest,
                instruction_digest,
                required - 1,
            ),
            Err(PrivateSettlementCarrierBindingErrorV1::CarrierTooLarge)
        );
        assert_eq!(
            binding.consume(barrier.prepared_bundle_digest, instruction_digest, required,),
            Ok(())
        );
    }

    #[test]
    fn signed_registration_refuses_an_unauthorized_plan_as_not_permitted() {
        use iroha_data_model::{
            asset::{AssetDefinitionId, AssetId},
            nexus::{
                PrivateSettlementPrepareBarrierV1,
                account_bridge::{PrivateSettlementAccountBatchV1, PrivateSettlementAccountRowV1},
            },
        };
        use iroha_primitives::numeric::Quantity;

        let (bundle, sponsor_key) = certified_commit_bundle_fixture();
        let barrier = PrivateSettlementPrepareBarrierV1 {
            version: bundle.version,
            manifest: bundle.manifest.clone(),
            authority_catalog: bundle.authority_catalog.clone(),
            deltas: bundle.legs.iter().map(|leg| leg.delta.clone()).collect(),
            prepare_certificates: bundle.legs.iter().map(|leg| leg.prepare.clone()).collect(),
            prepared_bundle_digest: bundle.legs[0].commit.body.prepared_bundle_digest,
        };
        let sign = |carrier: RegisterAtomicPrivateSettlementPrepareV1| {
            TransactionBuilder::new(
                barrier.manifest.network_id,
                barrier.manifest.sponsor().clone(),
                barrier.manifest.public_fee_intent.clone(),
            )
            .with_instructions([carrier])
            .sign(sponsor_key.private_key())
        };
        assert!(
            signed_private_settlement_carrier_binding_v1(&sign(
                RegisterAtomicPrivateSettlementPrepareV1::new(barrier.clone())
            ))
            .is_ok(),
            "control: the plan-free registration binds"
        );
        // The fixture's deltas authorize no plan, so a balanced, well-formed plan is the
        // caller's error and must not be reported as an internal failure.
        let definition = AssetDefinitionId::derive_from_components(
            iroha_model_base::domain::DomainId::try_new("bank", "universal").unwrap(),
            "coin".parse().unwrap(),
        );
        let row = |ticket: u8| PrivateSettlementAccountRowV1 {
            ticket: [ticket; 32],
            bucket: AssetId::new(definition.clone(), barrier.manifest.sponsor().clone()),
            atomic_scale: 0,
            quantity: Quantity::from(1_u32),
        };
        let plan = PrivateSettlementAccountBatchV1 {
            network_id: barrier.manifest.network_id,
            debits: vec![row(1)],
            credits: vec![row(2)],
        };
        let unauthorized = RegisterAtomicPrivateSettlementPrepareV1 {
            account_batch: Some(plan),
            barrier: barrier.clone(),
        };
        assert!(matches!(
            signed_private_settlement_carrier_binding_v1(&sign(unauthorized)),
            Err(ExecutionAttemptError::Rejected(
                ValidationFail::NotPermitted(_)
            ))
        ));
    }

    #[test]
    fn signed_abort_carrier_binds_manifest_reason_and_complete_transaction() {
        use iroha_data_model::nexus::PrivateSettlementAbortReasonV1;

        let (bundle, sponsor_key) = certified_commit_bundle_fixture();
        let manifest = bundle.manifest;
        let instruction = AbortAtomicPrivateSettlementV1::new(
            manifest.clone(),
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        );
        let transaction = TransactionBuilder::new(
            manifest.network_id,
            manifest.sponsor().clone(),
            manifest.public_fee_intent.clone(),
        )
        .with_instructions([instruction.clone()])
        .sign(sponsor_key.private_key());
        let exact_signed_bytes = u64::try_from(
            SignedTransaction::canonical_frame_len_from_wire_len_v1(
                transaction
                    .encode_wire_v1()
                    .expect("fixed V1 signed abort transaction encodes")
                    .len(),
            )
            .unwrap(),
        )
        .expect("fixture signed transaction length fits u64");
        let mut binding = signed_private_settlement_carrier_binding_v1(&transaction)
            .expect("abort carrier binding derives")
            .expect("fixture contains one direct abort carrier");
        assert_eq!(binding.signed_transaction_bytes, exact_signed_bytes);

        let manifest_digest = manifest.manifest_digest().expect("manifest digest encodes");
        let substituted =
            AbortAtomicPrivateSettlementV1::new(manifest, PrivateSettlementAbortReasonV1::Expired);
        let substituted_digest =
            private_settlement_abort_carrier_instruction_digest_v1(&substituted)
                .expect("substituted instruction digest encodes");
        assert_eq!(
            binding.consume(manifest_digest, substituted_digest, exact_signed_bytes),
            Err(PrivateSettlementCarrierBindingErrorV1::InstructionMismatch)
        );
        let instruction_digest =
            private_settlement_abort_carrier_instruction_digest_v1(&instruction)
                .expect("abort instruction digest encodes");
        assert_eq!(
            binding.consume(manifest_digest, instruction_digest, exact_signed_bytes),
            Ok(())
        );
    }

    #[test]
    fn mixed_terminal_carriers_are_rejected_before_execution() {
        use iroha_data_model::{isi::InstructionBox, nexus::PrivateSettlementAbortReasonV1};

        let (bundle, sponsor_key) = certified_commit_bundle_fixture();
        let manifest = bundle.manifest.clone();
        let instructions = vec![
            InstructionBox::from(FinalizeAtomicPrivateSettlementV1::new(bundle)),
            InstructionBox::from(AbortAtomicPrivateSettlementV1::new(
                manifest.clone(),
                PrivateSettlementAbortReasonV1::ParticipantRejected,
            )),
        ];
        let transaction = TransactionBuilder::new(
            manifest.network_id,
            manifest.sponsor().clone(),
            manifest.public_fee_intent,
        )
        .with_instructions(instructions)
        .sign(sponsor_key.private_key());
        assert!(matches!(
            signed_private_settlement_carrier_binding_v1(&transaction),
            Err(ExecutionAttemptError::Rejected(
                ValidationFail::NotPermitted(_)
            ))
        ));
    }

    #[test]
    fn abort_carrier_rejects_substituted_sponsor_and_fee_intent() {
        use iroha_data_model::{
            nexus::PrivateSettlementAbortReasonV1, transaction::FeePaymentIntent,
        };

        let (bundle, sponsor_key) = certified_commit_bundle_fixture();
        let manifest = bundle.manifest;
        let instruction = AbortAtomicPrivateSettlementV1::new(
            manifest.clone(),
            PrivateSettlementAbortReasonV1::ParticipantRejected,
        );
        let outsider_key = KeyPair::from_seed(vec![0xA9; 32], Algorithm::Ed25519);
        let outsider = AccountId::new(outsider_key.public_key().clone());
        let wrong_sponsor = TransactionBuilder::new(
            manifest.network_id,
            outsider,
            manifest.public_fee_intent.clone(),
        )
        .with_instructions([instruction.clone()])
        .sign(outsider_key.private_key());
        assert!(matches!(
            signed_private_settlement_carrier_binding_v1(&wrong_sponsor),
            Err(ExecutionAttemptError::Rejected(
                ValidationFail::NotPermitted(_)
            ))
        ));

        let wrong_fee = TransactionBuilder::new(
            manifest.network_id,
            manifest.sponsor().clone(),
            FeePaymentIntent::authority(Vec::new(), NonZeroU64::new(1)),
        )
        .with_instructions([instruction])
        .sign(sponsor_key.private_key());
        assert!(matches!(
            signed_private_settlement_carrier_binding_v1(&wrong_fee),
            Err(ExecutionAttemptError::Rejected(
                ValidationFail::NotPermitted(_)
            ))
        ));
    }

    #[test]
    fn commit_bundle_digest_is_domain_separated_and_deterministic() {
        let bundle = PrivateSettlementCommitBundleV1 {
            version: 1,
            manifest: AtomicPrivateSettlementV1::new(
                1,
                NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
                    Hash::new(b"network"),
                )),
                Hash::new(b"invalid-fixture-bundle"),
                1,
                2,
                AccountId::new(
                    KeyPair::from_seed(vec![0x51; 32], Algorithm::Ed25519)
                        .public_key()
                        .clone(),
                ),
                None,
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
                Hash::new(b"fee"),
                Hash::new(b"reimbursement"),
                0,
                Vec::new(),
            ),
            authority_catalog:
                iroha_data_model::nexus::PrivateSettlementAuthorityCatalogV1::default(),
            legs: Vec::new(),
        };
        let first = private_settlement_commit_bundle_digest_v1(&bundle)
            .expect("fixture encodes canonically");
        let second = private_settlement_commit_bundle_digest_v1(&bundle)
            .expect("fixture encodes canonically");
        assert_eq!(first, second);
        assert_ne!(first, Hash::new(norito::encode_canonical(&bundle).unwrap()));
    }
}
