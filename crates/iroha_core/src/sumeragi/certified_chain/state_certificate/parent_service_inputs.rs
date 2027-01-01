//! Prepare the cold external identities used by the parent QC's first header check.
//!
//! The ordinary commitment validator still visits all inputs in order, computes
//! the Merkle root and checks every payload commitment. Each worker borrows the
//! exact transaction the block gate checked. It cannot populate a memo itself.
//! For a caller that starts the signature equations early, the same encoding
//! also yields each signed message.

use iroha_data_model::{
    account::address::{ChainDiscriminantGuard, chain_discriminant},
    asset::instructions::TransferAsset,
    block::SignedBlock,
    isi::TransferBox,
    sumeragi_finality::ComparedProposal,
    transaction::{Executable, TransactionEntrypoint, signed::PreparedEntrypointIdentity},
};
use rayon::prelude::*;

use crate::{
    block::ahead::{EquationInput, EquationInputs},
    tx::{BlockInputsChecked, Ed25519EvidenceContext},
};

/// Check the caller's scope and install at most this many identities at a time.
const WINDOW: usize = 512;
/// Share one pool submission across eight windows. A 20,000-input proposal
/// needs five submissions, with the same fixed bound for larger proposals.
const BATCH: usize = 8 * WINDOW;
/// Inputs that one worker prepares at a time.
const PART: usize = 16;
/// Avoid scheduling small proposals on the pipeline pool.
const MIN_INPUTS: usize = 128;

#[cfg(test)]
thread_local! {
    /// Count submissions on this caller only, independent of other pool users.
    static SUBMISSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Called only after refusing an original proposal containing merged entries.
/// A missing gate decision, including one held local refusal, disables the
/// whole pass. In that case even the accepted prefix must stay cold (D2).
///
/// With `evidence`, return the equation of every single Ed25519 signature that
/// it holds no record of. An unfinished pass returns none, and so does one whose
/// equations do not fit in their memory budget.
#[expect(
    clippy::large_stack_arrays,
    reason = "one 160 KiB batch on the 64 MiB Sumeragi stack avoids an unadmitted heap allocation"
)]
pub(super) fn prepare_identities(
    proposal: &SignedBlock,
    gate: &BlockInputsChecked<'_>,
    pool: &rayon::ThreadPool,
    evidence: Option<&Ed25519EvidenceContext<'_>>,
) -> Option<EquationInputs> {
    let entries = proposal.external_entrypoints_slice();
    if entries.len() < MIN_INPUTS
        || pool.current_num_threads() < 2
        || !norito::core::unmetered_encode_root()
        || norito::core::effective_decode_flags().is_some()
        || !entries.iter().all(|entry| {
            let TransactionEntrypoint::External(tx) = entry else {
                return false;
            };
            if !gate.covers(tx) || tx.attachments().is_some() || !tx.metadata().is_empty() {
                return false;
            }
            let Executable::Instructions(list) = tx.instructions() else {
                return false;
            };
            let [only] = list.as_ref() else {
                return false;
            };
            let instruction = only.as_any();
            instruction.is::<TransferAsset>()
                || matches!(
                    instruction.downcast_ref::<TransferBox>(),
                    Some(TransferBox::Asset(_))
                )
        })
    {
        return None;
    }

    let profile = chain_discriminant();
    let mut prepared = [None; BATCH];
    // Without memory for the equations the pass prepares the identities alone.
    let mut terms = evidence.and_then(|_| EquationInputs::new(entries.len()));
    for (number, batch) in entries.chunks(BATCH).enumerate() {
        // Use the proposal codec scope only as a change detector. Both
        // endpoints run here on the caller. The workers check their own
        // unmetered layout before borrowing any transaction.
        let unchanged = ComparedProposal::validation_scope();
        let slots = &mut prepared[..batch.len()];
        #[cfg(test)]
        SUBMISSIONS.set(SUBMISSIONS.get() + 1);
        let first = number * BATCH;
        pool.install(|| {
            let chunks = batch
                .par_chunks(PART)
                .zip(slots.par_chunks_mut(PART))
                .enumerate();
            if let Some((terms, known)) = terms.as_mut().zip(evidence) {
                let terms = &mut terms.slots_mut()[first..first + batch.len()];
                chunks
                    .zip(terms.par_chunks_mut(PART))
                    .for_each(|((part, (chunk, out)), terms)| {
                        let _profile = ChainDiscriminantGuard::enter(profile);
                        prepare_part(first + part * PART, chunk, out, Some((terms, known)));
                    });
            } else {
                chunks.for_each(|(part, (chunk, out))| {
                    let _profile = ChainDiscriminantGuard::enter(profile);
                    prepare_part(first + part * PART, chunk, out, None);
                });
            }
        });
        if !install_windows(slots, || unchanged() && chain_discriminant() == profile) {
            return None;
        }
    }
    terms
}

