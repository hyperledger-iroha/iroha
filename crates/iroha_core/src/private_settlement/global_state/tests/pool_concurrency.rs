//! Deterministic concurrency of bundles that share only their pools.
//!
//! Every bundle spends its own nullifiers and creates its own output
//! commitments and one-time recipients on the same two governed pools, so a
//! pool is the only resource two bundles have in common. Each bundle anchors
//! its spends at a retained root and names no successor: registration admits
//! every such bundle, and finalization appends each one's outputs to the head
//! current in block order. Every scenario runs the replicated State path,
//! except the window-edge and per-pool-cap cases, whose tables no node
//! restores; they run the same registration planner on the in-memory tables.

use super::{
    state_machine_fixture::{fixture_node, header},
    *,
};
use crate::{
    private_settlement::{
        protocol::private_settlement_prepare_barrier_v1, state::PrivateSettlementPoolStateExtV1,
    },
    state::State,
};
use iroha_data_model::nexus::{
    PRIVATE_SETTLEMENT_ANCHOR_WINDOW_EPOCHS_V1, PRIVATE_SETTLEMENT_MAX_REGISTERED_LEGS_PER_POOL_V1,
    PrivateSettlementAbortReasonV1,
};
use iroha_model_base::topology::{DataSpaceId, LaneId};

/// Bundles in the measurement.
const BUNDLES: u8 = 4;
/// Governed pools, one per participant route, that every measured bundle shares.
const POOLS: u8 = 2;

/// One governed pool shared by every measured bundle.
struct SharedPool {
    route: PrivateSettlementRouteV1,
    pool_id: PrivacyPoolIdV1,
    asset_binding_commitment: Hash,
    audit_policy_digest: Hash,
}

/// The committee keys in native consensus-key order and its route-independent roster.
fn committee(fixture: &SidecarFixtureV1) -> (Vec<KeyPair>, PrivateSettlementCommitteeAuthorityV1) {
    let mut keys = fixture.validator_keys.clone();
    keys.sort_by_cached_key(|key| {
        crate::sumeragi::schedule::consensus_key(&PeerId::from(key.public_key().clone()))
            .expect("committee key")
    });
    let validators: Vec<_> = keys
        .iter()
        .map(|key| PeerId::from(key.public_key().clone()))
        .collect();
    let roster = PrivateSettlementCommitteeAuthorityV1 {
        route: fixture.sidecar.authority.route,
        validator_set_hash: HashOf::new(&validators),
        validators,
        validator_pops: keys
            .iter()
            .map(|key| iroha_crypto::bls_normal_pop_prove(key.private_key()).expect("PoP"))
            .collect(),
    };
    (keys, roster)
}

/// Distinct nonzero material for one role, bundle, leg and slot.
fn material(role: u8, bundle: u8, leg: u8, slot: usize) -> [u8; 32] {
    let mut bytes = [0xA5; 32];
    bytes[..4].copy_from_slice(&[role, bundle, leg, u8::try_from(slot).expect("slot")]);
    bytes
}

/// Bootstrap the shared pools through governance.
fn shared_pools(
    state: &mut PrivateSettlementGlobalStateV1,
    fixture: &SidecarFixtureV1,
) -> Vec<SharedPool> {
    (1..=POOLS)
        .map(|id| {
            let route = PrivateSettlementRouteV1 {
                dataspace_id: DataSpaceId::new(u64::from(id)),
                lane_id: LaneId::new(u32::from(id)),
                lane_incarnation: Hash::new([id]),
            };
            let pool_id = PrivacyPoolIdV1::new([id; 32]);
            let mut policy_body = fixture.sidecar.policy.body.clone();
            policy_body.dataspace_id = route.dataspace_id;
            let policy =
                PrivateSettlementAuditPolicyV1::new(policy_body).expect("participant policy");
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
                .expect("bootstrap shared pool");
            SharedPool {
                route,
                pool_id,
                asset_binding_commitment: governance.body.asset_binding_commitment,
                audit_policy_digest: policy.policy_digest,
            }
        })
        .collect()
}

