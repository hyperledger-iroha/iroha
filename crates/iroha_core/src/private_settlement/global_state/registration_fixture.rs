//! A signed private Prepare shared by native recovery and downstream delivery tests.
//! It registers custody without authorizing a private spend or a terminal abort.

use super::*;
use crate::{
    privacy_engines::atomic_private_settlement::test_fixtures::aps_sidecar_material_fixture_v1,
    private_settlement::{
        PrivateSettlementRestrictedSidecarV1,
        protocol::{
            aggregate_private_settlement_phase_votes_v1, private_settlement_phase_body_v1,
            private_settlement_prepare_barrier_v1,
            private_settlement_reserved_prepared_bundle_digest_v1,
            sign_private_settlement_phase_vote_v1,
        },
    },
    state::{State, World},
};
use iroha_crypto::{HashOf, KeyPair};
use iroha_data_model::nexus::{
    PrivateSettlementAuditPolicyV1, PrivateSettlementCommitteeAuthorityV1,
    PrivateSettlementPhaseCertificateV1, PrivateSettlementPhaseV1,
};
use iroha_model_base::{
    peer::PeerId,
    topology::{DataSpaceId, LaneId},
};

/// Exact all-Prepare registration retained for independent keyed test-chain starts.
///
/// The test frame carries the original replicated rows, bundle identifier and
/// deadline. It contains no signing keys or restricted sidecar. Even seeded
/// fixture generation uses fresh entropy for the audit policy and capsule, so
/// a second process must retain these exact rows to reproduce the genesis result.
#[derive(Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_settlement::PreparedRegistration")]
pub struct PreparedRegistration {
    original: PrivateSettlementGlobalStateV1,
    bundle: Hash,
    expiry: u64,
}

impl PreparedRegistration {
    /// Sign fresh Prepare certificates covering the requested inclusive deadline.
    ///
    /// # Panics
    /// The deadline must admit the fixture's authority context and two governed legs.
    #[must_use]
    pub fn new(expiry: u64) -> Self {
        let material = aps_sidecar_material_fixture_v1();
        let sidecar = PrivateSettlementRestrictedSidecarV1::from_test_parts(material.sidecar);
        let mut original = PrivateSettlementGlobalStateV1::default();
        let (barrier, _) = prepare_barrier(
            &mut original,
            &sidecar,
            &material.validator_keys,
            &material.pool_governance,
            2..=3,
            expiry,
        );
        assert_eq!(
            original
                .register_prepare(&barrier, barrier.manifest.authority_context_height)
                .unwrap(),
            PrivateSettlementGlobalStateOutcomeV1::Applied
        );
        assert_eq!(original.pools.len(), 2);
        assert_eq!(original.roots.len(), 2);
        assert!(original.staged_locks.len() > 1);
        Self {
            original,
            bundle: barrier.manifest.bundle_id,
            expiry,
        }
    }

    /// Inclusive deadline of the original all-Prepare registration.
    #[must_use]
    pub const fn expiry_height(&self) -> u64 {
        self.expiry
    }

    /// Build an independent World with exactly the same signed registration.
    #[must_use]
    pub fn world(&self) -> World {
        world_from_private_settlement_state(self.original.clone())
    }

    /// Check committed custody, exact pool heads and the absence of private effects.
    ///
    /// # Panics
    /// A registration, release or retained private row differs from the original cut.
    pub fn assert_custody(&self, state: &State) {
        let view = state.view();
        let world = view.world();
        let original = &self.original;
        assert!(
            world
                .private_settlement_governance
                .iter()
                .eq(original.governance.iter())
        );
        assert!(
            world
                .private_settlement_pools
                .iter()
                .eq(original.pools.iter())
        );
        assert!(
            world
                .private_settlement_roots
                .iter()
                .eq(original.roots.iter())
        );
        assert_eq!(world.private_settlement_receipts.len(), 0);
        assert_eq!(world.private_settlement_aborts.len(), 0);
        assert_eq!(world.private_settlement_nullifiers.len(), 0);
        assert_eq!(world.private_settlement_outputs.len(), 0);
        assert_eq!(world.private_settlement_recipient_index.len(), 0);
        if u64::try_from(state.committed_height()).unwrap() <= self.expiry {
            assert!(
                world
                    .private_settlement_staged_locks
                    .iter()
                    .eq(original.staged_locks.iter())
            );
            assert_eq!(world.private_settlement_lock_counts.len(), 1);
            assert_eq!(
                world.private_settlement_lock_counts.get(&self.bundle),
                Some(&original.staged_locks.len())
            );
            assert_eq!(world.private_settlement_lock_expiries.len(), 1);
            assert_eq!(
                world
                    .private_settlement_lock_expiries
                    .get(&(self.expiry, self.bundle)),
                Some(&())
            );
        } else {
            assert_eq!(world.private_settlement_staged_locks.len(), 0);
            assert_eq!(world.private_settlement_lock_counts.len(), 0);
            assert_eq!(world.private_settlement_lock_expiries.len(), 0);
        }
    }
}

