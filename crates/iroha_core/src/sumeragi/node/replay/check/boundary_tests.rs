//! A durable history boundary exists only where a restart path exists (`specs/sumeragi.md`
//! §16.5).
//!
//! A boundary forbids re-executing the blocks at or below it, so a store that holds one restarts
//! only from an authenticated snapshot at or above it. A World-only root authenticates no
//! snapshot and restarts only by replaying from signed genesis. If Kura learned a boundary from
//! such a root's committed State, the store could never restart. Exercise both instruction
//! admission and the independent publication check on a pre-seeded row.

use super::super::{NativeReplaySeed, tests::fixture_with_world};
use super::tests::{genesis_destination_from, inputs, restored_destination, run};
use super::*;
use crate::{
    runtime::catalog::additions::RUNTIME_LIFECYCLE,
    snapshot::CapturedStateSnapshot,
    state::{World, upgrade_checkpoint::UpgradeCheckpointV1},
    sumeragi::test_chain::{CertifiedTestChain, fixture_keys},
};
use iroha_crypto::HashOf;
use iroha_data_model::{
    block::BlockHeader,
    isi::runtime_boundary::RatifyRuntimeAdoptionAnchorV1,
    runtime::{
        checkpoint::{RuntimeAdoptionAnchorV1, RuntimeBoundaryV1},
        lifecycle::AdoptionRecordV1,
    },
};
use iroha_test_samples::ALICE_KEYPAIR;

/// The genesis World of a root that has activated the lifecycle State, optionally on the keyed
/// profile.
fn lifecycle_world(keyed: bool) -> World {
    let mut world = World::new();
    crate::runtime::activate_additions_for_testing(&world, RUNTIME_LIFECYCLE.module)
        .expect("activate the lifecycle addition");
    if keyed {
        crate::runtime::keyed_state::install_for_test(&mut world);
    }
    world
}

/// Every validator signs this exact record.
fn signed_anchor(chain: &CertifiedTestChain, height: u64) -> RuntimeAdoptionAnchorV1 {
    let hash = chain.committed(height).block_hash();
    let record = AdoptionRecordV1 {
        network: chain.network_id(),
        height,
        block_hash: *<HashOf<BlockHeader> as AsRef<[u8; 32]>>::as_ref(&hash),
        predecessor_world_root: [0; 32],
        imported_state_root: [0; 32],
        committee: [0; 32],
        selection: crate::runtime::release_catalog().unwrap().baseline_id,
        authorization: [0; 32],
    };
    RuntimeAdoptionAnchorV1 {
        attestations: fixture_keys()
            .iter()
            .map(|key| {
                RuntimeAdoptionAnchorV1::statement(&record, key.public_key().clone())
                    .unwrap()
                    .sign(key.private_key())
                    .unwrap()
            })
            .collect(),
        record,
    }
}

fn ratify(chain: &mut CertifiedTestChain, height: u64, time_ms: u64, expected: bool) {
    let anchor = signed_anchor(chain, height);
    let ratification = chain.sign(
        &ALICE_KEYPAIR,
        [RatifyRuntimeAdoptionAnchorV1 { anchor }.into()],
        time_ms - 1,
    );
    assert_eq!(chain.commit_at(time_ms, vec![ratification]), [expected]);
}

/// The boundary the committed State of `chain` holds.
fn committed_boundary(chain: &CertifiedTestChain) -> Option<UpgradeCheckpointV1> {
    crate::runtime::checkpoint::history_boundary(&chain.state().world_view(), u64::MAX)
}

/// The durable image of `chain`'s store: every file, opened as a Strict temporary store, which
/// loads any boundary the store learned.
fn image(chain: &CertifiedTestChain, seed: &NativeReplaySeed) -> Arc<Kura> {
    copy_store(
        chain.kura(),
        &seed.kura_config,
        &seed.nexus.lane_config,
        &seed.nexus.configured_lane_catalog,
        &mut |_| {},
    )
    .expect("the durable image opens as a Strict store")
}

/// The empty State that replays `image` from signed genesis, holding the boundary `image`
/// learned, as a restart on that store does.
fn genesis_restart(image: &Kura, seed: &NativeReplaySeed) -> Arc<State> {
    let state = genesis_destination_from(image, seed);
    // The replay seed founds a fresh World; found it on the same selection as the original.
    crate::runtime::activate_additions_for_testing(&state.world, RUNTIME_LIFECYCLE.module)
        .expect("activate the lifecycle addition");
    if let Some(boundary) = image.history_boundary() {
        state.kura().record_history_boundary(&boundary).unwrap();
    }
    state
}