/// One complete all-Prepare barrier for `bundle`, anchored at the pools' current heads.
///
/// `shape` edits each leg's delta, given its ordinal, before the digests are
/// bound and the certificates signed.
fn barrier(
    state: &PrivateSettlementGlobalStateV1,
    fixture: &SidecarFixtureV1,
    pools: &[SharedPool],
    (keys, roster): &(Vec<KeyPair>, PrivateSettlementCommitteeAuthorityV1),
    bundle: u8,
    shape: impl Fn(u8, &mut PrivateSettlementDeltaV1),
) -> PrivateSettlementPrepareBarrierV1 {
    let mut manifest = fixture.sidecar.manifest.clone();
    manifest.reimbursement_terms_commitment = Hash::new([b'p', b'o', b'o', b'l', bundle]);
    let template_leg = manifest.legs[0];
    manifest.legs.clear();
    let mut authorities = Vec::new();
    let mut deltas = Vec::new();
    for (index, pool) in pools.iter().enumerate() {
        let ordinal = u8::try_from(index).expect("leg ordinal");
        let head = &state.pools[&pool_key(pool)];
        let mut delta = fixture.sidecar.payload.delta.clone();
        delta.leg_ordinal = ordinal;
        delta.route = pool.route;
        delta.pool_id = pool.pool_id;
        delta.asset_binding_commitment = pool.asset_binding_commitment;
        delta.audit_policy_digest = pool.audit_policy_digest;
        for (slot, nullifier) in delta.nullifiers.iter_mut().enumerate() {
            *nullifier = PrivacyNullifierV1::new(material(1, bundle, ordinal, slot));
        }
        for (slot, output) in delta.encrypted_outputs.iter_mut().enumerate() {
            let commitment = PrivacyCommitmentV1::new(material(2, bundle, ordinal, slot));
            output.commitment = commitment;
            output.recipient = PrivacyRecipientIdV1::new(material(3, bundle, ordinal, slot));
            delta.output_commitments[slot] = commitment;
        }
        delta.anchor_epoch = head.epoch();
        delta.anchor_root = head.root();
        shape(ordinal, &mut delta);
        let mut leg = template_leg;
        leg.ordinal = ordinal;
        leg.route = pool.route;
        leg.pool_id = pool.pool_id;
        leg.audit_policy_digest = pool.audit_policy_digest;
        leg.asset_binding_commitment = pool.asset_binding_commitment;
        manifest.legs.push(leg);
        authorities.push(PrivateSettlementCommitteeAuthorityV1 {
            route: pool.route,
            ..roster.clone()
        });
        deltas.push(delta);
    }
    manifest.bundle_id = manifest.computed_bundle_id().expect("bundle id");
    for (leg, delta) in manifest.legs.iter_mut().zip(&mut deltas) {
        delta.bundle_id = manifest.bundle_id;
        leg.delta_digest = delta.digest().expect("delta digest");
    }
    let prepares = deltas
        .iter()
        .zip(&authorities)
        .map(|(delta, authority)| {
            certificate(
                &manifest,
                delta,
                authority,
                keys,
                PrivateSettlementPhaseV1::Prepare,
                private_settlement_reserved_prepared_bundle_digest_v1(),
            )
        })
        .collect();
    private_settlement_prepare_barrier_v1(manifest, &authorities, deltas, prepares)
        .expect("complete Prepare barrier")
}

/// The State key of one shared pool.
fn pool_key(pool: &SharedPool) -> PrivateSettlementPoolKeyV1 {
    PrivateSettlementPoolKeyV1::new(pool.route, pool.pool_id).expect("pool key")
}

