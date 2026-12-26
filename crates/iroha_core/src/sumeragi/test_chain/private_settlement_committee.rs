//! A live private-settlement committee and governed pools for downstream route tests.
//!
//! Installs into a [`TestChainConfig`], before its signed genesis, one fixed lane whose
//! committee is the exact ordered roster of a private-settlement committee authority, each
//! member with a live Committee-role consensus key, and governed pools planned by the
//! canonical bootstrap planner; or, for a fixture that builds its `State` directly, the
//! committee lane alone into a [`World`]. Nothing here grants proof authority: material bound to these
//! pools still meets the native proof verifier, and the module exists only with the
//! `iroha-core-tests` feature, like the rest of the certified test chain.

use super::TestChainConfig;
use crate::{
    private_settlement::{
        global_state::plan_private_settlement_pool_bootstrap_v1,
        state::PrivateSettlementPoolStateExtV1 as _,
    },
    state::World,
};
use iroha_data_model::{
    consensus::{ConsensusKeyId, ConsensusKeyRecord, ConsensusKeyRole, ConsensusKeyStatus},
    nexus::{
        PrivateSettlementCommitteeAuthorityV1, PrivateSettlementPoolGovernanceProjectionV1,
        PrivateSettlementPoolGovernanceV1, PrivateSettlementPoolKeyV1,
    },
    parameter::{Parameter, system::SumeragiParameters},
    privacy::{PrivacyCommitmentV1, PrivacyRootV1},
    sumeragi_lanes::{
        SumeragiFixedLane, SumeragiLaneFrontier, SumeragiLaneMember, SumeragiLanePolicy,
        SumeragiLaneRecord,
    },
};

/// One governed pool installed by [`install_private_settlement_committee_and_pools_v1`].
#[derive(Clone, Debug)]
pub struct InstalledPrivateSettlementPoolV1 {
    /// The pool's committed key.
    pub key: PrivateSettlementPoolKeyV1,
    /// The committed public governance projection of the restricted record.
    pub governance: PrivateSettlementPoolGovernanceProjectionV1,
    /// The committed head epoch, a retained root a leg spending from this pool may anchor at.
    pub anchor_epoch: u64,
    /// The committed head root, a retained root a leg spending from this pool may anchor at.
    pub anchor_root: PrivacyRootV1,
    /// The epoch finalizing one leg with the given outputs appends at this head.
    pub appended_epoch: u64,
    /// The root finalizing one leg with the given outputs appends at this head.
    pub appended_root: PrivacyRootV1,
}

/// Install `authority`'s route as a fixed lane with live committee keys, and each pool.
///
/// `authority` must name a non-universal route, with its validators in ascending peer order,
/// the order a canonical fixed-lane policy requires; its ordered validators and proofs of
/// possession become the lane committee exactly, so the native committee-authority check
/// accepts that authority and refuses any reordered or substituted roster. Its validators must
/// not be the chain's own validators ([`super::fixture_keys`] or `config.validator_keys`):
/// signed genesis registers their consensus keys under its own identifiers and refuses a key
/// already registered here. Each pool is `(restricted governance, origin commitments, output
/// commitments)`: the restricted record's public projection is planned by the canonical
/// bootstrap planner at the record's activation height, the first height at which the native
/// bootstrap could admit it, and its rows are written into `config.world`, and the returned
/// successor is the one committed state derives for those outputs. Call once per configuration, before
/// [`super::CertifiedTestChain::start`], on a configuration without a lane policy of its own.
///
/// # Panics
/// If the authority (its roster order included), a restricted record, a plan or a successor
/// is invalid.
pub fn install_private_settlement_committee_and_pools_v1(
    config: &mut TestChainConfig,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    pools: &[(
        &PrivateSettlementPoolGovernanceV1,
        &[PrivacyCommitmentV1],
        &[PrivacyCommitmentV1],
    )],
) -> Vec<InstalledPrivateSettlementPoolV1> {
    let route = authority.route;
    let members = install_private_settlement_committee_lane_v1(&mut config.world, authority);
    // The genesis lane step closes assignments absent from policy, so the signed
    // policy names this exact fixed committee.
    let mut policy = SumeragiLanePolicy::for_chain(
        SumeragiParameters::default(),
        iroha_sumeragi::availability::recommended_data_availability_layout(),
    );
    policy.fixed.push(SumeragiFixedLane {
        lane: route.lane_id,
        dataspace: route.dataspace_id,
        committee: members,
    });
    policy.validate().expect("canonical fixed-lane policy");
    config
        .genesis_parameters
        .push(Parameter::Custom(policy.into_custom_parameter()));
    pools
        .iter()
        .map(|(restricted, origin, outputs)| {
            install_private_settlement_pool_v1(&mut config.world, restricted, origin, outputs)
        })
        .collect()
}

