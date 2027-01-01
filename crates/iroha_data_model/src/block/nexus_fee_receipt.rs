//! Source/charge shape checks for receipt-bearing canonical execution outputs.
//! These checks do not authenticate execution, a fee policy, or finality.

use std::sync::{Arc, OnceLock};

use super::{NexusFeeReceipt, NexusFeeScheduleInputs, NexusFeeSettlementV1};
use crate::{
    block::execution_output::ExecutionOutputV1,
    isi::{InstructionRegistry, installed_instruction_registry},
    nexus::FeeDebitSource,
    transaction::{FeeChargeKind, SignedTransaction, TransactionEntrypoint, fee_metered_bytes},
};
use iroha_crypto::Hash;
use iroha_primitives::numeric::{Numeric, Quantity};

/// Hard portable bound on one actual Nexus receipt's canonical frame.
/// It includes the typed payer/program and every schedule field.
pub const MAX_NEXUS_FEE_RECEIPT_BYTES: usize = 16 * 1024;

// The standalone receipt and the enclosing Network row have distinct
// canonical frames. Keep only successful counts, never bytes or a verdict.
struct FlatFeeLengths {
    receipt: OnceLock<usize>,
    output: OnceLock<usize>,
}

fn measured_len(
    value: &impl norito::NoritoSerialize,
    slot: Option<&OnceLock<usize>>,
) -> Result<usize, norito::Error> {
    let Some(slot) = slot else {
        return norito::canonical_frame_len(value);
    };
    if let Some(&bytes) = slot.get() {
        return Ok(bytes);
    }
    let bytes = norito::canonical_frame_len(value)?;
    // Another thread measuring this same shape may have published first.
    let _ = slot.set(bytes);
    Ok(bytes)
}

impl NexusFeeReceipt {
    /// At an unmetered root a direct, integral flat fee has exactly one
    /// variable width. Both quantities have the same signed mantissa width.
    /// The other quantities are canonical zeros, the account and asset have
    /// fixed byte lengths, and the IDs, counters and height are fixed-width.
    /// This fixes every enclosing length prefix, including varint boundaries.
    fn flat_fee_lengths(&self) -> Option<&'static FlatFeeLengths> {
        if !norito::core::unmetered_encode_root() {
            return None;
        }
        let Self {
            version: _,
            source_id: _,
            dataspace_id: _,
            lane_id: _,
            block_height: _,
            debit_source: FeeDebitSource::Account(_),
            fee_asset_id: _,
            program_revision: None,
            lease_id: None,
            fee_amount,
            settlement: NexusFeeSettlementV1::Burn,
            schedule:
                NexusFeeScheduleInputs {
                    tx_bytes_len: _,
                    instruction_count: _,
                    gas_used: _,
                    base_fee,
                    per_byte_fee,
                    per_instruction_fee,
                    per_gas_unit_fee,
                },
        } = self
        else {
            return None;
        };
        if fee_amount.scale() != 0
            || base_fee.scale() != 0
            || fee_amount.mantissa() != base_fee.mantissa()
            || [per_byte_fee, per_instruction_fee, per_gas_unit_fee]
                .iter()
                .any(|rate| rate.scale() != 0 || !rate.is_zero())
        {
            return None;
        }
        // Cover the signed encodings of every positive u64, including its
        // possible sign byte. Wider amounts take the ordinary traversal.
        static WIDTHS: [FlatFeeLengths; 9] = [const {
            FlatFeeLengths {
                receipt: OnceLock::new(),
                output: OnceLock::new(),
            }
        }; 9];
        WIDTHS.get(fee_amount.mantissa().twos_byte_len().checked_sub(1)?)
    }

    /// Count this complete canonical receipt before settlement or publication.
    ///
    /// # Errors
    /// Propagates the canonical encoder's failure, including active work limits.
    pub fn budget_frame_len(&self) -> Result<usize, norito::Error> {
        measured_len(
            self,
            self.flat_fee_lengths().map(|lengths| &lengths.receipt),
        )
    }

    /// Bind public receipt structure to the exact network input and applying height.
    /// Consensus execution/finality must independently authenticate the charge.
    /// The metered byte count is the one execution bills, [`fee_metered_bytes`]
    /// of the signed transaction: its payload frame plus its bare witness
    /// (`specs/account_id_commitment.md` section 5.8).
    ///
    /// # Errors
    /// Rejects foreign source, payer/revision/caps, invalid arithmetic or oversized data.
    pub fn validate_for_network_input(
        &self,
        input: &TransactionEntrypoint,
        height: u64,
    ) -> Result<(), String> {
        self.validate_with_meter(input, height, fee_metered_bytes)
    }

    /// Only the local constructor may share its own measurement. Every
    /// received receipt goes through the independent signed-input meter.
    fn validate_with_meter(
        &self,
        input: &TransactionEntrypoint,
        height: u64,
        meter: impl FnOnce(&SignedTransaction) -> Result<usize, norito::Error>,
    ) -> Result<(), String> {
        let transaction = match input {
            TransactionEntrypoint::External(transaction) => transaction,
            TransactionEntrypoint::SealedReveal(reveal) => reveal.signed_transaction(),
            TransactionEntrypoint::SealedCommitment(_)
            | TransactionEntrypoint::AnonymousBallot(_) => {
                return Err("Nexus receipt source has no executed signed payload".into());
            }
        };
        let flat = self.flat_fee_lengths();
        if self.version != Self::VERSION
            || self.source_id != *Hash::from(input.hash()).as_ref()
            || self.block_height != height
            || height == 0
            || self.fee_amount.is_zero()
            || self.lease_id.is_some()
            || self.settlement != NexusFeeSettlementV1::Burn
            || measured_len(self, flat.map(|lengths| &lengths.receipt))
                .map_err(|error| error.to_string())?
                > MAX_NEXUS_FEE_RECEIPT_BYTES
        {
            return Err("Nexus receipt source, direct settlement or size differs".into());
        }
        let intent = transaction.fee_payment_intent();
        let selected = match intent.sponsor_program() {
            Some((program, revision)) => {
                self.debit_source == FeeDebitSource::SponsorProgram(program.clone())
                    && self.program_revision == Some(revision)
            }
            None => {
                self.debit_source == FeeDebitSource::Account(transaction.authority().clone())
                    && self.program_revision.is_none()
            }
        };
        let limit = intent
            .charge_limits()
            .iter()
            .find(|limit| limit.kind == FeeChargeKind::Nexus);
        if !selected
            || !limit.is_some_and(|limit| {
                limit.asset_definition_id == self.fee_asset_id
                    && limit.max_amount >= self.fee_amount
            })
            || self.schedule.tx_bytes_len
                != u64::try_from(meter(transaction).map_err(|error| error.to_string())?)
                    .map_err(|_| "Nexus metered length exceeds u64")?
        {
            return Err("Nexus receipt differs from its original signed fee intent".into());
        }
        // The shape check already established exact equality with the
        // bounded integer base and three scale-zero rates of zero. All
        // products and additions are exact for every u64 count.
        if flat.is_some() {
            return Ok(());
        }
        let mut amount = self.schedule.base_fee.clone();
        for (unit, count) in [
            (&self.schedule.per_byte_fee, self.schedule.tx_bytes_len),
            (
                &self.schedule.per_instruction_fee,
                self.schedule.instruction_count,
            ),
            (&self.schedule.per_gas_unit_fee, self.schedule.gas_used),
        ] {
            let component: Quantity = unit
                .try_mul_decimal(&Numeric::from(count))
                .map_err(|_| "Nexus receipt arithmetic exceeds numeric bounds")?;
            amount = amount
                .checked_add(&component)
                .map_err(|_| "Nexus receipt arithmetic exceeds numeric bounds")?;
        }
        if amount != self.fee_amount {
            return Err("Nexus receipt amount differs from actual schedule inputs".into());
        }
        Ok(())
    }
}

