//! Source receipts for the governed keyed-State Network executor.
//!
//! The original output owner brackets one source, including callback and fee
//! application. Rejected, deferred and output-limit attempts never emit a write.

use super::{
    EventBox, ExecutionAttemptError, ExecutionOutputV1, Hash, StateBlock, TransactionEntrypoint,
};
use crate::{
    exec_witness::{self, ExecWitnessCaptureIdentity},
    execution_attempt::norito_decode_attempt_error,
    state::world_projection::world_state_accumulator::world_state_cut::CutError,
};
use iroha_data_model::fastpq::TransferTranscript;

type AttemptError = ExecutionAttemptError<String>;

/// No decoded object can supply this pre-execution cut or its recorder.
pub(super) struct SourceReceipt<'source> {
    genesis: Option<&'source crate::block::AuthenticatedGenesisTransaction>,
    capture: ExecWitnessCaptureIdentity,
    index: u32,
    call: Hash,
    before: [u8; 32],
    event_start: usize,
}

fn cut_error(error: CutError) -> AttemptError {
    match error {
        CutError::Invalid(reason) => AttemptError::Rejected(reason),
        CutError::Deferred(original) => AttemptError::Deferred(original),
    }
}

fn codec_error(error: norito::Error) -> AttemptError {
    norito_decode_attempt_error(error, |cause| cause.to_string())
}

impl<'source> SourceReceipt<'source> {
    pub(super) fn begin(
        state: &StateBlock<'_>,
        index: u32,
        input: &TransactionEntrypoint,
        genesis: Option<&'source crate::block::AuthenticatedGenesisTransaction>,
    ) -> Result<Option<Self>, AttemptError> {
        if !state.axt_source_receipts_selected()? {
            return Ok(None);
        }
        let capture = exec_witness::current_exec_witness_capture_identity()
            .ok_or("AXT Network receipt requires the original block recorder")?;
        let call = Hash::from(input.execution_call_hash());
        if state.fastpq_transcripts.contains_key(&call)
            || state
                .fastpq_quantity_candidate
                .receipt_commitment(&call)
                .is_some()
        {
            return Err("AXT source already has applied quantity effects".into());
        }
        // Both projections use the current cut, never the predecessor block's
        // root. Projecting leaves the actual block seal for the common tail.
        let before = state
            .project_receipt_transition(genesis)
            .map_err(cut_error)?;
        Ok(Some(Self {
            genesis,
            capture,
            index,
            call,
            before: before.world_state_root.0,
            event_start: state.world.external_event_buf.len(),
        }))
    }

    pub(super) fn record(
        self,
        state: &StateBlock<'_>,
        row: &ExecutionOutputV1,
    ) -> Result<(), AttemptError> {
        if row.network_index() != Some(self.index) || !row.result().is_ok() {
            return Err("AXT receipt requires its successful Network result".into());
        }
        let after = state
            .project_receipt_transition(self.genesis)
            .map_err(cut_error)?
            .world_state_root
            .0;
        let events = state
            .world
            .external_event_buf
            .get(self.event_start..)
            .ok_or("AXT Network event prefix was lost")?;
        let transcripts = state
            .fastpq_transcripts
            .get(&self.call)
            .map_or(&[][..], Vec::as_slice);
        if transcripts
            .iter()
            .any(|entry| entry.batch_hash != self.call || entry.deltas.is_empty())
        {
            return Err("AXT Network receipt has a malformed transfer transcript".into());
        }
        // The mandatory journal also includes mints, burns and retirements.
        // Its digest never depends on optional proof archive availability.
        let quantity = state
            .fastpq_quantity_candidate
            .receipt_commitment(&self.call)
            .map(|commitment| commitment.digest())
            .transpose()
            .map_err(codec_error)?;
        let effects = self
            .effects_digest(after, row, events, transcripts, quantity)
            .map_err(codec_error)?;
        exec_witness::record_write_axt_source_receipt(
            &self.capture,
            self.call,
            self.index,
            after,
            effects,
        )
    }