/// Write `authority`'s route into `world` as a committed lane record whose committee is the
/// authority's exact ordered roster, each member with a live Committee-role consensus key, and
/// return the lane members.
///
/// This is the World part of [`install_private_settlement_committee_and_pools_v1`], for a
/// fixture that builds its `State` directly instead of through a signed genesis: the native
/// committee-authority check reads exactly these rows.
///
/// # Panics
/// If the authority is invalid.
pub fn install_private_settlement_committee_lane_v1(
    world: &mut World,
    authority: &PrivateSettlementCommitteeAuthorityV1,
) -> Vec<SumeragiLaneMember> {
    authority.validate().expect("valid committee authority");
    let route = authority.route;
    let members = authority
        .validators
        .iter()
        .zip(&authority.validator_pops)
        .enumerate()
        .map(|(index, (validator, pop))| {
            let id = ConsensusKeyId::new(
                ConsensusKeyRole::Committee,
                format!("private-settlement-committee-member-{index}"),
            );
            world
                .consensus_keys_by_pk
                .insert(validator.public_key().to_string(), vec![id.clone()]);
            world.consensus_keys.insert(
                id.clone(),
                ConsensusKeyRecord {
                    id,
                    public_key: validator.public_key().clone(),
                    pop: Some(pop.clone()),
                    activation_height: 1,
                    expiry_height: None,
                    replaces: None,
                    status: ConsensusKeyStatus::Pending,
                },
            );
            SumeragiLaneMember {
                peer: validator.clone(),
                pop: pop.clone(),
            }
        })
        .collect::<Vec<_>>();
    let mut lanes = world.sumeragi_lanes.view().get().clone();
    lanes.upsert(SumeragiLaneRecord {
        da_layout: iroha_sumeragi::availability::recommended_data_availability_layout(),
        lane: route.lane_id,
        dataspace: route.dataspace_id,
        incarnation: *route.lane_incarnation.as_ref(),
        params: SumeragiParameters::default(),
        committee: members.clone(),
        created_at: 0,
        active_from: 1,
        closing: None,
        anchor_freshness: 16,
        merged: SumeragiLaneFrontier::default(),
        merged_at: 1,
        rescued: 0,
    });
    world.sumeragi_lanes = mv::cell::Cell::new(lanes);
    members
}

