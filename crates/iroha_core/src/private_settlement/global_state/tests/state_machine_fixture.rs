//! Deterministic, independently governed pools and signed barriers for State machine tests.
use super::*;
use crate::{kura::Kura, query::store::LiveQueryStore, state::State};
use iroha_data_model::block::BlockHeader;
use iroha_model_base::chain::ChainId;
use std::num::NonZeroU64;

pub(super) fn prepare_barrier(
    state: &mut PrivateSettlementGlobalStateV1,
    fixture: &SidecarFixtureV1,
    pool_ids: std::ops::RangeInclusive<u8>,
    expiry_height: u64,
) -> (PrivateSettlementPrepareBarrierV1, Vec<KeyPair>) {
    registration_fixture::prepare_barrier(
        state,
        &fixture.sidecar,
        &fixture.validator_keys,
        &fixture.pool_governance,
        pool_ids,
        expiry_height,
    )
}

pub(super) fn fixture_node(
    private_state: PrivateSettlementGlobalStateV1,
    barrier: &PrivateSettlementPrepareBarrierV1,
    keys: &[KeyPair],
) -> State {
    let state = State::new_with_chain_and_network_id_for_testing(
        world_from_private_settlement_state(private_state),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
        ChainId::from("private-settlement-state-machine"),
        barrier.manifest.network_id,
    );
    install_private_settlement_authority_fixture(
        &state,
        &barrier.manifest,
        &barrier.authority_catalog,
        keys,
    );
    state
}

pub(super) fn header(height: u64) -> BlockHeader {
    BlockHeader::new(NonZeroU64::new(height).unwrap(), None, None, 0, 0)
}
