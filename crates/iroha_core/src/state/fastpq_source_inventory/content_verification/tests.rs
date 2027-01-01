//! Regressions for exact final map/bundle reconciliation without witness materialization.

use super::super::tests::{cache_canonical_test_transaction_set, delta, header, state};
use super::*;
use iroha_data_model::fastpq::TransferSmtWitness;
use iroha_primitives::numeric::Quantity;
use iroha_test_samples::ALICE_ID;

fn fixture(
    key_count: usize,
    occurrences: usize,
    deltas_per_occurrence: usize,
) -> (
    FastpqSourceInventoryV1,
    BTreeMap<Hash, Vec<TransferTranscript>>,
) {
    let _guard = crate::exec_witness::exec_witness_guard();
    let state = state();
    let mut block = state.block(header());
    cache_canonical_test_transaction_set(&mut block, &[]);
    for key_index in 0..key_count {
        let hash = Hash::new([u8::try_from(key_index).expect("fixture value fits u8"), 91]);
        // This component fixture owns a bounded invocation before staging
        // occurrences; it does not claim authenticated carrier publication.
        let mut tx = block.transaction_for_fastpq_testing(hash);
        for occurrence in 0..occurrences {
            let mut deltas = Vec::new();
            for delta_index in 0..deltas_per_occurrence {
                let ordinal =
                    u32::try_from(occurrence * deltas_per_occurrence + delta_index).unwrap();
                let mut current = delta();
                current.from_balance_before = Quantity::from(100_u32 - ordinal);
                current.from_balance_after = Quantity::from(99_u32 - ordinal);
                current.to_balance_before = Quantity::from(ordinal);
                current.to_balance_after = Quantity::from(ordinal + 1);
                deltas.push(current);
            }
            tx.record_test_transfer_transcripts(&ALICE_ID, hash, deltas);
        }
        tx.apply();
    }
    block
        .finalize_fastpq_source_inventory(&[], &[], &[])
        .unwrap();
    let inventory = block.fastpq_source_inventory().unwrap().unwrap().clone();
    let transcripts = block.drain_transfer_transcripts_with_pending(None);
    (inventory, transcripts)
}

fn bundles(transcripts: &BTreeMap<Hash, Vec<TransferTranscript>>) -> Vec<TransferTranscriptBundle> {
    transcripts
        .iter()
        .map(|(entry_hash, transcripts)| TransferTranscriptBundle {
            entry_hash: *entry_hash,
            transcripts: transcripts.clone(),
        })
        .collect()
}

fn assert_both_reject(
    inventory: &FastpqSourceInventoryV1,
    transcripts: &BTreeMap<Hash, Vec<TransferTranscript>>,
) {
    assert!(
        inventory
            .verify_finalized_transcript_map(transcripts)
            .is_err()
    );
    assert!(
        inventory
            .verify_ordinary_witness_bundles(&bundles(transcripts))
            .is_err()
    );
}

#[test]
fn amx_witness_donates_the_original_charged_key_and_value_to_capture() {
    use super::super::native_capture_fixture::{seal_native_source, with_native_capture_source};
    use iroha_data_model::sumeragi_amx::{AmxDecisionV1, AmxOutcomeV1, AmxRecordV1};

    with_native_capture_source(true, |_, mut block, _recording, mut source, _| {
        seal_native_source(&mut block, &mut source).unwrap();
        let inventory = block
            .verified_fastpq_source_inventory_for_capture()
            .unwrap();
        let pool = block.pipeline_ivm_prepared_cache.execution_budget();
        let record = AmxRecordV1::Decision(AmxDecisionV1 {
            tx: [46; 32],
            outcome: AmxOutcomeV1::Abort,
        });
        crate::exec_witness::record_write_amx_record(&record, pool).unwrap();
        let drained = DrainedWitness::drain(&inventory).unwrap();
        assert_eq!(drained.amx.count_for(pool), Some(1));
        assert_eq!(
            drained
                .amx
                .count_for(&iroha_allocation::AllocationBudget::new(65_536)),
            None
        );
        let (key, value) = drained.amx.original_buffers();
        let original = (key.as_ptr(), value.as_ptr());
        let owner = block.retain_quantity_source_witness(drained).unwrap();
        let write = owner
            .writes
            .iter()
            .find(|write| write.key.as_slice() == record.witness_key())
            .unwrap();
        assert_eq!((write.key.as_ptr(), write.value.as_ptr()), original);
        assert_eq!(write.value, record.witness_value().unwrap());
        owner.verify_current(&block).unwrap();
    });
}

