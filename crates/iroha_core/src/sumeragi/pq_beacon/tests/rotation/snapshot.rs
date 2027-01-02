//! Restart around B, the last block of an epoch. Its election reads the rows of both B−2 and
//! B−1, so a node cannot continue from a snapshot of B−1 alone.
use super::*;
use crate::{
    snapshot::{
        self, TryReadError, canonical_state_snapshot_hash,
        tests::{
            authenticate_native_snapshot, snapshot_read_budget_for_testing,
            strict_snapshot_read_for_custody_test,
        },
    },
    state::State,
    sumeragi::node::{PrepareInputs, prepare},
};
use iroha_data_model::parameter::system::ConsensusMode;
use std::{num::NonZeroUsize, path::Path, sync::Arc};

/// Rolling snapshots exist only under the keyed State commitment.
fn keyed_world() -> World {
    let mut world = World::new();
    crate::runtime::keyed_state::install_for_test(&mut world);
    world
}

#[test]
fn a_restart_continues_past_a_snapshot_that_cannot_apply_the_next_election() {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap()
                .block_on(async { restart_around_an_election() });
        })
        .unwrap()
        .join()
        .unwrap();
}

fn restart_around_an_election() {
    let chunk = NonZeroUsize::new(1024).unwrap();
    let signer = KeyPair::try_random().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let directory =
        |name: &str| PrivateDirectory::open_or_create(scratch.path().join(name)).unwrap();
    let store = scratch.path().join("snapshots");
    let lone = scratch.path().join("checkpoint-only");
    let (mut chain, _replica) = funded(keyed_world);
    let inbox = directory("input");
    let archive = directory("committed");
    chain
        .state()
        .attach_pq_beacon_inbox(inbox.retain().unwrap(), archive.retain().unwrap())
        .unwrap();
    let replacement = target();
    for key in &replacement {
        chain.provision_candidate_custody(key).unwrap();
    }
    let mut producer = NativeBeaconProducer::new(chain.instance(), None, None);
    while chain.height() < LAST - 2 {
        run_epoch_step(&mut chain, &mut producer, &inbox, &replacement);
    }
    snapshot::try_write_snapshot(chain.state(), &store, &signer, chunk).unwrap();

    run_epoch_step(&mut chain, &mut producer, &inbox, &replacement);
    assert_eq!(chain.height(), LAST - 1);
    let refused = snapshot::try_write_snapshot(chain.state(), &store, &signer, chunk).unwrap_err();
    assert!(
        refused.to_string().contains(&format!(
            "a snapshot at height {} could not apply",
            LAST - 1
        )),
        "{refused}"
    );
    // The committed policy can still place a retained checkpoint at this height.
    for target in [&store, &lone] {
        snapshot::write_snapshot_at_any_height(chain.state(), target, &signer, chunk).unwrap();
    }

    run_epoch_step(&mut chain, &mut producer, &inbox, &replacement);
    assert_eq!(chain.height(), LAST);
    let read = |path: &Path| -> Result<Box<State>, TryReadError> {
        strict_snapshot_read_for_custody_test(
            path,
            chain.state(),
            chain.kura(),
            &signer,
            &snapshot_read_budget_for_testing(),
            &|_| Ok(()),
        )
    };
    let Err(TryReadError::ElectionPredecessorRequired { snapshot_height }) = read(&lone) else {
        panic!("a lone snapshot before the election must name the missing block");
    };
    assert_eq!(snapshot_height, LAST - 1);

    let mut restored = read(&store).unwrap();
    assert_eq!(restored.committed_height() as u64, LAST - 2);
    authenticate_native_snapshot(chain.state(), &mut restored);
    let restored: Arc<State> = Arc::from(restored);
    let recovered = directory("recovered");
    restored
        .attach_pq_beacon_inbox(directory("empty"), recovered.retain().unwrap())
        .unwrap();
    for height in [4, 5, 10, 11, 16, 17] {
        let frame = archive.read(beacon_name(height), MAX_FREEZE_BYTES).unwrap();
        publish_beacon(&recovered, height, &frame).unwrap();
    }
    let _prepared = prepare(PrepareInputs {
        state: Arc::clone(&restored),
        events: tokio::sync::broadcast::channel(64).0,
        genesis: None,
        genesis_account: chain.genesis_account().clone(),
        consensus_mode: ConsensusMode::Npos,
    })
    .expect("replay the certified opening and election");
    assert_eq!(restored.committed_height() as u64, LAST);
    assert_eq!(
        restored.view().native_execution_tip(),
        chain.state().view().native_execution_tip()
    );
    assert_eq!(
        canonical_state_snapshot_hash(&restored).unwrap(),
        canonical_state_snapshot_hash(chain.state()).unwrap()
    );
    // The canonical snapshot hash omits derived rows. Check both the openings
    // rebuilt from the checkpoint prefix and the one added by replay.
    let draws = |state: &State| {
        let view = state.view();
        view.world()
            .pq_governance_draws()
            .iter()
            .map(|(key, id)| (key.clone(), *id))
            .collect::<Vec<_>>()
    };
    let live = draws(chain.state());
    assert_eq!(
        live.iter().map(|((_, slot), _)| *slot).collect::<Vec<_>>(),
        [5, 11, 17]
    );
    assert_eq!(draws(&restored), live);
    // The election is applied, so the writer resumes at this height.
    snapshot::try_write_snapshot(chain.state(), &store, &signer, chunk).unwrap();
}
