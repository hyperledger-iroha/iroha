//! Exact signed-transaction binding of the five private-swap carriers.
//!
//! A private-swap instruction acts only as the single direct instruction of a
//! signed transaction. Reached through a trigger, a contract, a multisig
//! proposal, a batch or beside another instruction it has no binding and is
//! refused. Admission derives a one-use binding from the actual signed
//! executable; native dispatch consumes it against the exact typed
//! instruction it executes.
//!
//! The binding carries the operation kind, so the digest of one carrier never
//! authorizes another. Who may sign and who pays differs by kind:
//!
//! - pool registration and pool update: the liquidity provider, with any fee
//!   intent (the planners compare the signer with the pool owner);
//! - priced Prepare registration: exactly the intent sponsor, with exactly the
//!   fee intent the intent commits to;
//! - recording a Commit certificate and releasing after expiry: any account,
//!   paying its own fee. A sponsor-program fee intent is refused, so the
//!   sponsor of the bundle cannot be made to pay for, or be required for,
//!   completion.
//!
//! The three ordinary `AtomicPrivateSettlementV1` carriers keep their own
//! recognizer (`crate::private_settlement::carrier`); neither recognizer
//! accepts the other family's instructions.

use core::any::Any;

use iroha_crypto::Hash;
use iroha_data_model::{
    ValidationFail,
    isi::private_swap::{
        RecordPricedSettlementCommitV1, RegisterPricedSettlementPrepareV1,
        RegisterPrivateSwapPoolV1, ReleaseExpiredPricedSettlementV1, UpdatePrivateSwapPoolV1,
    },
    nexus::PRICED_SETTLEMENT_MAX_CONTINUATION_TRANSACTION_BYTES_V1,
    transaction::{Executable, FeePaymentIntent, SignedTransaction},
};
use thiserror::Error;

const CARRIER_INSTRUCTION_DIGEST_DOMAIN_V1: &[u8] =
    b"iroha:nexus:priced-private-settlement:carrier:v1\0";

/// Which of the five private-swap operations a signed carrier is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PrivateSwapCarrierKindV1 {
    /// `RegisterPrivateSwapPoolV1`.
    RegisterPool,
    /// `UpdatePrivateSwapPoolV1`.
    UpdatePool,
    /// `RegisterPricedSettlementPrepareV1`.
    RegisterPrepare,
    /// `RecordPricedSettlementCommitV1`.
    RecordCommit,
    /// `ReleaseExpiredPricedSettlementV1`.
    ReleaseExpired,
}

impl PrivateSwapCarrierKindV1 {
    /// The wire identifier of the carrier's instruction.
    #[must_use]
    pub const fn wire_id(self) -> &'static str {
        match self {
            Self::RegisterPool => RegisterPrivateSwapPoolV1::WIRE_ID,
            Self::UpdatePool => UpdatePrivateSwapPoolV1::WIRE_ID,
            Self::RegisterPrepare => RegisterPricedSettlementPrepareV1::WIRE_ID,
            Self::RecordCommit => RecordPricedSettlementCommitV1::WIRE_ID,
            Self::ReleaseExpired => ReleaseExpiredPricedSettlementV1::WIRE_ID,
        }
    }

    /// Whether the carrier continues an existing registration.
    ///
    /// A continuation runs under the frame bound its registration pinned and
    /// stays executable after admission of new registrations closes.
    #[must_use]
    pub const fn is_continuation(self) -> bool {
        matches!(self, Self::RecordCommit | Self::ReleaseExpired)
    }
}

/// Identity of one exact carrier instruction, bound to its operation kind.
///
/// `H = Hash::new_from_chunks(domain, le64(len(wire_id)), wire_id,
/// le64(len(frame)), frame)` with `frame` the canonical Norito frame of the
/// typed instruction.
///
/// # Errors
///
/// Returns a Norito error when the instruction cannot be encoded.
pub fn private_swap_carrier_instruction_identity_v1<T: norito::NoritoSerialize>(
    kind: PrivateSwapCarrierKindV1,
    instruction: &T,
) -> Result<PrivateSwapCarrierIdentityV1, norito::Error> {
    let too_large = || norito::Error::Io(std::io::Error::other("canonical carrier is too large"));
    let wire_id = kind.wire_id().as_bytes();
    let encoded = norito::encode_canonical(instruction)?;
    let wire_id_len = u64::try_from(wire_id.len()).map_err(|_| too_large())?;
    let encoded_len = u64::try_from(encoded.len()).map_err(|_| too_large())?;
    Ok(PrivateSwapCarrierIdentityV1 {
        kind,
        instruction: Hash::new_from_chunks(&[
            CARRIER_INSTRUCTION_DIGEST_DOMAIN_V1,
            &wire_id_len.to_le_bytes(),
            wire_id,
            &encoded_len.to_le_bytes(),
            encoded.as_slice(),
        ]),
    })
}