/// The original registry owner, including a still-cold default registry.
/// Only a canonical, unmetered root admits a single visit to the framed
/// payload and the bare witness.
struct TransferFeeProfile(Option<Arc<InstructionRegistry>>);

impl TransferFeeProfile {
    /// Keep the registry alive across one local measurement and its use.
    fn capture() -> Option<Self> {
        (norito::core::unmetered_encode_root()
            && norito::core::effective_decode_flags().is_none()
            && !norito::core::prepaid_validation_active()
            && norito::core::default_encode_flags() == norito::core::header_flags::COMPACT_LEN)
            .then(|| Self(installed_instruction_registry()))
    }

    /// Every install changes the owner even when restoring the same wire ID.
    fn unchanged(&self) -> bool {
        match (&self.0, Self::capture()) {
            (Some(before), Some(Self(Some(after)))) => Arc::ptr_eq(before, &after),
            (None, Some(Self(None))) => true,
            _ => false,
        }
    }
}

impl ExecutionOutputV1 {
    /// Produce a receipt for an empty successful Network transfer. The source
    /// and byte count in the template are overwritten. No supplied receipt or
    /// measurement is accepted as evidence of execution or funding.
    ///
    /// The caller must use ordinary execution if construction returns `None`.
    /// A received row must always go through [`Self::validate_structure`].
    #[must_use]
    pub fn with_measured_transfer_fee(
        mut self,
        inputs: &crate::block::SignedBlock,
        signed: &SignedTransaction,
        mut template: NexusFeeReceipt,
    ) -> Option<Self> {
        use crate::{
            asset::instructions::TransferAsset, isi::transfer::TransferBox, transaction::Executable,
        };

        let network = self.network()?;
        let input = inputs.network_entrypoint_at(usize::try_from(network.input_index).ok()?)?;
        let TransactionEntrypoint::External(actual) = input else {
            return None;
        };
        if !std::ptr::eq(actual, signed)
            || actual.attachments().is_some()
            || !actual.metadata().is_empty()
            || actual.fee_payment_intent().sponsor_program().is_some()
            || network.result.nexus_fee_receipt().is_some()
            || !matches!(&*network.result, Ok(steps) if steps.is_empty())
            || !network.result.batch_transfer_outcomes().is_empty()
            || !network.result.contract_events().is_empty()
            || !network.completions.is_empty()
            || self
                .trigger_lifecycle()
                .is_some_and(|trace| !trace.effects().is_empty())
        {
            return None;
        }
        let Executable::Instructions(list) = actual.instructions() else {
            return None;
        };
        let [instruction] = list.as_ref() else {
            return None;
        };
        let any = instruction.as_any();
        if !any.is::<TransferAsset>()
            && !matches!(
                any.downcast_ref::<TransferBox>(),
                Some(TransferBox::Asset(_))
            )
        {
            return None;
        }

        let height = inputs.header().height().get();
        template.source_id = *Hash::from(actual.try_hash_as_entrypoint().ok()?).as_ref();
        let profile = TransferFeeProfile::capture();
        let bytes = fee_metered_bytes(actual).ok()?;
        template.schedule.tx_bytes_len = u64::try_from(bytes).ok()?;
        if let Some(profile) = &profile {
            // For an External Network success the only structure check that
            // depends on the receipt is validate_for_network_input. Check the
            // entire remaining row (including any lifecycle trace) as usual.
            self.validate_structure(height, inputs).ok()?;
            template
                .validate_with_meter(input, height, |transaction| {
                    // This borrow covers the complete concrete instruction,
                    // signed terms and witness. Nothing escapes this call.
                    if std::ptr::eq(actual, transaction) && profile.unchanged() {
                        Ok(bytes)
                    } else {
                        fee_metered_bytes(transaction)
                    }
                })
                .ok()?;
        }
        let result = match &mut self {
            Self::Network(row) => &mut row.result,
            Self::NetworkWithLifecycle(row) => &mut row.execution.result,
            _ => return None,
        };
        result.set_nexus_fee_receipt(Some(template));
        if profile.is_none() {
            // In a bounded or noncanonical scope preserve the complete
            // receipt-bearing traversal, including its second meter visit.
            self.validate_structure(height, inputs).ok()?;
        }
        Some(self)
    }