/// The Commit-certified receipt of a registered barrier, finalized at `height`.
fn receipt_for(
    barrier: &PrivateSettlementPrepareBarrierV1,
    keys: &[KeyPair],
    height: u64,
) -> PrivateSettlementReceiptV1 {
    let legs = barrier
        .deltas
        .iter()
        .zip(&barrier.prepare_certificates)
        .enumerate()
        .map(|(index, (delta, prepare))| {
            let authority = barrier
                .authority_catalog
                .authority_for_leg(&barrier.manifest, index)
                .expect("leg authority");
            PrivateSettlementLegReceiptV1 {
                delta: delta.clone(),
                prepare: prepare.clone(),
                commit: certificate(
                    &barrier.manifest,
                    delta,
                    &authority,
                    keys,
                    PrivateSettlementPhaseV1::Commit,
                    barrier.prepared_bundle_digest,
                ),
            }
        })
        .collect();
    PrivateSettlementReceiptV1 {
        version: barrier.version,
        manifest: barrier.manifest.clone(),
        authority_catalog: barrier.authority_catalog.clone(),
        legs,
        finalized_height: height,
    }
}

/// One outcome of a replicated private-settlement transaction.
type Outcome = Result<PrivateSettlementGlobalStateOutcomeV1, PrivateSettlementGlobalStateErrorV1>;

/// Register every barrier in one block, in order, and publish the block.
fn register_all(
    state: &State,
    barriers: &[&PrivateSettlementPrepareBarrierV1],
    height: u64,
) -> Vec<Outcome> {
    let mut block = state.block(header(height));
    let mut tx = block.transaction();
    let outcomes = barriers
        .iter()
        .map(|barrier| tx.apply_private_settlement_prepare_locks_v1(barrier, &[]))
        .collect();
    tx.apply();
    block
        .commit_world_overlay_for_testing()
        .expect("publish registrations");
    outcomes
}

/// Finalize every receipt in one block at `height`, in order, and publish the block.
fn finalize_all(
    state: &State,
    receipts: Vec<PrivateSettlementReceiptV1>,
    height: u64,
) -> Vec<Outcome> {
    let mut block = state.block(header(height));
    let mut tx = block.transaction();
    let outcomes = receipts
        .into_iter()
        .map(|receipt| tx.apply_private_settlement_receipt_v1(receipt))
        .collect();
    tx.apply();
    block
        .commit_world_overlay_for_testing()
        .expect("publish finalizations");
    outcomes
}

/// Abort one registered barrier in a block at `height` and publish the block.
fn abort(state: &State, barrier: &PrivateSettlementPrepareBarrierV1, height: u64) -> Outcome {
    let mut block = state.block(header(height));
    let mut tx = block.transaction();
    let outcome = tx.apply_private_settlement_abort_v1(PrivateSettlementAbortReceiptV1 {
        version: barrier.version,
        network_id: barrier.manifest.network_id,
        bundle_id: barrier.manifest.bundle_id,
        manifest_digest: barrier.manifest.manifest_digest().expect("manifest digest"),
        finalized_height: height,
        reason: PrivateSettlementAbortReasonV1::ParticipantRejected,
    });
    tx.apply();
    block
        .commit_world_overlay_for_testing()
        .expect("publish abort");
    outcome
}

/// The private-settlement tables a node holds once its blocks below `height` are published.
fn tables(state: &State, height: u64) -> PrivateSettlementGlobalStateV1 {
    let mut block = state.block(header(height));
    let tx = block.transaction();
    private_settlement_transaction_snapshot(&tx)
}

/// The shared pools, the committee and one disjoint barrier per bundle.
struct Scenario {
    fixture: SidecarFixtureV1,
    committee: (Vec<KeyPair>, PrivateSettlementCommitteeAuthorityV1),
    pools: Vec<SharedPool>,
    bootstrap: PrivateSettlementGlobalStateV1,
    barriers: Vec<PrivateSettlementPrepareBarrierV1>,
    registered_at: u64,
}

