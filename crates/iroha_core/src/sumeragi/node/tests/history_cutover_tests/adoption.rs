//! A stopped four-seat import, paid first successor, unanimous ratification and cold replay.

use super::*;
use crate::{
    runtime::checkpoint::{attest_anchor, committed_anchor},
    state::native_execution_tip::adoption_fixture,
    sumeragi::{certified_chain::CertifiedChain, driver::traits::RecordStore as _},
};
use iroha_data_model::{
    isi::runtime_boundary::RatifyRuntimeAdoptionAnchorV1,
    nexus::LaneCatalog,
    runtime::{adoption::certificate::VerifiedAdoption, checkpoint::RuntimeAdoptionAnchorV1},
};
use mv::storage::StorageReadOnly as _;

fn reopen_approved(
    disk: Disk,
    approval: &VerifiedAdoption,
    opaque: &[Vec<u8>],
    import: bool,
) -> Disk {
    let Disk { kura, dir } = disk;
    let before = persisted_frames(&kura, opaque.len());
    await_sole_owner(&kura, "stopped checkpoint journal");
    drop(kura);
    let root = store_root(&dir);
    let config = store_config(&root);
    let open = || {
        Kura::new_with_adoption(
            &config,
            &LaneGeometry::default(),
            &LaneCatalog::default(),
            approval.clone(),
        )
    };
    if import {
        let path = Kura::canonical_storage_path(&root).join("blocks.data");
        let mut data = std::fs::read(&path).unwrap();
        for (frame, archived) in before.iter().zip(opaque) {
            let index = data.windows(frame.len()).position(|w| w == frame).unwrap();
            assert_eq!(frame.len(), archived.len());
            data[index..index + frame.len()].copy_from_slice(archived);
            assert!(decode_framed_signed_block(archived).is_err());
        }
        std::fs::write(&path, &data).unwrap();
        for archived in opaque {
            corrupt_persisted_frame(&root, archived);
            assert!(
                open().is_err(),
                "an altered original journal must stop Strict startup"
            );
            std::fs::write(&path, &data).unwrap();
        }
    }
    let (kura, _) = open().expect("strict approved store");
    assert_eq!(persisted_frames(&kura, opaque.len()), opaque);
    assert_eq!(kura.first_readable_height().get(), opaque.len() + 1);
    Disk { kura, dir }
}

