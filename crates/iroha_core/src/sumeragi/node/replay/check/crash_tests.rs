//! Interruption matrix for one payment block (`specs/sumeragi.md` §16.5, interruption points).
//!
//! The block is interrupted at each seam: executed, certified, durably appended, refused after
//! publication preparation, and published. The test copies the store at that moment: the copy is
//! the durable image a crash leaves. The image restarts the way a Strict node restarts under the
//! root's commitment profile. A World-only root replays from signed genesis, because its root
//! cannot authenticate a snapshot. A keyed root restores an older snapshot, which its certified
//! successor authenticates, and replays the blocks above it. Every restart must reproduce each
//! certified result and reach the complete State of the uninterrupted original at the same
//! height. The payment's original entrypoint must be a member exactly when its block is durable,
//! and a crash before the append completes once the original certified block arrives.

use super::super::{
    NativeReplaySeed,
    tests::{fixture, keyed_fixture},
};
use super::tests::{
    decode, genesis_destination_from, index, inputs, inventory, restored_destination, run, transfer,
};
use super::*;
use crate::{
    snapshot::CapturedStateSnapshot,
    state::{StateBlock, StateReadOnlyWithTransactions as _},
    sumeragi::test_chain::Signers,
};
use iroha_data_model::prelude::*;
use iroha_test_samples::{ALICE_KEYPAIR, BOB_ID};

/// Where the payment block's processing stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seam {
    /// Executed by the original worker; no certificate.
    Executed,
    /// Certified and prepared for publication; not appended to Kura.
    Certified,
    /// Durably appended; State not published.
    Appended,
    /// Durably appended; publication refused after preparation (`PublicationRecoveryRequired`).
    PublicationRefused,
    /// Published.
    Published,
}

impl Seam {
    /// Whether the interrupted block is durable in the image this seam leaves.
    fn durable(self) -> bool {
        matches!(
            self,
            Self::Appended | Self::PublicationRefused | Self::Published
        )
    }
}

/// The root's State commitment profile, which decides how a node restarts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Profile {
    /// The LtHash World root: restart replays from signed genesis.
    WorldOnly,
    /// The keyed complete-State root: restart restores the snapshot taken at height three.
    Keyed,
}

/// Height of the payment block. The fixture holds genesis and one transfer; two more transfers
/// precede the payment, and the snapshot is taken at height three.
const PAYMENT_HEIGHT: u64 = 5;
const SNAPSHOT_HEIGHT: u64 = 3;

/// Copy `source` as a crash leaves it: every durable file, opened as a Strict temporary store.
fn crash_image(source: &Kura, seed: &NativeReplaySeed) -> Arc<Kura> {
    copy_store(
        source,
        &seed.kura_config,
        &seed.nexus.lane_config,
        &seed.nexus.configured_lane_catalog,
        &mut |_| {},
    )
    .expect("the durable image opens as a Strict store")
}

/// Restart `image` as a Strict node of `profile` does, and require every block it holds to
/// reproduce its certified result and the final cold State check to pass.
fn restart(
    profile: Profile,
    image: &Arc<Kura>,
    seed: &NativeReplaySeed,
    snapshot: &str,
    durable: u64,
) -> Arc<State> {
    let (state, start) = match profile {
        Profile::WorldOnly => (
            genesis_destination_from(image, seed),
            ReplayCheckStart::Genesis,
        ),
        Profile::Keyed => (
            restored_destination(seed, snapshot, image),
            ReplayCheckStart::Snapshot(SNAPSHOT_HEIGHT),
        ),
    };
    let report = check_replay(inputs(seed, Arc::clone(&state)), &mut |_, _| {})
        .expect("the restart reaches a verdict");
    assert_eq!(
        report,
        ReplayCheckReport {
            start,
            replayed_to: durable,
            outcome: ReplayCheckOutcome::Matched,
        },
        "{profile:?}"
    );
    state
}

/// The complete published State: its cold-checked root under the selected profile and its full
/// snapshot encoding, which also carries derived fields that the root does not commit.
fn complete(state: &State) -> (iroha_data_model::sumeragi_finality::KeyedStateRoot, String) {
    let root = state
        .verify_replayed_state_commitment()
        .expect("the published State matches a cold build");
    let json = CapturedStateSnapshot::capture(state)
        .expect("a quiescent State captures")
        .as_json()
        .to_owned();
    (root, json)
}