impl Scenario {
    fn new() -> Self {
        let fixture = sidecar_fixture();
        let committee = committee(&fixture);
        let mut bootstrap = PrivateSettlementGlobalStateV1::default();
        let pools = shared_pools(&mut bootstrap, &fixture);
        let barriers: Vec<_> = (1..=BUNDLES)
            .map(|bundle| barrier(&bootstrap, &fixture, &pools, &committee, bundle, |_, _| {}))
            .collect();
        let registered_at = barriers[0].manifest.authority_context_height;
        assert!(
            registered_at + 8 < barriers[0].manifest.expiry_height,
            "every scenario runs inside the expiry window"
        );
        Self {
            fixture,
            committee,
            pools,
            bootstrap,
            barriers,
            registered_at,
        }
    }

    /// A fresh node at the bootstrap state.
    fn node(&self) -> State {
        self.node_at(self.bootstrap.clone())
    }

    /// A fresh node restored from `tables`.
    fn node_at(&self, tables: PrivateSettlementGlobalStateV1) -> State {
        fixture_node(tables, &self.barriers[0], &self.committee.0)
    }

    /// One more bundle anchored at the bootstrap heads, shaped by `shape`.
    fn another(
        &self,
        bundle: u8,
        shape: impl Fn(u8, &mut PrivateSettlementDeltaV1),
    ) -> PrivateSettlementPrepareBarrierV1 {
        barrier(
            &self.bootstrap,
            &self.fixture,
            &self.pools,
            &self.committee,
            bundle,
            shape,
        )
    }

    /// Register every bundle on `state`, which must admit all of them.
    fn register_every_bundle(&self, state: &State) {
        let outcomes = register_all(
            state,
            &self.barriers.iter().collect::<Vec<_>>(),
            self.registered_at,
        );
        assert!(
            outcomes
                .iter()
                .all(|outcome| *outcome == Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)),
            "{outcomes:?}"
        );
    }

    /// Finalize the bundles in `order`, one per block from `first_height`.
    fn finalize_in_order(&self, state: &State, order: &[usize], first_height: u64) {
        for (offset, &bundle) in order.iter().enumerate() {
            let height = first_height + u64::try_from(offset).expect("offset");
            assert_eq!(
                finalize_all(
                    state,
                    vec![receipt_for(
                        &self.barriers[bundle],
                        &self.committee.0,
                        height
                    )],
                    height,
                ),
                vec![Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)],
                "bundle {bundle} at height {height}"
            );
        }
    }

    /// The head of one shared pool after the bundles' outputs are appended in `order`.
    fn appended_head(&self, pool: &SharedPool, order: &[usize]) -> (u64, PrivacyRootV1) {
        let key = pool_key(pool);
        let leg = self
            .pools
            .iter()
            .position(|shared| pool_key(shared) == key)
            .expect("shared pool");
        let outputs: Vec<_> = order
            .iter()
            .flat_map(|&bundle| self.barriers[bundle].deltas[leg].output_commitments.clone())
            .collect();
        let (_, root) =
            PrivateSettlementPoolStateExtV1::successor(&self.bootstrap.pools[&key], &outputs)
                .expect("the pool takes every output")
                .epoch_and_root_for_tests_v1();
        (
            self.bootstrap.pools[&key].epoch() + u64::try_from(order.len()).expect("order"),
            root,
        )
    }
}

/// The measured concurrency of bundles that share only their pools.
#[derive(Debug, PartialEq, Eq)]
struct PoolConcurrency {
    /// Bundles whose Prepare registered in one block at the bootstrap heads.
    registered_together: usize,
    /// Registered bundles that finalized, without a new proof, after another
    /// bundle had already moved the heads they anchor at.
    finalized_after_the_head_moved: usize,
}