#[test]
fn adopted_checkpoint_four_seats_restore_ratify_restart_and_pay() {
    let _scenario = real_node_scenario_guard();
    if crate::unit_test_support::run_in_isolated_harness(
        "sumeragi::node::tests::history_cutover_tests::adoption::adopted_checkpoint_four_seats_restore_ratify_restart_and_pay",
    ) {
        return;
    }
    let keyed_world = || {
        let mut world = initial_world();
        // Ratification needs the lifecycle instruction in the committed selection
        // as well as the complete keyed State profile.
        crate::runtime::activate_additions_for_testing(
            &world,
            crate::runtime::catalog::additions::RUNTIME_LIFECYCLE.module,
        )
        .expect("activate lifecycle in the fixture selection");
        crate::runtime::keyed_state::install_for_test(&mut world);
        world
    };
    // Adoption requires each original record to have no signing activity above H.
    // Keep the first idle timeout at H+1 beyond the time allowed for all four
    // seats to apply H and stop. Each payment explicitly wakes the leader.
    let chain = chain_with_world(4, 600_000, |_| Vec::new(), keyed_world);
    let disks = stored_disks(&chain);
    let states = disks
        .iter()
        .map(|disk| {
            empty_state_with_world(keyed_world(), &chain.chain_id, &chain.genesis, &disk.kura)
        })
        .collect();
    let validators = start_all_with_states(&chain, &disks, true, states);
    let fee_asset = iroha_config::parameters::defaults::nexus::fees::genesis_policy().fee_asset_id;
    let recipient = AssetId::new(fee_asset.clone(), second_shard_account());
    let wait = |validators: &[Validator], hash| {
        wait_until(
            validators,
            Duration::from_secs(300),
            "all four seats acknowledge the paid execution",
            || committed_everywhere(validators, hash),
        )
    };
    let pay = |validators: &[Validator], amount: u32, total: u32| {
        let hash = submit_instruction(
            &chain,
            validators,
            &ALICE_KEYPAIR,
            Transfer::asset_quantity(
                AssetId::new(fee_asset.clone(), ALICE_ID.clone()),
                amount,
                second_shard_account(),
            )
            .into(),
        );
        wait(validators, hash);
        for validator in validators {
            assert_eq!(
                validator
                    .state
                    .view()
                    .world()
                    .assets()
                    .get(&recipient)
                    .unwrap()
                    .as_ref(),
                &(1_000_000u32 + total).into()
            );
            assert_eq!(
                validator.state.latest_block_hash_fast(),
                validators[0].state.latest_block_hash_fast()
            );
        }
        hash
    };
    let first = pay(&validators, 1, 1);
    let second = pay(&validators, 2, 3);
    let published = Arc::clone(&validators[0].state);
    shutdown(validators);
    await_sole_owner(&published, "stopped predecessor State");
    let snapshot = adoption_fixture::snapshot_at(&published);
    let mut certificate = adoption_fixture::from_published(
        &published,
        &chain.genesis,
        SAMPLE_GENESIS_ACCOUNT_KEYPAIR.public_key(),
        &SAMPLE_GENESIS_ACCOUNT_ID,
        &chain.keys,
    );
    drop(published);
    // Each original frame is deliberately opaque, including genesis. The operator's single
    // approved archive is the same on all seats even when local CommitQC subsets differed.
    let opaque: Vec<_> = persisted_frames(&disks[0].kura, 3)
        .into_iter()
        .zip(1u8..)
        .map(|(frame, i)| vec![0xd0 + i; frame.len()])
        .collect();
    certificate.facts.wire_hashes = opaque.iter().map(iroha_crypto::Hash::new).collect();
    adoption_fixture::sign_with(&mut certificate, &chain.keys);
    let record = certificate.record;
    let pin = record.id().unwrap();
    let approval = certificate.verify(record.network, &pin).unwrap();
    assert_eq!(approval.record().height, 3);
    assert_eq!(
        norito::decode_canonical::<iroha_sumeragi::message::Qc>(approval.commit_qc_bytes())
            .unwrap(),
        approval.facts().commit_qc
    );
    let restart = |disks: Vec<Disk>, import| {
        let disks: Vec<_> = disks
            .into_iter()
            .map(|disk| reopen_approved(disk, &approval, &opaque, import))
            .collect();
        let restore = |kura: &Arc<Kura>| -> Arc<State> {
            let mut state = decode_snapshot(&snapshot, kura).expect("exact-H import");
            state.configure_test_runtime_defaults();
            Arc::from(state)
        };
        // Rehearse the stopped-store path separately. A matching H reports no executed
        // successors. A second run after ratification must reproduce the complete suffix.
        let source = &disks[0].kura;
        let copy = replay_check::copy_store_with_history(
            source,
            &store_config(&source.store_root()),
            &LaneGeometry::default(),
            &LaneCatalog::default(),
            Some(crate::kura::PredecessorHistory::Approved(Box::new(
                approval.clone(),
            ))),
            &mut |_| {},
        )
        .unwrap();
        let mut replayed = Vec::new();
        let report = replay_check::check_replay(
            replay_check::ReplayCheckInputs {
                source_lanes: copy.store_root().join("lanes"),
                state: restore(&copy),
                genesis_account: SAMPLE_GENESIS_ACCOUNT_ID.clone(),
                consensus_mode: ConsensusMode::Permissioned,
            },
            &mut |height, _| replayed.push(height),
        )
        .unwrap();
        assert!(matches!(
            report.outcome,
            replay_check::ReplayCheckOutcome::Matched
        ));
        assert_eq!(report.replayed_to, source.blocks_count() as u64);
        assert_eq!(replayed, (4..=report.replayed_to).collect::<Vec<_>>());
        let states = disks.iter().map(|disk| restore(&disk.kura)).collect();
        let validators = start_all_with_states(&chain, &disks, false, states);
        for (validator, key) in validators.iter().zip(&chain.keys) {
            let view = validator.state.view();
            let proof = CertifiedChain::new(&view).unwrap();
            assert!(proof.committed(3).is_err());
            assert!(matches!(
                crate::sumeragi::certified_chain::bounded_signed_genesis(
                    &view,
                    usize::MAX,
                    &view.execution_budget()
                ),
                Err(crate::execution_attempt::ExecutionAttemptError::Rejected(
                    crate::sumeragi::certified_chain::ChainReadError::Archived { height: 1 }
                ))
            ));
            for height in 1..=3 {
                let identity =
                    crate::sumeragi::certified_chain::committed_identity(&view, height).unwrap();
                assert_eq!(
                    identity.block_hash(),
                    approval.ledger_header(height).unwrap().hash()
                );
            }
            assert!(
                view.kura()
                    .get_block(NonZeroUsize::new(3).unwrap(), &view.execution_budget())
                    .is_err()
            );
            if import {
                assert_eq!(view.height(), 3);
                assert!(
                    attest_anchor(
                        &proof,
                        &record.network,
                        view.kura().adoption_authority(),
                        approval.committee(),
                        &record,
                        key
                    )
                    .is_err()
                );
            }
            for hash in [first, second] {
                assert!(validator.state.has_committed_entrypoint(hash));
            }
        }
        (disks, validators)
    };
    let originals = |disks: &[Disk]| {
        disks
            .iter()
            .zip(&chain.keys)
            .map(|(disk, key)| {
                let store = FileRecordStore::open(
                    disk.dir.path().join("records"),
                    disk.dir.path().join("keys").join("installation.log"),
                )
                .unwrap();
                store
                    .load(&approval.instance(), &core_key(key.public_key()).unwrap())
                    .unwrap()
            })
            .collect::<Vec<_>>()
    };
    let before = originals(&disks);
    let (disks, validators) = restart(disks, true);
    assert_eq!(before, originals(&disks));
    let successor = pay(&validators, 4, 7);
    let attestations = validators
        .iter()
        .zip(&chain.keys)
        .map(|(validator, key)| {
            let view = validator.state.view();
            let proof = CertifiedChain::new(&view).unwrap();
            assert_eq!(
                *proof
                    .committed(4)
                    .unwrap()
                    .commitment()
                    .execution
                    .parent_world_state_root
                    .payload(),
                record.imported_state_root
            );
            attest_anchor(
                &proof,
                &record.network,
                view.kura().adoption_authority(),
                approval.committee(),
                &record,
                key,
            )
            .unwrap()
        })
        .collect();
    let anchor = RuntimeAdoptionAnchorV1 {
        record,
        attestations,
    };
    let ratified = submit_instruction(
        &chain,
        &validators,
        &ALICE_KEYPAIR,
        RatifyRuntimeAdoptionAnchorV1 {
            anchor: anchor.clone(),
        }
        .into(),
    );
    wait(&validators, ratified);
    let roots = |validators: &[Validator]| {
        let root = validators[0]
            .state
            .verify_replayed_state_commitment()
            .unwrap();
        for validator in validators {
            assert_eq!(
                validator.state.verify_replayed_state_commitment().unwrap(),
                root
            );
            assert_eq!(
                committed_anchor(validator.state.view().world()).as_ref(),
                Some(&anchor)
            );
            assert!(validator.state.has_committed_entrypoint(successor));
            assert!(validator.state.has_committed_entrypoint(ratified));
            assert_eq!(
                validator.state.latest_block_hash_fast(),
                validators[0].state.latest_block_hash_fast()
            );
        }
        root
    };
    let expected = roots(&validators);
    shutdown(validators);
    let (_disks, validators) = restart(disks, false);
    assert_eq!(roots(&validators), expected);
    pay(&validators, 8, 15);
    assert_ne!(roots(&validators), expected);
    shutdown(validators);
}