/// The operation kind and exact instruction of one carrier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSwapCarrierIdentityV1 {
    kind: PrivateSwapCarrierKindV1,
    instruction: Hash,
}

impl PrivateSwapCarrierIdentityV1 {
    /// The operation kind.
    #[must_use]
    pub const fn kind(&self) -> PrivateSwapCarrierKindV1 {
        self.kind
    }
}

/// One-use identity installed from an exact signed carrier transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSwapCarrierBindingV1 {
    identity: PrivateSwapCarrierIdentityV1,
    signed_transaction_bytes: u64,
    consumed: bool,
}

impl PrivateSwapCarrierBindingV1 {
    /// The operation kind of the signed carrier.
    #[must_use]
    pub const fn kind(&self) -> PrivateSwapCarrierKindV1 {
        self.identity.kind
    }

    /// Canonical frame length of the signed carrier transaction.
    #[must_use]
    pub const fn signed_transaction_bytes(&self) -> u64 {
        self.signed_transaction_bytes
    }

    /// Consume the binding once, after every comparison succeeds.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapCarrierBindingErrorV1`] when the executing
    /// instruction is not the signed one, the signed frame is over
    /// `max_signed_transaction_bytes`, or the binding was already consumed.
    pub(crate) fn consume(
        &mut self,
        executing: PrivateSwapCarrierIdentityV1,
        max_signed_transaction_bytes: u64,
    ) -> Result<(), PrivateSwapCarrierBindingErrorV1> {
        if self.identity != executing {
            return Err(PrivateSwapCarrierBindingErrorV1::InstructionMismatch);
        }
        if max_signed_transaction_bytes == 0
            || self.signed_transaction_bytes > max_signed_transaction_bytes
        {
            return Err(PrivateSwapCarrierBindingErrorV1::CarrierTooLarge);
        }
        if self.consumed {
            return Err(PrivateSwapCarrierBindingErrorV1::AlreadyConsumed);
        }
        self.consumed = true;
        Ok(())
    }
}

/// Whether `instruction` is one of the five private-swap carrier instructions.
#[must_use]
pub fn is_private_swap_carrier_instruction_v1(instruction: &dyn Any) -> bool {
    instruction.is::<RegisterPrivateSwapPoolV1>()
        || instruction.is::<UpdatePrivateSwapPoolV1>()
        || instruction.is::<RegisterPricedSettlementPrepareV1>()
        || instruction.is::<RecordPricedSettlementCommitV1>()
        || instruction.is::<ReleaseExpiredPricedSettlementV1>()
}

fn carrier_identity_v1(
    instruction: &dyn Any,
) -> Option<Result<PrivateSwapCarrierIdentityV1, norito::Error>> {
    use PrivateSwapCarrierKindV1 as Kind;
    if let Some(carrier) = instruction.downcast_ref::<RegisterPrivateSwapPoolV1>() {
        return Some(private_swap_carrier_instruction_identity_v1(
            Kind::RegisterPool,
            carrier,
        ));
    }
    if let Some(carrier) = instruction.downcast_ref::<UpdatePrivateSwapPoolV1>() {
        return Some(private_swap_carrier_instruction_identity_v1(
            Kind::UpdatePool,
            carrier,
        ));
    }
    if let Some(carrier) = instruction.downcast_ref::<RegisterPricedSettlementPrepareV1>() {
        return Some(private_swap_carrier_instruction_identity_v1(
            Kind::RegisterPrepare,
            carrier,
        ));
    }
    if let Some(carrier) = instruction.downcast_ref::<RecordPricedSettlementCommitV1>() {
        return Some(private_swap_carrier_instruction_identity_v1(
            Kind::RecordCommit,
            carrier,
        ));
    }
    instruction
        .downcast_ref::<ReleaseExpiredPricedSettlementV1>()
        .map(|carrier| private_swap_carrier_instruction_identity_v1(Kind::ReleaseExpired, carrier))
}

