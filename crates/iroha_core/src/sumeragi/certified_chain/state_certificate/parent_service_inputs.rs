//! Prepare the cold external identities used by the parent QC's first header check.
//!
//! The ordinary commitment validator still visits all inputs in order, computes
//! the Merkle root and checks every payload commitment. Each worker borrows the
//! exact transaction the block gate checked. It cannot populate a memo itself.

use iroha_data_model::{
    account::address::{ChainDiscriminantGuard, chain_discriminant},
    asset::instructions::TransferAsset,
    block::SignedBlock,
    isi::TransferBox,
    sumeragi_finality::ComparedProposal,
    transaction::{Executable, TransactionEntrypoint},
};
use rayon::prelude::*;

use crate::tx::BlockInputsChecked;

// Bound the temporary prepared identities on the stack independently of
// proposal size. Avoid scheduling small batches on the pipeline pool.
const WINDOW: usize = 512;
const MIN_INPUTS: usize = 128;

/// Called only after refusing an original proposal containing merged entries.
/// A missing gate decision, including one held local refusal, disables the
/// whole pass. In that case even the accepted prefix must stay cold (D2).
#[expect(
    clippy::large_stack_arrays,
    reason = "one 20 KiB window on the 64 MiB Sumeragi stack avoids an unadmitted heap allocation"
)]
pub(super) fn prepare_identities(
    proposal: &SignedBlock,
    gate: &BlockInputsChecked<'_>,
    pool: &rayon::ThreadPool,
) {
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
        return;
    }

    let profile = chain_discriminant();
    let mut prepared = [None; WINDOW];
    for window in entries.chunks(WINDOW) {
        // Use the proposal codec scope only as a change detector. Both
        // endpoints run here on the caller. The workers check their own
        // unmetered layout before borrowing any transaction.
        let unchanged = ComparedProposal::validation_scope();
        let slots = &mut prepared[..window.len()];
        let complete = pool.install(|| {
            window
                .par_chunks(16)
                .zip(slots.par_chunks_mut(16))
                .all(|(chunk, out)| {
                    if !norito::core::unmetered_encode_root()
                        || norito::core::effective_decode_flags().is_some()
                    {
                        return false;
                    }
                    let _profile = ChainDiscriminantGuard::enter(profile);
                    for (entry, slot) in chunk.iter().zip(out) {
                        let TransactionEntrypoint::External(tx) = entry else {
                            return false;
                        };
                        let Ok(identity) = tx.prepare_entrypoint_identity() else {
                            return false;
                        };
                        *slot = Some(identity);
                    }
                    true
                })
        });
        // Recheck the original codec scope and registry after the join. A
        // worker miss leaves this entire window and every later memo alone.
        // The caller's ordinary ordered validator handles any actual refusal.
        if !complete || !unchanged() || chain_discriminant() != profile {
            return;
        }
        for slot in slots {
            slot.take().expect("completed input window").install();
        }
    }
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

    #[test]
    fn full_gate_prepares_exact_identities_once_across_window_boundary() {
        // A concurrent registry installation or archive-limit change correctly
        // stops preparation after a window. Measure the stable-scope path alone.
        if crate::unit_test_support::run_in_isolated_harness(
            "sumeragi::certified_chain::state_certificate::parent_service_inputs::tests::full_gate_prepares_exact_identities_once_across_window_boundary",
        ) {
            return;
        }
        let count = WINDOW + 1;
        let (block, payer, wire) = proposal(count, false);
        let gate = ValidBlock::inputs_checked_for_test(&block);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let watch = Watch::new(&payer);
        prepare_identities(&block, &gate, &pool);
        assert_eq!(watch.computations(), count);
        ValidBlock::validate_proposal_commitments_after_gate(&block, Some(&gate)).unwrap();
        assert_eq!(watch.computations(), count);
        assert_eq!(block.encode_wire().unwrap(), wire);
    }

    #[test]
    fn partial_or_foreign_gate_and_scoped_codecs_leave_all_identities_cold() {
        let (block, payer, wire) = proposal(MIN_INPUTS, false);
        let foreign = decode_framed_signed_block(&wire).unwrap();
        let other = ValidBlock::inputs_checked_for_test(&foreign);
        let gate = ValidBlock::inputs_checked_for_test(&block);
        let partial = BlockInputsChecked::for_test(
            block.external_entrypoints_slice()[..MIN_INPUTS - 1]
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
        prepare_identities(&block, &other, &pool);
        prepare_identities(&block, &partial, &pool);
        ValidBlock::validate_proposal_commitments_after_gate(&block, Some(&partial)).unwrap();
        norito::core::with_decode_limits_scope(norito::canonical_decode_limits(wire.len()), || {
            prepare_identities(&block, &gate, &pool);
        });
        {
            let _flags =
                norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
            prepare_identities(&block, &gate, &pool);
        }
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
                |pool| prepare_identities(&block, &gate, pool),
            )
            .unwrap();
        assert_eq!(watch.hashes(), 0);
        block.validate_proposal_commitments().unwrap();
        assert_eq!(watch.computations(), MIN_INPUTS);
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
        prepare_identities(&block, &gate, &pool);
        assert_eq!(watch.hashes(), 0);
        block.validate_proposal_commitments().unwrap();
        assert_eq!(watch.computations(), MIN_INPUTS);
    }
}