/// Run the measurement on the replicated State path.
fn measure_pool_concurrency() -> PoolConcurrency {
    let scenario = Scenario::new();
    let state = scenario.node();
    let outcomes = register_all(
        &state,
        &scenario.barriers.iter().collect::<Vec<_>>(),
        scenario.registered_at,
    );
    let registered: Vec<_> = scenario
        .barriers
        .iter()
        .zip(&outcomes)
        .filter(|(_, outcome)| **outcome == Ok(PrivateSettlementGlobalStateOutcomeV1::Applied))
        .map(|(barrier, _)| barrier)
        .collect();
    let mut finalized_after_the_head_moved = 0;
    for (offset, barrier) in registered.iter().enumerate() {
        let height = scenario.registered_at + 1 + u64::try_from(offset).expect("offset");
        let outcome = finalize_all(
            &state,
            vec![receipt_for(barrier, &scenario.committee.0, height)],
            height,
        );
        if offset > 0 && outcome == vec![Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)] {
            finalized_after_the_head_moved += 1;
        }
    }
    PoolConcurrency {
        registered_together: registered.len(),
        finalized_after_the_head_moved,
    }
}

#[test]
fn disjoint_bundles_on_one_pool_register_together_and_each_appends_without_reproving() {
    // No row reserves a pool head and no delta names a successor: every bundle
    // registers at the same anchors, and each finalization appends to the
    // head the previous one left.
    assert_eq!(
        measure_pool_concurrency(),
        PoolConcurrency {
            registered_together: usize::from(BUNDLES),
            finalized_after_the_head_moved: usize::from(BUNDLES) - 1,
        }
    );
}

#[test]
fn block_order_decides_the_appended_heads_and_replicas_agree_byte_for_byte() {
    let scenario = Scenario::new();
    let forward = [0, 1, 2, 3];
    let shuffled = [2, 0, 3, 1];
    let mut finals = Vec::new();
    for order in [forward, shuffled, forward] {
        let state = scenario.node();
        scenario.register_every_bundle(&state);
        scenario.finalize_in_order(&state, &order, scenario.registered_at + 1);
        let end = scenario.registered_at + 1 + u64::try_from(order.len()).expect("order");
        let settled = tables(&state, end);
        settled.validate().expect("the settled tables validate");
        assert!(settled.staged_locks.is_empty());
        for pool in &scenario.pools {
            let key = pool_key(pool);
            let head = &settled.pools[&key];
            assert_eq!(
                (head.epoch(), head.root()),
                scenario.appended_head(pool, &order)
            );
            // Each root records the bundle whose finalization appended it.
            for (offset, &bundle) in order.iter().enumerate() {
                let epoch = head.epoch() - u64::try_from(order.len() - 1 - offset).expect("offset");
                let (root, provenance) = settled
                    .roots
                    .iter()
                    .find(|(root, _)| root.pool == key && root.epoch == epoch)
                    .expect("one root per epoch");
                assert_eq!(root.epoch, epoch);
                match provenance {
                    PrivateSettlementRootProvenanceV1::Settlement(reference) => assert_eq!(
                        reference.bundle_id,
                        scenario.barriers[bundle].manifest.bundle_id
                    ),
                    other => panic!("epoch {epoch} root is not a settlement's: {other:?}"),
                }
            }
        }
        finals.push(norito::encode_canonical(&settled).expect("encode tables"));
    }
    // The same block sequence gives every replica the same bytes; another
    // order is another valid history.
    assert_eq!(finals[0], finals[2]);
    assert_ne!(finals[0], finals[1]);
}

#[test]
fn bundles_appended_within_one_block_follow_transaction_order() {
    let scenario = Scenario::new();
    let state = scenario.node();
    scenario.register_every_bundle(&state);
    let height = scenario.registered_at + 1;
    let order = [3, 1, 0, 2];
    let outcomes = finalize_all(
        &state,
        order
            .iter()
            .map(|&bundle| receipt_for(&scenario.barriers[bundle], &scenario.committee.0, height))
            .collect(),
        height,
    );
    assert!(
        outcomes
            .iter()
            .all(|outcome| *outcome == Ok(PrivateSettlementGlobalStateOutcomeV1::Applied))
    );
    let settled = tables(&state, height + 1);
    settled.validate().expect("the settled tables validate");
    for pool in &scenario.pools {
        let head = &settled.pools[&pool_key(pool)];
        assert_eq!(
            (head.epoch(), head.root()),
            scenario.appended_head(pool, &order)
        );
    }
}