    /// Stream complete canonical Norito frames in this order. Each variable
    /// sequence begins with its u64 count. No block-finality field or witness
    /// write participates in its own receipt.
    fn effects_digest(
        &self,
        after: [u8; 32],
        output: &ExecutionOutputV1,
        events: &[EventBox],
        transfers: &[TransferTranscript],
        quantity: Option<Hash>,
    ) -> Result<Hash, norito::Error> {
        use norito::core::write_canonical_to_writer as frame;
        let mut encoded = Ok(());
        let digest = Hash::new_from_writer(|writer| {
            writer.write_all(b"iroha:axt:network-execution-effects:v1\0")?;
            encoded = (|| -> Result<(), norito::Error> {
                frame(&self.call, writer)?;
                frame(&self.index, writer)?;
                frame(&self.before, writer)?;
                frame(&after, writer)?;
                frame(output, writer)?;
                frame(&(events.len() as u64), writer)?;
                for event in events {
                    frame(event, writer)?;
                }
                frame(&(transfers.len() as u64), writer)?;
                for transcript in transfers {
                    frame(transcript, writer)?;
                }
                frame(&quantity, writer)
            })();
            Ok(())
        })
        .map_err(norito::Error::Io)?;
        encoded?;
        Ok(digest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        state::World,
        sumeragi::test_chain::{CertifiedTestChain, Signers, TestChainConfig},
    };
    use iroha_data_model::{
        block::execution_output::NetworkExecutionOutputV1,
        events::time::{TimeEvent, TimeInterval},
        execution_witness::ExecutionWitnessKeyTagV1,
        isi::{SetKeyValue, Unregister},
        nexus::{axt_source_receipt_opening_v1, verify_axt_source_receipt_opening_v1},
        parameter::Parameter,
        transaction::TransactionResult,
    };
    use iroha_primitives::json::Json;
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};

    #[test]
    fn only_the_original_axt_genesis_receipt_can_observe_the_pending_fee_policy() {
        use crate::block::{authenticate_genesis_block_intents, genesis_policies::GenesisPolicies};
        use iroha_data_model::account::AccountId;

        let mut config = TestChainConfig::new(World::new(), 1_000);
        config.genesis_parameters.push(Parameter::Custom(
            crate::runtime::catalog::axt_source_receipts_genesis_parameter_v1().unwrap(),
        ));
        let prepared = CertifiedTestChain::prepare(config).unwrap();
        let block = prepared.genesis.block();
        let authority = AccountId::new(prepared.genesis.public_key().clone());
        let source = authenticate_genesis_block_intents(block, &authority).unwrap();
        let first = source.transaction_for(block, 0).unwrap();
        let mut policies = Some(source.initial_policies(block).unwrap());
        let state = &prepared.state;
        let generation = state.state_view_generation();
        let (mut overlay, recorder) = state
            .block_with_recorded_pristine_carrier_stage(
                block,
                |overlay| {
                    GenesisPolicies::install(&mut policies, block, overlay, state, generation)
                        .map_err(|error| error.to_string())
                },
                |error| error,
            )
            .unwrap();
        let missing = |error| {
            assert!(matches!(error, CutError::Invalid(reason)
                if reason.contains("committed root fee policy is missing")));
        };
        assert!(overlay.world.parameters.get().root_fees().is_none());
        assert!(overlay.axt_source_receipts_selected().unwrap());
        // Match the production output phase, which stages the signed membership
        // before opening the first receipt.
        overlay
            .stage_prepaid_ordinary_carrier_membership(block, std::num::NonZeroUsize::MIN)
            .unwrap();
        let before = overlay.project_receipt_transition(Some(&first)).unwrap();
        missing(overlay.project_keyed_state_transition().unwrap_err());
        missing(overlay.seal_state_transition().unwrap_err());
        let foundation = overlay.genesis_runtime_foundation.take().unwrap();
        missing(
            overlay
                .project_receipt_transition(Some(&first))
                .unwrap_err(),
        );
        overlay.genesis_runtime_foundation = Some(foundation);
        let retry = overlay.project_receipt_transition(Some(&first)).unwrap();
        assert_eq!(before.world_state_root, retry.world_state_root);
        assert!(overlay.world.parameters.get().root_fees().is_none());
        drop((overlay, recorder));
        assert_eq!(state.committed_height(), 0);
        assert_eq!(state.state_view_generation(), generation);
        assert_eq!(prepared.kura.blocks_count(), 0);
    }

