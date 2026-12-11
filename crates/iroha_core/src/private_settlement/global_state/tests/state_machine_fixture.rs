//! Deterministic, independently governed pools and signed barriers for State machine tests.
use super::*;
use crate::{
    kura::Kura,
    private_settlement::{
        protocol::private_settlement_prepare_barrier_v1, state::PrivateSettlementPoolStateExtV1,
    },
    query::store::LiveQueryStore,
    state::State,
};
use iroha_data_model::block::BlockHeader;
use iroha_model_base::{
    chain::ChainId,
    topology::{DataSpaceId, LaneId},
};
use std::num::NonZeroU64;

pub(super) fn prepare_barrier(
    state: &mut PrivateSettlementGlobalStateV1,
    fixture: &SidecarFixtureV1,
    pool_ids: std::ops::RangeInclusive<u8>,
    expiry_height: u64,
) -> (PrivateSettlementPrepareBarrierV1, Vec<KeyPair>) {
    let mut keys = fixture.validator_keys.clone();
    keys.sort_by_cached_key(|key| {
        crate::sumeragi::schedule::consensus_key(&PeerId::from(key.public_key().clone()))
            .expect("committee key")
    });
    let validators: Vec<_> = keys
        .iter()
        .map(|k| PeerId::from(k.public_key().clone()))
        .collect();
    let roster = PrivateSettlementCommitteeAuthorityV1 {
        route: fixture.sidecar.authority.route,
        validator_set_hash: HashOf::new(&validators),
        validators,
        validator_pops: keys
            .iter()
            .map(|k| iroha_crypto::bls_normal_pop_prove(k.private_key()).unwrap())
            .collect(),
    };

    let mut manifest = fixture.sidecar.manifest.clone();
    manifest.expiry_height = expiry_height;
    let template_leg = manifest.legs[0];
    manifest.legs.clear();
    let mut authorities = Vec::new();
    let mut deltas = Vec::new();

    for (index, id) in pool_ids.enumerate() {
        let ordinal = u8::try_from(index).unwrap();
        let route_id = ordinal + 1;
        let route = PrivateSettlementRouteV1 {
            dataspace_id: DataSpaceId::new(u64::from(route_id)),
            lane_id: LaneId::new(u32::from(route_id)),
            lane_incarnation: Hash::new([route_id]),
        };
        let pool_id = PrivacyPoolIdV1::new([id; 32]);
        let mut policy_body = fixture.sidecar.policy.body.clone();
        policy_body.dataspace_id = route.dataspace_id;
        let policy = PrivateSettlementAuditPolicyV1::new(policy_body).expect("participant policy");
        let governance = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
            route,
            pool_id,
            fixture.pool_governance.body.asset_definition_id.clone(),
            [id; 32],
            &policy,
            fixture.pool_governance.body.lifecycle,
        )
        .expect("governed pool");
        state
            .bootstrap_pool(
                &governance,
                &[PrivacyCommitmentV1::new([0xE1; 32])],
                governance.body.lifecycle.activation_height,
            )
            .unwrap();
        let pool = &state.pools[&PrivateSettlementPoolKeyV1::new(route, pool_id).unwrap()];
        let mut delta = fixture.sidecar.payload.delta.clone();
        delta.leg_ordinal = ordinal;
        delta.route = route;
        delta.pool_id = pool_id;
        delta.asset_binding_commitment = governance.body.asset_binding_commitment;
        delta.audit_policy_digest = policy.policy_digest;
        // Nullifiers and commitments are pool-scoped. Recipient IDs are globally unique.
        for (slot, output) in delta.encrypted_outputs.iter_mut().enumerate() {
            let mut recipient = [id; 32];
            recipient[0] = u8::try_from(slot).unwrap();
            output.recipient = PrivacyRecipientIdV1::new(recipient);
        }
        let successor =
            PrivateSettlementPoolStateExtV1::successor(pool, &delta.output_commitments).unwrap();
        delta.old_epoch = pool.epoch();
        delta.old_root = pool.root();
        delta.new_epoch = successor.epoch;
        delta.new_root = successor.root;
        let mut leg = template_leg;
        leg.ordinal = ordinal;
        leg.route = route;
        leg.pool_id = pool_id;
        leg.audit_policy_digest = policy.policy_digest;
        leg.asset_binding_commitment = governance.body.asset_binding_commitment;
        manifest.legs.push(leg);
        authorities.push(PrivateSettlementCommitteeAuthorityV1 {
            route,
            ..roster.clone()
        });
        deltas.push(delta);
    }
    manifest.bundle_id = manifest.computed_bundle_id().unwrap();
    for (leg, delta) in manifest.legs.iter_mut().zip(&mut deltas) {
        delta.bundle_id = manifest.bundle_id;
        leg.delta_digest = delta.digest().unwrap();
    }
    let prepares = deltas
        .iter()
        .zip(&authorities)
        .map(|(delta, authority)| {
            certificate(
                &manifest,
                delta,
                authority,
                &keys,
                PrivateSettlementPhaseV1::Prepare,
                private_settlement_reserved_prepared_bundle_digest_v1(),
            )
        })
        .collect();
    let barrier = private_settlement_prepare_barrier_v1(manifest, &authorities, deltas, prepares)
        .expect("complete Prepare barrier");
    (barrier, keys)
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
