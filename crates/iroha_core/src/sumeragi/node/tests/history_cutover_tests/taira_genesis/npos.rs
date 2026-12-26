//! Native NPoS seats for a cut within the signed first epoch, before any beacon pulse.

use super::*;
use iroha_data_model::parameter::system::SumeragiNposParameters;

fn policy() -> SumeragiNposParameters {
    SumeragiNposParameters {
        xor_asset_definition_id: defaults::nexus::fees::genesis_policy().fee_asset_id,
        max_validators: 4,
        ..SumeragiNposParameters::default()
    }
}

pub(super) fn chain(
    genesis_ms: u64,
    world: impl FnOnce() -> World,
    opening: impl FnOnce(GenesisBuilder, AssetDefinitionId) -> GenesisBuilder,
) -> NodeTestChain {
    chain_with_opening(
        4,
        200,
        |_| {
            let election = policy();
            vec![
                Parameter::Sumeragi(SumeragiParameter::EpochLengthBlocks(
                    election.epoch_length_blocks,
                )),
                Parameter::Custom(election.into_custom_parameter()),
            ]
        },
        world,
        ConsensusMode::Npos,
        genesis_ms,
        opening,
    )
}

// Check the actual committee and each certified successor against the signed
// authority. A successful startup alone does not prove which mode ran.
fn check_epoch(chain: &NodeTestChain, state: &State) {
    let view = state.view();
    let expected = policy();
    assert_eq!(
        view.world().sumeragi_npos_parameters().unwrap().as_ref(),
        Some(&expected)
    );
    let (epoch, _) = crate::sumeragi::epoch::authenticated_genesis(&chain.genesis)
        .expect("signed original committee and proofs")
        .into_parts();
    assert_eq!(epoch.mode, ConsensusMode::Npos);
    assert_eq!(epoch.leader_seed, expected.epoch_seed);
    assert_eq!(
        epoch.authorization.last_height,
        expected.epoch_length_blocks.get()
    );
    assert_eq!(epoch.committee.len(), 4);
    assert_eq!(chain.keys.len(), 4);
    for (member, key) in epoch.committee.iter().zip(&chain.keys) {
        assert_eq!(member.validator.public_key(), key.public_key());
    }
    let tip = view.native_execution_tip().unwrap();
    assert!(tip.height() < epoch.authorization.last_height - 1);
    let history = CertifiedChain::new(&view).unwrap();
    assert_eq!(history.genesis().hash(), chain.genesis.hash());
    for block in history.walk(1, tip.height()) {
        let block = block.expect("continuous certified NPoS history");
        assert_eq!(block.commitment().schedule.current, epoch);
        assert_eq!(block.commit_qc().is_some(), block.height() > 1);
    }
}

pub(super) fn start_all(
    chain: &NodeTestChain,
    disks: &[Disk],
    fresh: bool,
    world: impl Fn(usize) -> World,
) -> Vec<Validator> {
    assert_eq!(disks.len(), 4);
    let states = disks
        .iter()
        .enumerate()
        .map(|(index, disk)| {
            empty_state_with_world(world(index), &chain.chain_id, &chain.genesis, &disk.kura)
        })
        .collect();
    let nodes = start_all_with_states(chain, disks, fresh, states);
    for node in &nodes {
        check_epoch(chain, &node.state);
    }
    nodes
}

pub(super) fn replay(
    chain: &NodeTestChain,
    disk: &Disk,
    fresh: bool,
    world: World,
) -> (Arc<State>, Prepared) {
    let state = empty_state_with_world(world, &chain.chain_id, &chain.genesis, &disk.kura);
    let prepared = prepare(PrepareInputs {
        state: Arc::clone(&state),
        events: tokio::sync::broadcast::channel(64).0,
        genesis: fresh.then(|| chain.genesis.clone()),
        genesis_account: SAMPLE_GENESIS_ACCOUNT_ID.clone(),
        consensus_mode: ConsensusMode::Npos,
    })
    .expect("native NPoS startup");
    check_epoch(chain, &state);
    (state, prepared)
}