    #[test]
    fn only_successful_inputs_under_the_selected_service_open_at_their_own_positions() {
        let _epoch = crossbeam_epoch::pin();
        for selected in [false, true] {
            let mut config = TestChainConfig::new(World::new(), 1_000);
            config.genesis_key = ALICE_KEYPAIR.clone();
            if selected {
                config.genesis_parameters.push(Parameter::Custom(
                    crate::runtime::catalog::axt_source_receipts_genesis_parameter_v1().unwrap(),
                ));
            } else {
                crate::runtime::keyed_state::install_for_test(&mut config.world);
            }
            let mut chain = CertifiedTestChain::start(config).unwrap();
            let write = |value: u32| {
                chain.sign(
                    &ALICE_KEYPAIR,
                    [SetKeyValue::account(
                        ALICE_ID.clone(),
                        "receipt".parse().unwrap(),
                        Json::new(value),
                    )
                    .into()],
                    1_001,
                )
            };
            let rejected = chain.sign(
                &ALICE_KEYPAIR,
                [Unregister::account(BOB_ID.clone()).into()],
                1_001,
            );
            let proposal = chain.proposal(None, vec![write(1), rejected, write(2)]);
            let mut pending = chain
                .begin_proposal(proposal, iroha_sumeragi::types::ControlWitness::default())
                .unwrap();
            pending.prepare(Signers::Quorum).unwrap();
            pending.publish(Signers::Quorum).unwrap();
            let original = pending.take_finalized_fastpq_source().unwrap();
            let committed = original.native().committed();
            let block = committed.block();
            let writes = original.offered_wire_for_test();
            let root = committed.commitment().execution.ordinary_writes_root;
            assert_eq!(
                writes
                    .writes
                    .iter()
                    .filter(|kv| {
                        kv.key.first() == Some(&(ExecutionWitnessKeyTagV1::AxtSourceReceipt as u8))
                    })
                    .count(),
                if selected { 2 } else { 0 },
            );
            let mut first = None;
            for index in 0..3 {
                let (_, output) = block.network_execution_output_at(index).unwrap();
                assert_eq!(output.result().is_ok(), index != 1);
                let opening = axt_source_receipt_opening_v1(writes, [7; 32], index, 1024, 1 << 20);
                if !selected || index == 1 {
                    assert!(opening.is_none());
                    continue;
                }
                let (receipt, path) = opening.unwrap();
                let input = block.network_entrypoint_at(index as usize).unwrap();
                assert_eq!(
                    receipt.source_tx_commitment,
                    <[u8; 32]>::from(Hash::from(input.execution_call_hash()))
                );
                assert!(verify_axt_source_receipt_opening_v1(
                    &receipt, index, root, &path
                ));
                if index == 0 {
                    first = Some(receipt.post_transaction_state_root);
                } else {
                    assert_ne!(first.unwrap(), receipt.post_transaction_state_root);
                }
            }
        }
    }

    #[test]
    fn receipt_effects_bind_the_ordered_events_transfers_quantity_tape_and_result() {
        let _guard = exec_witness::begin_exec_witness_capture().unwrap();
        let mut receipt = SourceReceipt {
            genesis: None,
            capture: exec_witness::current_exec_witness_capture_identity().unwrap(),
            index: 0,
            call: Hash::new(b"call"),
            before: [1; 32],
            event_start: 0,
        };
        let result = ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
            input_index: 0,
            result: TransactionResult::new(Ok(vec![])),
            completions: vec![],
        });
        let events = [10, 20].map(|since_ms| {
            EventBox::Time(TimeEvent::new(TimeInterval {
                since_ms,
                length_ms: 1,
            }))
        });
        let transfers = [1, 2].map(|authority| TransferTranscript {
            batch_hash: receipt.call,
            authority_digest: Hash::new([authority]),
            deltas: vec![],
            poseidon_preimage_digest: None,
        });
        let tape = Some(Hash::new(b"quantity"));
        let digest = receipt
            .effects_digest([2; 32], &result, &events, &transfers, tape)
            .unwrap();
        let mut reordered = events.clone();
        reordered.reverse();
        let mut altered = transfers.clone();
        altered.reverse();
        for changed in [
            receipt.effects_digest([3; 32], &result, &events, &transfers, tape),
            receipt.effects_digest([2; 32], &result, &reordered, &transfers, tape),
            receipt.effects_digest([2; 32], &result, &events, &altered, tape),
            receipt.effects_digest([2; 32], &result, &events, &transfers, None),
            receipt.effects_digest(
                [2; 32],
                &ExecutionOutputV1::network_output_limit_rejection(0),
                &events,
                &transfers,
                tape,
            ),
        ] {
            assert_ne!(digest, changed.unwrap());
        }
        receipt.before[0] ^= 1;
        assert_ne!(
            digest,
            receipt
                .effects_digest([2; 32], &result, &events, &transfers, tape)
                .unwrap()
        );
    }

    #[test]
    fn local_receipt_failures_remain_deferred() {
        let deferred = ivm::error::ExecutionDeferral::ActiveMemoryCapacity;
        assert!(
            matches!(cut_error(CutError::Deferred(deferred.into())), AttemptError::Deferred(original) if original.reason() == deferred)
        );
        assert!(matches!(
            cut_error(CutError::Invalid("changed".into())),
            AttemptError::Rejected(_)
        ));
        assert!(matches!(
            codec_error(norito::Error::AllocationFailed { bytes: 1 }),
            AttemptError::Deferred(_)
        ));
        assert!(matches!(
            codec_error(norito::Error::NonCanonicalEncoding),
            AttemptError::Rejected(_)
        ));
    }
}