#[test]
fn first_drain_reuses_only_the_original_unchanged_unmetered_recorder() {
    use super::super::native_capture_fixture::{seal_native_source, with_native_capture_source};
    use crate::exec_witness;

    let check = |case: &str| {
        with_native_capture_source(true, |_, mut block, _recording, mut source, _| {
            seal_native_source(&mut block, &mut source).unwrap();
            let inventory = block
                .verified_fastpq_source_inventory_for_capture()
                .unwrap();
            let expected = bundles(source.fastpq_transcripts());
            MAP_SEAL_PASSES.set(0);
            let drain = |owner: &FastpqSourceInventoryV1| {
                let witness = DrainedWitness::drain(owner).unwrap();
                assert_eq!(
                    witness.original_limit.is_some(),
                    case == "original",
                    "{case}"
                );
                assert_eq!(witness.bundles, expected, "{case}");
            };
            match case {
                "original" => drain(&inventory),
                "equal inventory" => drain(&(*inventory).clone()),
                "resynchronized" => {
                    exec_witness::synchronize_fastpq_transcripts(source.fastpq_transcripts());
                    drain(&inventory);
                }
                "overlay" => {
                    let overlay = exec_witness::begin_exec_witness_overlay();
                    exec_witness::synchronize_fastpq_transcripts(source.fastpq_transcripts());
                    overlay.commit();
                    drain(&inventory);
                }
                "nested" => {
                    let _nested = norito::core::EncodeValueDepthGuard::enter().unwrap();
                    drain(&inventory);
                }
                "decode limits" => {
                    norito::with_decode_limits_scope(
                        norito::canonical_decode_limits(1 << 20),
                        || {
                            drain(&inventory);
                        },
                    );
                }
                "encode meter" => {
                    // The public seal streams canonical frames. The bounded
                    // writer refuses that source even with ample work left.
                    let result = norito::core::with_bounded_encode_work(
                        norito::core::EncodeWorkLimits {
                            max_frame_bytes: 1 << 20,
                            max_byte_visits: usize::MAX,
                            max_operations: usize::MAX,
                            max_depth: 128,
                        },
                        || {
                            let error = DrainedWitness::drain(&inventory)
                                .err()
                                .expect("a metered drain must recheck the public seal");
                            assert!(
                                error.contains("public transcript sealing failed"),
                                "{error}"
                            );
                            Ok(())
                        },
                    );
                    assert!(matches!(
                        result,
                        Err(norito::core::BoundedEncodeWorkError::Refused(
                            norito::core::EncodeWorkRefusal::Source
                        ))
                    ));
                    exec_witness::finish_cached_exec_witness_capture()
                        .expect("refused drain clears and deactivates the recorder");
                }
                _ => unreachable!(),
            }
            assert_eq!(
                MAP_SEAL_PASSES.get(),
                usize::from(case != "original"),
                "{case}"
            );
        });
    };
    for case in [
        "original",
        "equal inventory",
        "resynchronized",
        "overlay",
        "nested",
        "decode limits",
        "encode meter",
    ] {
        check(case);
    }
}