    /// Count the complete canonical frame of an output for budget accounting.
    /// Only a plain Network terminal or empty direct flat-fee success has a
    /// reusable count. The input index is a fixed-width u32 in both cases.
    pub(in crate::block) fn budget_frame_len(&self) -> Result<usize, norito::Error> {
        static TERMINAL: OnceLock<usize> = OnceLock::new();
        let slot = match self {
            Self::Network(row)
                if matches!(&*row.result, Ok(steps) if steps.is_empty())
                    && row.result.batch_transfer_outcomes().is_empty()
                    && row.result.contract_events().is_empty()
                    && row.completions.is_empty() =>
            {
                row.result
                    .nexus_fee_receipt()
                    .and_then(NexusFeeReceipt::flat_fee_lengths)
                    .map(|lengths| &lengths.output)
            }
            Self::Network(_)
                if norito::core::unmetered_encode_root() && self.is_output_limit_rejection() =>
            {
                Some(&TERMINAL)
            }
            _ => None,
        };
        measured_len(self, slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        NetworkId,
        account::AccountId,
        block::{
            BlockHeader,
            execution_output::{ExecutionOutputV1, NetworkExecutionOutputV1},
            output_budget::{
                ExecutionOutputBudget, ExecutionOutputLimits, ExecutionOutputPhaseReservation,
            },
        },
        nexus::FeeSponsorProgramId,
        transaction::{
            FeeChargeLimit, FeePaymentIntent, TransactionBuilder, TransactionResult,
            error::{TransactionLimitError, TransactionRejectionReason},
        },
    };
    use iroha_crypto::{Algorithm, HashOf, KeyPair};

    fn fixture(sponsored: bool) -> (TransactionEntrypoint, NexusFeeReceipt) {
        let key = KeyPair::from_seed(vec![41; 32], Algorithm::Ed25519);
        let authority = AccountId::new(key.public_key().clone());
        let asset: crate::asset::AssetDefinitionId =
            "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
        let limits = vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            asset.clone(),
            Quantity::from(10_u32),
        )];
        let program = FeeSponsorProgramId::new(authority.clone(), "receipt".parse().unwrap());
        let intent = if sponsored {
            FeePaymentIntent::sponsor(program.clone(), 7, limits, None)
        } else {
            FeePaymentIntent::authority(limits, None)
        };
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::new(b"public receipt fixture"),
        ));
        let mut builder = TransactionBuilder::new(network, authority.clone(), intent);
        builder.set_creation_time(std::time::Duration::from_millis(123));
        let signed = builder.sign(key.private_key());
        let bytes = crate::transaction::fee_metered_bytes(&signed).unwrap() as u64;
        let input = TransactionEntrypoint::External(signed);
        let receipt = NexusFeeReceipt {
            version: NexusFeeReceipt::VERSION,
            source_id: *Hash::from(input.hash()).as_ref(),
            dataspace_id: iroha_model_base::topology::DataSpaceId::new(7),
            lane_id: iroha_model_base::topology::LaneId::new(1),
            block_height: 42,
            debit_source: if sponsored {
                FeeDebitSource::SponsorProgram(program)
            } else {
                FeeDebitSource::Account(authority)
            },
            fee_asset_id: asset,
            program_revision: sponsored.then_some(7),
            lease_id: None,
            fee_amount: Quantity::from(2_u32),
            settlement: NexusFeeSettlementV1::Burn,
            schedule: super::super::NexusFeeScheduleInputs {
                tx_bytes_len: bytes,
                instruction_count: 0,
                gas_used: 0,
                base_fee: Quantity::from(2_u32),
                per_byte_fee: Quantity::zero(),
                per_instruction_fee: Quantity::zero(),
                per_gas_unit_fee: Quantity::zero(),
            },
        };
        (input, receipt)
    }

    fn row(receipt: Option<NexusFeeReceipt>, reason_bytes: Option<usize>) -> ExecutionOutputV1 {
        let inner = reason_bytes.map_or_else(
            || Ok(Vec::new()),
            |bytes| {
                Err(TransactionRejectionReason::LimitCheck(
                    TransactionLimitError {
                        reason: "x".repeat(bytes),
                    },
                ))
            },
        );
        let mut result = TransactionResult::new(inner);
        result.set_nexus_fee_receipt(receipt);
        ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
            input_index: 0,
            result,
            completions: Vec::new(),
        })
    }

    #[test]
    fn flat_fee_counts_match_every_signed_width_and_exact_budget() {
        let (_, mut receipt) = fixture(false);
        let mut outputs = Vec::new();
        for width in 1..=9 {
            let next = 1_u128 << (8 * width - 1);
            for amount in [next - 1, next] {
                receipt.fee_amount = Quantity::from(amount);
                receipt.schedule.base_fee = receipt.fee_amount.clone();
                receipt.schedule.tx_bytes_len = if amount == next { 0 } else { u64::MAX };
                receipt.source_id = [if amount == next { 255 } else { 0 }; 32];
                receipt.block_height = receipt.schedule.tx_bytes_len;
                let lengths = receipt.flat_fee_lengths();
                assert_eq!(lengths.is_some(), amount < (1_u128 << 71));
                assert_eq!(
                    receipt.budget_frame_len().unwrap(),
                    norito::encode_canonical(&receipt).unwrap().len()
                );
                let mut output = row(Some(receipt.clone()), None);
                let ExecutionOutputV1::Network(network) = &mut output else {
                    unreachable!()
                };
                network.input_index = if amount == next { 0 } else { u32::MAX };
                outputs.push(output);
            }
        }
        outputs.extend([
            ExecutionOutputV1::network_output_limit_rejection(0),
            ExecutionOutputV1::network_output_limit_rejection(u32::MAX),
            row(None, Some(400)),
            row(Some(fixture(true).1), None),
            row(None, None),
        ]);
        let mut total = 0;
        let mut largest = 0;
        for output in &outputs {
            let len = norito::encode_canonical(output).unwrap().len();
            assert_eq!(output.budget_frame_len().unwrap(), len);
            largest = largest.max(len as u64);
            total += len as u64;
        }
        let mut limits = ExecutionOutputLimits {
            max_outputs: outputs.len().try_into().unwrap(),
            max_output_bytes: largest,
            max_total_output_bytes: total,
            max_executed_wire_bytes: total,
        };
        limits.validate_outputs(&outputs).unwrap();
        limits.max_total_output_bytes -= 1;
        assert_eq!(
            limits.validate_outputs(&outputs).unwrap_err(),
            "execution output aggregate exceeds applying byte policy"
        );
    }

    #[test]
    fn flat_fee_requires_the_actual_base_and_three_zero_integer_rates() {
        let (input, mut direct) = fixture(false);
        direct.schedule.gas_used = u64::MAX;
        direct.schedule.instruction_count = u64::MAX;
        direct.validate_for_network_input(&input, 42).unwrap();
        assert!(direct.flat_fee_lengths().is_some());
        for mut receipt in [fixture(true).1, direct.clone()] {
            if receipt.program_revision.is_none() {
                receipt.fee_amount = "0.2".parse().unwrap();
                receipt.schedule.base_fee = receipt.fee_amount.clone();
            }
            assert!(receipt.flat_fee_lengths().is_none());
        }
        for rate in 0..3 {
            let mut receipt = direct.clone();
            let schedule = &mut receipt.schedule;
            let unit = match rate {
                0 => &mut schedule.per_byte_fee,
                1 => &mut schedule.per_instruction_fee,
                _ => &mut schedule.per_gas_unit_fee,
            };
            *unit = Quantity::from(1_u32);
            assert!(receipt.flat_fee_lengths().is_none());
            assert!(receipt.validate_for_network_input(&input, 42).is_err());
        }
        direct.schedule.base_fee = Quantity::from(1_u32);
        assert!(direct.flat_fee_lengths().is_none());
        assert!(direct.validate_for_network_input(&input, 42).is_err());
    }

    /// Reuse must stop even for an identical registry reinstall or a scope
    /// which would have enough remaining work for another full traversal.
    #[test]
    fn transfer_fee_profile_refuses_changed_limits_layout_and_registry() {
        use norito::core::{DecodeLimits, WireLayout, WireLayoutGuard, with_decode_limits_scope};

        // Keep the model's thread-local test registry on a disposable thread.
        std::thread::spawn(|| {
            crate::isi::set_instruction_registry(InstructionRegistry::new());
            let profile = TransferFeeProfile::capture().unwrap();
            assert!(profile.unchanged());
            with_decode_limits_scope(
                DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 256),
                || assert!(!profile.unchanged()),
            );
            for layout in [WireLayout::Fixed, WireLayout::Dense] {
                let _guard = WireLayoutGuard::enter(layout);
                assert!(!profile.unchanged());
            }
            assert!(profile.unchanged());
            crate::isi::set_instruction_registry(InstructionRegistry::new());
            assert!(!profile.unchanged());
        })
        .join()
        .unwrap();
    }

    #[test]
    fn warm_frame_counts_keep_bounded_work_and_active_decode_checks() {
        use norito::core::{
            EncodeWorkBudget, EncodeWorkLimits, with_bounded_encode_work,
            with_cumulative_encode_work,
        };
        let (_, receipt) = fixture(false);
        let rows = [
            ExecutionOutputV1::network_output_limit_rejection(0),
            row(Some(receipt.clone()), None),
        ];
        for output in &rows {
            let warm = output.budget_frame_len().unwrap();
            let charge = |use_budget: bool| {
                let mut budget = EncodeWorkBudget::new(usize::MAX, usize::MAX);
                let len = with_cumulative_encode_work(&mut budget, || {
                    with_bounded_encode_work(
                        EncodeWorkLimits {
                            max_frame_bytes: 1 << 20,
                            max_byte_visits: usize::MAX,
                            max_operations: usize::MAX,
                            max_depth: 256,
                        },
                        || {
                            assert!(receipt.flat_fee_lengths().is_none());
                            if use_budget {
                                output.budget_frame_len()
                            } else {
                                norito::canonical_frame_len(output)
                            }
                        },
                    )
                })
                .unwrap()
                .unwrap();
                assert_eq!(warm, len);
                (
                    budget.remaining_byte_visits(),
                    budget.remaining_operations(),
                )
            };
            assert_eq!(charge(true), charge(false));
        }
        norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, usize::MAX, 64),
            || assert!(receipt.flat_fee_lengths().is_none()),
        );
    }

    #[test]
    fn network_leaf_hash_covers_direct_sponsored_and_oversized_receipts() {
        use crate::block::payload::output_leaf_hash;

        let (_, direct) = fixture(false);
        let (_, sponsored) = fixture(true);
        let mut wide = direct.clone();
        let quantity: Quantity = "9".repeat(150).parse().unwrap();
        wide.fee_amount = quantity.clone();
        wide.schedule.base_fee = quantity.clone();
        wide.schedule.per_byte_fee = quantity.clone();
        wide.schedule.per_instruction_fee = quantity.clone();
        wide.schedule.per_gas_unit_fee = quantity;
        let direct = row(Some(direct), None);
        let wide = row(Some(wide), None);
        assert!(norito::codec::encode_adaptive(&direct).len() <= 512);
        assert!(norito::codec::encode_adaptive(&wide).len() > 512);
        for output in [direct, row(Some(sponsored), None), wide] {
            assert_eq!(output_leaf_hash(&output), HashOf::new(&output));
            let frame = norito::encode_canonical(&output).unwrap();
            assert_eq!(
                norito::decode_canonical::<ExecutionOutputV1>(&frame).unwrap(),
                output
            );
        }
    }

    fn paid_output_and_transcript() -> (ExecutionOutputV1, crate::fastpq::TransferTranscript) {
        use crate::fastpq::{TransferDeltaTranscript, TransferTranscript};

        let (input, receipt) = fixture(false);
        let FeeDebitSource::Account(payer) = receipt.debit_source.clone() else {
            unreachable!()
        };
        let receiver = KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519);
        let batch_hash = Hash::from(input.hash());
        let transcript = TransferTranscript {
            batch_hash,
            deltas: vec![TransferDeltaTranscript {
                from_account: payer,
                to_account: AccountId::new(receiver.public_key().clone()),
                asset_definition: receipt.fee_asset_id.clone(),
                amount: Quantity::from(1_u32),
                from_balance_before: Quantity::from(10_u32),
                from_balance_after: Quantity::from(9_u32),
                to_balance_before: Quantity::zero(),
                to_balance_after: Quantity::from(1_u32),
                from_smt_witness: Default::default(),
                to_smt_witness: Default::default(),
            }],
            authority_digest: Hash::new(b"authority"),
            poseidon_preimage_digest: Some(Hash::new(b"transfer")),
        };
        (row(Some(receipt), None), transcript)
    }

    #[test]
    fn staged_result_replays_paid_network_output_and_transfer_transcript() {
        use crate::block::{
            BlockResult, RESULT_CHUNK_BYTES, StagedBlockResult, payload::output_leaf_hash,
        };
        use iroha_allocation::AllocationBudget;

        let (output, transcript) = paid_output_and_transcript();
        let batch_hash = transcript.batch_hash;
        let mut result = BlockResult {
            output_merkle: [output_leaf_hash(&output)].into_iter().collect(),
            outputs: vec![output],
            committed_fragment_count: 1,
            fastpq_transcripts: [(batch_hash, vec![transcript.clone()])].into(),
            ..BlockResult::default()
        };
        let budget = AllocationBudget::new(RESULT_CHUNK_BYTES);
        let prepare =
            |result: &BlockResult| StagedBlockResult::prepare(result, 0, u64::MAX, &budget);
        let staged = prepare(&result).expect("ordinary paid result fits");
        assert_eq!(budget.reserved_bytes(), RESULT_CHUNK_BYTES);
        assert!(
            prepare(&result).is_none(),
            "pool pressure is a scratch miss"
        );
        assert_eq!(
            norito::codec::encode_adaptive(&staged),
            norito::codec::encode_adaptive(&result)
        );
        drop(staged);
        assert_eq!(budget.reserved_bytes(), 0);
        result
            .fastpq_transcripts
            .insert(batch_hash, vec![transcript; 8]);
        assert!(prepare(&result).is_none(), "never replay partial results");
        assert_eq!(budget.reserved_bytes(), 0);
    }

    fn paid_result() -> crate::block::BlockResult {
        let (output, transcript) = paid_output_and_transcript();
        let mut result = crate::block::BlockResult::default();
        for i in 0..257_u32 {
            let mut output = output.clone();
            let ExecutionOutputV1::Network(network) = &mut output else {
                unreachable!()
            };
            network.input_index = i;
            let mut entry = transcript.clone();
            entry.batch_hash = Hash::new(i.to_le_bytes());
            entry.deltas[0].from_balance_before = Quantity::from(i + 1);
            entry.deltas[0].from_balance_after = Quantity::from(i);
            result
                .fastpq_transcripts
                .insert(entry.batch_hash, vec![entry]);
            result.outputs.push(output);
        }
        result.committed_fragment_count = 257;
        result
    }

    #[test]
    fn scheduled_paid_rows_preserve_receipts_map_order_and_wire_bytes() {
        use crate::block::{output_proposal::output_tree, output_staging::Rows};
        use iroha_allocation::AllocationBudget;
        let mut result = paid_result();
        let budget = AllocationBudget::new(257 * 1024);
        let mut staging = Rows::new(
            &result.outputs,
            &result.fastpq_transcripts,
            u64::MAX,
            &budget,
        )
        .unwrap();
        result.output_merkle = output_tree(&result.outputs, Some(&mut staging), |job| {
            std::thread::scope(|scope| {
                scope.spawn(job);
            });
        });
        assert_eq!(
            result.output_merkle,
            output_tree(&result.outputs, None, |_| {})
        );
        assert!(budget.reserved_bytes() > 0);
        assert_eq!(
            norito::codec::encode_adaptive(
                &staging.project(&result).expect("complete paid result")
            ),
            norito::codec::encode_adaptive(&result)
        );
        assert!(staging.project(&result.clone()).is_none());
        norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
            assert!(staging.project(&result).is_none());
        });
        drop(staging);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn scheduled_paid_rows_never_replay_incomplete_or_refused_slots() {
        use crate::block::{output_proposal::output_tree, output_staging::Rows};
        use iroha_allocation::AllocationBudget;
        let mut result = paid_result();
        let budget = AllocationBudget::new(257 * 1024);
        assert!(
            Rows::new(
                &result.outputs,
                &result.fastpq_transcripts,
                257 * 1024 - 1,
                &budget
            )
            .is_none()
        );
        assert!(
            Rows::new(
                &result.outputs[..256],
                &result.fastpq_transcripts,
                u64::MAX,
                &budget
            )
            .is_none()
        );
        let serial = output_tree(&result.outputs, None, |_| {});
        for mode in 0..3 {
            let mut staging = Rows::new(
                &result.outputs,
                &result.fastpq_transcripts,
                u64::MAX,
                &budget,
            )
            .unwrap();
            let refused =
                (mode == 0).then(|| budget.try_reserve_bytes(budget.limit_bytes()).unwrap());
            let tree = output_tree(&result.outputs, Some(&mut staging), |job| match mode {
                0 => job(),
                1 => (),
                _ => {
                    norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), job)
                }
            });
            assert_eq!(tree, serial);
            assert!(staging.project(&result).is_none());
            drop(refused);
            assert_eq!(budget.reserved_bytes(), 0);
        }
        let (_, entries) = result.fastpq_transcripts.iter_mut().next_back().unwrap();
        entries.resize(8, entries[0].clone());
        {
            let mut staging = Rows::new(
                &result.outputs,
                &result.fastpq_transcripts,
                u64::MAX,
                &budget,
            )
            .unwrap();
            let last = result.outputs.len() - 1;
            assert_eq!(
                staging.start(&result.outputs).unwrap().capture(last),
                Some(crate::block::payload::output_leaf_hash(
                    &result.outputs[last]
                ))
            );
            assert_eq!(
                output_tree(&result.outputs, Some(&mut staging), |job| job()),
                serial
            );
            assert!(budget.reserved_bytes() > 0);
            assert!(staging.project(&result).is_none());
        }
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[cfg(feature = "transparent_api")]
    #[test]
    fn paid_result_installation_checks_the_real_wire_and_declined_worker() {
        use crate::block::{OutputProposal, decode_framed_signed_block, output_test_support};
        let block = output_test_support::proposal(257);
        let wire = block.encode_wire().unwrap();
        let mut mangled = wire.clone();
        *mangled.last_mut().unwrap() ^= 1;
        let mut result = paid_result();
        // This proposal has no fees. The test above covers the charged leaves.
        result.outputs = (0..257)
            .map(|i| output_test_support::network(i, Ok(vec![])))
            .collect();
        let mut expected = None;
        for (candidate, run) in [(&wire, true), (&wire, false), (&mangled, true)] {
            let mut installed = block.clone();
            let (_, measured) = OutputProposal::new(&mut installed)
                .install(
                    result.outputs.clone(),
                    257,
                    result.fastpq_transcripts.clone(),
                    vec![],
                    Default::default(),
                    Default::default(),
                    &output_test_support::limits(),
                    Some(candidate),
                    |job| {
                        if run {
                            job()
                        }
                    },
                )
                .unwrap();
            let bytes = installed.encode_wire().unwrap();
            assert_eq!(measured, Some((bytes.len() as u64, Hash::new(&bytes))));
            assert_eq!(decode_framed_signed_block(&bytes).unwrap(), installed);
            assert_eq!(expected.get_or_insert_with(|| bytes.clone()), &bytes);
        }
    }

    #[test]
    fn actual_receipt_is_required_nullable_and_changes_the_result_leaf() {
        let (input, receipt) = fixture(false);
        let plain = row(None, None);
        let charged = row(Some(receipt), None);
        charged.validate_structure(42, &[input]).unwrap();
        assert_ne!(
            plain.network().unwrap().result.hash(),
            charged.network().unwrap().result.hash()
        );
        assert_ne!(
            norito::encode_canonical(&plain).unwrap(),
            norito::encode_canonical(&charged).unwrap()
        );
        for row in [plain, charged] {
            let bytes = norito::encode_canonical(&row).unwrap();
            assert_eq!(
                norito::decode_canonical::<ExecutionOutputV1>(&bytes).unwrap(),
                row
            );
            let value = norito::json::to_value(&row.network().unwrap().result).unwrap();
            assert_eq!(
                norito::json::from_value::<TransactionResult>(value.clone()).unwrap(),
                row.network().unwrap().result
            );
            let mut omitted = value;
            omitted.as_object_mut().unwrap().remove("nexus_fee_receipt");
            assert!(norito::json::from_value::<TransactionResult>(omitted).is_err());
        }
    }

    #[test]
    fn canonical_result_without_nullable_receipt_slot_is_rejected() {
        #[derive(norito::NoritoSerialize, norito::NoritoSchema)]
        #[norito_schema(name = "iroha_data_model::transaction::signed::model::TransactionResult")]
        struct MissingReceiptSlot(
            crate::transaction::TransactionResultInner,
            Vec<crate::events::data::prelude::AssetBatchTransferOutcome>,
            crate::smart_contract::event::ContractEmissionsV1,
        );
        // The intentionally incomplete frame advertises the actual result identity.
        assert_eq!(
            norito::schema::identity::frame_hash::<MissingReceiptSlot>(),
            norito::schema::identity::frame_hash::<TransactionResult>(),
        );
        let bytes = norito::encode_canonical(&MissingReceiptSlot(
            Ok(Vec::new()),
            Vec::new(),
            crate::smart_contract::event::ContractEmissionsV1::default(),
        ))
        .unwrap();
        assert!(norito::decode_canonical::<TransactionResult>(&bytes).is_err());

        // Derive malformed bare payloads from successful same-type controls, so
        // neither a root-frame identity nor a checksum can explain rejection.
        let (_, receipt) = fixture(false);
        for output in [row(None, None), row(Some(receipt), None)] {
            let result = &output.network().unwrap().result;
            let flags = norito::core::default_encode_flags();
            let _flags = norito::core::DecodeFlagsGuard::enter(flags);
            let mut payload = Vec::new();
            let mut encoder = norito::core::Encoder::for_buffer(&mut payload);
            norito::SerializePayload::serialize(result, &mut encoder).unwrap();
            let (decoded, used) =
                norito::core::decode_field_canonical::<TransactionResult>(&payload).unwrap();
            assert_eq!(used, payload.len());
            assert_eq!(decoded, *result);

            let mut receipt_offset = 0;
            for _ in 0..2 {
                let (length, header) =
                    norito::core::read_len_from_slice_with_flags(&payload[receipt_offset..], flags)
                        .unwrap();
                receipt_offset += header + length;
            }
            let (length, header) =
                norito::core::read_len_from_slice_with_flags(&payload[receipt_offset..], flags)
                    .unwrap();
            assert!(length > 0, "the present Option must encode an explicit tag");
            let receipt_end = receipt_offset + header + length;
            let receipt_payload = &payload[receipt_offset + header..receipt_end];
            let (decoded_receipt, used) =
                norito::core::decode_field_canonical::<Option<NexusFeeReceipt>>(receipt_payload)
                    .unwrap();
            assert_eq!(used, receipt_payload.len());
            assert_eq!(decoded_receipt.as_ref(), result.nexus_fee_receipt());
            if result.nexus_fee_receipt().is_none() {
                assert_eq!(receipt_payload, &[0]);
            }

            // The required event field follows the receipt in the current tuple.
            // Keep it byte-for-byte in both mutations so only the receipt differs.
            let tail = &payload[receipt_end..];
            let (event_length, event_header) =
                norito::core::read_len_from_slice_with_flags(tail, flags).unwrap();
            assert_eq!(event_header + event_length, tail.len());
            let (events, used) = norito::core::decode_field_canonical::<
                crate::smart_contract::event::ContractEmissionsV1,
            >(&tail[event_header..])
            .unwrap();
            assert_eq!(used, event_length);
            assert_eq!(&events, result.contract_events());

            let mut missing_slot = payload[..receipt_offset].to_vec();
            missing_slot.extend_from_slice(tail);
            assert!(
                norito::core::decode_field_canonical::<TransactionResult>(&missing_slot).is_err()
            );
            let mut missing_option_tag = payload[..receipt_offset].to_vec();
            norito::core::write_len_to_vec_with_flags(&mut missing_option_tag, 0, flags);
            missing_option_tag.extend_from_slice(tail);
            assert!(
                norito::core::decode_field_canonical::<TransactionResult>(&missing_option_tag)
                    .is_err()
            );
        }
    }

    #[test]
    fn receipt_rejects_foreign_source_height_asset_revision_payer_amount_and_meter() {
        for sponsored in [false, true] {
            let (input, receipt) = fixture(sponsored);
            receipt.validate_for_network_input(&input, 42).unwrap();
            let mut variants = Vec::new();
            let mut changed = receipt.clone();
            changed.source_id[0] ^= 1;
            variants.push(changed);
            let mut changed = receipt.clone();
            changed.block_height += 1;
            variants.push(changed);
            let mut changed = receipt.clone();
            changed.program_revision = Some(8);
            variants.push(changed);
            let mut changed = receipt.clone();
            changed.lease_id = Some(Hash::new(b"unsupported lease"));
            variants.push(changed);
            let mut changed = receipt.clone();
            changed.fee_amount = Quantity::zero();
            variants.push(changed);
            let mut changed = receipt.clone();
            changed.fee_amount = Quantity::from(11_u32);
            variants.push(changed);
            let mut changed = receipt.clone();
            changed.schedule.tx_bytes_len += 1;
            variants.push(changed);
            // The payload frame alone omits the carried witness that execution bills.
            let TransactionEntrypoint::External(signed) = &input else {
                unreachable!("the fixture input is external")
            };
            let mut changed = receipt.clone();
            changed.schedule.tx_bytes_len =
                norito::canonical_frame_len(signed.payload()).unwrap() as u64;
            assert_ne!(changed.schedule.tx_bytes_len, receipt.schedule.tx_bytes_len);
            variants.push(changed);
            let mut changed = receipt.clone();
            changed.schedule.base_fee = Quantity::from(3_u32);
            variants.push(changed);
            let mut changed = receipt.clone();
            changed.debit_source = FeeDebitSource::Account(AccountId::new(
                KeyPair::from_seed(vec![42; 32], Algorithm::Ed25519)
                    .public_key()
                    .clone(),
            ));
            variants.push(changed);
            let mut changed = receipt.clone();
            changed.fee_asset_id = crate::asset::AssetDefinitionId::derive_from_components(
                iroha_model_base::domain::DomainId::try_new("fee", "universal").unwrap(),
                "other".parse().unwrap(),
            );
            variants.push(changed);
            for variant in variants {
                assert!(variant.validate_for_network_input(&input, 42).is_err());
            }
        }
    }

    #[test]
    fn oversized_rejection_preserves_actual_charge_and_later_terminal_budget() {
        let (_, receipt) = fixture(false);
        let terminal = ExecutionOutputV1::network_output_limit_rejection(0);
        let unit = norito::canonical_frame_len(&terminal).unwrap() as u64;
        let maximum =
            norito::canonical_frame_len(&row(Some(receipt.clone()), Some(256))).unwrap() as u64;
        let limits = ExecutionOutputLimits {
            max_outputs: 2,
            max_output_bytes: maximum,
            max_total_output_bytes: maximum + unit,
            max_executed_wire_bytes: 1024 * 1024,
        };
        let mut budget = ExecutionOutputBudget::new(
            limits,
            [
                ExecutionOutputPhaseReservation {
                    count: 2,
                    terminal_bytes_per_output: unit,
                },
                ExecutionOutputPhaseReservation {
                    count: 0,
                    terminal_bytes_per_output: 0,
                },
                ExecutionOutputPhaseReservation {
                    count: 0,
                    terminal_bytes_per_output: 0,
                },
            ],
        )
        .unwrap();
        let retained = budget
            .begin(terminal.clone())
            .unwrap()
            .finish_network_rejection(row(Some(receipt.clone()), Some(32_768)))
            .unwrap();
        assert_eq!(retained.result().nexus_fee_receipt(), Some(&receipt));
        assert!(!retained.is_output_limit_rejection());
        assert!(norito::canonical_frame_len(&retained).unwrap() as u64 <= maximum);
        budget
            .begin(ExecutionOutputV1::network_output_limit_rejection(1))
            .unwrap()
            .finish(ExecutionOutputV1::network_output_limit_rejection(1))
            .unwrap();
        assert_eq!(budget.finish().unwrap().0, 2);
    }

    #[test]
    fn unfunded_paid_rejection_refuses_carrier_instead_of_losing_fee_evidence() {
        let (_, receipt) = fixture(false);
        let terminal = ExecutionOutputV1::network_output_limit_rejection(0);
        let unit = norito::canonical_frame_len(&terminal).unwrap() as u64;
        let limits = ExecutionOutputLimits {
            max_outputs: 1,
            max_output_bytes: unit,
            max_total_output_bytes: unit,
            max_executed_wire_bytes: 1024 * 1024,
        };
        let mut budget = ExecutionOutputBudget::new(
            limits,
            [
                ExecutionOutputPhaseReservation {
                    count: 1,
                    terminal_bytes_per_output: unit,
                },
                ExecutionOutputPhaseReservation {
                    count: 0,
                    terminal_bytes_per_output: 0,
                },
                ExecutionOutputPhaseReservation {
                    count: 0,
                    terminal_bytes_per_output: 0,
                },
            ],
        )
        .unwrap();
        assert!(
            budget
                .begin(terminal)
                .unwrap()
                .finish_network_rejection(row(Some(receipt), Some(32_768)))
                .is_err()
        );
        assert!(budget.finish().is_err());
    }
}