/// Require two complete State encodings to be equal, naming the first difference.
fn assert_same_state(left: &str, right: &str, what: &str) {
    if left == right {
        return;
    }
    let at = left
        .bytes()
        .zip(right.bytes())
        .position(|(left, right)| left != right)
        .unwrap_or_else(|| left.len().min(right.len()));
    let window = |encoded: &str| {
        let bytes = encoded.as_bytes();
        let start = at.saturating_sub(160).min(bytes.len());
        let end = at.saturating_add(160).min(bytes.len());
        String::from_utf8_lossy(&bytes[start..end]).into_owned()
    };
    panic!(
        "{what}: complete States differ at byte {at} (lengths {} and {}):\n left: ...{}...\nright: ...{}...",
        left.len(),
        right.len(),
        window(left),
        window(right)
    );
}

/// Interrupt the payment block at `seam` on a root of `profile` and restart its durable image.
fn interrupt(profile: Profile, seam: Seam) {
    run(move || {
        let (mut chain, seed, asset) = match profile {
            Profile::WorldOnly => fixture(),
            Profile::Keyed => keyed_fixture(),
        };
        transfer(&mut chain, &asset, 1_200);
        let snapshot = CapturedStateSnapshot::capture(chain.state())
            .expect("stable snapshot cut at height three");
        transfer(&mut chain, &asset, 1_300);
        let kura = Arc::clone(chain.kura());
        let parent = complete(chain.state());
        let parent_files = inventory(&kura.store_root());

        let payment = chain.sign(
            &ALICE_KEYPAIR,
            [Transfer::asset_quantity(asset.clone(), 1_u32, BOB_ID.clone()).into()],
            1_399,
        );
        let entrypoint = payment.hash_as_entrypoint();
        let proposal = chain.proposal(Some(1_400), vec![payment]);
        let mut pending = chain
            .begin_proposal(proposal, Default::default())
            .expect("the original worker executes the payment block");
        if seam == Seam::PublicationRefused {
            // Certify, append and prepare the original publication, stopped before visibility,
            // so that its fault can be armed on the original worker thread.
            pending
                .prepare_publication_for_inspection(Signers::Quorum)
                .expect("the original publication is prepared before visibility");
        } else {
            if seam != Seam::Executed {
                pending
                    .prepare(Signers::Quorum)
                    .expect("the original execution is certified");
            }
            if seam.durable() {
                pending
                    .append_prepared()
                    .expect("the certified block is appended");
            }
        }
        match seam {
            Seam::PublicationRefused => {
                pending
                    .inspect_prepared(|_| StateBlock::fail_publication_after_preparation_for_test())
                    .expect("the prepared execution is retained");
                let Err(refusal) = pending.publish(Signers::Quorum) else {
                    panic!("publication is refused after preparation");
                };
                assert!(
                    refusal.to_lowercase().contains("recovery"),
                    "a consumed publication requires recovery: {refusal}"
                );
            }
            Seam::Published => {
                pending
                    .publish(Signers::Quorum)
                    .expect("the payment block is published");
            }
            Seam::Executed | Seam::Certified | Seam::Appended => {}
        }
        let image = crash_image(&kura, &seed);
        let durable = if seam.durable() {
            PAYMENT_HEIGHT
        } else {
            PAYMENT_HEIGHT - 1
        };
        assert_eq!(
            image.exact_durable_blocks_count().unwrap(),
            usize::try_from(durable).unwrap(),
            "{seam:?}"
        );
        if !seam.durable() {
            assert_eq!(
                inventory(&kura.store_root()),
                parent_files,
                "nothing before the Kura append is durable ({profile:?}, {seam:?})"
            );
        }

        // The uninterrupted original continues from the same owner. Its published State and its
        // certified block are what every restart must reach.
        let original = if seam == Seam::PublicationRefused {
            drop(pending);
            assert_eq!(
                chain.state().committed_height(),
                usize::try_from(PAYMENT_HEIGHT - 1).unwrap(),
                "a refused publication leaves the parent State visible"
            );
            None
        } else {
            if seam != Seam::Published {
                pending
                    .publish(Signers::Quorum)
                    .expect("the original owner completes after the copy");
            }
            drop(pending);
            let block = kura
                .get_block(index(PAYMENT_HEIGHT), &chain.state().ivm_execution_budget())
                .unwrap()
                .expect("the original certified payment block");
            Some((complete(chain.state()), block))
        };
        if profile == Profile::Keyed && seam == Seam::Published {
            // A snapshot at the Kura tip has no certified successor to authenticate it: the
            // decoder refuses it and startup restores the older generation instead.
            let tip_snapshot = CapturedStateSnapshot::capture(chain.state()).unwrap();
            let Err(refused) = decode(&seed, tip_snapshot.as_json(), &crash_image(&image, &seed))
            else {
                panic!("a keyed snapshot at the Kura tip is only a claim");
            };
            assert!(
                matches!(
                    refused,
                    crate::state::deserialize::StateRestoreError::SuccessorRequired {
                        height: PAYMENT_HEIGHT
                    }
                ),
                "{refused:?}"
            );
        }
        drop(chain);

        let restarted = restart(profile, &image, &seed, snapshot.as_json(), durable);
        assert_eq!(
            restarted.view().has_entrypoint(entrypoint),
            seam.durable(),
            "the payment is a member exactly when its block is durable ({profile:?}, {seam:?})"
        );
        let reached = complete(&restarted);
        drop(restarted);
        match &original {
            Some(((root, json), _)) if seam.durable() => {
                assert_eq!(&reached.0, root, "{profile:?}, {seam:?}");
                assert_same_state(
                    &reached.1,
                    json,
                    &format!("restart and original publication ({profile:?}, {seam:?})"),
                );
            }
            Some(_) | None if !seam.durable() => {
                assert_eq!(reached.0, parent.0, "{profile:?}, {seam:?}");
                assert_same_state(
                    &reached.1,
                    &parent.1,
                    &format!("restart and original parent ({profile:?}, {seam:?})"),
                );
            }
            // A refused publication has no uninterrupted original; the restart reproduced its
            // certified result above.
            _ => {}
        }

        // Catch-up: the original certified block arrives at a node that crashed before
        // appending it. The payment completes with its original identity and result.
        if !seam.durable() {
            let ((root, json), block) = original.expect("the original completed");
            let synced = crash_image(&image, &seed);
            synced.store_block(block).unwrap();
            let caught_up = restart(profile, &synced, &seed, snapshot.as_json(), PAYMENT_HEIGHT);
            assert!(
                caught_up.view().has_entrypoint(entrypoint),
                "{profile:?}, {seam:?}"
            );
            let reached = complete(&caught_up);
            assert_eq!(reached.0, root, "{profile:?}, {seam:?}");
            assert_same_state(
                &reached.1,
                &json,
                &format!("catch-up and original publication ({profile:?}, {seam:?})"),
            );
        }
    });
}