#[test]
fn checked_drain_moves_exact_bundles_and_rechecks_foreign_or_metered_views() {
    use super::super::public_seal::BUNDLE_SEAL_PASSES as passes;
    use crate::exec_witness;
    use iroha_data_model::block::consensus::ExecKv;

    let (inventory, mut transcripts) = fixture(2, 2, 2);
    let first = &mut transcripts.values_mut().next().unwrap()[0].deltas[0];
    first.from_smt_witness = TransferSmtWitness::new([2; 32], [3; 32], vec![1], vec![[4; 32]]);
    let _guard = exec_witness::exec_witness_guard();
    let drain = || {
        exec_witness::start_block();
        exec_witness::synchronize_fastpq_transcripts(&transcripts);
        let mut capture = DrainedWitness::drain(&inventory).unwrap();
        assert!(capture.ordinary.fastpq_transcripts.is_empty());
        capture.ordinary.writes.push(ExecKv {
            key: vec![7],
            value: vec![3],
        });
        capture
    };
    passes.set(0);
    let checked = drain();
    let original = checked.bundles.as_ptr();
    let (actual, amx) = checked.finish(&inventory).unwrap();
    assert_eq!(
        amx.count_for(&iroha_allocation::AllocationBudget::new(0)),
        Some(0)
    );
    assert_eq!(actual.fastpq_transcripts.as_ptr(), original);
    assert_eq!(actual.fastpq_transcripts, bundles(&transcripts));
    assert_eq!(passes.get(), 0);

    let metered = drain();
    norito::with_decode_limits_scope(norito::canonical_decode_limits(1 << 20), || {
        assert_eq!(metered.finish(&inventory).unwrap().0, actual);
    });
    assert_eq!(passes.get(), 1);
    let mut other = inventory.clone();
    assert_eq!(drain().finish(&other).unwrap().0, actual);
    assert_eq!(passes.get(), 2);
    other.transcript_seal.digest = Hash::new(b"another source");
    assert!(drain().finish(&other).is_err());
    assert_eq!(passes.get(), 3);
    let mut injected = drain();
    injected.ordinary.fastpq_transcripts = bundles(&transcripts);
    assert!(injected.finish(&inventory).is_err());
    let mut replaced = actual;
    replaced.fastpq_transcripts.reverse();
    assert!(DrainedWitness::from(replaced).finish(&inventory).is_err());
}

#[test]
fn exact_empty_single_and_multiple_owned_archives_accept_both_borrowed_views() {
    for (keys, occurrences, deltas) in [(0, 0, 0), (1, 1, 1), (2, 2, 2)] {
        let (inventory, transcripts) = fixture(keys, occurrences, deltas);
        let witness = bundles(&transcripts);
        let before = witness.clone();
        inventory
            .verify_finalized_transcript_map(&transcripts)
            .unwrap();
        inventory.verify_ordinary_witness_bundles(&witness).unwrap();
        assert_eq!(witness, before);
    }
}

#[test]
fn final_views_reject_missing_extra_duplicate_and_unordered_keys() {
    let (inventory, original) = fixture(2, 2, 1);
    let key = *original.keys().next().unwrap();
    let mut missing = original.clone();
    missing.remove(&key);
    assert_both_reject(&inventory, &missing);
    let mut extra = original.clone();
    extra.insert(
        Hash::new(b"extra final recorder key"),
        original[&key].clone(),
    );
    assert_both_reject(&inventory, &extra);
    let mut reversed = bundles(&original);
    reversed.reverse();
    assert!(
        inventory
            .verify_ordinary_witness_bundles(&reversed)
            .is_err()
    );
    let mut duplicate = bundles(&original);
    duplicate[1] = duplicate[0].clone();
    assert!(
        inventory
            .verify_ordinary_witness_bundles(&duplicate)
            .is_err()
    );
    assert_both_reject(&inventory, &BTreeMap::new());
}

#[test]
fn final_views_check_counts_and_ordinary_identity_before_public_hashing() {
    let (inventory, original) = fixture(1, 2, 1);
    let key = *original.keys().next().unwrap();
    for mutation in 0..5 {
        let mut changed = original.clone();
        let bundle = changed.get_mut(&key).unwrap();
        let expected = match mutation {
            0 => {
                bundle.push(bundle[0].clone());
                "transcript count exceeds"
            }
            1 => {
                let duplicate = bundle[0].deltas[0].clone();
                bundle[0].deltas.push(duplicate);
                "delta count exceeds"
            }
            2 => {
                bundle[0].batch_hash = Hash::new(b"inner identity is not the ordinary key");
                "ordinary identity"
            }
            3 => {
                bundle[0].deltas.clear();
                "delta shape"
            }
            _ => {
                bundle.clear();
                "empty transcript bundle"
            }
        };
        assert!(
            inventory
                .verify_finalized_transcript_map(&changed)
                .unwrap_err()
                .contains(expected)
        );
        assert!(
            inventory
                .verify_ordinary_witness_bundles(&bundles(&changed))
                .unwrap_err()
                .contains(expected)
        );
    }
    let mut truncated = original.clone();
    truncated.get_mut(&key).unwrap().pop();
    assert!(
        inventory
            .verify_finalized_transcript_map(&truncated)
            .unwrap_err()
            .contains("occurrence counts")
    );
    assert_both_reject(&inventory, &truncated);
}