#[test]
fn a_shared_nullifier_still_excludes_the_second_bundle_and_its_retry() {
    let scenario = Scenario::new();
    let first = &scenario.barriers[0];
    let spent = first.deltas[0].nullifiers[0];
    let double_spend = scenario.another(9, |ordinal, delta| {
        if ordinal == 0 {
            delta.nullifiers[0] = spent;
        }
    });
    let state = scenario.node();
    assert_eq!(
        register_all(&state, &[first, &double_spend], scenario.registered_at),
        vec![
            Ok(PrivateSettlementGlobalStateOutcomeV1::Applied),
            Err(PrivateSettlementGlobalStateErrorV1::Conflict),
        ]
    );
    let height = scenario.registered_at + 1;
    assert_eq!(
        finalize_all(
            &state,
            vec![receipt_for(first, &scenario.committee.0, height)],
            height
        ),
        vec![Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)]
    );
    // The anchor is still retained and in the window; the nullifier is spent.
    assert_eq!(
        register_all(&state, &[&double_spend], height + 1),
        vec![Err(PrivateSettlementGlobalStateErrorV1::Conflict)]
    );
    tables(&state, height + 2)
        .validate()
        .expect("one bundle settled");
}

#[test]
fn an_abort_releases_only_its_own_rows_and_the_others_still_append() {
    let scenario = Scenario::new();
    let state = scenario.node();
    scenario.register_every_bundle(&state);
    let mut height = scenario.registered_at + 1;
    assert_eq!(
        abort(&state, &scenario.barriers[1], height),
        Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
    );
    let after_abort = tables(&state, height + 1);
    after_abort.validate().expect("aborted tables validate");
    // One bundle row and eight resource rows per leg remain for each live bundle.
    assert_eq!(
        after_abort.staged_locks.len(),
        (usize::from(BUNDLES) - 1) * (1 + POOLS as usize * 8)
    );
    for pool in &scenario.pools {
        assert_eq!(
            after_abort.pools[&pool_key(pool)],
            scenario.bootstrap.pools[&pool_key(pool)],
            "an abort never moves a head"
        );
    }
    let order = [3, 0, 2];
    height += 1;
    scenario.finalize_in_order(&state, &order, height);
    let settled = tables(&state, height + 3);
    settled.validate().expect("settled tables validate");
    assert!(settled.staged_locks.is_empty());
    for pool in &scenario.pools {
        let head = &settled.pools[&pool_key(pool)];
        assert_eq!(
            (head.epoch(), head.root()),
            scenario.appended_head(pool, &order)
        );
    }
}

#[test]
fn a_restarted_node_restores_live_registrations_and_reaches_the_same_bytes() {
    let scenario = Scenario::new();
    let order = [1, 3, 0, 2];
    let uninterrupted = scenario.node();
    scenario.register_every_bundle(&uninterrupted);
    scenario.finalize_in_order(&uninterrupted, &order, scenario.registered_at + 1);
    let end = scenario.registered_at + 1 + u64::try_from(order.len()).expect("order");
    let expected = tables(&uninterrupted, end);

    // Stop after two finalizations, persist and validate the tables, restart.
    let interrupted = scenario.node();
    scenario.register_every_bundle(&interrupted);
    scenario.finalize_in_order(&interrupted, &order[..2], scenario.registered_at + 1);
    let persisted = tables(&interrupted, scenario.registered_at + 3);
    persisted.validate().expect("mid-flight tables validate");
    let decoded = norito::decode_canonical::<PrivateSettlementGlobalStateV1>(
        &norito::encode_canonical(&persisted).expect("encode tables"),
    )
    .expect("decode tables");
    assert_eq!(decoded, persisted);
    let restarted = scenario.node_at(decoded);
    scenario.finalize_in_order(&restarted, &order[2..], scenario.registered_at + 3);
    assert_eq!(
        norito::encode_canonical(&tables(&restarted, end)).expect("encode tables"),
        norito::encode_canonical(&expected).expect("encode tables")
    );
}