#[test]
fn a_world_only_root_never_learns_a_boundary_that_forbids_its_only_restart() {
    run(|| {
        let (mut chain, mut seeds, _) = fixture_with_world(lifecycle_world(false), 1);
        let seed = seeds.pop().unwrap();
        ratify(&mut chain, 2, 1_200, false);
        assert_eq!(committed_boundary(&chain), None);

        let image = image(&chain, &seed);
        let report = check_replay(
            inputs(&seed, genesis_restart(&image, &seed)),
            &mut |_, _| {},
        )
        .expect("a World-only store restarts by replaying from signed genesis");
        assert_eq!(
            report,
            ReplayCheckReport {
                start: ReplayCheckStart::Genesis,
                replayed_to: 3,
                outcome: ReplayCheckOutcome::Matched,
            }
        );
        assert_eq!(chain.kura().history_boundary(), None);
        assert_eq!(image.history_boundary(), None);
        assert!(
            !chain
                .kura()
                .store_root()
                .join("runtime-history-boundary.norito")
                .exists()
        );
    });
}

#[test]
fn publication_ignores_an_injected_world_only_boundary() {
    let unchanged = run(|| {
        let (mut chain, mut seeds, _) = fixture_with_world(lifecycle_world(false), 1);
        let seed = seeds.pop().unwrap();
        // This row cannot pass the instruction guard. Exercise publication
        // independently so dropping its selection check is still detected.
        let anchor = signed_anchor(&chain, 2);
        chain.setup_world_at(1_200, |tx| {
            tx.world
                .runtime_boundaries
                .insert(2, RuntimeBoundaryV1::AdoptionAnchor(anchor));
        });
        chain.commit_at(1_200, Vec::new());
        assert_eq!(committed_boundary(&chain).unwrap().height, 2);
        assert_eq!(chain.kura().history_boundary(), None);
        let (prepared, floor) = prepare_restored(
            PrepareInputs {
                state: Arc::clone(chain.state()),
                events: tokio::sync::broadcast::channel(1).0,
                genesis: None,
                genesis_account: seed.genesis_account.clone(),
                consensus_mode: seed.consensus_mode,
            },
            startup::applied_height(chain.state()),
            None,
        )
        .expect("the in-memory State has no snapshot claim");
        drop(prepared);
        assert!(floor.is_none());
        chain.kura().history_boundary().is_none()
            && image(&chain, &seed).history_boundary().is_none()
    });
    assert!(
        unchanged,
        "unauthenticated World data must not advance the durable boundary at startup"
    );
}

#[test]
fn a_keyed_root_learns_its_boundary_and_restarts_from_a_snapshot_at_it() {
    run(|| {
        let (mut chain, mut seeds, _) = fixture_with_world(lifecycle_world(true), 1);
        let seed = seeds.pop().unwrap();
        let snapshot =
            CapturedStateSnapshot::capture(chain.state()).expect("stable snapshot at height two");
        ratify(&mut chain, 2, 1_200, true);
        let anchor = committed_boundary(&chain).expect("the ratified anchor is committed");
        assert_eq!(chain.kura().history_boundary(), Some(anchor));

        let image = image(&chain, &seed);
        assert_eq!(image.history_boundary(), Some(anchor));
        // Blocks at or below the boundary are never re-executed.
        let Err(refused) = check_replay(
            inputs(&seed, genesis_restart(&image, &seed)),
            &mut |_, _| {},
        ) else {
            panic!("a store with a boundary does not replay from genesis");
        };
        assert!(
            matches!(
                refused,
                ReplayCheckError::BelowCheckpoint {
                    start: 0,
                    checkpoint: 2
                }
            ),
            "{refused}"
        );
        // The snapshot at the boundary is authenticated by its certified successor.
        let restored = restored_destination(&seed, snapshot.as_json(), &image);
        let report = check_replay(inputs(&seed, restored), &mut |_, _| {})
            .expect("a keyed store restarts from its snapshot at the boundary");
        assert_eq!(
            report,
            ReplayCheckReport {
                start: ReplayCheckStart::Snapshot(2),
                replayed_to: 3,
                outcome: ReplayCheckOutcome::Matched,
            }
        );
    });
}