#[test]
fn crash_after_execution_restarts_at_the_parent_and_catches_up_with_the_original_block() {
    interrupt(Profile::WorldOnly, Seam::Executed);
    interrupt(Profile::Keyed, Seam::Executed);
}

#[test]
fn crash_after_certification_restarts_at_the_parent_and_catches_up_with_the_original_block() {
    interrupt(Profile::WorldOnly, Seam::Certified);
    interrupt(Profile::Keyed, Seam::Certified);
}

#[test]
fn crash_after_append_replays_the_durable_block() {
    interrupt(Profile::WorldOnly, Seam::Appended);
    interrupt(Profile::Keyed, Seam::Appended);
}

#[test]
fn restart_after_refused_publication_replays_the_durable_block() {
    interrupt(Profile::WorldOnly, Seam::PublicationRefused);
    interrupt(Profile::Keyed, Seam::PublicationRefused);
}

#[test]
fn crash_after_publication_replays_from_the_older_snapshot_not_the_tip_claim() {
    interrupt(Profile::WorldOnly, Seam::Published);
    interrupt(Profile::Keyed, Seam::Published);
}

/// Keep a registered two-leg barrier live during a funded transfer. The transfer has
/// independent authorization. Neither a local refusal nor a restart may spend or
/// release the locked notes, manufacture a private receipt or duplicate the transfer.
#[test]
fn keyed_payment_retries_kura_and_reauthenticates_after_restart_with_live_custody() {
    use crate::{
        execution_attempt::ExecutionAttemptError,
        private_settlement::global_state::tests::prepared_world_fixture,
        state::{FinalizedEventReadError, StateViewError, WorldReadOnly as _},
        sumeragi::node::replay::tests::fixture_with_world,
    };
    use mv::storage::StorageReadOnly as _;
    run(|| {
        let mut world = prepared_world_fixture();
        let (bundle, locks) = {
            let owners = world.private_settlement_lock_counts.view();
            assert_eq!(owners.len(), 1);
            let (&id, &count) = owners.first_key_value().unwrap();
            assert!(count > 1);
            (id, count)
        };
        crate::runtime::keyed_state::install_for_test(&mut world);
        let (mut chain, mut seeds, asset) = fixture_with_world(world, 1);
        let seed = seeds.pop().unwrap();
        transfer(&mut chain, &asset, 1_200);
        let snapshot = CapturedStateSnapshot::capture(chain.state()).unwrap();
        transfer(&mut chain, &asset, 1_300);
        let state = Arc::clone(chain.state());
        let kura = Arc::clone(chain.kura());
        let recipient = AssetId::new(asset.definition().clone(), BOB_ID.clone());
        let payment = chain.sign(
            &ALICE_KEYPAIR,
            [Transfer::asset_quantity(asset.clone(), 1_u32, BOB_ID.clone()).into()],
            1_399,
        );
        let entrypoint = payment.hash_as_entrypoint();
        let inspect = |state: &State, paid: bool| {
            let view = state.view();
            assert_eq!(view.has_entrypoint(entrypoint), paid);
            let world = view.world();
            let units = u32::from(paid);
            assert_eq!(
                *world.assets().get(&asset).unwrap().as_ref(),
                (95_u32 - units).into()
            );
            assert_eq!(
                *world.assets().get(&recipient).unwrap().as_ref(),
                (15_u32 + units).into()
            );
            assert_eq!(
                world.private_settlement_lock_counts.get(&bundle),
                Some(&locks)
            );
            assert_eq!(world.private_settlement_staged_locks.len(), locks);
            assert_eq!(world.private_settlement_lock_expiries.len(), 1);
            assert!(world.private_settlement_receipts.get(&bundle).is_none());
            assert!(world.private_settlement_aborts.get(&bundle).is_none());
            assert_eq!(world.private_settlement_nullifiers.len(), 0);
            assert_eq!(world.private_settlement_outputs.len(), 0);
            world
                .private_settlement_pools
                .iter()
                .map(|(key, pool)| (*key, pool.clone()))
                .collect::<Vec<_>>()
        };
        let heads = inspect(&state, false);
        assert_eq!(heads.len(), 2);
        let proposal = chain.proposal(Some(1_400), vec![payment]);
        let mut pending = chain.begin_proposal(proposal, Default::default()).unwrap();
        pending.prepare(Signers::Quorum).unwrap();
        kura.fail_next_store_for_tests();
        assert!(pending.append_prepared().is_err());
        assert_eq!(kura.exact_durable_blocks_count().unwrap(), 4);
        assert_eq!(inspect(&state, false), heads);
        pending
            .append_prepared()
            .expect("retry with the same QC and staged body");
        assert_eq!(kura.exact_durable_blocks_count().unwrap(), 5);
        assert_eq!(inspect(&state, false), heads);
        let image = crash_image(&kura, &seed);
        let committed = pending.publish(Signers::Quorum).unwrap();
        let retry = pending.publish(Signers::Quorum).unwrap();
        assert_eq!(committed.block_hash(), retry.block_hash());
        assert_eq!(committed.result(), retry.result());
        drop(pending);
        assert_eq!(inspect(&state, true), heads);
        let published_root = complete(&state).0;
        drop((chain, state));
        let recovered = restart(
            Profile::Keyed,
            &image,
            &seed,
            snapshot.as_json(),
            PAYMENT_HEIGHT,
        );
        assert_eq!(inspect(&recovered, true), heads);
        assert_eq!(complete(&recovered).0, published_root);

        // The consumer lost its old operation. Authenticate the prefix again, retain it
        // across capacity and publication pressure, and release only the original H5.
        let pool = recovered.ivm_execution_budget();
        let mut read = recovered
            .begin_finalized_execution_carrier_read(index(PAYMENT_HEIGHT))
            .unwrap();
        assert!(read.advance().unwrap().is_none());
        let charged = pool.reserved_bytes();
        let pressure = pool
            .try_reserve_bytes(pool.limit_bytes() - charged)
            .unwrap();
        assert!(matches!(
            read.advance(),
            Err(FinalizedEventReadError::Execution(
                ExecutionAttemptError::Deferred(_)
            ))
        ));
        drop(pressure);
        assert_eq!(inspect(&recovered, true), heads);
        recovered.with_held_view_publication_for_reader_test(|owner| {
            assert!(matches!(read.advance(),
                Err(FinalizedEventReadError::StateView(StateViewError::Busy(wait))) if wait == owner));
        });
        assert!(read.advance().unwrap().is_none());
        let carrier = read.advance().unwrap().unwrap();
        assert_eq!(carrier.block().hash(), committed.block_hash());
        assert_eq!(
            carrier
                .block()
                .commit_certificate()
                .unwrap()
                .result_preimage(),
            committed
                .block()
                .commit_certificate()
                .unwrap()
                .result_preimage()
        );
        assert_eq!(inspect(&recovered, true), heads);
    });
}

mod expiry;