#[test]
fn final_views_reject_public_substitution_without_repairing_digests() {
    let (inventory, original) = fixture(1, 2, 1);
    let key = *original.keys().next().unwrap();
    for mutation in 0..5 {
        let mut changed = original.clone();
        let bundle = changed.get_mut(&key).unwrap();
        match mutation {
            0 => bundle.swap(0, 1),
            1 => bundle[0].authority_digest = Hash::new(b"replacement final authority"),
            2 => bundle[0].poseidon_preimage_digest = None,
            3 => bundle[0].poseidon_preimage_digest = Some(Hash::new(b"wrong final digest")),
            _ => {
                let transcript = &mut bundle[0];
                let delta = &mut transcript.deltas[0];
                delta.amount = Quantity::from(2_u32);
                delta.from_balance_after = Quantity::from(98_u32);
                delta.to_balance_after = Quantity::from(2_u32);
                transcript.poseidon_preimage_digest = Some(
                    crate::fastpq::poseidon_preimage_digest(delta, &transcript.batch_hash),
                );
            }
        }
        let before = changed.clone();
        assert!(
            inventory
                .verify_finalized_transcript_map(&changed)
                .unwrap_err()
                .contains("public content")
        );
        assert!(
            inventory
                .verify_ordinary_witness_bundles(&bundles(&changed))
                .unwrap_err()
                .contains("public content")
        );
        assert_eq!(
            changed, before,
            "rejected mutation {mutation} must remain unrepaired"
        );
    }
}

#[test]
fn final_views_bind_grouping_even_with_all_keys_and_counts_unchanged() {
    let (inventory, original) = fixture(1, 2, 2);
    let key = *original.keys().next().unwrap();
    let mut changed = original.clone();
    let bundle = changed.get_mut(&key).unwrap();
    let moved = bundle[0].deltas.pop().unwrap();
    bundle[1].deltas.insert(0, moved);
    // Both original headers keep None. This checker must compare exact grouping rather
    // than normalize the optional digest of the now-single-delta first occurrence.
    assert_eq!(bundle.len(), 2);
    assert_eq!(
        bundle.iter().map(|entry| entry.deltas.len()).sum::<usize>(),
        4
    );
    assert!(
        inventory
            .verify_finalized_transcript_map(&changed)
            .unwrap_err()
            .contains("public content")
    );
    assert_both_reject(&inventory, &changed);
}

#[test]
fn final_views_exclude_private_paths_and_preserve_supplied_ownership() {
    let (inventory, mut transcripts) = fixture(2, 2, 2);
    for transcript in transcripts.values_mut().flatten() {
        for delta in &mut transcript.deltas {
            delta.from_smt_witness =
                TransferSmtWitness::new([1; 32], [2; 32], vec![3; 128], vec![[4; 32]; 128]);
            delta.to_smt_witness =
                TransferSmtWitness::new([5; 32], [6; 32], vec![7; 129], vec![[8; 32]; 129]);
        }
    }
    let before = transcripts.clone();
    inventory
        .verify_finalized_transcript_map(&transcripts)
        .unwrap();
    let witness = bundles(&transcripts);
    inventory.verify_ordinary_witness_bundles(&witness).unwrap();
    assert_eq!(transcripts, before);
}

#[test]
fn owned_count_addition_rejects_overflow_and_above_sealed_limits() {
    assert_eq!(checked_owned_count(0, 0, 0, "transcript").unwrap(), 0);
    assert_eq!(
        checked_owned_count(u64::MAX - 1, 1, u64::MAX, "delta").unwrap(),
        u64::MAX
    );
    assert!(checked_owned_count(u64::MAX, 1, u64::MAX, "delta").is_err());
    assert!(checked_owned_count(1, 1, 1, "transcript").is_err());
}