#[test]
fn registration_refuses_an_anchor_that_is_not_retained_or_is_outside_the_window() {
    let scenario = Scenario::new();
    let state = scenario.node();
    scenario.register_every_bundle(&state);
    scenario.finalize_in_order(&state, &[0], scenario.registered_at + 1);

    // A root the pool never had at that epoch.
    let unretained = scenario.another(10, |ordinal, delta| {
        if ordinal == 1 {
            delta.anchor_root = PrivacyRootV1::new([0x5A; 32]);
        }
    });
    // An epoch the pool has not reached.
    let future = scenario.another(11, |ordinal, delta| {
        if ordinal == 0 {
            delta.anchor_epoch = 3;
        }
    });
    // A retained anchor behind the moved head registers without a new proof.
    let behind = scenario.another(12, |_, _| {});
    assert_eq!(
        register_all(
            &state,
            &[&unretained, &future, &behind],
            scenario.registered_at + 2,
        ),
        vec![
            Err(PrivateSettlementGlobalStateErrorV1::Anchor),
            Err(PrivateSettlementGlobalStateErrorV1::Anchor),
            Ok(PrivateSettlementGlobalStateOutcomeV1::Applied),
        ]
    );

    // A pool whose head is more than the window past the anchor refuses it,
    // and the window's edge still admits it. The far heads are the bootstrap
    // frontier relabelled at a later epoch with the anchor kept retained. A
    // node's startup validation refuses such tables, and reaching the head
    // honestly takes a window of finalizations, so the registration planner
    // the State path runs is applied to the in-memory tables instead.
    for (distance, expected) in [
        (
            PRIVATE_SETTLEMENT_ANCHOR_WINDOW_EPOCHS_V1,
            Ok(PrivateSettlementGlobalStateOutcomeV1::Applied),
        ),
        (
            PRIVATE_SETTLEMENT_ANCHOR_WINDOW_EPOCHS_V1 + 1,
            Err(PrivateSettlementGlobalStateErrorV1::Anchor),
        ),
    ] {
        let mut far = scenario.bootstrap.clone();
        let key = pool_key(&scenario.pools[0]);
        let mut head = far.pools[&key].clone();
        head.epoch += distance;
        far.roots.insert(
            PrivateSettlementRootKeyV1 {
                pool: key,
                epoch: head.epoch,
                root: head.root,
            },
            PrivateSettlementRootProvenanceV1::Governance {
                governance_digest: Hash::new(b"relabelled head"),
                admitted_at_height: 1,
            },
        );
        far.pools.insert(key, head);
        assert_eq!(
            far.register_prepare(&scenario.barriers[0], scenario.registered_at),
            expected,
            "head {distance} epochs past the anchor"
        );
    }
}

#[test]
fn registration_refuses_a_pool_at_its_registered_leg_cap() {
    let scenario = Scenario::new();
    let key = pool_key(&scenario.pools[1]);
    // Output rows of the cap's worth of registered legs, owned by another
    // bundle. A node's startup validation refuses rows without their bundle's
    // registration, and registering the cap's worth of bundles honestly
    // dominates the suite's time, so the registration planner the State path
    // runs is applied to the in-memory tables instead.
    let mut full = scenario.bootstrap.clone();
    let owner = Hash::new(b"registered elsewhere");
    for row in
        0..PRIVATE_SETTLEMENT_MAX_REGISTERED_LEGS_PER_POOL_V1 * PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1
    {
        let mut commitment = [0x77; 32];
        commitment[..8].copy_from_slice(&u64::try_from(row).expect("row").to_be_bytes());
        full.staged_locks.insert(
            PrivateSettlementStagedLockKeyV1::Output(PrivateSettlementOutputKeyV1 {
                pool: key,
                commitment: PrivacyCommitmentV1::new(commitment),
            }),
            PrivateSettlementStagedLockRecordV1::Resource {
                bundle_id: owner,
                prepared_bundle_digest: private_settlement_reserved_prepared_bundle_digest_v1(),
                leg_ordinal: 0,
            },
        );
    }
    let mut one_below = full.clone();
    for _ in 0..PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1 {
        let last = *one_below.staged_locks.keys().next_back().expect("rows");
        one_below.staged_locks.remove(&last);
    }
    for (tables, expected) in [
        (
            one_below,
            Ok(PrivateSettlementGlobalStateOutcomeV1::Applied),
        ),
        (full, Err(PrivateSettlementGlobalStateErrorV1::Capacity)),
    ] {
        let mut tables = tables;
        assert_eq!(
            tables.register_prepare(&scenario.barriers[0], scenario.registered_at),
            expected
        );
    }
}