pub(super) fn certificate(
    manifest: &iroha_data_model::nexus::AtomicPrivateSettlementV1,
    delta: &PrivateSettlementDeltaV1,
    authority: &PrivateSettlementCommitteeAuthorityV1,
    keys: &[KeyPair],
    phase: PrivateSettlementPhaseV1,
    prepared_bundle_digest: Hash,
) -> PrivateSettlementPhaseCertificateV1 {
    let body =
        private_settlement_phase_body_v1(manifest, delta, authority, phase, prepared_bundle_digest)
            .expect("phase body");
    let votes = keys[..3]
        .iter()
        .map(|key| sign_private_settlement_phase_vote_v1(body, key).expect("phase vote"))
        .collect::<Vec<_>>();
    aggregate_private_settlement_phase_votes_v1(body, delta.leg_ordinal, authority, &votes)
        .expect("phase certificate")
}

pub(super) fn prepare_barrier(
    state: &mut PrivateSettlementGlobalStateV1,
    sidecar: &PrivateSettlementRestrictedSidecarV1,
    validator_keys: &[KeyPair],
    pool_governance: &PrivateSettlementPoolGovernanceV1,
    pool_ids: std::ops::RangeInclusive<u8>,
    expiry_height: u64,
) -> (PrivateSettlementPrepareBarrierV1, Vec<KeyPair>) {
    let mut keys = validator_keys.to_vec();
    keys.sort_by_cached_key(|key| {
        crate::sumeragi::schedule::consensus_key(&PeerId::from(key.public_key().clone()))
            .expect("committee key")
    });
    let validators: Vec<_> = keys
        .iter()
        .map(|k| PeerId::from(k.public_key().clone()))
        .collect();
    let roster = PrivateSettlementCommitteeAuthorityV1 {
        route: sidecar.authority.route,
        validator_set_hash: HashOf::new(&validators),
        validators,
        validator_pops: keys
            .iter()
            .map(|k| iroha_crypto::bls_normal_pop_prove(k.private_key()).unwrap())
            .collect(),
    };

    let mut manifest = sidecar.manifest.clone();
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
        let mut policy_body = sidecar.policy.body.clone();
        policy_body.dataspace_id = route.dataspace_id;
        let policy = PrivateSettlementAuditPolicyV1::new(policy_body).expect("participant policy");
        let governance = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
            route,
            pool_id,
            pool_governance.body.asset_definition_id.clone(),
            [id; 32],
            &policy,
            pool_governance.body.lifecycle,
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
        let mut delta = sidecar.payload.delta.clone();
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
        delta.anchor_epoch = pool.epoch();
        delta.anchor_root = pool.root();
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

/// Build a World from the original private-settlement rows.
pub fn world_from_private_settlement_state(
    state: PrivateSettlementGlobalStateV1,
) -> crate::state::World {
    world_with_private_settlement_state(crate::state::World::default(), state)
}

/// Install the private-settlement tables of `state` into an existing World.
pub fn world_with_private_settlement_state(
    mut world: crate::state::World,
    state: PrivateSettlementGlobalStateV1,
) -> crate::state::World {
    let PrivateSettlementGlobalStateV1 {
        governance,
        pools,
        roots,
        nullifiers,
        outputs,
        recipient_index,
        staged_locks,
        receipts,
        aborts,
    } = state;
    world.private_settlement_governance = mv::storage::Storage::from_iter(governance);
    world.private_settlement_pools = mv::storage::Storage::from_iter(pools);
    world.private_settlement_roots = mv::storage::Storage::from_iter(roots);
    world.private_settlement_nullifiers = mv::storage::Storage::from_iter(nullifiers);
    world.private_settlement_outputs = mv::storage::Storage::from_iter(outputs);
    world.private_settlement_recipient_index = mv::storage::Storage::from_iter(recipient_index);
    world.private_settlement_staged_locks = mv::storage::Storage::from_iter(staged_locks);
    (
        world.private_settlement_lock_counts,
        world.private_settlement_lock_expiries,
    ) = crate::state::private_settlement_lock_index_storage(&world.private_settlement_staged_locks);
    world.private_settlement_receipts = mv::storage::Storage::from_iter(receipts);
    world.private_settlement_aborts = mv::storage::Storage::from_iter(aborts);
    world
}

#[cfg(test)]
#[test]
fn prepared_registration_frame_retains_the_original_pre_genesis_rows() {
    let registration = PreparedRegistration::new(11);
    let frame = norito::to_bytes(&registration).unwrap();
    let restored: PreparedRegistration = norito::decode_canonical(&frame).unwrap();
    assert_eq!(restored.expiry_height(), 11);
    assert_eq!(restored.bundle, registration.bundle);
    assert!(restored.original == registration.original);
    restored.original.validate().unwrap();
    assert!(norito::to_bytes(&restored).unwrap() == frame);
    assert!(norito::decode_canonical::<PreparedRegistration>(&frame[..frame.len() - 1]).is_err());
}