/// Derive the optional one-use carrier identity from a signed transaction.
///
/// A transaction without a private-swap instruction returns `Ok(None)`. With
/// one, the executable must be that single direct instruction, and the signer
/// and fee intent must be the ones its kind admits.
///
/// # Errors
///
/// Returns [`ValidationFail::NotPermitted`] when a private-swap instruction is
/// not the single direct instruction, or its signer or fee intent is refused.
pub fn signed_private_swap_carrier_binding_v1(
    transaction: &SignedTransaction,
) -> Result<Option<PrivateSwapCarrierBindingV1>, ValidationFail> {
    let explicit_carrier_count = transaction
        .instructions()
        .explicit_instructions()
        .filter(|instruction| is_private_swap_carrier_instruction_v1(instruction.as_any()))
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
    let identity = carrier_identity_v1(instruction)
        .ok_or_else(not_permitted)?
        .map_err(|error| {
            ValidationFail::InternalError(format!("failed to encode private-swap carrier: {error}"))
        })?;
    if let Some(carrier) = instruction.downcast_ref::<RegisterPricedSettlementPrepareV1>() {
        let intent = &carrier.barrier.manifest.intent;
        if transaction.signature_count()
            > iroha_data_model::privacy::PRIVATE_SETTLEMENT_MAX_CARRIER_SIGNERS_V1
            || intent.material.validate_sponsor().is_err()
            || transaction.authority() != intent.material.sponsor()
            || transaction.fee_payment_intent() != &intent.public_fee_intent
        {
            return Err(not_permitted());
        }
    }
    if identity.kind.is_continuation()
        && !matches!(
            transaction.fee_payment_intent(),
            FeePaymentIntent::Authority(_)
        )
    {
        return Err(not_permitted());
    }
    // Measure the wire without its bytes, so no refused allocation can reject the carrier.
    let wire = transaction.wire_plan_v1().map_err(|error| {
        ValidationFail::InternalError(format!(
            "failed to encode private-swap carrier transaction: {error}"
        ))
    })?;
    let signed_transaction_bytes =
        SignedTransaction::canonical_frame_len_from_wire_len_v1(wire.wire_length())
            .and_then(|bytes| u64::try_from(bytes).ok())
            .ok_or_else(|| {
                ValidationFail::InternalError("private-swap carrier frame length overflows".into())
            })?;
    if identity.kind != PrivateSwapCarrierKindV1::RegisterPrepare
        && signed_transaction_bytes > PRICED_SETTLEMENT_MAX_CONTINUATION_TRANSACTION_BYTES_V1
    {
        return Err(not_permitted());
    }
    Ok(Some(PrivateSwapCarrierBindingV1 {
        identity,
        signed_transaction_bytes,
        consumed: false,
    }))
}

fn not_permitted() -> ValidationFail {
    ValidationFail::NotPermitted(
        "a private-swap instruction requires one exact direct signed carrier with the signer and fee intent of its kind"
            .to_owned(),
    )
}