#[test]
fn capacity_counts_every_registered_leg_against_the_cap_and_the_tree() {
    let scenario = Scenario::new();
    let pool = scenario.bootstrap.pools[&pool_key(&scenario.pools[0])].clone();
    let slots = PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1;
    let cap = PRIVATE_SETTLEMENT_MAX_REGISTERED_LEGS_PER_POOL_V1;
    assert!(pool_registration_has_capacity_v1(0, &pool, 1));
    assert!(pool_registration_has_capacity_v1(
        (cap - 1) * slots,
        &pool,
        1
    ));
    assert!(!pool_registration_has_capacity_v1(cap * slots, &pool, 1));
    assert!(!pool_registration_has_capacity_v1(
        (cap - 1) * slots,
        &pool,
        2
    ));
    // The tree takes 2^32 leaves, and every registered leg must still fit.
    let leaves = 1_u64 << crate::privacy_engines::ivm_private_note::PRIVATE_NOTE_TREE_DEPTH_V1;
    let mut nearly_full = pool;
    nearly_full.tree_size = leaves - 2 * u64::try_from(slots).expect("slots");
    assert!(pool_registration_has_capacity_v1(slots, &nearly_full, 1));
    assert!(!pool_registration_has_capacity_v1(
        2 * slots,
        &nearly_full,
        1
    ));
    nearly_full.tree_size = leaves;
    assert!(!pool_registration_has_capacity_v1(0, &nearly_full, 1));
}

#[test]
fn restore_refuses_a_root_chain_with_a_gap_or_out_of_finalization_order() {
    let scenario = Scenario::new();
    let state = scenario.node();
    scenario.register_every_bundle(&state);
    scenario.finalize_in_order(&state, &[0, 1], scenario.registered_at + 1);
    let persisted = tables(&state, scenario.registered_at + 3);
    persisted.validate().expect("mid-flight tables validate");
    let key = pool_key(&scenario.pools[0]);
    let root_at = |epoch: u64| {
        *persisted
            .roots
            .keys()
            .find(|root| root.pool == key && root.epoch == epoch)
            .expect("one root per epoch")
    };
    let (second, third) = (root_at(2), root_at(3));

    // A missing appended root.
    let mut gap = persisted.clone();
    gap.roots.remove(&second);
    assert_eq!(
        gap.validate(),
        Err(PrivateSettlementGlobalStateErrorV1::Conflict)
    );

    // Two appended roots whose finalizations are recorded out of block order.
    let mut reordered = persisted.clone();
    reordered.roots.insert(second, persisted.roots[&third]);
    reordered.roots.insert(third, persisted.roots[&second]);
    assert_eq!(
        reordered.validate(),
        Err(PrivateSettlementGlobalStateErrorV1::Conflict)
    );

    // A head that is not the last appended root.
    let mut stale_head = persisted.clone();
    let mut head = stale_head.pools[&key].clone();
    head.epoch = 2;
    head.root = second.root;
    stale_head.pools.insert(key, head);
    assert!(stale_head.validate().is_err());
}