/// Prepare consecutive inputs on one worker, up to the first that it cannot prepare. With
/// `equations`, also copy the terms of every signature that the evidence does not hold.
fn prepare_part<'a>(
    first: usize,
    chunk: &'a [TransactionEntrypoint],
    out: &mut [Option<PreparedEntrypointIdentity<'a>>],
    equations: Option<(&mut [Option<EquationInput>], &Ed25519EvidenceContext<'_>)>,
) {
    if !norito::core::unmetered_encode_root() || norito::core::effective_decode_flags().is_some() {
        return;
    }
    let (terms, known) = equations.unzip();
    let mut terms = terms.into_iter().flatten();
    for (index, (entry, slot)) in (first..).zip(chunk.iter().zip(out)) {
        let TransactionEntrypoint::External(tx) = entry else {
            return;
        };
        let term = terms
            .next()
            .filter(|_| known.is_some_and(|known| !known.holds_signature(tx)));
        let prepared = if let Some(term) = term {
            tx.prepare_signed_intent().map(|(identity, message)| {
                *term = EquationInput::of(tx, index, &message);
                identity
            })
        } else {
            tx.prepare_entrypoint_identity()
        };
        let Ok(identity) = prepared else {
            return;
        };
        *slot = Some(identity);
    }
}

/// Return true only after draining every slot for reuse. A missing result
/// leaves its entire window and all later memos cold, even when a worker
/// finished a later window. The ordered validator handles actual refusals.
fn install_windows(
    slots: &mut [Option<PreparedEntrypointIdentity<'_>>],
    mut unchanged: impl FnMut() -> bool,
) -> bool {
    for window in slots.chunks_mut(WINDOW) {
        if window.iter().any(Option::is_none) || !unchanged() {
            return false;
        }
        for slot in window {
            slot.take().expect("completed input window").install();
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroU64, time::Duration};

    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
    use iroha_data_model::{
        Level, NetworkId,
        account::AccountId,
        asset::AssetId,
        block::{BlockHeader, builder::BlockBuilder, decode_framed_signed_block},
        isi::Transfer,
        prelude::Log,
        transaction::{FeePaymentIntent, TransactionBuilder, signed::identity_probe::Watch},
    };

    use super::*;
    use crate::{
        block::ValidBlock,
        sumeragi::test_chain::native_payment::{asset, recipient},
    };

    // The builder warms all intent memos. Decode fresh signed bytes so the test
    // measures the first parent check on a received proposal, as on a follower.
    fn proposal(count: usize, mixed: bool) -> (SignedBlock, AccountId, Vec<u8>) {
        let signer = KeyPair::random_with_algorithm(Algorithm::Ed25519);
        let payer = AccountId::new(signer.public_key().clone());
        let source = AssetId::of(asset("cash"), payer.clone());
        let destination = recipient();
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::new(b"parent QC input preparation"),
        ));
        let mut builder = BlockBuilder::new(BlockHeader::new(
            NonZeroU64::new(3).unwrap(),
            None,
            None,
            10_200,
            0,
        ));
        for index in 1..=count {
            let mut tx = TransactionBuilder::new(
                network,
                payer.clone(),
                FeePaymentIntent::authority(Vec::new(), None),
            );
            tx.set_creation_time(Duration::from_millis(10_100));
            let tx = if mixed && index == count {
                tx.with_instructions([Log::new(Level::DEBUG, "mixed tail".into())])
            } else {
                tx.with_instructions([Transfer::asset_quantity(
                    source.clone(),
                    u32::try_from(index).unwrap(),
                    destination.clone(),
                )])
            };
            builder.push_transaction(tx.sign(signer.private_key()));
        }
        let signed = builder.build_with_signature(0, signer.private_key());
        let wire = signed.encode_wire().unwrap();
        (decode_framed_signed_block(&wire).unwrap(), payer, wire)
    }

    /// Cross both the install boundary and a second submission with a one-input tail.
    #[test]
    fn full_gate_prepares_exact_identities_once_across_window_boundary() {
        // A concurrent registry installation or archive-limit change correctly
        // stops preparation after a window. Measure the stable-scope path alone.
        if crate::unit_test_support::run_in_isolated_harness(
            "sumeragi::certified_chain::state_certificate::parent_service_inputs::tests::full_gate_prepares_exact_identities_once_across_window_boundary",
        ) {
            return;
        }
        let count = 4_097;
        let (block, payer, wire) = proposal(count, false);
        let serial = decode_framed_signed_block(&wire).unwrap();
        let reference = ValidBlock::validate_proposal_commitments_after_gate(
            &serial,
            Some(&ValidBlock::inputs_checked_for_test(&serial)),
        );
        assert_eq!(reference, Ok(()));
        let gate = ValidBlock::inputs_checked_for_test(&block);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let watch = Watch::new(&payer);
        SUBMISSIONS.set(0);
        prepare_identities(&block, &gate, &pool, None);
        assert_eq!(SUBMISSIONS.get(), 2);
        assert_eq!(watch.computations(), count);
        assert_eq!(
            ValidBlock::validate_proposal_commitments_after_gate(&block, Some(&gate)),
            reference
        );
        assert_eq!(watch.computations(), count);
        assert_eq!(block.encode_wire().unwrap(), wire);
    }

    /// The same pass also returns every signature equation at its own position, across a
    /// second submission, and none when it does not run to the end.
    #[test]
    fn signed_messages_come_from_the_same_encoding_as_the_identities() {
        use crate::{
            block::ahead::EarlyEquations,
            kura::Kura,
            query::store::LiveQueryStore,
            state::{State, World},
        };
        use iroha_data_model::{
            crypto_admission_policy::CryptoAdmissionPolicyV1, transaction::AuthorizingKeys,
        };

        if crate::unit_test_support::run_in_isolated_harness(
            "sumeragi::certified_chain::state_certificate::parent_service_inputs::tests::signed_messages_come_from_the_same_encoding_as_the_identities",
        ) {
            return;
        }
        let state = State::new_for_testing(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let policy = CryptoAdmissionPolicyV1::new(vec![Algorithm::Ed25519]).unwrap();
        let evidence = Ed25519EvidenceContext::new(&state, &policy);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let count = BATCH + 1;
        let (block, payer, wire) = proposal(count, false);
        let gate = ValidBlock::inputs_checked_for_test(&block);
        let watch = Watch::new(&payer);
        let mut inputs = prepare_identities(&block, &gate, &pool, Some(&evidence)).unwrap();
        assert_eq!(inputs.slots_mut().iter().flatten().count(), count);
        assert_eq!(watch.computations(), count);
        ValidBlock::validate_proposal_commitments_after_gate(&block, Some(&gate)).unwrap();
        assert_eq!(watch.computations(), count);
        assert_eq!(block.encode_wire().unwrap(), wire);
        let mut found = vec![None; count];
        EarlyEquations::equations(&pool, inputs)
            .unwrap()
            .into_proofs(|index, proof| found[index] = Some(proof));
        for (tx, found) in block.external_transactions().zip(found) {
            let AuthorizingKeys::Single { key, .. } = tx
                .bound_authority_witness()
                .and_then(|bound| bound.authorizing_keys())
                .unwrap()
            else {
                panic!("a single-key payer")
            };
            let key = iroha_crypto::ed25519_parse_public_key(key).unwrap();
            let message = HashOf::new(tx.payload());
            let expected = key
                .verify_equation_for_evidence(message.as_ref(), tx.signature().payload().payload());
            assert!(expected.is_some());
            assert_eq!(found, expected);
        }
        let (mixed, _, _) = proposal(MIN_INPUTS, true);
        let gate = ValidBlock::inputs_checked_for_test(&mixed);
        assert!(prepare_identities(&mixed, &gate, &pool, Some(&evidence)).is_none());
    }

    /// Even a completed tail cannot cross a worker miss or a caller scope change.
    #[test]
    fn incomplete_second_window_falls_back_at_its_first_input() {
        let count = 2 * WINDOW + 1;
        let (_, payer, wire) = proposal(count, false);
        for worker_miss in [true, false] {
            let block = decode_framed_signed_block(&wire).unwrap();
            let mut slots = block
                .external_entrypoints_slice()
                .iter()
                .map(|entry| {
                    let TransactionEntrypoint::External(tx) = entry else {
                        unreachable!()
                    };
                    Some(tx.prepare_entrypoint_identity().unwrap())
                })
                .collect::<Vec<_>>();
            if worker_miss {
                slots[2 * WINDOW - 1] = None;
            }
            let mut checks = 0;
            assert!(!install_windows(&mut slots, || {
                checks += 1;
                worker_miss || checks == 1
            }));
            assert_eq!(checks, if worker_miss { 1 } else { 2 });
            assert!(slots[..WINDOW].iter().all(Option::is_none));
            assert!(slots[WINDOW].is_some() && slots[2 * WINDOW].is_some());
            let watch = Watch::new(&payer);
            block.validate_proposal_commitments().unwrap();
            assert_eq!(watch.computations(), count - WINDOW);
        }
    }

    /// Compare fresh proposal graphs at the actual parent-service boundary.
    /// A malformed root must beat a full pool, and a valid root must retain
    /// the original QC refusal and authenticate the same signers on retry.
    #[test]
    fn batched_parent_inputs_match_serial_refusal_order_and_retry() {
        use crate::{
            state::World,
            sumeragi::{
                certified_chain::{
                    ParentServiceError, ParentServicePreparation, admit_parent_service_fixture,
                },
                test_chain::{CertifiedTestChain, TestChainConfig},
            },
        };
        use iroha_sumeragi::qc_custody::PreparedQc;

        if crate::unit_test_support::run_in_isolated_harness(
            "sumeragi::certified_chain::state_certificate::parent_service_inputs::tests::batched_parent_inputs_match_serial_refusal_order_and_retry",
        ) {
            return;
        }
        let _epoch = crossbeam_epoch::pin();
        let mut chain =
            CertifiedTestChain::start(TestChainConfig::new(World::new(), 1_000)).unwrap();
        chain.commit_at(2_000, Vec::new());
        chain.commit_at(3_000, Vec::new());
        let signer = KeyPair::random_with_algorithm(Algorithm::Ed25519);
        let payer = AccountId::new(signer.public_key().clone());
        let source = AssetId::of(asset("cash"), payer);
        let destination = recipient();
        let transactions = (1..=513_u32)
            .map(|amount| {
                let transfer =
                    Transfer::asset_quantity(source.clone(), amount, destination.clone());
                chain.sign(&signer, [transfer.into()], 3_999)
            })
            .collect();
        let wire = chain
            .proposal(Some(4_000), transactions)
            .encode_wire()
            .unwrap();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let budget = chain.state().ivm_execution_budget();
        let view = chain.state().view();
        let check = |workers: Option<&rayon::ThreadPool>| {
            let mut proposal = decode_framed_signed_block(&wire).unwrap();
            admit_parent_service_fixture(&mut proposal, &budget).unwrap();
            let mut payload = proposal.payload().clone();
            payload.header.merkle_root = Some(HashOf::from_untyped_unchecked(Hash::new(b"wrong")));
            let bad = SignedBlock::unsigned_with_payload(payload);
            let bad_gate = ValidBlock::gate_inputs_before_validation(&bad, &view, None).unwrap();
            let gate = ValidBlock::gate_inputs_before_validation(&proposal, &view, None).unwrap();
            let mut attempt = ParentServicePreparation::default();
            attempt.prepare(&view, 3).unwrap();
            let original = attempt.original_pointers();
            let pressure = budget
                .try_reserve_bytes(budget.limit_bytes() - budget.reserved_bytes())
                .unwrap();
            let expected = budget
                .try_reserve_layouts(PreparedQc::control_layouts())
                .unwrap_err();
            SUBMISSIONS.set(0);
            let Err(ParentServiceError::Invalid(reason)) =
                attempt.prepare_original_proposal_qc(&view, &bad, Some(&bad_gate), workers, None)
            else {
                panic!("the original root is checked before QC admission")
            };
            assert!(reason.contains("proposal header commitments"));
            assert_eq!(attempt.qc_pointers(), (0, 0));
            let Err(ParentServiceError::Deferred(refusal)) =
                attempt.prepare_original_proposal_qc(&view, &proposal, Some(&gate), workers, None)
            else {
                panic!("the original QC needs allocation credit")
            };
            assert_eq!(refusal.allocation_refusal(), Some(&expected));
            assert_eq!(budget.reserved_bytes(), budget.limit_bytes());
            assert_eq!(attempt.original_pointers(), original);
            let (source, bitmap) = attempt.qc_pointers();
            assert_ne!(source, 0);
            assert_eq!(bitmap, 0);
            drop(pressure);
            attempt
                .prepare_original_proposal_qc(&view, &proposal, Some(&gate), workers, None)
                .unwrap();
            assert_eq!(SUBMISSIONS.get(), if workers.is_some() { 3 } else { 0 });
            assert_eq!(attempt.qc_pointers().0, source);
            let verified = attempt.authenticate(&view, &proposal).unwrap().unwrap();
            verified.require_proposal(&proposal).unwrap();
            assert_eq!(proposal.encode_wire().unwrap(), wire);
            (
                reason,
                verified.height(),
                verified.timestamp_ms(),
                verified.signer_keys().cloned().collect::<Vec<_>>(),
            )
        };
        let serial = check(None);
        assert_eq!(serial.1, 3);
        assert_eq!(serial.3.len(), 3);
        assert_eq!(check(Some(&pool)), serial);
    }

    /// No covered prefix may be hashed before the final gate decision.
    #[test]
    fn partial_or_foreign_gate_and_scoped_codecs_leave_all_identities_cold() {
        let count = WINDOW + 1;
        let (block, payer, wire) = proposal(count, false);
        let foreign = decode_framed_signed_block(&wire).unwrap();
        let other = ValidBlock::inputs_checked_for_test(&foreign);
        let gate = ValidBlock::inputs_checked_for_test(&block);
        let partial = BlockInputsChecked::for_test(
            block.external_entrypoints_slice()[..count - 1]
                .iter()
                .map(|entry| {
                    let TransactionEntrypoint::External(tx) = entry else {
                        unreachable!()
                    };
                    tx
                })
                .collect(),
        );
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let watch = Watch::new(&payer);
        SUBMISSIONS.set(0);
        prepare_identities(&block, &other, &pool, None);
        prepare_identities(&block, &partial, &pool, None);
        ValidBlock::validate_proposal_commitments_after_gate(&block, Some(&partial)).unwrap();
        norito::core::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
            prepare_identities(&block, &gate, &pool, None);
        });
        {
            let _flags =
                norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
            prepare_identities(&block, &gate, &pool, None);
        }
        assert_eq!(SUBMISSIONS.get(), 0);
        // Worker-local scopes must prevent preparation even when the
        // caller is unmetered and holds the exact full gate.
        rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build_scoped(
                |worker| {
                    let _flags =
                        norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
                    worker.run();
                },
                |pool| prepare_identities(&block, &gate, pool, None),
            )
            .unwrap();
        assert_eq!(SUBMISSIONS.get(), 1);
        assert_eq!(watch.hashes(), 0);
        block.validate_proposal_commitments().unwrap();
        assert_eq!(watch.computations(), count);
    }

    #[test]
    fn mixed_tail_disables_work_on_the_transfer_prefix() {
        let (block, payer, _) = proposal(MIN_INPUTS, true);
        let gate = ValidBlock::inputs_checked_for_test(&block);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let watch = Watch::new(&payer);
        prepare_identities(&block, &gate, &pool, None);
        assert_eq!(watch.hashes(), 0);
        block.validate_proposal_commitments().unwrap();
        assert_eq!(watch.computations(), MIN_INPUTS);
    }
}