/// Closed failure while consuming a transaction-scoped private-swap binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PrivateSwapCarrierBindingErrorV1 {
    /// The committed private-settlement policy is unavailable.
    #[error("private-swap committed policy is unavailable")]
    Policy,
    /// Genesis configures policy and note pools before any monetary obligation.
    #[error("private-swap carriers are forbidden in genesis")]
    GenesisCarrier,
    /// No exact direct carrier was installed from the current signed payload.
    #[error("the current signed transaction has no bound private-swap carrier")]
    MissingBinding,
    /// The executing instruction or its kind differs from the signed carrier.
    #[error("private-swap instruction differs from the signed carrier")]
    InstructionMismatch,
    /// The signed transaction exceeds the frame bound of its kind.
    #[error("private-swap signed carrier exceeds its byte limit")]
    CarrierTooLarge,
    /// A nested or repeated execution attempted to replay the carrier.
    #[error("private-swap carrier was already consumed")]
    AlreadyConsumed,
    /// The transaction has no authenticated position in its block.
    #[error("private-swap carrier has no authenticated execution position")]
    Position,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::private_swap::tests::{BarrierSpecV1, PricedCoreFixtureV1, account, priced_fixture};
    use iroha_crypto::{Algorithm, KeyPair};
    use iroha_data_model::{
        isi::{InstructionBox, Log},
        nexus::SwapBookRootV1,
        transaction::TransactionBuilder,
    };
    use std::num::NonZeroU32;

    fn key(seed: u8) -> KeyPair {
        KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
    }

    fn signed(
        fixture: &PricedCoreFixtureV1,
        signer: u8,
        fee: FeePaymentIntent,
        instructions: Vec<InstructionBox>,
    ) -> SignedTransaction {
        let mut builder = TransactionBuilder::new(fixture.network_id, account(signer), fee)
            .with_instructions(instructions);
        builder.set_nonce(NonZeroU32::new(7).expect("nonce"));
        builder.sign(key(signer).private_key())
    }

    /// An authority-paid intent that is not the one the fixture intent commits to.
    fn authority_fee() -> FeePaymentIntent {
        FeePaymentIntent::authority(Vec::new(), std::num::NonZeroU64::new(1))
    }

    /// The fee intent the fixture's priced intent commits its sponsor to.
    fn committed_fee(fixture: &PricedCoreFixtureV1) -> FeePaymentIntent {
        fixture.ordinary_receipt.manifest.public_fee_intent.clone()
    }

    /// A sponsor-program intent: someone else's vault pays.
    fn sponsor_program_fee() -> FeePaymentIntent {
        FeePaymentIntent::sponsor(
            iroha_data_model::nexus::FeeSponsorProgramId::new(
                account(0x23),
                "priced_recorder".parse().expect("program name"),
            ),
            1,
            Vec::new(),
            None,
        )
    }

    fn carriers(fixture: &PricedCoreFixtureV1) -> [(PrivateSwapCarrierKindV1, InstructionBox); 5] {
        let market = &fixture.market;
        let barrier = fixture.barrier(&fixture.ledger, market, &BarrierSpecV1::new(1));
        [
            (
                PrivateSwapCarrierKindV1::RegisterPool,
                market.registration().into(),
            ),
            (
                PrivateSwapCarrierKindV1::UpdatePool,
                UpdatePrivateSwapPoolV1::new(
                    market.config.pool_id,
                    market.config.digest(),
                    market.initial_head,
                    11,
                    SwapBookRootV1::new([0x31; 32]),
                )
                .into(),
            ),
            (
                PrivateSwapCarrierKindV1::RegisterPrepare,
                RegisterPricedSettlementPrepareV1::new(barrier.clone()).into(),
            ),
            (
                PrivateSwapCarrierKindV1::RecordCommit,
                RecordPricedSettlementCommitV1::new(fixture.commit(&barrier, 0, [0, 1, 2])).into(),
            ),
            (
                PrivateSwapCarrierKindV1::ReleaseExpired,
                ReleaseExpiredPricedSettlementV1::new(
                    barrier.manifest.intent.bundle_id,
                    barrier.prepared_bundle_digest,
                )
                .into(),
            ),
        ]
    }

    #[test]
    fn kinds_name_five_distinct_wire_ids_and_two_continuations() {
        use PrivateSwapCarrierKindV1 as Kind;
        let kinds = [
            Kind::RegisterPool,
            Kind::UpdatePool,
            Kind::RegisterPrepare,
            Kind::RecordCommit,
            Kind::ReleaseExpired,
        ];
        let ids: std::collections::BTreeSet<_> = kinds.iter().map(|kind| kind.wire_id()).collect();
        assert_eq!(ids.len(), 5);
        assert_eq!(
            kinds.map(Kind::is_continuation),
            [false, false, false, true, true]
        );
    }

    #[test]
    fn identity_binds_the_kind_and_the_exact_instruction() {
        let fixture = priced_fixture();
        let market = &fixture.market;
        let update = UpdatePrivateSwapPoolV1::new(
            market.config.pool_id,
            market.config.digest(),
            market.initial_head,
            11,
            SwapBookRootV1::new([0x31; 32]),
        );
        let identity = private_swap_carrier_instruction_identity_v1(
            PrivateSwapCarrierKindV1::UpdatePool,
            &update,
        )
        .expect("identity");
        assert_eq!(identity.kind(), PrivateSwapCarrierKindV1::UpdatePool);
        assert_eq!(
            identity,
            private_swap_carrier_instruction_identity_v1(
                PrivateSwapCarrierKindV1::UpdatePool,
                &update.clone()
            )
            .expect("identity")
        );
        // The same bytes under another kind, and another instruction under the
        // same kind, are different identities.
        assert_ne!(
            identity,
            private_swap_carrier_instruction_identity_v1(
                PrivateSwapCarrierKindV1::RegisterPool,
                &update
            )
            .expect("identity")
        );
        let mut other = update;
        other.new_active_rank = 12;
        assert_ne!(
            identity,
            private_swap_carrier_instruction_identity_v1(
                PrivateSwapCarrierKindV1::UpdatePool,
                &other
            )
            .expect("identity")
        );
    }

    #[test]
    fn every_carrier_binds_only_as_the_single_direct_instruction() {
        let fixture = priced_fixture();
        let fee = authority_fee();
        assert_eq!(fixture.sponsor, account(0x23));
        for (kind, instruction) in carriers(&fixture) {
            // The registration needs the sponsor and its committed fee intent;
            // every other kind binds for another signer paying its own fee.
            let (signer, intent) = if kind == PrivateSwapCarrierKindV1::RegisterPrepare {
                (0x23, committed_fee(&fixture))
            } else {
                (0x52, fee.clone())
            };
            let alone = signed(&fixture, signer, intent.clone(), vec![instruction.clone()]);
            let binding = signed_private_swap_carrier_binding_v1(&alone)
                .expect("a single direct carrier binds")
                .expect("binding");
            assert_eq!(binding.kind(), kind);
            assert!(binding.signed_transaction_bytes() > 0);

            let beside = signed(
                &fixture,
                signer,
                intent.clone(),
                vec![
                    instruction.clone(),
                    Log::new(iroha_data_model::Level::INFO, "beside".to_owned()).into(),
                ],
            );
            assert!(
                signed_private_swap_carrier_binding_v1(&beside).is_err(),
                "{kind:?} beside another instruction"
            );
            let twice = signed(
                &fixture,
                signer,
                intent,
                vec![instruction.clone(), instruction],
            );
            assert!(
                signed_private_swap_carrier_binding_v1(&twice).is_err(),
                "{kind:?} twice"
            );
        }
        let ordinary = signed(
            &fixture,
            0x52,
            fee,
            vec![Log::new(iroha_data_model::Level::INFO, "plain".to_owned()).into()],
        );
        assert_eq!(signed_private_swap_carrier_binding_v1(&ordinary), Ok(None));
    }

    #[test]
    fn registration_needs_the_sponsor_and_its_committed_fee_intent() {
        let fixture = priced_fixture();
        let barrier = fixture.barrier(&fixture.ledger, &fixture.market, &BarrierSpecV1::new(1));
        let register: InstructionBox = RegisterPricedSettlementPrepareV1::new(barrier).into();
        let committed = committed_fee(&fixture);
        assert!(
            signed_private_swap_carrier_binding_v1(&signed(
                &fixture,
                0x23,
                committed.clone(),
                vec![register.clone()]
            ))
            .expect("sponsor carrier")
            .is_some()
        );
        // Another signer with the committed fee intent.
        assert!(
            signed_private_swap_carrier_binding_v1(&signed(
                &fixture,
                0x52,
                committed,
                vec![register.clone()]
            ))
            .is_err()
        );
        // The sponsor with another fee intent.
        let other_fee = authority_fee();
        assert_ne!(other_fee, committed_fee(&fixture));
        assert!(
            signed_private_swap_carrier_binding_v1(&signed(
                &fixture,
                0x23,
                other_fee,
                vec![register]
            ))
            .is_err()
        );
    }

    #[test]
    fn continuations_refuse_sponsor_program_fee_payment() {
        let fixture = priced_fixture();
        let sponsor_program = sponsor_program_fee();
        assert!(matches!(sponsor_program, FeePaymentIntent::Sponsor(_)));
        for (kind, instruction) in carriers(&fixture) {
            let outcome = signed_private_swap_carrier_binding_v1(&signed(
                &fixture,
                0x52,
                sponsor_program.clone(),
                vec![instruction],
            ));
            match kind {
                PrivateSwapCarrierKindV1::RecordCommit
                | PrivateSwapCarrierKindV1::ReleaseExpired => {
                    assert!(outcome.is_err(), "{kind:?} paid by a sponsor program");
                }
                PrivateSwapCarrierKindV1::RegisterPool | PrivateSwapCarrierKindV1::UpdatePool => {
                    assert!(
                        outcome.expect("pool carrier").is_some(),
                        "{kind:?} admits any fee intent"
                    );
                }
                PrivateSwapCarrierKindV1::RegisterPrepare => {
                    assert!(outcome.is_err(), "another signer and another fee intent");
                }
            }
        }
    }

    /// Execution binds the carrier of a committed transaction, so a node without memory for its
    /// wire must not reject it.
    #[test]
    fn binding_a_carrier_allocates_no_wire() {
        let fixture = priced_fixture();
        let [(_, pool), ..] = carriers(&fixture);
        let transaction = signed(&fixture, 0x61, authority_fee(), vec![pool]);
        let expected = signed_private_swap_carrier_binding_v1(&transaction)
            .expect("carrier")
            .expect("binding");
        assert_eq!(
            expected.signed_transaction_bytes(),
            u64::try_from(transaction.canonical_frame_len().unwrap()).unwrap()
        );
        let no_memory =
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        let (wire, binding) = norito::core::with_decode_limits_scope(no_memory, || {
            (
                transaction.encode_wire_v1(),
                signed_private_swap_carrier_binding_v1(&transaction),
            )
        });
        assert!(wire.is_err(), "the wire needs an allocation");
        assert_eq!(binding, Ok(Some(expected)));
    }

    #[test]
    fn a_binding_is_consumed_once_by_the_exact_instruction_within_its_frame_bound() {
        let fixture = priced_fixture();
        let [(_, pool), (_, update), ..] = carriers(&fixture);
        let transaction = signed(&fixture, 0x61, authority_fee(), vec![update.clone()]);
        let binding = signed_private_swap_carrier_binding_v1(&transaction)
            .expect("carrier")
            .expect("binding");
        let executing = carrier_identity_v1(update.as_any())
            .expect("carrier")
            .expect("identity");
        let other = carrier_identity_v1(pool.as_any())
            .expect("carrier")
            .expect("identity");
        let bytes = binding.signed_transaction_bytes();

        let mut substituted = binding;
        assert_eq!(
            substituted.consume(other, u64::MAX),
            Err(PrivateSwapCarrierBindingErrorV1::InstructionMismatch)
        );
        let mut oversized = binding;
        assert_eq!(
            oversized.consume(executing, bytes - 1),
            Err(PrivateSwapCarrierBindingErrorV1::CarrierTooLarge)
        );
        assert_eq!(
            oversized.consume(executing, 0),
            Err(PrivateSwapCarrierBindingErrorV1::CarrierTooLarge)
        );
        // A refused comparison does not use the binding up.
        assert_eq!(oversized.consume(executing, bytes), Ok(()));
        let mut once = binding;
        assert_eq!(once.consume(executing, bytes), Ok(()));
        assert_eq!(
            once.consume(executing, bytes),
            Err(PrivateSwapCarrierBindingErrorV1::AlreadyConsumed)
        );
    }

    #[test]
    fn the_recognizer_knows_exactly_the_five_instructions() {
        let fixture = priced_fixture();
        for (kind, instruction) in carriers(&fixture) {
            assert!(
                is_private_swap_carrier_instruction_v1(instruction.as_any()),
                "{kind:?}"
            );
            assert_eq!(
                carrier_identity_v1(instruction.as_any())
                    .expect("carrier")
                    .expect("identity")
                    .kind(),
                kind
            );
        }
        let log: InstructionBox =
            Log::new(iroha_data_model::Level::INFO, "plain".to_owned()).into();
        assert!(!is_private_swap_carrier_instruction_v1(log.as_any()));
        assert!(carrier_identity_v1(log.as_any()).is_none());
        // An ordinary carrier is not a private-swap carrier.
        let ordinary: InstructionBox =
            iroha_data_model::isi::private_settlement::AbortAtomicPrivateSettlementV1::new(
                fixture.ordinary_receipt.manifest.clone(),
                iroha_data_model::nexus::PrivateSettlementAbortReasonV1::ParticipantRejected,
            )
            .into();
        assert!(!is_private_swap_carrier_instruction_v1(ordinary.as_any()));
    }
}