/// Plan one governed pool from its restricted record at its activation height and write its
/// rows.
fn install_private_settlement_pool_v1(
    world: &mut World,
    restricted: &PrivateSettlementPoolGovernanceV1,
    origin: &[PrivacyCommitmentV1],
    outputs: &[PrivacyCommitmentV1],
) -> InstalledPrivateSettlementPoolV1 {
    restricted.validate().expect("valid restricted governance");
    let body = &restricted.body;
    let governance = PrivateSettlementPoolGovernanceProjectionV1 {
        version: body.version,
        route: body.route,
        pool_id: body.pool_id,
        asset_binding_commitment: body.asset_binding_commitment,
        audit_policy_digest: body.audit_policy_digest,
        audit_key_epoch: body.audit_key_epoch,
        lifecycle: body.lifecycle,
        governance_digest: restricted.governance_digest,
        prior_revisions: Vec::new(),
    };
    let plan = plan_private_settlement_pool_bootstrap_v1(
        &world.private_settlement_governance.view(),
        &world.private_settlement_pools.view(),
        &world.private_settlement_roots.view(),
        governance,
        origin,
        body.lifecycle.activation_height,
    )
    .expect("canonical pool bootstrap plan")
    .expect("a new pool");
    plan.pool.validate().expect("valid planned pool");
    let (appended_epoch, appended_root) = plan
        .pool
        .successor(outputs)
        .expect("committed successor frontier")
        .epoch_and_root_for_tests_v1();
    let installed = InstalledPrivateSettlementPoolV1 {
        key: plan.key,
        governance: plan.governance.clone(),
        anchor_epoch: plan.pool.epoch(),
        anchor_root: plan.pool.root(),
        appended_epoch,
        appended_root,
    };
    world
        .private_settlement_governance
        .insert(plan.key, plan.governance);
    world.private_settlement_pools.insert(plan.key, plan.pool);
    world
        .private_settlement_roots
        .insert(plan.root_key, plan.root_provenance);
    installed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        private_settlement::{
            protocol::validate_private_settlement_committee_authority_v1,
            sidecar_store::tests::sidecar_fixture,
        },
        state::World,
        sumeragi::test_chain::CertifiedTestChain,
    };
    use iroha_model_base::peer::PeerId;

    #[test]
    fn installed_committee_is_live_and_pools_are_governed_heads() {
        let fixture = sidecar_fixture();
        // A fixed lane's committee is in ascending peer order: the fixture's committee
        // keys, on the fixture leg's route, in that order.
        let mut keys = fixture.validator_keys.clone();
        keys.sort_by_key(|key| PeerId::from(key.public_key().clone()));
        let validators = keys
            .iter()
            .map(|key| PeerId::from(key.public_key().clone()))
            .collect::<Vec<_>>();
        let authority = PrivateSettlementCommitteeAuthorityV1 {
            route: fixture.sidecar.authority.route,
            validator_set_hash: iroha_crypto::HashOf::new(&validators),
            validators,
            validator_pops: keys
                .iter()
                .map(|key| {
                    iroha_crypto::bls_normal_pop_prove(key.private_key()).expect("committee PoP")
                })
                .collect(),
        };
        let origin = fixture
            .plaintext
            .inputs
            .iter()
            .map(|input| input.commitment)
            .collect::<Vec<_>>();
        let outputs = fixture.sidecar.payload.statement.output_commitments.clone();
        let mut config = TestChainConfig::new(World::new(), 1_000);
        let installed = install_private_settlement_committee_and_pools_v1(
            &mut config,
            &authority,
            &[(&fixture.pool_governance, &origin, &outputs)],
        );
        let [installed] = installed.as_slice() else {
            panic!("one installed pool");
        };
        let chain = CertifiedTestChain::start(config).expect("signed genesis with the committee");
        let view = chain.state().view();
        validate_private_settlement_committee_authority_v1(&view, 1, &authority)
            .expect("the exact roster is the live committee");
        let mut reordered = authority.clone();
        reordered.validators.swap(0, 1);
        reordered.validator_pops.swap(0, 1);
        reordered.validator_set_hash = iroha_crypto::HashOf::new(&reordered.validators);
        assert!(
            validate_private_settlement_committee_authority_v1(&view, 1, &reordered).is_err(),
            "a reordered roster is not the committee"
        );
        assert_eq!(installed.key.route, authority.route);
        assert_eq!(
            installed.governance.governance_digest,
            fixture.pool_governance.governance_digest
        );
        assert_eq!(
            view.world()
                .private_settlement_governance
                .get(&installed.key),
            Some(&installed.governance)
        );
        let pool = view
            .world()
            .private_settlement_pools
            .get(&installed.key)
            .expect("committed pool")
            .clone();
        assert_eq!(
            (pool.epoch(), pool.root()),
            (installed.anchor_epoch, installed.anchor_root)
        );
        assert_eq!(
            pool.successor(&outputs)
                .expect("committed successor")
                .epoch_and_root_for_tests_v1(),
            (installed.appended_epoch, installed.appended_root)
        );
        assert_ne!(installed.appended_root, installed.anchor_root);
    }

    #[test]
    fn committee_lane_installed_into_a_world_is_live_in_a_direct_state() {
        use crate::{kura::Kura, query::store::LiveQueryStore, state::State};

        let fixture = sidecar_fixture();
        let authority = fixture.sidecar.authority.clone();
        let state_of = |world: World| {
            State::new_with_chain_and_network_id_for_testing(
                world,
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
                iroha_model_base::chain::ChainId::from("private-settlement-committee-lane"),
                fixture.sidecar.manifest.network_id,
            )
        };

        let bare = state_of(World::default());
        assert!(
            validate_private_settlement_committee_authority_v1(&bare.view(), 1, &authority)
                .is_err(),
            "no committee without the lane"
        );

        let mut world = World::default();
        let members = install_private_settlement_committee_lane_v1(&mut world, &authority);
        assert_eq!(
            members
                .iter()
                .map(|member| member.peer.clone())
                .collect::<Vec<_>>(),
            authority.validators
        );
        let state = state_of(world);
        let view = state.view();
        validate_private_settlement_committee_authority_v1(&view, 1, &authority)
            .expect("the exact roster is the live committee");
        let mut reordered = authority.clone();
        reordered.validators.swap(0, 1);
        reordered.validator_pops.swap(0, 1);
        reordered.validator_set_hash = iroha_crypto::HashOf::new(&reordered.validators);
        assert!(
            validate_private_settlement_committee_authority_v1(&view, 1, &reordered).is_err(),
            "a reordered roster is not the committee"
        );
    }
}
