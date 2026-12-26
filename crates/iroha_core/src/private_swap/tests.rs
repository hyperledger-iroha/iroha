//! Planner, certificate and recovery tests over small in-memory ledgers.
//!
//! Every certificate here is a genuine BLS aggregate of a fixture committee.
//! The swap-statement digest comes from the PROBE proof system
//! ([`super::protocol::probe`]), which is not the APX1 relation: none of
//! these tests is a genuine-proof test.

use std::collections::{BTreeMap, BTreeSet};

use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    isi::private_swap::{RegisterPrivateSwapPoolV1, UpdatePrivateSwapPoolV1},
    nexus::{
        ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1, LedgerPositionV1, LedgerSwapStatementV1,
        PRICED_PRIVATE_SETTLEMENT_VERSION_V1, PRICED_SETTLEMENT_RESOURCE_LOCKS_V1,
        PRIVATE_SWAP_DEPTH_V1, PRIVATE_SWAP_MAX_VISITS_V1, PRIVATE_SWAP_PROFILE_APX1,
        PRIVATE_SWAP_PROTOCOL_V1, PricedBundleIdV1, PricedBundleStateV1, PricedCommitRecordV1,
        PricedPhaseBodyV1, PricedPhaseCertificateV1, PricedPhaseVoteV1, PricedPrepareBarrierV1,
        PricedPrivateSettlementV1, PricedSettlementIntentV1, PrivateSettlementAbortReasonV1,
        PrivateSettlementAbortReceiptV1, PrivateSettlementAuditPolicyV1,
        PrivateSettlementBundleLegMaterialV1, PrivateSettlementCommitteeAuthorityV1,
        PrivateSettlementNullifierKeyV1, PrivateSettlementOutputKeyV1, PrivateSettlementPhaseV1,
        PrivateSettlementPoolGovernanceLifecycleV1, PrivateSettlementPoolGovernanceProjectionV1,
        PrivateSettlementPoolGovernanceV1, PrivateSettlementPoolKeyV1,
        PrivateSettlementPoolStateV1, PrivateSettlementReceiptV1, PrivateSettlementRouteV1,
        PrivateSwapEventV1, PrivateSwapTermV1, SwapAssetBindingV1, SwapBookRootV1, SwapDirectionV1,
        SwapHeadLockV1, SwapOrderCommitmentV1, SwapPoolConfigV1, SwapPoolHeadV1, SwapPoolIdV1,
        SwapPoolRecordV1, SwapRuleV1, SwapSlotV1, SwapStatementDigestV1, SwapTransitionCauseV1,
        SwapTransitionKeyV1, SwapTransitionRecordV1,
        priced_authority_catalog_from_leg_authorities_v1, priced_authority_for_leg_v1,
        priced_phase_body_v1, private_swap_order_commitment_v1, private_swap_pool_id_v1,
        private_swap_proof_digest_v1,
    },
    privacy::{
        PrivacyCommitmentV1, PrivacyNullifierV1, PrivacyPoolIdV1, PrivacyRecipientIdV1,
        PrivateSettlementValidityLimitsV1,
    },
};
use iroha_model_base::peer::PeerId;
use mv::storage::{Storage, StorageReadOnly as _};

use super::{
    planner::{
        PricedAdmissionV1, PricedCommitRecordPlanV1, PricedExecutionContextV1,
        PricedRegistrationPlanV1, PricedReleasePlanV1, PrivateSwapLedgerErrorV1,
        PrivateSwapLedgerReadV1, PrivateSwapPoolRegistrationPlanV1, PrivateSwapPoolUpdatePlanV1,
        plan_priced_commit_record_v1, plan_priced_prepare_registration_v1,
        plan_priced_prepare_registration_with_proof_system_v1, plan_priced_release_v1,
        plan_private_swap_pool_registration_v1, plan_private_swap_pool_update_v1,
        priced_completion_on_note_pool_at_v1, priced_staged_lock_records_v1,
    },
    protocol::{
        Apx1PrivateSwapProofSystemV1, PricedProtocolErrorV1, PrivateSwapProofErrorV1,
        PrivateSwapProofSystemV1, aggregate_priced_phase_votes_v1,
        check_private_swap_statement_digest_v1,
        probe::{PROBE_PROOF_V1, PrivateSwapProofProbeForTestV1, probe_statement_digest_v1},
        sign_priced_phase_vote_v1, verify_priced_commit_certificate_v1,
        verify_priced_phase_certificate_v1, verify_priced_phase_vote_v1,
        verify_priced_prepare_barrier_v1, verify_private_swap_proof_v1,
    },
    recovery::{
        PrivateSwapRecoveryErrorV1, ResolvedFinalizationV1, private_swap_tables_are_empty_v1,
        resolve_finalization_reference_v1, validate_private_settlement_and_swap_persisted_state_v1,
        validate_private_swap_network_binding_v1,
    },
};
use crate::private_settlement::{
    global_state::{
        PrivateSettlementFinalizationReferenceV1, PrivateSettlementGlobalStateErrorV1,
        PrivateSettlementGlobalStateOutcomeV1, PrivateSettlementGlobalStateV1,
        PrivateSettlementPoolKeyExtV1 as _, PrivateSettlementRootKeyV1,
        PrivateSettlementRootProvenanceV1, PrivateSettlementStagedLockKeyV1,
        PrivateSettlementStagedLockRecordV1, prepare_barrier_from_receipt_v1,
        tests::{fixture as ordinary_fixture, recertify_receipt_with_validator_keys},
        validate_private_settlement_persisted_state_v1,
    },
    state::PrivateSettlementPoolStateExtV1 as _,
};

/// Everything the planners read and write, as plain maps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TestLedgerV1 {
    /// The ordinary private-settlement maps both families share.
    pub(crate) notes: PrivateSettlementGlobalStateV1,
    pub(crate) swap_pools: BTreeMap<SwapPoolIdV1, SwapPoolRecordV1>,
    pub(crate) bundles: BTreeMap<PricedBundleIdV1, PricedBundleStateV1>,
    pub(crate) head_locks: BTreeMap<SwapPoolIdV1, SwapHeadLockV1>,
    pub(crate) transitions: BTreeMap<SwapTransitionKeyV1, SwapTransitionRecordV1>,
    /// Routes the test treats as committed native routes.
    pub(crate) native_routes: BTreeSet<PrivateSettlementRouteV1>,
    /// Committees the test treats as committed route authorities.
    pub(crate) authorities: BTreeSet<PrivateSettlementCommitteeAuthorityV1>,
    pub(crate) events: Vec<PrivateSwapEventV1>,
}

impl PrivateSwapLedgerReadV1 for TestLedgerV1 {
    fn note_governance(
        &self,
        key: &PrivateSettlementPoolKeyV1,
    ) -> Option<&PrivateSettlementPoolGovernanceProjectionV1> {
        self.notes.governance.get(key)
    }

    fn note_pool(&self, key: &PrivateSettlementPoolKeyV1) -> Option<&PrivateSettlementPoolStateV1> {
        self.notes.pools.get(key)
    }

    fn note_root_exists(&self, key: &PrivateSettlementRootKeyV1) -> bool {
        self.notes.roots.contains_key(key)
    }

    fn note_pool_output_rows(&self, key: &PrivateSettlementPoolKeyV1, limit: usize) -> usize {
        self.notes
            .staged_locks
            .range(crate::private_settlement::global_state::pool_output_lock_range_v1(*key))
            .take(limit)
            .count()
    }

    fn nullifier_exists(&self, key: &PrivateSettlementNullifierKeyV1) -> bool {
        self.notes.nullifiers.contains_key(key)
    }

    fn output_exists(&self, key: &PrivateSettlementOutputKeyV1) -> bool {
        self.notes.outputs.contains_key(key)
    }

    fn recipient_exists(&self, recipient: &PrivacyRecipientIdV1) -> bool {
        self.notes.recipient_index.contains_key(recipient)
    }

    fn staged_lock(
        &self,
        key: &PrivateSettlementStagedLockKeyV1,
    ) -> Option<&PrivateSettlementStagedLockRecordV1> {
        self.notes.staged_locks.get(key)
    }

    fn lock_count(&self, owner: &Hash) -> Option<usize> {
        let count = self
            .notes
            .staged_locks
            .values()
            .filter(|record| match record {
                PrivateSettlementStagedLockRecordV1::Bundle { barrier, .. } => {
                    barrier.manifest.bundle_id == *owner
                }
                PrivateSettlementStagedLockRecordV1::Resource { bundle_id, .. } => {
                    bundle_id == owner
                }
            })
            .count();
        (count != 0).then_some(count)
    }

    fn ordinary_terminal_exists(&self, bundle_id: &Hash) -> bool {
        self.notes.receipts.contains_key(bundle_id) || self.notes.aborts.contains_key(bundle_id)
    }

    fn swap_pool(&self, pool_id: &SwapPoolIdV1) -> Option<&SwapPoolRecordV1> {
        self.swap_pools.get(pool_id)
    }

    fn priced_bundle(&self, bundle_id: &PricedBundleIdV1) -> Option<&PricedBundleStateV1> {
        self.bundles.get(bundle_id)
    }

    fn swap_head_lock(&self, pool_id: &SwapPoolIdV1) -> Option<&SwapHeadLockV1> {
        self.head_locks.get(pool_id)
    }

    fn swap_transition_exists(&self, key: &SwapTransitionKeyV1) -> bool {
        self.transitions.contains_key(key)
    }

    fn route_is_native(&self, route: PrivateSettlementRouteV1, _height: u64) -> bool {
        self.native_routes.contains(&route)
    }

    fn committee_is_authoritative(
        &self,
        authority: &PrivateSettlementCommitteeAuthorityV1,
        _authority_context_height: u64,
    ) -> bool {
        self.authorities.contains(authority)
    }
}

impl TestLedgerV1 {
    pub(crate) fn apply_pool_registration(&mut self, plan: PrivateSwapPoolRegistrationPlanV1) {
        self.swap_pools.insert(plan.pool_id, plan.record);
        self.events.push(plan.event);
    }

    pub(crate) fn apply_pool_update(&mut self, plan: PrivateSwapPoolUpdatePlanV1) {
        self.swap_pools.insert(plan.pool_id, plan.record);
        self.transitions
            .insert(plan.transition_key, plan.transition);
        self.events.push(plan.event);
    }

    pub(crate) fn apply_registration(&mut self, plan: PricedRegistrationPlanV1) {
        self.notes.staged_locks.extend(plan.resource_locks);
        self.head_locks.insert(plan.pool_id, plan.head_lock);
        self.bundles.insert(
            plan.bundle_id,
            PricedBundleStateV1::Registered(plan.registration),
        );
        self.events.push(plan.event);
    }

    pub(crate) fn apply_commit(&mut self, plan: PricedCommitRecordPlanV1) {
        match plan {
            PricedCommitRecordPlanV1::Recorded(plan) => {
                let plan = *plan;
                self.bundles.insert(
                    plan.bundle_id,
                    PricedBundleStateV1::Registered(plan.registration),
                );
                self.events.push(plan.event);
            }
            PricedCommitRecordPlanV1::Completed(plan) => {
                let plan = *plan;
                for leg in plan.legs {
                    self.notes.pools.insert(leg.key, leg.next_pool);
                    self.notes.roots.insert(
                        leg.root_key,
                        PrivateSettlementRootProvenanceV1::Settlement(leg.reference),
                    );
                    for key in leg.nullifiers {
                        self.notes.nullifiers.insert(key, leg.reference);
                    }
                    for (key, record) in leg.outputs {
                        self.notes.outputs.insert(key, record);
                    }
                    for recipient in leg.recipients {
                        self.notes.recipient_index.insert(recipient, leg.reference);
                    }
                }
                for key in plan.released_locks {
                    self.notes.staged_locks.remove(&key);
                }
                self.head_locks.remove(&plan.pool_id);
                self.swap_pools.insert(plan.pool_id, plan.pool);
                self.transitions
                    .insert(plan.transition_key, plan.transition);
                self.bundles
                    .insert(plan.bundle_id, PricedBundleStateV1::Completed(plan.receipt));
                self.events.extend(plan.events);
            }
        }
    }

    pub(crate) fn apply_release(&mut self, plan: PricedReleasePlanV1) {
        for key in plan.released_locks {
            self.notes.staged_locks.remove(&key);
        }
        self.head_locks.remove(&plan.pool_id);
        self.bundles
            .insert(plan.bundle_id, PricedBundleStateV1::Released(plan.release));
        self.events.push(plan.event);
    }

    /// Plan and apply a priced registration through the PROBE proof system.
    ///
    /// Returns whether a new registration was written (`false` for a retry).
    pub(crate) fn register(
        &mut self,
        fixture: &PricedCoreFixtureV1,
        at: (u64, u32),
        barrier: &PricedPrepareBarrierV1,
    ) -> Result<bool, PrivateSwapLedgerErrorV1> {
        let probe = PrivateSwapProofProbeForTestV1::default();
        let plan = plan_priced_prepare_registration_with_proof_system_v1(
            &*self,
            &fixture.context(at),
            &fixture.admission(),
            &probe,
            &fixture.sponsor,
            barrier,
        )?;
        Ok(plan.map(|plan| self.apply_registration(plan)).is_some())
    }

    /// Plan and apply one Commit record. Returns whether the bundle completed.
    pub(crate) fn record(
        &mut self,
        fixture: &PricedCoreFixtureV1,
        at: (u64, u32),
        certificate: &PricedPhaseCertificateV1,
    ) -> Result<bool, PrivateSwapLedgerErrorV1> {
        let plan = plan_priced_commit_record_v1(&*self, &fixture.context(at), certificate)?;
        let completed = matches!(plan, PricedCommitRecordPlanV1::Completed(_));
        self.apply_commit(plan);
        Ok(completed)
    }

    /// Plan and apply one release after expiry.
    pub(crate) fn release(
        &mut self,
        fixture: &PricedCoreFixtureV1,
        at: (u64, u32),
        barrier: &PricedPrepareBarrierV1,
    ) -> Result<(), PrivateSwapLedgerErrorV1> {
        let plan = plan_priced_release_v1(
            &*self,
            &fixture.context(at),
            &barrier.manifest.intent.bundle_id,
            &barrier.prepared_bundle_digest,
        )?;
        self.apply_release(plan);
        Ok(())
    }

    /// Plan and apply one LP update that moves the book to `(rank, root)`.
    pub(crate) fn update_pool(
        &mut self,
        fixture: &PricedCoreFixtureV1,
        at: (u64, u32),
        market: &MarketV1,
        rank: u32,
        root: u8,
    ) -> Result<(), PrivateSwapLedgerErrorV1> {
        let expected = self.swap_pools[&market.config.pool_id].head;
        let plan = plan_private_swap_pool_update_v1(
            &*self,
            &fixture.context(at),
            &market.owner,
            Hash::new([root, 0x55]),
            &UpdatePrivateSwapPoolV1::new(
                market.config.pool_id,
                market.config.digest(),
                expected,
                rank,
                SwapBookRootV1::new([root; 32]),
            ),
        )?;
        self.apply_pool_update(plan);
        Ok(())
    }

    /// Rotate one note pool's governance at `height` as the State does: the
    /// ordinary rotation, refused when a priced completion on the pool
    /// finalized at `height`. A refusal changes nothing.
    pub(crate) fn rotate_note_pool_policy(
        &mut self,
        expected_governance_digest: Hash,
        replacement: PrivateSettlementPoolGovernanceProjectionV1,
        height: u64,
    ) -> Result<PrivateSettlementGlobalStateOutcomeV1, PrivateSettlementGlobalStateErrorV1> {
        let key = PrivateSettlementPoolKeyV1::new(replacement.route, replacement.pool_id)?;
        let mut notes = self.notes.clone();
        let outcome = notes.rotate_pool_policy(expected_governance_digest, replacement, height)?;
        if outcome == PrivateSettlementGlobalStateOutcomeV1::Applied
            && priced_completion_on_note_pool_at_v1(self.bundles.values(), key, height)
        {
            return Err(PrivateSettlementGlobalStateErrorV1::Governance);
        }
        self.notes = notes;
        Ok(outcome)
    }

    /// Run the restore validator over every table of this ledger.
    pub(crate) fn validate(
        &self,
        network_id: &NetworkId,
    ) -> Result<(), PrivateSwapRecoveryErrorV1> {
        self.validate_with(Some(network_id))
    }

    /// Run only the network-bound restore check of the swap tables.
    pub(crate) fn validate_network_binding(
        &self,
        network_id: &NetworkId,
    ) -> Result<(), PrivateSwapRecoveryErrorV1> {
        validate_private_swap_network_binding_v1(
            network_id,
            &Storage::from_iter(self.swap_pools.clone()).view(),
            &Storage::from_iter(self.bundles.clone()).view(),
        )
    }

    /// Run the restore validator with or without the node's network.
    pub(crate) fn validate_with(
        &self,
        network_id: Option<&NetworkId>,
    ) -> Result<(), PrivateSwapRecoveryErrorV1> {
        let governance = Storage::from_iter(self.notes.governance.clone());
        let pools = Storage::from_iter(self.notes.pools.clone());
        let roots = Storage::from_iter(self.notes.roots.clone());
        let nullifiers = Storage::from_iter(self.notes.nullifiers.clone());
        let outputs = Storage::from_iter(self.notes.outputs.clone());
        let recipient_index = Storage::from_iter(self.notes.recipient_index.clone());
        let staged_locks = Storage::from_iter(self.notes.staged_locks.clone());
        let receipts = Storage::from_iter(self.notes.receipts.clone());
        let aborts = Storage::from_iter(self.notes.aborts.clone());
        let swap_pools = Storage::from_iter(self.swap_pools.clone());
        let bundles = Storage::from_iter(self.bundles.clone());
        let head_locks = Storage::from_iter(self.head_locks.clone());
        let transitions = Storage::from_iter(self.transitions.clone());
        validate_private_settlement_and_swap_persisted_state_v1(
            network_id,
            &governance.view(),
            &pools.view(),
            &roots.view(),
            &nullifiers.view(),
            &outputs.view(),
            &recipient_index.view(),
            &staged_locks.view(),
            &receipts.view(),
            &aborts.view(),
            &swap_pools.view(),
            &bundles.view(),
            &head_locks.view(),
            &transitions.view(),
        )
    }

    fn note_head(&self, side: &NoteSideV1) -> (u64, iroha_data_model::privacy::PrivacyRootV1) {
        let pool = &self.notes.pools[&side.key()];
        (pool.epoch(), pool.root())
    }

    fn registration(
        &self,
        barrier: &PricedPrepareBarrierV1,
    ) -> &iroha_data_model::nexus::PricedRegistrationV1 {
        match self.bundles.get(&barrier.manifest.intent.bundle_id) {
            Some(PricedBundleStateV1::Registered(registration)) => registration,
            other => panic!("bundle is not registered: {other:?}"),
        }
    }
}

/// One governed note pool as a swap side and as a settlement leg.
#[derive(Clone, Debug)]
pub(crate) struct NoteSideV1 {
    pub(crate) route: PrivateSettlementRouteV1,
    pub(crate) pool_id: PrivacyPoolIdV1,
    pub(crate) asset_binding_commitment: Hash,
    pub(crate) audit_policy_digest: Hash,
    pub(crate) audit_key_epoch: u64,
}

impl NoteSideV1 {
    pub(crate) fn key(&self) -> PrivateSettlementPoolKeyV1 {
        PrivateSettlementPoolKeyV1::new(self.route, self.pool_id).expect("fixture note-pool key")
    }

    fn binding(&self) -> SwapAssetBindingV1 {
        SwapAssetBindingV1 {
            route: self.route,
            note_pool_id: self.pool_id,
            asset_binding_commitment: self.asset_binding_commitment,
        }
    }
}

/// One swap pool: its owner, configuration and the two note pools it prices.
///
/// Leg ordinal `i` of every bundle on this market settles in `sides[i]`;
/// side zero is the base asset and side one the quote asset.
#[derive(Clone, Debug)]
pub(crate) struct MarketV1 {
    pub(crate) owner: AccountId,
    pub(crate) creation_nonce: [u8; 32],
    pub(crate) config: SwapPoolConfigV1,
    pub(crate) sides: [NoteSideV1; 2],
    pub(crate) initial_head: SwapPoolHeadV1,
}

impl MarketV1 {
    pub(crate) fn registration(&self) -> RegisterPrivateSwapPoolV1 {
        RegisterPrivateSwapPoolV1::new(
            self.creation_nonce,
            self.config,
            self.initial_head.active_rank,
            self.initial_head.root,
        )
    }
}

/// What distinguishes one fixture bundle from another on the same market.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BarrierSpecV1 {
    /// Varies nullifiers, outputs, recipients, the order and the new book root.
    pub(crate) seed: u8,
    pub(crate) direction: SwapDirectionV1,
    pub(crate) authority_context_height: u64,
    pub(crate) expiry_height: u64,
    pub(crate) new_active_rank: u32,
    pub(crate) prepare_signers: [usize; 3],
    /// Overrides the paying leg; `None` follows the direction and the pool's sides.
    pub(crate) paying_ordinal: Option<u8>,
}

impl BarrierSpecV1 {
    pub(crate) const fn new(seed: u8) -> Self {
        Self {
            seed,
            direction: SwapDirectionV1::BaseIn,
            authority_context_height: CONTEXT_HEIGHT,
            expiry_height: EXPIRY_HEIGHT,
            new_active_rank: 8,
            prepare_signers: [0, 1, 2],
            paying_ordinal: None,
        }
    }
}

/// The values a swap proof fixes in a priced manifest.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SwapManifestInputsV1 {
    /// Commitment to the payer's order.
    pub(crate) order_cm: SwapOrderCommitmentV1,
    /// Slot-zero output commitment and memo of the paying leg.
    pub(crate) paying: SwapSlotV1,
    /// Slot-zero output commitment and memo of the delivering leg.
    pub(crate) delivering: SwapSlotV1,
    /// Book root after the swap.
    pub(crate) new_root: SwapBookRootV1,
}

/// Authority context height of the ordinary fixture and of the default bundle.
pub(crate) const CONTEXT_HEIGHT: u64 = 10;
/// Expiry height of the ordinary fixture and of the default bundle.
pub(crate) const EXPIRY_HEIGHT: u64 = 100;

/// A ledger with four governed note pools and two registered swap pools.
///
/// Two separately built fixtures differ: the audit policies carry hybrid
/// auditor encryption keys whose ML-KEM half mixes OS entropy
/// (`HybridKeyPair::generate`), so every audit-policy digest, governance digest
/// and note-pool `restricted_pool_policy_digest` is new per build. Tests that
/// compare two runs clone one fixture.
#[derive(Clone)]
pub(crate) struct PricedCoreFixtureV1 {
    pub(crate) ledger: TestLedgerV1,
    pub(crate) network_id: NetworkId,
    pub(crate) sponsor: AccountId,
    /// The four BLS keys of the committee both routes share.
    pub(crate) keys: Vec<KeyPair>,
    pub(crate) limits: PrivateSettlementValidityLimitsV1,
    /// Market over the two note pools the ordinary fixture also settles in.
    pub(crate) market: MarketV1,
    /// Market over two further note pools on the same routes.
    pub(crate) other_market: MarketV1,
    /// A complete ordinary settlement over `market`'s note pools.
    pub(crate) ordinary_receipt: PrivateSettlementReceiptV1,
}

pub(crate) fn account(seed: u8) -> AccountId {
    AccountId::new(
        KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

fn bytes32(label: &[u8], seed: u8, leg: usize, slot: usize) -> [u8; 32] {
    let leg = u8::try_from(leg).expect("fixture leg fits u8");
    let slot = u8::try_from(slot).expect("fixture slot fits u8");
    Hash::new_from_chunks(&[b"priced-core-fixture-v1", label, &[seed, leg, slot]]).into()
}

/// Build the shared fixture ledger.
pub(crate) fn priced_fixture() -> PricedCoreFixtureV1 {
    priced_fixture_with(false)
}

/// The shared fixture with its committee in native consensus-key order.
///
/// A State resolves a route's committee from the committed lane record, whose
/// members are ordered by consensus key; the certificates of this fixture name
/// exactly that ordered committee, so they verify against a State prepared by
/// `install_private_settlement_authority_fixture`.
pub(crate) fn priced_state_fixture() -> PricedCoreFixtureV1 {
    priced_fixture_with(true)
}

fn priced_fixture_with(consensus_ordered_committee: bool) -> PricedCoreFixtureV1 {
    priced_fixture_with_market(consensus_ordered_committee, |_, _| {})
}

/// The shared fixture whose first market `shape` reconfigures before it registers.
///
/// `shape` may change the pricing fields of the configuration and the initial
/// head; the pool identifier and both asset bindings stay the fixture's.
pub(crate) fn priced_fixture_with_market(
    consensus_ordered_committee: bool,
    shape: impl FnOnce(&mut SwapPoolConfigV1, &mut SwapPoolHeadV1),
) -> PricedCoreFixtureV1 {
    let (mut notes, ordinary_receipt, sidecar) = ordinary_fixture();
    let ordinary_receipt = if consensus_ordered_committee {
        recertify_receipt_with_validator_keys(ordinary_receipt, &sidecar.validator_keys)
    } else {
        ordinary_receipt
    };
    let manifest = ordinary_receipt.manifest.clone();
    assert_eq!(manifest.authority_context_height, CONTEXT_HEIGHT);
    assert_eq!(manifest.expiry_height, EXPIRY_HEIGHT);
    let network_id = manifest.network_id;
    let side_of = |index: usize| {
        let delta = &ordinary_receipt.legs[index].delta;
        NoteSideV1 {
            route: delta.route,
            pool_id: delta.pool_id,
            asset_binding_commitment: delta.asset_binding_commitment,
            audit_policy_digest: delta.audit_policy_digest,
            audit_key_epoch: delta.audit_key_epoch,
        }
    };
    let first_sides = [side_of(0), side_of(1)];

    // Two further governed note pools on the same two routes.
    let mut second_policy_body = sidecar.sidecar.policy.body.clone();
    second_policy_body.dataspace_id = first_sides[1].route.dataspace_id;
    second_policy_body.policy_id = Hash::new(b"second-dataspace-audit-policy");
    let second_policy =
        PrivateSettlementAuditPolicyV1::new(second_policy_body).expect("second audit policy");
    let policies = [&sidecar.sidecar.policy, &second_policy];
    let mut extra_side = |index: usize| {
        let byte = 0xA3 + u8::try_from(index).expect("fixture index fits u8");
        let governance = PrivateSettlementPoolGovernanceV1::from_restricted_mapping(
            first_sides[index].route,
            PrivacyPoolIdV1::new([byte; 32]),
            sidecar.pool_governance.body.asset_definition_id.clone(),
            [byte; 32],
            policies[index],
            PrivateSettlementPoolGovernanceLifecycleV1 {
                governance_revision: 1,
                activation_height: 5,
                retirement_height: Some(500),
            },
        )
        .expect("extra pool governance");
        assert_eq!(
            notes.bootstrap_pool(&governance, &[PrivacyCommitmentV1::new([0xE1; 32])], 5),
            Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
        );
        NoteSideV1 {
            route: governance.body.route,
            pool_id: governance.body.pool_id,
            asset_binding_commitment: governance.body.asset_binding_commitment,
            audit_policy_digest: governance.body.audit_policy_digest,
            audit_key_epoch: governance.body.audit_key_epoch,
        }
    };
    let second_sides = [extra_side(0), extra_side(1)];

    let owner = account(0x61);
    let market_of = |nonce: u8, sides: [NoteSideV1; 2]| {
        let creation_nonce = [nonce; 32];
        let pool_id = private_swap_pool_id_v1(&network_id, &owner, &creation_nonce)
            .expect("fixture swap-pool id");
        MarketV1 {
            owner: owner.clone(),
            creation_nonce,
            config: SwapPoolConfigV1 {
                pool_id,
                base: sides[0].binding(),
                quote: sides[1].binding(),
                base_scale: 2,
                quote_scale: 6,
                fee_pips: 3_000,
                bin_step: 25,
                first_bin_id: -32,
                depth: PRIVATE_SWAP_DEPTH_V1,
                max_visits: PRIVATE_SWAP_MAX_VISITS_V1,
                rule: SwapRuleV1::LadderV1,
            },
            sides,
            initial_head: SwapPoolHeadV1 {
                epoch: 0,
                active_rank: 10,
                root: SwapBookRootV1::new([0x21; 32]),
            },
        }
    };
    let mut market = market_of(0x33, first_sides);
    let pool_id = market.config.pool_id;
    shape(&mut market.config, &mut market.initial_head);
    assert_eq!(market.config.pool_id, pool_id, "the shape keeps the pool");
    let other_market = market_of(0x34, second_sides);

    let authorities = [0, 1].map(|index| {
        ordinary_receipt
            .authority_catalog
            .authority_for_leg(&manifest, index)
            .expect("fixture route authority")
    });
    let mut fixture = PricedCoreFixtureV1 {
        ledger: TestLedgerV1 {
            notes,
            native_routes: authorities
                .iter()
                .map(|authority| authority.route)
                .collect(),
            authorities: authorities.into_iter().collect(),
            ..TestLedgerV1::default()
        },
        network_id,
        sponsor: manifest.sponsor().clone(),
        keys: sidecar.validator_keys.clone(),
        limits: PrivateSettlementValidityLimitsV1::protocol_default(),
        market,
        other_market,
        ordinary_receipt,
    };
    for (index, market) in [fixture.market.clone(), fixture.other_market.clone()]
        .iter()
        .enumerate()
    {
        let plan = plan_private_swap_pool_registration_v1(
            &fixture.ledger,
            &fixture.context((6, u32::try_from(index).expect("fixture index fits u32"))),
            &market.owner,
            &market.registration(),
        )
        .expect("fixture swap pool registers");
        fixture.ledger.apply_pool_registration(plan);
    }
    fixture
        .ledger
        .validate(&network_id)
        .expect("fixture ledger validates");
    fixture
}

impl PricedCoreFixtureV1 {
    pub(crate) fn context(&self, at: (u64, u32)) -> PricedExecutionContextV1 {
        PricedExecutionContextV1 {
            network_id: self.network_id,
            position: LedgerPositionV1 {
                height: at.0,
                transaction_index: at.1,
            },
        }
    }

    pub(crate) fn admission(&self) -> PricedAdmissionV1<'_> {
        PricedAdmissionV1 {
            limits: &self.limits,
            exclusive_deadline: None,
        }
    }

    /// The committee authority of one leg of `market`.
    pub(crate) fn authority(
        &self,
        market: &MarketV1,
        leg_index: usize,
    ) -> PrivateSettlementCommitteeAuthorityV1 {
        self.ledger
            .authorities
            .iter()
            .find(|authority| authority.route == market.sides[leg_index].route)
            .cloned()
            .expect("fixture route authority")
    }

    /// Sign `body` with three fixture validators and aggregate the votes.
    pub(crate) fn certify(
        &self,
        body: PricedPhaseBodyV1,
        authority: &PrivateSettlementCommitteeAuthorityV1,
        signers: [usize; 3],
    ) -> PricedPhaseCertificateV1 {
        let votes = signers.map(|signer| {
            sign_priced_phase_vote_v1(body, &self.keys[signer]).expect("fixture phase vote")
        });
        aggregate_priced_phase_votes_v1(body, authority, &votes).expect("fixture certificate")
    }

    /// Build the manifest and deltas of a bundle on `market` from the heads in `ledger`.
    pub(crate) fn manifest(
        &self,
        ledger: &TestLedgerV1,
        market: &MarketV1,
        spec: &BarrierSpecV1,
    ) -> (
        PricedPrivateSettlementV1,
        [iroha_data_model::nexus::PrivateSettlementDeltaV1; 2],
    ) {
        self.manifest_with(ledger, market, spec, None)
    }

    /// [`Self::manifest`] with the values a swap proof fixes, when given.
    ///
    /// The order commitment, the slot-zero output and memo of the paying and
    /// delivering legs and the new book root come from `proved`; the statement
    /// digest is still the PROBE digest, which a genuine-proof test replaces.
    pub(crate) fn manifest_with(
        &self,
        ledger: &TestLedgerV1,
        market: &MarketV1,
        spec: &BarrierSpecV1,
        proved: Option<&SwapManifestInputsV1>,
    ) -> (
        PricedPrivateSettlementV1,
        [iroha_data_model::nexus::PrivateSettlementDeltaV1; 2],
    ) {
        let ordinary = &self.ordinary_receipt.manifest;
        let pool_id = market.config.pool_id;
        let paying = spec.paying_ordinal.unwrap_or(match spec.direction {
            SwapDirectionV1::BaseIn => 0,
            SwapDirectionV1::QuoteIn => 1,
        });
        let delivering = 1 - paying;
        let legs = [0_usize, 1].map(|index| PrivateSettlementBundleLegMaterialV1 {
            ordinal: u8::try_from(index).expect("fixture ordinal"),
            route: market.sides[index].route,
            pool_id: market.sides[index].pool_id,
            asset_binding_commitment: market.sides[index].asset_binding_commitment,
            audit_policy_digest: market.sides[index].audit_policy_digest,
        });
        let order_cm = proved.map_or_else(
            || {
                private_swap_order_commitment_v1(
                    &pool_id,
                    spec.direction,
                    1_000_000,
                    990_000,
                    &[spec.seed | 0x80; 32],
                    spec.expiry_height,
                    &[spec.seed ^ 0x5A; 32],
                )
            },
            |proved| proved.order_cm,
        );
        let predecessor = ledger.swap_pools[&pool_id].head;
        let swap = PrivateSwapTermV1 {
            pool_id,
            config_digest: market.config.digest(),
            direction: spec.direction,
            paying_ordinal: paying,
            delivering_ordinal: delivering,
            order_cm,
            predecessor,
        };
        let intent = PricedSettlementIntentV1::new(
            self.network_id,
            spec.authority_context_height,
            spec.expiry_height,
            self.sponsor.clone(),
            None,
            ordinary.public_fee_intent.clone(),
            ordinary.reimbursement_terms_commitment,
            ordinary.reimbursement_leg_ordinal,
            legs,
            swap,
        )
        .expect("fixture priced intent");

        let template = &self.ordinary_receipt.legs[0].delta;
        let deltas = [0_usize, 1].map(|index| {
            let side = &market.sides[index];
            let mut delta = template.clone();
            delta.bundle_id = intent.bundle_id.0;
            delta.leg_ordinal = u8::try_from(index).expect("fixture ordinal");
            delta.route = side.route;
            delta.pool_id = side.pool_id;
            delta.asset_binding_commitment = side.asset_binding_commitment;
            delta.audit_policy_digest = side.audit_policy_digest;
            delta.audit_key_epoch = side.audit_key_epoch;
            for (slot, nullifier) in delta.nullifiers.iter_mut().enumerate() {
                *nullifier = PrivacyNullifierV1::new(bytes32(b"nullifier", spec.seed, index, slot));
            }
            for (slot, (commitment, output)) in delta
                .output_commitments
                .iter_mut()
                .zip(&mut delta.encrypted_outputs)
                .enumerate()
            {
                // A repeated byte, as the governed origin commitment of the
                // note pools is: accepted by the frontier whatever its field.
                let byte = 0x20
                    + (spec.seed % 8) * 16
                    + u8::try_from(index * 4 + slot).expect("fixture commitment byte");
                *commitment = PrivacyCommitmentV1::new([byte; 32]);
                output.commitment = *commitment;
                output.recipient =
                    PrivacyRecipientIdV1::new(bytes32(b"recipient", spec.seed, index, slot));
            }
            if let Some(proved) = proved {
                let slot = if index == usize::from(paying) {
                    proved.paying
                } else {
                    proved.delivering
                };
                delta.output_commitments[0] = slot.commitment;
                delta.encrypted_outputs[0].commitment = slot.commitment;
            }
            let pool = &ledger.notes.pools[&side.key()];
            delta.anchor_epoch = pool.epoch();
            delta.anchor_root = pool.root();
            delta
        });
        let leg_commitments = [0_usize, 1].map(|index| {
            let mut leg = ordinary.legs[index];
            let side = &market.sides[index];
            leg.route = side.route;
            leg.pool_id = side.pool_id;
            leg.asset_binding_commitment = side.asset_binding_commitment;
            leg.audit_policy_digest = side.audit_policy_digest;
            leg.delta_digest = deltas[index].digest().expect("fixture delta digest");
            leg
        });
        let slot = |ordinal: u8, memo: u8| SwapSlotV1 {
            commitment: deltas[usize::from(ordinal)].output_commitments[0],
            memo: proved.map_or([memo; 32], |proved| {
                if ordinal == paying {
                    proved.paying.memo
                } else {
                    proved.delivering.memo
                }
            }),
        };
        let swap_statement = LedgerSwapStatementV1 {
            protocol: PRIVATE_SWAP_PROTOCOL_V1,
            profile: PRIVATE_SWAP_PROFILE_APX1,
            network_id: self.network_id,
            pool_id,
            config_digest: market.config.digest(),
            direction: spec.direction,
            old: predecessor,
            new_active_rank: spec.new_active_rank,
            new_root: proved.map_or_else(
                || SwapBookRootV1::new([0x40 + spec.seed; 32]),
                |proved| proved.new_root,
            ),
            paying: slot(paying, 0x46),
            delivering: slot(delivering, 0x47),
            order_cm,
            intent_digest: intent.proof_binding_digest().expect("fixture binding"),
            expiry_height: spec.expiry_height,
        };
        let manifest = PricedPrivateSettlementV1 {
            leg_statement_digests: [deltas[0].statement_digest, deltas[1].statement_digest],
            // PROBE digest: a stand-in for the APX1 public-input digest.
            swap_statement_digest: probe_statement_digest_v1(&swap_statement, &market.config),
            swap_proof_digest: private_swap_proof_digest_v1(PROBE_PROOF_V1),
            shared_evidence_digest: Hash::new([0x49, spec.seed]),
            intent,
            legs: leg_commitments,
            swap_statement,
        };
        (manifest, deltas)
    }

    /// Certify both Prepare bodies of `manifest` and assemble the barrier.
    pub(crate) fn seal(
        &self,
        market: &MarketV1,
        manifest: PricedPrivateSettlementV1,
        deltas: [iroha_data_model::nexus::PrivateSettlementDeltaV1; 2],
        prepare_signers: [usize; 3],
    ) -> PricedPrepareBarrierV1 {
        let routes = manifest.routes();
        let authorities = priced_authority_catalog_from_leg_authorities_v1(
            &routes,
            &[self.authority(market, 0), self.authority(market, 1)],
        )
        .expect("fixture authority catalog");
        let prepares = [0_usize, 1].map(|index| {
            let body = priced_phase_body_v1(
                &manifest,
                &authorities,
                index,
                PrivateSettlementPhaseV1::Prepare,
                None,
            )
            .expect("fixture Prepare body");
            let authority = priced_authority_for_leg_v1(&authorities, &routes, index)
                .expect("fixture leg authority");
            self.certify(body, &authority, prepare_signers)
        });
        PricedPrepareBarrierV1::new(manifest, authorities, deltas, prepares)
            .expect("fixture priced barrier")
    }

    /// A complete, certified Prepare barrier on `market` from the heads in `ledger`.
    pub(crate) fn barrier(
        &self,
        ledger: &TestLedgerV1,
        market: &MarketV1,
        spec: &BarrierSpecV1,
    ) -> PricedPrepareBarrierV1 {
        let (manifest, deltas) = self.manifest(ledger, market, spec);
        self.seal(market, manifest, deltas, spec.prepare_signers)
    }

    /// The Commit certificate of one leg of `barrier`.
    pub(crate) fn commit(
        &self,
        barrier: &PricedPrepareBarrierV1,
        leg_index: usize,
        signers: [usize; 3],
    ) -> PricedPhaseCertificateV1 {
        let body = barrier
            .expected_phase_body(leg_index, PrivateSettlementPhaseV1::Commit)
            .expect("fixture Commit body");
        let authority = barrier
            .authority_for_leg(leg_index)
            .expect("fixture leg authority");
        self.certify(body, &authority, signers)
    }
}

/// A World whose current cut is `current` and whose last block replaced `previous`.
///
/// Only the thirteen settlement tables are filled. The derived lock indexes are
/// rebuilt from the staged locks of both cuts, exactly as snapshot decoding
/// rebuilds them.
pub(crate) fn world_with_predecessor(
    previous: &TestLedgerV1,
    current: &TestLedgerV1,
) -> crate::state::World {
    let mut world = crate::state::World::default();
    fill_world_with_predecessor(&mut world, previous, current);
    world
}

/// Replace the thirteen settlement tables of `world`, and its derived lock
/// indexes, by `current` with `previous` as the cut before the last block.
///
/// A World block committed afterwards moves every predecessor cut, so a root
/// selection is activated on `world` before this call.
pub(crate) fn fill_world_with_predecessor(
    world: &mut crate::state::World,
    previous: &TestLedgerV1,
    current: &TestLedgerV1,
) {
    use crate::state::rebuild_derived_storage_with_previous as table;
    world.private_settlement_governance = table(
        current.notes.governance.clone(),
        previous.notes.governance.clone(),
    );
    world.private_settlement_pools =
        table(current.notes.pools.clone(), previous.notes.pools.clone());
    world.private_settlement_roots =
        table(current.notes.roots.clone(), previous.notes.roots.clone());
    world.private_settlement_nullifiers = table(
        current.notes.nullifiers.clone(),
        previous.notes.nullifiers.clone(),
    );
    world.private_settlement_outputs = table(
        current.notes.outputs.clone(),
        previous.notes.outputs.clone(),
    );
    world.private_settlement_recipient_index = table(
        current.notes.recipient_index.clone(),
        previous.notes.recipient_index.clone(),
    );
    world.private_settlement_staged_locks = table(
        current.notes.staged_locks.clone(),
        previous.notes.staged_locks.clone(),
    );
    (
        world.private_settlement_lock_counts,
        world.private_settlement_lock_expiries,
    ) = crate::state::private_settlement_lock_index_storage(&world.private_settlement_staged_locks);
    world.private_settlement_receipts = table(
        current.notes.receipts.clone(),
        previous.notes.receipts.clone(),
    );
    world.private_settlement_aborts =
        table(current.notes.aborts.clone(), previous.notes.aborts.clone());
    world.private_swap_pools = table(current.swap_pools.clone(), previous.swap_pools.clone());
    world.priced_settlement_bundles = table(current.bundles.clone(), previous.bundles.clone());
    world.private_swap_head_locks = table(current.head_locks.clone(), previous.head_locks.clone());
    world.private_swap_transitions =
        table(current.transitions.clone(), previous.transitions.clone());
}

/// The fixture ledger with one bundle registered at `(10, 0)` and, optionally,
/// its second leg's Commit certificate recorded at `(11, 0)`.
pub(crate) fn registered_ledger(
    fixture: &PricedCoreFixtureV1,
    record_one: bool,
) -> (TestLedgerV1, PricedPrepareBarrierV1) {
    let mut ledger = fixture.ledger.clone();
    let barrier = fixture.barrier(&ledger, &fixture.market, &BarrierSpecV1::new(1));
    assert_eq!(ledger.register(fixture, (10, 0), &barrier), Ok(true));
    if record_one {
        assert_eq!(
            ledger.record(fixture, (11, 0), &fixture.commit(&barrier, 1, [0, 1, 2])),
            Ok(false)
        );
    }
    (ledger, barrier)
}

#[test]
fn a_world_with_a_predecessor_keeps_both_cuts_of_every_table() {
    let fixture = priced_fixture();
    let (registered, barrier) = registered_ledger(&fixture, true);
    let mut completed = registered.clone();
    assert_eq!(
        completed.record(&fixture, (12, 0), &fixture.commit(&barrier, 0, [0, 1, 2])),
        Ok(true)
    );
    let world = world_with_predecessor(&registered, &completed);
    let bundle_id = barrier.manifest.intent.bundle_id;
    // Current cut: completed, every lock released.
    assert!(matches!(
        world.priced_settlement_bundles.view().get(&bundle_id),
        Some(PricedBundleStateV1::Completed(_))
    ));
    assert!(world.private_swap_head_locks.view().iter().next().is_none());
    assert!(
        world
            .private_settlement_staged_locks
            .view()
            .iter()
            .next()
            .is_none()
    );
    assert!(
        world
            .private_settlement_lock_counts
            .view()
            .get(&bundle_id.0)
            .is_none()
    );
    assert_eq!(world.private_swap_transitions.view().iter().count(), 1);
    // The predecessor cut retains the registration's sixteen resource locks and owner count.
    assert!(matches!(
        world
            .priced_settlement_bundles
            .block_and_revert()
            .get(&bundle_id),
        Some(PricedBundleStateV1::Registered(_))
    ));
    assert_eq!(
        world
            .private_swap_head_locks
            .block_and_revert()
            .iter()
            .count(),
        1
    );
    assert_eq!(
        world
            .private_settlement_staged_locks
            .block_and_revert()
            .iter()
            .count(),
        PRICED_SETTLEMENT_RESOURCE_LOCKS_V1
    );
    assert_eq!(
        world
            .private_settlement_lock_counts
            .block_and_revert()
            .get(&bundle_id.0),
        Some(&PRICED_SETTLEMENT_RESOURCE_LOCKS_V1)
    );
    assert!(
        world
            .private_settlement_lock_expiries
            .block_and_revert()
            .iter()
            .next()
            .is_none()
    );
    assert!(
        world
            .private_swap_transitions
            .block_and_revert()
            .iter()
            .next()
            .is_none()
    );
}

fn registration_plan(
    fixture: &PricedCoreFixtureV1,
    ledger: &TestLedgerV1,
    at: (u64, u32),
    barrier: &PricedPrepareBarrierV1,
) -> Result<Option<PricedRegistrationPlanV1>, PrivateSwapLedgerErrorV1> {
    plan_priced_prepare_registration_with_proof_system_v1(
        ledger,
        &fixture.context(at),
        &fixture.admission(),
        &PrivateSwapProofProbeForTestV1::default(),
        &fixture.sponsor,
        barrier,
    )
}

fn priced_lock_rows(ledger: &TestLedgerV1, barrier: &PricedPrepareBarrierV1) -> usize {
    ledger
        .lock_count(&barrier.manifest.intent.bundle_id.0)
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Certificates
// ---------------------------------------------------------------------------

#[test]
fn phase_votes_aggregate_into_a_verifying_exact_quorum_certificate() {
    let fixture = priced_fixture();
    let barrier = fixture.barrier(&fixture.ledger, &fixture.market, &BarrierSpecV1::new(1));
    let authority = barrier.authority_for_leg(0).expect("authority");
    let body = barrier
        .expected_phase_body(0, PrivateSettlementPhaseV1::Commit)
        .expect("Commit body");
    let votes = fixture
        .keys
        .iter()
        .map(|key| sign_priced_phase_vote_v1(body, key).expect("vote"))
        .collect::<Vec<_>>();

    for subset in [[0_usize, 1, 2], [0, 1, 3], [0, 2, 3], [1, 2, 3]] {
        let chosen = subset.map(|index| votes[index].clone());
        let certificate =
            aggregate_priced_phase_votes_v1(body, &authority, &chosen).expect("certificate");
        assert_eq!(certificate.signers_bitmap.count_ones(), 3);
        assert_eq!(certificate.body, body);
        assert_eq!(
            verify_priced_phase_certificate_v1(&certificate, &authority),
            Ok(())
        );
    }

    // Too few, too many, duplicated, foreign and misbound votes are refused.
    assert_eq!(
        aggregate_priced_phase_votes_v1(body, &authority, &votes[..2]),
        Err(PricedProtocolErrorV1::Quorum)
    );
    assert_eq!(
        aggregate_priced_phase_votes_v1(body, &authority, &votes),
        Err(PricedProtocolErrorV1::Quorum)
    );
    assert_eq!(
        aggregate_priced_phase_votes_v1(
            body,
            &authority,
            &[votes[0].clone(), votes[0].clone(), votes[1].clone()]
        ),
        Err(PricedProtocolErrorV1::Vote)
    );
    let outsider = KeyPair::from_seed(vec![0x09; 32], Algorithm::BlsNormal);
    assert_eq!(
        aggregate_priced_phase_votes_v1(
            body,
            &authority,
            &[
                votes[0].clone(),
                votes[1].clone(),
                sign_priced_phase_vote_v1(body, &outsider).expect("outsider vote")
            ]
        ),
        Err(PricedProtocolErrorV1::Vote)
    );
    let other_body = barrier
        .expected_phase_body(1, PrivateSettlementPhaseV1::Commit)
        .expect("other body");
    assert_eq!(
        aggregate_priced_phase_votes_v1(
            body,
            &authority,
            &[
                votes[0].clone(),
                votes[1].clone(),
                sign_priced_phase_vote_v1(other_body, &fixture.keys[2]).expect("other vote")
            ]
        ),
        Err(PricedProtocolErrorV1::Vote)
    );
    let mut forged = votes[2].clone();
    forged.signature = votes[1].signature.clone();
    assert_eq!(
        aggregate_priced_phase_votes_v1(
            body,
            &authority,
            &[votes[0].clone(), votes[1].clone(), forged]
        ),
        Err(PricedProtocolErrorV1::Vote)
    );
    assert_eq!(
        sign_priced_phase_vote_v1(body, &KeyPair::from_seed(vec![7; 32], Algorithm::Ed25519)),
        Err(PricedProtocolErrorV1::Vote)
    );
}

/// An ML-DSA-65 committee for `route`: its keys in roster order and its authority.
/// The members sign individually, and the roster carries no proofs of possession.
pub(crate) fn ml_dsa_committee(
    route: PrivateSettlementRouteV1,
) -> (Vec<KeyPair>, PrivateSettlementCommitteeAuthorityV1) {
    let keys: Vec<_> = (0xB1_u8..=0xB4)
        .map(|seed| KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa))
        .collect();
    let validators: Vec<_> = keys
        .iter()
        .map(|key| PeerId::from(key.public_key().clone()))
        .collect();
    let authority = PrivateSettlementCommitteeAuthorityV1 {
        route,
        validator_set_hash: HashOf::new(&validators),
        validators,
        validator_pops: Vec::new(),
    };
    (keys, authority)
}

/// The keys of `authority`'s members, in roster order.
pub(crate) fn in_roster_order<'a>(
    authority: &PrivateSettlementCommitteeAuthorityV1,
    keys: &'a [KeyPair],
) -> [&'a KeyPair; 4] {
    std::array::from_fn(|member| {
        keys.iter()
            .find(|key| PeerId::from(key.public_key().clone()) == authority.validators[member])
            .expect("the member's key")
    })
}

/// Give a sponsor's tally one member's reply after another, as they arrive, and return the
/// quorum. `verify` is the sponsor's check of one reply. It returns the certified body.
pub(crate) fn collect_replies<B: PartialEq, T>(
    arrivals: impl IntoIterator<Item = (usize, T)>,
    verify: impl Fn(usize, &T) -> Option<B>,
) -> Option<Vec<(usize, T)>> {
    let mut tally = iroha_torii_shared::private_swap::PrivateSwapTallyV1::default();
    for (member, reply) in arrivals {
        match verify(member, &reply) {
            Some(body) => {
                let quorum = tally.count(member, body, reply);
                if quorum.is_some() {
                    return quorum;
                }
            }
            None => tally.exclude(member),
        }
        if !tally.can_complete() {
            return None;
        }
    }
    None
}

/// One member of the committee answers first with its genuine vote for another bundle. The
/// sponsor refuses it, and the other three votes still form the certificate.
fn a_vote_for_another_bundle_does_not_block(suite: Algorithm, phase: PrivateSettlementPhaseV1) {
    let fixture = priced_fixture();
    let barrier = fixture.barrier(&fixture.ledger, &fixture.market, &BarrierSpecV1::new(1));
    let other = fixture.barrier(&fixture.ledger, &fixture.market, &BarrierSpecV1::new(2));
    assert_ne!(
        barrier.manifest.intent.bundle_id,
        other.manifest.intent.bundle_id
    );
    let routes = barrier.manifest.routes();
    let bls = [0, 1].map(|leg| barrier.authority_for_leg(leg).expect("authority"));
    let (ml_dsa_keys, _) = ml_dsa_committee(routes[0]);
    let ml_dsa = routes.map(|route| ml_dsa_committee(route).1);
    let (authorities, keys) = match suite {
        Algorithm::MlDsa => (&ml_dsa, &ml_dsa_keys[..]),
        _ => (&bls, &fixture.keys[..]),
    };
    let catalog =
        priced_authority_catalog_from_leg_authorities_v1(&routes, authorities).expect("catalog");
    let authority = &authorities[0];
    let keys = in_roster_order(authority, keys);
    let certified = |barrier: &PricedPrepareBarrierV1| {
        let prepared = matches!(phase, PrivateSettlementPhaseV1::Commit)
            .then_some(barrier.prepared_bundle_digest);
        priced_phase_body_v1(&barrier.manifest, &catalog, 0, phase, prepared).expect("phase body")
    };
    let (body, foreign) = (certified(&barrier), certified(&other));
    let sign = |body: PricedPhaseBodyV1| {
        keys.map(|key| sign_priced_phase_vote_v1(body, key).expect("vote"))
    };
    let (votes, elsewhere) = (sign(body), sign(foreign));
    for faulty in 0..4 {
        // The committee is the same, so the vote is genuine for its own bundle.
        let verify = |member: usize, vote: &PricedPhaseVoteV1, body| {
            verify_priced_phase_vote_v1(vote, authority, member, body)
        };
        assert_eq!(verify(faulty, &elsewhere[faulty], &foreign), Ok(()));
        // It arrives before every other reply.
        let arrivals = std::iter::once((faulty, elsewhere[faulty].clone())).chain(
            (0..4)
                .filter(|member| *member != faulty)
                .map(|member| (member, votes[member].clone())),
        );
        let quorum = collect_replies(arrivals, |member, vote| {
            verify(member, vote, &body).is_ok().then_some(vote.body)
        })
        .expect("three members certify the requested body");
        let (members, chosen): (Vec<_>, Vec<_>) = quorum.into_iter().unzip();
        assert!(!members.contains(&faulty));
        let certificate = aggregate_priced_phase_votes_v1(body, authority, &chosen)
            .expect("the collected quorum forms a certificate");
        assert_eq!(certificate.signers_bitmap, 0b1111 ^ (1 << faulty));
        assert_eq!(
            verify(faulty, &elsewhere[faulty], &body),
            Err(PricedProtocolErrorV1::Binding)
        );
    }
    // No field of the body is left to the member.
    let stray = Hash::new(b"another settlement");
    for changed in [
        PricedPhaseBodyV1 {
            bundle_id: PricedBundleIdV1(stray),
            ..body
        },
        PricedPhaseBodyV1 {
            manifest_digest: stray,
            ..body
        },
        PricedPhaseBodyV1 {
            swap_statement_digest: foreign.swap_statement_digest,
            ..body
        },
        PricedPhaseBodyV1 {
            delta_digest: stray,
            ..body
        },
        PricedPhaseBodyV1 {
            authority_context_height: body.authority_context_height + 1,
            ..body
        },
        PricedPhaseBodyV1 {
            expiry_height: body.expiry_height + 1,
            ..body
        },
        PricedPhaseBodyV1 {
            prepared_bundle_digest: body.prepared_bundle_digest.map(|_| stray),
            manifest_digest: body
                .prepared_bundle_digest
                .map_or(stray, |_| body.manifest_digest),
            ..body
        },
    ] {
        let vote = sign_priced_phase_vote_v1(changed, keys[0]).expect("vote");
        assert_eq!(
            verify_priced_phase_vote_v1(&vote, authority, 0, &body),
            Err(PricedProtocolErrorV1::Binding)
        );
    }
}

#[test]
fn a_bls_prepare_vote_for_another_bundle_does_not_block() {
    a_vote_for_another_bundle_does_not_block(
        Algorithm::BlsNormal,
        PrivateSettlementPhaseV1::Prepare,
    );
}

#[test]
fn a_bls_commit_vote_for_another_bundle_does_not_block() {
    a_vote_for_another_bundle_does_not_block(
        Algorithm::BlsNormal,
        PrivateSettlementPhaseV1::Commit,
    );
}

#[test]
fn an_ml_dsa_prepare_vote_for_another_bundle_does_not_block() {
    a_vote_for_another_bundle_does_not_block(Algorithm::MlDsa, PrivateSettlementPhaseV1::Prepare);
}

#[test]
fn an_ml_dsa_commit_vote_for_another_bundle_does_not_block() {
    a_vote_for_another_bundle_does_not_block(Algorithm::MlDsa, PrivateSettlementPhaseV1::Commit);
}

#[test]
fn phase_votes_are_verified_one_by_one_before_a_collector_counts_them() {
    let fixture = priced_fixture();
    let barrier = fixture.barrier(&fixture.ledger, &fixture.market, &BarrierSpecV1::new(1));
    let bls = barrier.authority_for_leg(0).expect("authority");
    let bls_body = barrier
        .expected_phase_body(0, PrivateSettlementPhaseV1::Commit)
        .expect("Commit body");
    // The same leg under an ML-DSA-65 committee.
    let (ml_dsa_keys, ml_dsa) = ml_dsa_committee(bls.route);
    let ml_dsa_body = PricedPhaseBodyV1 {
        authority_digest: ml_dsa.digest().expect("authority digest"),
        ..bls_body
    };
    let other_leg = barrier
        .expected_phase_body(1, PrivateSettlementPhaseV1::Commit)
        .expect("other leg's body");
    let prepare = barrier
        .expected_phase_body(0, PrivateSettlementPhaseV1::Prepare)
        .expect("Prepare body");
    for (authority, body, keys, outsider) in [
        (
            &bls,
            bls_body,
            &fixture.keys[..],
            KeyPair::from_seed(vec![0x09; 32], Algorithm::BlsNormal),
        ),
        (
            &ml_dsa,
            ml_dsa_body,
            &ml_dsa_keys[..],
            KeyPair::from_seed(vec![0x0A; 32], Algorithm::MlDsa),
        ),
    ] {
        let at = |vote: &PricedPhaseVoteV1| {
            authority
                .validators
                .iter()
                .position(|validator| validator == &vote.signer)
                .expect("roster member")
        };
        let verify = |vote: &PricedPhaseVoteV1, index| {
            verify_priced_phase_vote_v1(vote, authority, index, &body)
        };
        let votes: Vec<_> = keys
            .iter()
            .map(|key| sign_priced_phase_vote_v1(body, key).expect("vote"))
            .collect();
        for vote in &votes {
            assert_eq!(verify(vote, at(vote)), Ok(()));
            assert_eq!(
                verify(vote, (at(vote) + 1) % 4),
                Err(PricedProtocolErrorV1::Vote)
            );
            for expected in [&other_leg, &prepare] {
                assert_eq!(
                    verify_priced_phase_vote_v1(vote, authority, at(vote), expected),
                    Err(PricedProtocolErrorV1::Binding)
                );
            }
        }
        // Malformed replies: a corrupted signature, another member's signature, a
        // signature by a key outside the roster, a body bound to the other committee.
        let mut corrupted = votes[0].clone();
        crate::private_settlement::protocol::corrupt_member_signature_for_tests_v1(
            &mut corrupted.signature,
            0,
        );
        let mut swapped = votes[1].clone();
        swapped.signature = votes[2].signature.clone();
        let foreign = sign_priced_phase_vote_v1(body, &outsider).expect("outsider vote");
        let other_committee = if std::ptr::eq(authority, &bls) {
            &ml_dsa
        } else {
            &bls
        };
        for malformed in [&corrupted, &swapped] {
            assert_eq!(
                verify(malformed, at(malformed)),
                Err(PricedProtocolErrorV1::Vote)
            );
        }
        for index in 0..4 {
            assert_eq!(verify(&foreign, index), Err(PricedProtocolErrorV1::Vote));
        }
        assert_eq!(
            verify_priced_phase_vote_v1(&votes[3], other_committee, at(&votes[3]), &body),
            Err(PricedProtocolErrorV1::Binding)
        );
        // The collector's view: member 0's first reply is malformed, member 2 never
        // answers, and member 0 answers validly only after member 3. Counting only
        // verified replies still reaches an exact quorum that aggregates.
        let mut by_member = vec![None; 4];
        for (index, vote) in votes.iter().enumerate() {
            by_member[at(vote)] = Some(index);
        }
        let reply = |member: usize| votes[by_member[member].expect("member vote")].clone();
        let mut malformed_first = reply(0);
        crate::private_settlement::protocol::corrupt_member_signature_for_tests_v1(
            &mut malformed_first.signature,
            1,
        );
        let arrivals = [
            (0, malformed_first),
            (1, reply(1)),
            (3, reply(3)),
            (0, reply(0)),
        ];
        let mut accepted = std::collections::BTreeMap::new();
        for (member, vote) in arrivals {
            if accepted.len() < 3
                && !accepted.contains_key(&member)
                && verify(&vote, member).is_ok()
            {
                accepted.insert(member, vote);
            }
        }
        assert_eq!(accepted.keys().copied().collect::<Vec<_>>(), vec![0, 1, 3]);
        let chosen: Vec<_> = accepted.into_values().collect();
        let certificate =
            aggregate_priced_phase_votes_v1(body, authority, &chosen).expect("certificate");
        assert_eq!(certificate.signers_bitmap, 0b1011);
        assert_eq!(
            verify_priced_phase_certificate_v1(&certificate, authority),
            Ok(())
        );
    }
}

#[test]
fn certificate_verification_refuses_tampering_and_other_committees() {
    let fixture = priced_fixture();
    let barrier = fixture.barrier(&fixture.ledger, &fixture.market, &BarrierSpecV1::new(1));
    let authority = barrier.authority_for_leg(0).expect("authority");
    let certificate = fixture.commit(&barrier, 0, [0, 1, 2]);
    assert_eq!(
        verify_priced_phase_certificate_v1(&certificate, &authority),
        Ok(())
    );

    let mut bad_signature = certificate.clone();
    crate::private_settlement::protocol::corrupt_quorum_signature_for_tests_v1(
        &mut bad_signature.quorum_signature,
        5,
    );
    assert_eq!(
        verify_priced_phase_certificate_v1(&bad_signature, &authority),
        Err(PricedProtocolErrorV1::Certificate)
    );

    // The same aggregate under another three-of-four signer set.
    let mut other_subset = certificate.clone();
    other_subset.signers_bitmap = 0b1101;
    assert_eq!(
        verify_priced_phase_certificate_v1(&other_subset, &authority),
        Err(PricedProtocolErrorV1::Certificate)
    );

    // A signer superset or subset is never an exact quorum.
    for bitmap in [0b1111_u8, 0b0011, 0b1_0111] {
        let mut wrong_quorum = certificate.clone();
        wrong_quorum.signers_bitmap = bitmap;
        assert!(verify_priced_phase_certificate_v1(&wrong_quorum, &authority).is_err());
    }

    // A changed body no longer matches the signed preimage.
    let mut other_height = certificate.clone();
    other_height.body.expiry_height += 1;
    assert_eq!(
        verify_priced_phase_certificate_v1(&other_height, &authority),
        Err(PricedProtocolErrorV1::Certificate)
    );

    // The other route's authority has another digest and route.
    let other_authority = barrier.authority_for_leg(1).expect("other authority");
    assert_eq!(
        verify_priced_phase_certificate_v1(&certificate, &other_authority),
        Err(PricedProtocolErrorV1::Binding)
    );

    // A committee whose proof of possession does not verify is no authority.
    let mut bad_pop = authority.clone();
    bad_pop.validator_pops[0] = bad_pop.validator_pops[1].clone();
    assert_eq!(
        verify_priced_phase_certificate_v1(&certificate, &bad_pop),
        Err(PricedProtocolErrorV1::Authority)
    );
}

#[test]
fn an_ordinary_certificate_never_verifies_as_a_priced_one() {
    let fixture = priced_fixture();
    let barrier = fixture.barrier(&fixture.ledger, &fixture.market, &BarrierSpecV1::new(1));
    let authority = barrier.authority_for_leg(0).expect("authority");
    let priced = fixture.commit(&barrier, 0, [0, 1, 2]);
    let ordinary = &fixture.ordinary_receipt.legs[0].commit;

    // The ordinary Commit aggregate was produced by the same committee keys
    // over the ordinary signing domain.
    let mut replayed = priced.clone();
    replayed.signers_bitmap = ordinary.signers_bitmap;
    replayed.quorum_signature = ordinary.quorum_signature.clone();
    assert_eq!(
        verify_priced_phase_certificate_v1(&replayed, &authority),
        Err(PricedProtocolErrorV1::Certificate)
    );
    assert_eq!(
        verify_priced_commit_certificate_v1(&barrier, &replayed),
        Err(PricedProtocolErrorV1::Certificate)
    );
}

#[test]
fn prepare_barrier_verification_checks_structure_and_both_certificates() {
    let fixture = priced_fixture();
    let barrier = fixture.barrier(&fixture.ledger, &fixture.market, &BarrierSpecV1::new(1));
    assert_eq!(verify_priced_prepare_barrier_v1(&barrier), Ok(()));

    for leg in 0..2 {
        let mut forged = barrier.clone();
        crate::private_settlement::protocol::corrupt_quorum_signature_for_tests_v1(
            &mut forged.prepares[leg].quorum_signature,
            9,
        );
        assert_eq!(
            verify_priced_prepare_barrier_v1(&forged),
            Err(PricedProtocolErrorV1::Certificate)
        );
    }

    // A Commit aggregate in a Prepare slot signs another body.
    let mut commit_as_prepare = barrier.clone();
    commit_as_prepare.prepares[0].quorum_signature =
        fixture.commit(&barrier, 0, [0, 1, 2]).quorum_signature;
    assert_eq!(
        verify_priced_prepare_barrier_v1(&commit_as_prepare),
        Err(PricedProtocolErrorV1::Certificate)
    );

    // A structurally broken barrier is refused before any signature check.
    let mut wrong_digest = barrier.clone();
    wrong_digest.prepared_bundle_digest = Hash::new(b"another prepared digest");
    assert_eq!(
        verify_priced_prepare_barrier_v1(&wrong_digest),
        Err(PricedProtocolErrorV1::Barrier)
    );
}

#[test]
fn commit_certificate_is_bound_to_the_registered_barrier() {
    let fixture = priced_fixture();
    let barrier = fixture.barrier(&fixture.ledger, &fixture.market, &BarrierSpecV1::new(1));
    let other = fixture.barrier(&fixture.ledger, &fixture.market, &BarrierSpecV1::new(2));

    for leg in 0..2_usize {
        let certificate = fixture.commit(&barrier, leg, [1, 2, 3]);
        assert_eq!(
            verify_priced_commit_certificate_v1(&barrier, &certificate),
            Ok(u8::try_from(leg).expect("ordinal"))
        );
        // The same committee's certificate for another bundle.
        assert_eq!(
            verify_priced_commit_certificate_v1(&other, &certificate),
            Err(PricedProtocolErrorV1::Binding)
        );
    }
    // A Prepare certificate is not a Commit certificate.
    assert_eq!(
        verify_priced_commit_certificate_v1(&barrier, &barrier.prepares[0]),
        Err(PricedProtocolErrorV1::Binding)
    );
    // A valid aggregate presented under the other leg's ordinal.
    let mut relabelled = fixture.commit(&barrier, 0, [0, 1, 2]);
    relabelled.body.leg_ordinal = 1;
    relabelled.authority_catalog_index = 1;
    assert_eq!(
        verify_priced_commit_certificate_v1(&barrier, &relabelled),
        Err(PricedProtocolErrorV1::Binding)
    );
}

// ---------------------------------------------------------------------------
// Proof seam
// ---------------------------------------------------------------------------

#[test]
fn the_linked_apx1_adapter_refuses_a_probe_digest_and_a_probe_wire() {
    let fixture = priced_fixture();
    let barrier = fixture.barrier(&fixture.ledger, &fixture.market, &BarrierSpecV1::new(1));
    let manifest = &barrier.manifest;
    let adapter = Apx1PrivateSwapProofSystemV1;
    // The fixture statement resolves under APX1, but its certified digest is
    // the PROBE digest, not the APX1 public-input digest.
    let resolved = adapter
        .resolve_statement(&manifest.swap_statement, &fixture.market.config)
        .expect("the fixture statement resolves under APX1");
    let apx1 = adapter.statement_digest(&resolved).expect("APX1 digest");
    assert_ne!(apx1, manifest.swap_statement_digest);
    assert_eq!(
        check_private_swap_statement_digest_v1(
            &adapter,
            &manifest.swap_statement,
            &fixture.market.config,
            &manifest.swap_statement_digest,
        ),
        Err(PrivateSwapProofErrorV1::Statement)
    );
    assert_eq!(
        check_private_swap_statement_digest_v1(
            &adapter,
            &manifest.swap_statement,
            &fixture.market.config,
            &apx1,
        ),
        Ok(())
    );
    // An invalid statement does not resolve: its rank moves against the
    // direction.
    let mut backwards = manifest.swap_statement;
    backwards.new_active_rank = backwards.old.active_rank + 1;
    assert_eq!(
        adapter
            .resolve_statement(&backwards, &fixture.market.config)
            .err(),
        Some(PrivateSwapProofErrorV1::Statement)
    );
    // The PROBE wire is not an APX1 wire: refused at the length check.
    assert_eq!(
        verify_private_swap_proof_v1(
            &adapter,
            &manifest.swap_statement,
            &fixture.market.config,
            PROBE_PROOF_V1,
        ),
        Err(PrivateSwapProofErrorV1::Proof)
    );
    // The production registration entry links the adapter: it refuses the
    // PROBE-certified barrier that the probe-backed entry accepts.
    assert_eq!(
        plan_priced_prepare_registration_v1(
            &fixture.ledger,
            &fixture.context((CONTEXT_HEIGHT, 0)),
            &fixture.admission(),
            &fixture.sponsor,
            &barrier,
        ),
        Err(PrivateSwapLedgerErrorV1::Statement)
    );
    assert!(matches!(
        registration_plan(&fixture, &fixture.ledger, (CONTEXT_HEIGHT, 0), &barrier),
        Ok(Some(_))
    ));
}

#[test]
fn probe_seam_recomputes_the_statement_digest_and_bounds_the_proof_wire() {
    // PROBE proof system: exercises the seam's control flow, not a proof.
    let fixture = priced_fixture();
    let barrier = fixture.barrier(&fixture.ledger, &fixture.market, &BarrierSpecV1::new(1));
    let statement = barrier.manifest.swap_statement;
    let config = fixture.market.config;
    let digest = barrier.manifest.swap_statement_digest;
    let probe = PrivateSwapProofProbeForTestV1::default();

    assert_eq!(
        check_private_swap_statement_digest_v1(&probe, &statement, &config, &digest),
        Ok(())
    );
    assert_eq!((probe.resolved.get(), probe.digests.get()), (1, 1));

    // Every statement field moves the digest.
    let mut moved_root = statement;
    moved_root.new_root = SwapBookRootV1::new([0x7E; 32]);
    let mut moved_expiry = statement;
    moved_expiry.expiry_height += 1;
    let mut moved_slot = statement;
    moved_slot.paying.memo[0] ^= 1;
    for changed in [moved_root, moved_expiry, moved_slot] {
        assert_eq!(
            check_private_swap_statement_digest_v1(&probe, &changed, &config, &digest),
            Err(PrivateSwapProofErrorV1::Statement)
        );
    }
    assert_eq!(
        check_private_swap_statement_digest_v1(
            &probe,
            &statement,
            &config,
            &SwapStatementDigestV1::new([0x48; 48])
        ),
        Err(PrivateSwapProofErrorV1::Statement)
    );
    // Another pool's configuration does not resolve the statement.
    assert_eq!(
        check_private_swap_statement_digest_v1(
            &probe,
            &statement,
            &fixture.other_market.config,
            &digest
        ),
        Err(PrivateSwapProofErrorV1::Statement)
    );

    assert_eq!(
        verify_private_swap_proof_v1(&probe, &statement, &config, PROBE_PROOF_V1),
        Ok(digest)
    );
    assert_eq!(probe.verified.get(), 1);
    // A wire that is not exactly the bound length never reaches the verifier.
    let mut long = PROBE_PROOF_V1.to_vec();
    long.push(0);
    for wire in [&PROBE_PROOF_V1[1..], long.as_slice()] {
        assert_eq!(
            verify_private_swap_proof_v1(&probe, &statement, &config, wire),
            Err(PrivateSwapProofErrorV1::Proof)
        );
    }
    assert_eq!(probe.verified.get(), 1);
    let mut wrong = PROBE_PROOF_V1.to_vec();
    wrong[0] ^= 1;
    assert_eq!(
        verify_private_swap_proof_v1(&probe, &statement, &config, &wrong),
        Err(PrivateSwapProofErrorV1::Proof)
    );
    probe.refuse_resolution.set(true);
    assert_eq!(
        verify_private_swap_proof_v1(&probe, &statement, &config, PROBE_PROOF_V1),
        Err(PrivateSwapProofErrorV1::Statement)
    );
}

// ---------------------------------------------------------------------------
// Swap pools
// ---------------------------------------------------------------------------

#[test]
fn pool_registration_derives_the_identifier_and_checks_both_bindings() {
    let fixture = priced_fixture();
    let market = &fixture.market;
    let record = &fixture.ledger.swap_pools[&market.config.pool_id];
    assert_eq!(record.owner, market.owner);
    assert_eq!(record.config, market.config);
    assert_eq!(record.config_digest, market.config.digest());
    assert_eq!(record.initial_head, market.initial_head);
    assert_eq!(record.head, market.initial_head);
    assert_eq!(
        fixture.ledger.events[0],
        PrivateSwapEventV1::PoolRegistered {
            pool_id: market.config.pool_id,
            config_digest: market.config.digest(),
            head: market.initial_head,
        }
    );
    assert!(fixture.ledger.transitions.is_empty());

    let plan = |ledger: &TestLedgerV1, height: u64, owner: &AccountId, market: &MarketV1| {
        plan_private_swap_pool_registration_v1(
            ledger,
            &fixture.context((height, 0)),
            owner,
            &market.registration(),
        )
        .map(|_| ())
    };
    // A fresh nonce over governed pools registers.
    let mut fresh = market.clone();
    fresh.creation_nonce = [0x35; 32];
    fresh.config.pool_id =
        private_swap_pool_id_v1(&fixture.network_id, &fresh.owner, &fresh.creation_nonce)
            .expect("pool id");
    assert_eq!(plan(&fixture.ledger, 7, &fresh.owner, &fresh), Ok(()));

    // The identifier is taken, or belongs to another owner or network.
    assert_eq!(
        plan(&fixture.ledger, 7, &market.owner, market),
        Err(PrivateSwapLedgerErrorV1::Pool)
    );
    assert_eq!(
        plan(&fixture.ledger, 7, &account(0x62), &fresh),
        Err(PrivateSwapLedgerErrorV1::Pool)
    );

    // The configuration must be the first selected profile.
    let reconfigure = |change: &dyn Fn(&mut SwapPoolConfigV1)| {
        let mut changed = fresh.clone();
        change(&mut changed.config);
        changed
    };
    for changed in [
        reconfigure(&|config| config.depth = 5),
        reconfigure(&|config| config.max_visits = 5),
        reconfigure(&|config| config.fee_pips = 1_000_000),
        reconfigure(&|config| config.bin_step = 0),
        reconfigure(&|config| config.quote = config.base),
    ] {
        assert_eq!(
            plan(&fixture.ledger, 7, &changed.owner, &changed),
            Err(PrivateSwapLedgerErrorV1::Pool)
        );
    }
    // The reference arithmetic also bounds the geometric price of both array
    // endpoints (at most 20 000): with a 10% step the largest admitted
    // |bin id| is 103. The data model's shape check admits all four arrays.
    for (first_bin_id, admitted) in [(40, true), (41, false), (-103, true), (-104, false)] {
        let changed = reconfigure(&|config| {
            config.bin_step = 100_000;
            config.first_bin_id = first_bin_id;
        });
        assert_eq!(changed.config.validate(), Ok(()));
        assert_eq!(
            plan(&fixture.ledger, 7, &changed.owner, &changed),
            if admitted {
                Ok(())
            } else {
                Err(PrivateSwapLedgerErrorV1::Pool)
            },
            "first bin id {first_bin_id}"
        );
    }
    let mut bad_head = fresh.clone();
    bad_head.initial_head.active_rank = 64;
    assert_eq!(
        plan(&fixture.ledger, 7, &bad_head.owner, &bad_head),
        Err(PrivateSwapLedgerErrorV1::Pool)
    );

    // Each side must name an active route and a governed note pool with the
    // configured asset binding, at the execution height.
    for changed in [
        reconfigure(&|config| config.base.note_pool_id = PrivacyPoolIdV1::new([0xEE; 32])),
        reconfigure(&|config| config.quote.asset_binding_commitment = Hash::new(b"other asset")),
    ] {
        assert_eq!(
            plan(&fixture.ledger, 7, &changed.owner, &changed),
            Err(PrivateSwapLedgerErrorV1::NotePool)
        );
    }
    let mut closed_route = fixture.ledger.clone();
    closed_route.native_routes.remove(&fresh.sides[1].route);
    assert_eq!(
        plan(&closed_route, 7, &fresh.owner, &fresh),
        Err(PrivateSwapLedgerErrorV1::NotePool)
    );
    // Governance activates at height 5 and retires at height 500.
    for height in [0, 4, 500] {
        assert_eq!(
            plan(&fixture.ledger, height, &fresh.owner, &fresh),
            Err(PrivateSwapLedgerErrorV1::NotePool)
        );
    }
    assert_eq!(plan(&fixture.ledger, 499, &fresh.owner, &fresh), Ok(()));
}

#[test]
fn lp_update_is_a_compare_and_set_on_the_exact_head() {
    let fixture = priced_fixture();
    let market = &fixture.market;
    let pool_id = market.config.pool_id;
    let mut ledger = fixture.ledger.clone();
    let update = |expected: SwapPoolHeadV1, rank: u32, root: u8| {
        UpdatePrivateSwapPoolV1::new(
            pool_id,
            market.config.digest(),
            expected,
            rank,
            SwapBookRootV1::new([root; 32]),
        )
    };
    let transaction = Hash::new(b"lp update transaction");
    let plan = |ledger: &TestLedgerV1, owner: &AccountId, update: &UpdatePrivateSwapPoolV1| {
        plan_private_swap_pool_update_v1(
            ledger,
            &fixture.context((7, 2)),
            owner,
            transaction,
            update,
        )
    };

    let first = update(market.initial_head, 12, 0x31);
    let applied = plan(&ledger, &market.owner, &first).expect("update plans");
    let successor = SwapPoolHeadV1 {
        epoch: 1,
        active_rank: 12,
        root: SwapBookRootV1::new([0x31; 32]),
    };
    assert_eq!(applied.record.head, successor);
    assert_eq!(applied.record.initial_head, market.initial_head);
    assert_eq!(
        applied.transition,
        SwapTransitionRecordV1 {
            old: market.initial_head,
            new: successor,
            position: LedgerPositionV1 {
                height: 7,
                transaction_index: 2
            },
            cause: SwapTransitionCauseV1::LpUpdate { transaction },
        }
    );
    assert_eq!(
        applied.transition_key,
        SwapTransitionKeyV1 {
            pool_id,
            old_epoch: 0
        }
    );
    ledger.apply_pool_update(applied);
    ledger.validate(&fixture.network_id).expect("updated state");

    // The same update from the same head loses; a second writer must re-read.
    assert_eq!(
        plan(&ledger, &market.owner, &first).map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::Head)
    );
    // Every field of the expected head is compared.
    for stale in [
        SwapPoolHeadV1 {
            epoch: 0,
            ..successor
        },
        SwapPoolHeadV1 {
            active_rank: 11,
            ..successor
        },
        SwapPoolHeadV1 {
            root: SwapBookRootV1::new([0x32; 32]),
            ..successor
        },
    ] {
        assert_eq!(
            plan(&ledger, &market.owner, &update(stale, 13, 0x33)).map(|_| ()),
            Err(PrivateSwapLedgerErrorV1::Head)
        );
    }
    // Only the owner, only this pool's configuration, only a valid book.
    assert_eq!(
        plan(&ledger, &account(0x62), &update(successor, 13, 0x33)).map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::Authority)
    );
    let mut other_config = update(successor, 13, 0x33);
    other_config.config_digest = fixture.other_market.config.digest();
    assert_eq!(
        plan(&ledger, &market.owner, &other_config).map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::Pool)
    );
    let mut unknown = update(successor, 13, 0x33);
    unknown.pool_id = SwapPoolIdV1::new([0x77; 32]);
    assert_eq!(
        plan(&ledger, &market.owner, &unknown).map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::Pool)
    );
    for (rank, root) in [(64, 0x33), (13, 0x00)] {
        assert_eq!(
            plan(&ledger, &market.owner, &update(successor, rank, root)).map(|_| ()),
            Err(PrivateSwapLedgerErrorV1::Head)
        );
    }
    // An update that keeps the book still advances the epoch.
    let unchanged = plan(&ledger, &market.owner, &update(successor, 12, 0x31)).expect("no-op");
    assert_eq!(unchanged.record.head.epoch, 2);
    ledger.apply_pool_update(unchanged);
    ledger.validate(&fixture.network_id).expect("twice updated");
    assert_eq!(ledger.transitions.len(), 2);
}

#[test]
fn lp_update_and_registration_exclude_each_other() {
    let fixture = priced_fixture();
    let market = &fixture.market;

    // Registered first: the LP cannot move the book under the registration.
    let mut ledger = fixture.ledger.clone();
    let barrier = fixture.barrier(&ledger, market, &BarrierSpecV1::new(1));
    assert_eq!(ledger.register(&fixture, (10, 0), &barrier), Ok(true));
    assert_eq!(
        ledger.update_pool(&fixture, (10, 1), market, 12, 0x31),
        Err(PrivateSwapLedgerErrorV1::PoolLocked)
    );
    // Another pool of the same owner is unaffected.
    assert_eq!(
        ledger.update_pool(&fixture, (10, 2), &fixture.other_market, 12, 0x31),
        Ok(())
    );

    // Updated first: a barrier certified against the old head cannot register.
    let mut ledger = fixture.ledger.clone();
    assert_eq!(
        ledger.update_pool(&fixture, (10, 0), market, 11, 0x31),
        Ok(())
    );
    assert_eq!(
        ledger.register(&fixture, (10, 1), &barrier),
        Err(PrivateSwapLedgerErrorV1::Head)
    );
    // A barrier certified against the new head registers.
    let rebuilt = fixture.barrier(&ledger, market, &BarrierSpecV1::new(1));
    assert_eq!(ledger.register(&fixture, (10, 2), &rebuilt), Ok(true));
    ledger.validate(&fixture.network_id).expect("registered");
}

// ---------------------------------------------------------------------------
// Registration
// ---------------------------------------------------------------------------

#[test]
fn the_lock_set_is_four_nullifiers_six_outputs_and_six_recipients() {
    let fixture = priced_fixture();
    let barrier = fixture.barrier(&fixture.ledger, &fixture.market, &BarrierSpecV1::new(1));
    let records = priced_staged_lock_records_v1(&barrier).expect("lock rows");
    assert_eq!(records.len(), PRICED_SETTLEMENT_RESOURCE_LOCKS_V1);
    // No row locks a note pool's head: completion appends to whatever head is current.
    let mut kinds = [0_usize; 4];
    for (key, record) in &records {
        let leg = match key {
            PrivateSettlementStagedLockKeyV1::Bundle(_) => panic!("a priced bundle has no row"),
            PrivateSettlementStagedLockKeyV1::AccountLock(_) => {
                panic!("a priced bundle pins no funding lock")
            }
            PrivateSettlementStagedLockKeyV1::Nullifier(key) => {
                kinds[1] += 1;
                barrier
                    .deltas
                    .iter()
                    .position(|delta| delta.nullifiers.contains(&key.nullifier))
                    .expect("nullifier belongs to a leg")
            }
            PrivateSettlementStagedLockKeyV1::Output(key) => {
                kinds[2] += 1;
                barrier
                    .deltas
                    .iter()
                    .position(|delta| {
                        delta.pool_id == key.pool.pool_id
                            && delta.output_commitments.contains(&key.commitment)
                    })
                    .expect("output belongs to a leg")
            }
            PrivateSettlementStagedLockKeyV1::Recipient(recipient) => {
                kinds[3] += 1;
                barrier
                    .deltas
                    .iter()
                    .position(|delta| {
                        delta
                            .encrypted_outputs
                            .iter()
                            .any(|output| output.recipient == *recipient)
                    })
                    .expect("recipient belongs to a leg")
            }
        };
        assert_eq!(
            record,
            &PrivateSettlementStagedLockRecordV1::Resource {
                bundle_id: barrier.manifest.intent.bundle_id.0,
                prepared_bundle_digest: barrier.prepared_bundle_digest,
                leg_ordinal: u8::try_from(leg).expect("ordinal"),
            }
        );
    }
    assert_eq!(kinds, [0, 4, 6, 6]);

    // Two legs that would lock the same recipient are refused.
    let mut colliding = barrier.clone();
    colliding.deltas[1].encrypted_outputs[0].recipient =
        colliding.deltas[0].encrypted_outputs[0].recipient;
    assert_eq!(
        priced_staged_lock_records_v1(&colliding),
        Err(PrivateSwapLedgerErrorV1::Conflict)
    );
}

#[test]
fn registration_takes_exactly_its_locks_and_a_retry_is_a_no_op() {
    let fixture = priced_fixture();
    let market = &fixture.market;
    let mut ledger = fixture.ledger.clone();
    let before = ledger.clone();
    let barrier = fixture.barrier(&ledger, market, &BarrierSpecV1::new(1));
    let bundle_id = barrier.manifest.intent.bundle_id;

    assert_eq!(ledger.register(&fixture, (11, 4), &barrier), Ok(true));
    let registration = ledger.registration(&barrier).clone();
    assert_eq!(registration.barrier, barrier);
    assert_eq!(
        registration.registered_at,
        LedgerPositionV1 {
            height: 11,
            transaction_index: 4
        }
    );
    assert_eq!(registration.recorded, [None, None]);
    assert_eq!(
        registration.note_policy_revisions,
        [0, 1].map(|index| ledger.notes.governance[&market.sides[index].key()].governance_digest)
    );
    assert_eq!(
        ledger.notes.staged_locks,
        priced_staged_lock_records_v1(&barrier).expect("lock rows")
    );
    assert_eq!(
        ledger.head_locks,
        BTreeMap::from([(
            market.config.pool_id,
            SwapHeadLockV1 {
                predecessor: market.initial_head,
                bundle_id,
                prepared_digest: barrier.prepared_bundle_digest,
            }
        )])
    );
    assert_eq!(
        ledger.events.last(),
        Some(&PrivateSwapEventV1::PrepareRegistered {
            bundle_id,
            prepared_bundle_digest: barrier.prepared_bundle_digest,
            pool_id: market.config.pool_id,
            expiry_height: EXPIRY_HEIGHT,
        })
    );
    // Nothing of value moved: notes, replay tables and both pools are as before.
    assert_eq!(ledger.notes.pools, before.notes.pools);
    assert_eq!(ledger.notes.roots, before.notes.roots);
    assert!(ledger.notes.nullifiers.is_empty() && ledger.notes.outputs.is_empty());
    assert_eq!(ledger.swap_pools, before.swap_pools);
    assert!(ledger.transitions.is_empty());
    ledger.validate(&fixture.network_id).expect("registered");

    // The same barrier again, and the same barrier certified by other signer
    // subsets, change nothing: the stored certificates are kept.
    let registered = ledger.clone();
    assert_eq!(ledger.register(&fixture, (12, 0), &barrier), Ok(false));
    let (manifest, deltas) = fixture.manifest(&before, market, &BarrierSpecV1::new(1));
    let recertified = fixture.seal(market, manifest, deltas, [1, 2, 3]);
    assert_ne!(recertified.prepares, barrier.prepares);
    assert_eq!(
        recertified.prepared_bundle_digest,
        barrier.prepared_bundle_digest
    );
    assert_eq!(ledger.register(&fixture, (12, 1), &recertified), Ok(false));
    assert!(ledger == registered);

    // A retry whose certificates do not verify is refused, not treated as equivalent.
    let mut forged = recertified.clone();
    crate::private_settlement::protocol::corrupt_quorum_signature_for_tests_v1(
        &mut forged.prepares[1].quorum_signature,
        3,
    );
    assert_eq!(
        ledger.register(&fixture, (12, 2), &forged),
        Err(PrivateSwapLedgerErrorV1::Certificate)
    );
    // A retry after the stored lock set was damaged is refused.
    let mut damaged = ledger.clone();
    let first_lock = damaged
        .notes
        .staged_locks
        .keys()
        .next()
        .cloned()
        .expect("a lock row");
    damaged.notes.staged_locks.remove(&first_lock);
    assert_eq!(
        damaged.register(&fixture, (12, 3), &barrier),
        Err(PrivateSwapLedgerErrorV1::LockSet)
    );
    assert!(ledger == registered);
}

#[test]
fn registration_refuses_every_misbound_barrier() {
    let fixture = priced_fixture();
    let market = &fixture.market;
    let ledger = &fixture.ledger;
    let spec = BarrierSpecV1::new(1);
    let barrier = fixture.barrier(ledger, market, &spec);
    let at = (CONTEXT_HEIGHT, 0);
    assert!(matches!(
        registration_plan(&fixture, ledger, at, &barrier),
        Ok(Some(_))
    ));

    // Another network, and a signer who is not the intent sponsor.
    let mut other_network = fixture.context(at);
    other_network.network_id = NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"another network")),
    );
    let plan_with = |context: &PricedExecutionContextV1,
                     admission: &PricedAdmissionV1<'_>,
                     sponsor: &AccountId,
                     barrier: &PricedPrepareBarrierV1| {
        plan_priced_prepare_registration_with_proof_system_v1(
            ledger,
            context,
            admission,
            &PrivateSwapProofProbeForTestV1::default(),
            sponsor,
            barrier,
        )
        .map(|_| ())
    };
    assert_eq!(
        plan_with(
            &other_network,
            &fixture.admission(),
            &fixture.sponsor,
            &barrier
        ),
        Err(PrivateSwapLedgerErrorV1::Network)
    );
    assert_eq!(
        plan_with(
            &fixture.context(at),
            &fixture.admission(),
            &account(0x62),
            &barrier
        ),
        Err(PrivateSwapLedgerErrorV1::Authority)
    );

    // The committed admission window: context <= H <= expiry, bounded span,
    // and the drain deadline of a pending policy change.
    for height in [CONTEXT_HEIGHT - 1, EXPIRY_HEIGHT + 1] {
        assert_eq!(
            registration_plan(&fixture, ledger, (height, 0), &barrier).map(|_| ()),
            Err(PrivateSwapLedgerErrorV1::Height)
        );
    }
    assert!(matches!(
        registration_plan(&fixture, ledger, (EXPIRY_HEIGHT, 0), &barrier),
        Ok(Some(_))
    ));
    let mut short = fixture.limits;
    short.max_expiry_blocks = EXPIRY_HEIGHT - CONTEXT_HEIGHT - 1;
    assert_eq!(
        plan_with(
            &fixture.context(at),
            &PricedAdmissionV1 {
                limits: &short,
                exclusive_deadline: None
            },
            &fixture.sponsor,
            &barrier
        ),
        Err(PrivateSwapLedgerErrorV1::Height)
    );
    assert_eq!(
        plan_with(
            &fixture.context(at),
            &PricedAdmissionV1 {
                limits: &fixture.limits,
                exclusive_deadline: Some(EXPIRY_HEIGHT)
            },
            &fixture.sponsor,
            &barrier
        ),
        Err(PrivateSwapLedgerErrorV1::Height)
    );
    assert_eq!(
        plan_with(
            &fixture.context(at),
            &PricedAdmissionV1 {
                limits: &fixture.limits,
                exclusive_deadline: Some(EXPIRY_HEIGHT + 1)
            },
            &fixture.sponsor,
            &barrier
        ),
        Ok(())
    );

    // A substituted swap-statement digest, certified by the committees: the
    // ledger recomputes S and refuses.
    let (mut manifest, deltas) = fixture.manifest(ledger, market, &spec);
    manifest.swap_statement_digest = SwapStatementDigestV1::new([0x48; 48]);
    let substituted = fixture.seal(market, manifest, deltas, [0, 1, 2]);
    assert_eq!(
        registration_plan(&fixture, ledger, at, &substituted).map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::Statement)
    );

    // A well-formed, certified bundle whose roles do not match the pool's
    // sides: quote input paid from the base asset's note pool.
    let misaligned = fixture.barrier(
        ledger,
        market,
        &BarrierSpecV1 {
            direction: SwapDirectionV1::QuoteIn,
            new_active_rank: 12,
            paying_ordinal: Some(0),
            ..spec
        },
    );
    assert_eq!(
        registration_plan(&fixture, ledger, at, &misaligned).map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::Barrier)
    );
    // The aligned quote-input bundle registers.
    let quote_in = fixture.barrier(
        ledger,
        market,
        &BarrierSpecV1 {
            direction: SwapDirectionV1::QuoteIn,
            new_active_rank: 12,
            ..spec
        },
    );
    assert!(matches!(
        registration_plan(&fixture, ledger, at, &quote_in),
        Ok(Some(_))
    ));
    // More visits than the pool admits.
    let too_far = fixture.barrier(
        ledger,
        market,
        &BarrierSpecV1 {
            new_active_rank: 5,
            ..spec
        },
    );
    assert_eq!(
        registration_plan(&fixture, ledger, at, &too_far).map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::Barrier)
    );

    // An unknown pool, a route that is not native, a committee that is not
    // the committed authority of its route.
    let mut without_pool = ledger.clone();
    without_pool.swap_pools.remove(&market.config.pool_id);
    assert_eq!(
        registration_plan(&fixture, &without_pool, at, &barrier).map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::Pool)
    );
    let mut closed_route = ledger.clone();
    closed_route.native_routes.remove(&market.sides[0].route);
    assert_eq!(
        registration_plan(&fixture, &closed_route, at, &barrier).map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::NotePool)
    );
    let mut other_committee = ledger.clone();
    let removed = fixture.authority(market, 1);
    other_committee.authorities.remove(&removed);
    assert_eq!(
        registration_plan(&fixture, &other_committee, at, &barrier).map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::CommitteeAuthority)
    );

    // Identifier separation: an ordinary terminal marker or lock under the
    // same identifier refuses the priced registration.
    let bundle_id = barrier.manifest.intent.bundle_id.0;
    let mut marked = ledger.clone();
    marked.notes.aborts.insert(
        bundle_id,
        PrivateSettlementAbortReceiptV1 {
            version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
            network_id: fixture.network_id,
            bundle_id,
            manifest_digest: Hash::new(b"ordinary manifest"),
            finalized_height: CONTEXT_HEIGHT,
            reason: PrivateSettlementAbortReasonV1::ParticipantRejected,
        },
    );
    assert_eq!(
        registration_plan(&fixture, &marked, at, &barrier).map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::Substitution)
    );

    // Replay and conflict keys of committed state.
    let delta = &barrier.deltas[0];
    let pool = market.sides[0].key();
    let reference = PrivateSettlementFinalizationReferenceV1 {
        bundle_id: Hash::new(b"another settlement"),
        receipt_digest: Hash::new(b"another receipt"),
        leg_ordinal: 0,
        finalized_height: 9,
    };
    let mut spent = ledger.clone();
    spent.notes.nullifiers.insert(
        PrivateSettlementNullifierKeyV1 {
            pool,
            nullifier: delta.nullifiers[1],
        },
        reference,
    );
    assert_eq!(
        registration_plan(&fixture, &spent, at, &barrier).map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::Conflict)
    );
    let mut used_recipient = ledger.clone();
    used_recipient
        .notes
        .recipient_index
        .insert(delta.encrypted_outputs[2].recipient, reference);
    assert_eq!(
        registration_plan(&fixture, &used_recipient, at, &barrier).map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::Conflict)
    );
    let mut locked = ledger.clone();
    locked.notes.staged_locks.insert(
        PrivateSettlementStagedLockKeyV1::Recipient(delta.encrypted_outputs[0].recipient),
        PrivateSettlementStagedLockRecordV1::Resource {
            bundle_id: Hash::new(b"another owner"),
            prepared_bundle_digest: Hash::new(b"another digest"),
            leg_ordinal: 0,
        },
    );
    assert_eq!(
        registration_plan(&fixture, &locked, at, &barrier).map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::Conflict)
    );
}

// ---------------------------------------------------------------------------
// Commit records and completion
// ---------------------------------------------------------------------------

#[test]
fn both_recording_orders_complete_in_one_step_and_the_first_record_moves_nothing() {
    let fixture = priced_fixture();
    let market = &fixture.market;
    let mut finals = Vec::new();
    for order in [[0_usize, 1], [1, 0]] {
        let mut ledger = fixture.ledger.clone();
        let barrier = fixture.barrier(&ledger, market, &BarrierSpecV1::new(1));
        let bundle_id = barrier.manifest.intent.bundle_id;
        assert_eq!(ledger.register(&fixture, (10, 1), &barrier), Ok(true));
        let certificates = [
            fixture.commit(&barrier, 0, [0, 1, 2]),
            fixture.commit(&barrier, 1, [1, 2, 3]),
        ];

        // First record: the certificate slot and one event, nothing else.
        let registered = ledger.clone();
        let first = order[0];
        assert_eq!(
            ledger.record(&fixture, (11, 0), &certificates[first]),
            Ok(false)
        );
        let mut expected = registered.clone();
        let first_record = PricedCommitRecordV1 {
            certificate: certificates[first].clone(),
            recorded_at: LedgerPositionV1 {
                height: 11,
                transaction_index: 0,
            },
        };
        match expected.bundles.get_mut(&bundle_id) {
            Some(PricedBundleStateV1::Registered(registration)) => {
                registration.recorded[first] = Some(first_record.clone());
            }
            other => panic!("unexpected bundle state: {other:?}"),
        }
        expected.events.push(PrivateSwapEventV1::CommitRecorded {
            bundle_id,
            leg_ordinal: u8::try_from(first).expect("ordinal"),
            body_digest: certificates[first].body.digest().expect("body digest"),
        });
        assert!(
            ledger == expected,
            "the first Commit record may change only its certificate slot"
        );
        ledger.validate(&fixture.network_id).expect("one recorded");

        // Second record: the whole settlement in one write set.
        let second = order[1];
        assert_eq!(
            ledger.record(&fixture, (12, 5), &certificates[second]),
            Ok(true)
        );
        let finalized_at = LedgerPositionV1 {
            height: 12,
            transaction_index: 5,
        };
        let receipt = match &ledger.bundles[&bundle_id] {
            PricedBundleStateV1::Completed(receipt) => receipt.clone(),
            other => panic!("unexpected bundle state: {other:?}"),
        };
        let receipt_digest = receipt.digest().expect("receipt digest");
        assert_eq!(receipt.barrier, barrier);
        assert_eq!(receipt.finalized_at, finalized_at);
        assert_eq!(receipt.commits[first], first_record);
        assert_eq!(receipt.commits[second].certificate, certificates[second]);
        assert_eq!(receipt.commits[second].recorded_at, finalized_at);
        let successor = SwapPoolHeadV1 {
            epoch: 1,
            active_rank: 8,
            root: SwapBookRootV1::new([0x41; 32]),
        };
        assert_eq!(receipt.successor, successor);

        // Both note frontiers advanced by appending each leg's outputs to its head.
        for (index, delta) in barrier.deltas.iter().enumerate() {
            let side = &market.sides[index];
            let key = side.key();
            let previous = &registered.notes.pools[&key];
            let derived = previous
                .successor(&delta.output_commitments)
                .expect("derived successor");
            assert_eq!((derived.epoch, derived.root), ledger.note_head(side));
            assert_eq!(derived.epoch, delta.anchor_epoch + 1);
            let reference = PrivateSettlementFinalizationReferenceV1 {
                bundle_id: bundle_id.0,
                receipt_digest,
                leg_ordinal: u8::try_from(index).expect("ordinal"),
                finalized_height: 12,
            };
            assert_eq!(
                ledger.notes.roots.get(&PrivateSettlementRootKeyV1 {
                    pool: key,
                    epoch: derived.epoch,
                    root: derived.root,
                }),
                Some(&PrivateSettlementRootProvenanceV1::Settlement(reference))
            );
            for nullifier in &delta.nullifiers {
                assert_eq!(
                    ledger
                        .notes
                        .nullifiers
                        .get(&PrivateSettlementNullifierKeyV1 {
                            pool: key,
                            nullifier: *nullifier,
                        }),
                    Some(&reference)
                );
            }
            for (commitment, output) in delta
                .output_commitments
                .iter()
                .zip(&delta.encrypted_outputs)
            {
                let record = &ledger.notes.outputs[&PrivateSettlementOutputKeyV1 {
                    pool: key,
                    commitment: *commitment,
                }];
                assert_eq!(record.reference, reference);
                assert_eq!(&record.encrypted_output, output);
                assert_eq!(
                    ledger.notes.recipient_index.get(&output.recipient),
                    Some(&reference)
                );
            }
        }
        assert_eq!(ledger.notes.nullifiers.len(), 4);
        assert_eq!(ledger.notes.outputs.len(), 6);
        assert_eq!(ledger.notes.recipient_index.len(), 6);

        // The pool head advanced once, with its cause; every lock is gone.
        assert_eq!(ledger.swap_pools[&market.config.pool_id].head, successor);
        assert_eq!(
            ledger.transitions,
            BTreeMap::from([(
                SwapTransitionKeyV1 {
                    pool_id: market.config.pool_id,
                    old_epoch: 0,
                },
                SwapTransitionRecordV1 {
                    old: market.initial_head,
                    new: successor,
                    position: finalized_at,
                    cause: SwapTransitionCauseV1::Settlement {
                        bundle_id,
                        receipt_digest,
                    },
                }
            )])
        );
        assert!(ledger.notes.staged_locks.is_empty());
        assert!(ledger.head_locks.is_empty());
        assert_eq!(priced_lock_rows(&ledger, &barrier), 0);
        assert_eq!(
            ledger.events[ledger.events.len() - 2..],
            [
                PrivateSwapEventV1::CommitRecorded {
                    bundle_id,
                    leg_ordinal: u8::try_from(second).expect("ordinal"),
                    body_digest: certificates[second].body.digest().expect("body digest"),
                },
                PrivateSwapEventV1::Completed {
                    bundle_id,
                    receipt_digest,
                    pool_id: market.config.pool_id,
                    successor,
                },
            ]
        );
        // The other market and the ordinary family saw nothing.
        assert_eq!(
            ledger.swap_pools[&fixture.other_market.config.pool_id],
            registered.swap_pools[&fixture.other_market.config.pool_id]
        );
        assert!(ledger.notes.receipts.is_empty() && ledger.notes.aborts.is_empty());
        ledger.validate(&fixture.network_id).expect("completed");

        // Terminal: nothing can be recorded, registered or released again.
        for certificate in &certificates {
            assert_eq!(
                ledger.record(&fixture, (13, 0), certificate),
                Err(PrivateSwapLedgerErrorV1::Terminal)
            );
        }
        assert_eq!(
            ledger.register(&fixture, (13, 1), &barrier),
            Err(PrivateSwapLedgerErrorV1::Terminal)
        );
        assert_eq!(
            ledger.release(&fixture, (EXPIRY_HEIGHT + 1, 0), &barrier),
            Err(PrivateSwapLedgerErrorV1::Terminal)
        );
        finals.push(ledger);
    }
    // Both orders reach the same notes and the same pool head.
    assert_eq!(finals[0].notes.pools, finals[1].notes.pools);
    assert_eq!(
        finals[0].swap_pools[&market.config.pool_id].head,
        finals[1].swap_pools[&market.config.pool_id].head
    );
}

#[test]
fn commit_records_are_refused_unless_they_complete_the_live_registration() {
    let fixture = priced_fixture();
    let market = &fixture.market;
    let mut ledger = fixture.ledger.clone();
    let barrier = fixture.barrier(&ledger, market, &BarrierSpecV1::new(1));
    let certificate = fixture.commit(&barrier, 0, [0, 1, 2]);

    // No registration yet.
    assert_eq!(
        ledger.record(&fixture, (11, 0), &certificate),
        Err(PrivateSwapLedgerErrorV1::Unknown)
    );
    assert_eq!(ledger.register(&fixture, (10, 3), &barrier), Ok(true));
    let registered = ledger.clone();

    // Not strictly after the registration's own position.
    for at in [(10, 3), (10, 2), (9, 9)] {
        assert_eq!(
            ledger.record(&fixture, at, &certificate),
            Err(PrivateSwapLedgerErrorV1::Height)
        );
    }
    // A forged aggregate, and a certificate over another statement.
    let mut forged = certificate.clone();
    crate::private_settlement::protocol::corrupt_quorum_signature_for_tests_v1(
        &mut forged.quorum_signature,
        0,
    );
    assert_eq!(
        ledger.record(&fixture, (11, 0), &forged),
        Err(PrivateSwapLedgerErrorV1::Certificate)
    );
    let mut other_statement = certificate.clone();
    other_statement.body.swap_statement_digest = SwapStatementDigestV1::new([0x48; 48]);
    assert_eq!(
        ledger.record(&fixture, (11, 0), &other_statement),
        Err(PrivateSwapLedgerErrorV1::Certificate)
    );
    assert_eq!(
        ledger.record(&fixture, (11, 0), &barrier.prepares[0]),
        Err(PrivateSwapLedgerErrorV1::Certificate)
    );
    // Another network's node refuses the same certificate.
    let mut other_network = fixture.context((11, 0));
    other_network.network_id = NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(Hash::new(b"another network")),
    );
    assert!(matches!(
        plan_priced_commit_record_v1(&ledger, &other_network, &certificate),
        Err(PrivateSwapLedgerErrorV1::Network)
    ));
    // A damaged lock set refuses the record.
    let mut damaged = ledger.clone();
    damaged.head_locks.clear();
    assert_eq!(
        damaged.record(&fixture, (11, 0), &certificate),
        Err(PrivateSwapLedgerErrorV1::LockSet)
    );
    assert!(ledger == registered, "refusals write nothing");

    // Same block as the registration, at a later index.
    assert_eq!(ledger.record(&fixture, (10, 4), &certificate), Ok(false));
    // The leg is recorded: neither the same nor another valid subset replaces it.
    for signers in [[0, 1, 2], [1, 2, 3]] {
        assert_eq!(
            ledger.record(&fixture, (11, 0), &fixture.commit(&barrier, 0, signers)),
            Err(PrivateSwapLedgerErrorV1::AlreadyRecorded)
        );
    }
    assert_eq!(
        ledger.registration(&barrier).recorded[0]
            .as_ref()
            .map(|record| &record.certificate),
        Some(&certificate)
    );
}

#[test]
fn a_refusal_while_planning_completion_keeps_the_first_record() {
    let fixture = priced_fixture();
    let market = &fixture.market;
    let mut ledger = fixture.ledger.clone();
    let barrier = fixture.barrier(&ledger, market, &BarrierSpecV1::new(1));
    assert_eq!(ledger.register(&fixture, (10, 0), &barrier), Ok(true));
    assert_eq!(
        ledger.record(&fixture, (11, 0), &fixture.commit(&barrier, 1, [0, 1, 2])),
        Ok(false)
    );
    let recorded = ledger.clone();
    let last = fixture.commit(&barrier, 0, [0, 1, 3]);
    let reference = PrivateSettlementFinalizationReferenceV1 {
        bundle_id: Hash::new(b"another settlement"),
        receipt_digest: Hash::new(b"another receipt"),
        leg_ordinal: 0,
        finalized_height: 9,
    };

    // A spent nullifier of the second leg: found while planning leg one,
    // after leg zero's writes were already planned.
    let mut spent = recorded.clone();
    spent.notes.nullifiers.insert(
        PrivateSettlementNullifierKeyV1 {
            pool: market.sides[1].key(),
            nullifier: barrier.deltas[1].nullifiers[0],
        },
        reference,
    );
    let injected = spent.clone();
    assert_eq!(
        spent.record(&fixture, (12, 0), &last),
        Err(PrivateSwapLedgerErrorV1::Conflict)
    );
    assert!(spent == injected, "a refused completion writes nothing");
    assert!(spent.registration(&barrier).recorded[1].is_some());

    // A successor of the pool head that already exists.
    let mut moved = recorded.clone();
    moved.transitions.insert(
        SwapTransitionKeyV1 {
            pool_id: market.config.pool_id,
            old_epoch: 0,
        },
        SwapTransitionRecordV1 {
            old: market.initial_head,
            new: market
                .initial_head
                .successor(3, SwapBookRootV1::new([9; 32]))
                .expect("head"),
            position: LedgerPositionV1 {
                height: 11,
                transaction_index: 7,
            },
            cause: SwapTransitionCauseV1::LpUpdate {
                transaction: Hash::new(b"injected"),
            },
        },
    );
    assert_eq!(
        moved.record(&fixture, (12, 0), &last),
        Err(PrivateSwapLedgerErrorV1::Head)
    );

    // A note pool whose governance revision is no longer the pinned one.
    let mut rotated = recorded.clone();
    let key = market.sides[0].key();
    let pinned = rotated.notes.governance[&key].governance_digest;
    let replacement = Hash::new(b"replacement governance digest");
    rotated
        .notes
        .governance
        .get_mut(&key)
        .expect("governance")
        .governance_digest = replacement;
    let pool = rotated.notes.pools[&key]
        .rotate_governance_digest(pinned, replacement)
        .expect("rotated pool");
    rotated.notes.pools.insert(key, pool);
    let injected = rotated.clone();
    assert_eq!(
        rotated.record(&fixture, (12, 0), &last),
        Err(PrivateSwapLedgerErrorV1::Governance)
    );
    assert!(rotated == injected, "a refused completion writes nothing");

    // Without the injected conflict the same certificate completes.
    let mut ledger = recorded;
    assert_eq!(ledger.record(&fixture, (12, 0), &last), Ok(true));
    ledger.validate(&fixture.network_id).expect("completed");
}

#[test]
fn of_two_bundles_on_one_head_only_one_can_ever_register() {
    let fixture = priced_fixture();
    let market = &fixture.market;
    let mut ledger = fixture.ledger.clone();
    let first = fixture.barrier(&ledger, market, &BarrierSpecV1::new(1));
    let second = fixture.barrier(&ledger, market, &BarrierSpecV1::new(2));
    assert_ne!(
        first.manifest.intent.bundle_id,
        second.manifest.intent.bundle_id
    );
    assert_eq!(
        first.manifest.intent.swap.predecessor,
        second.manifest.intent.swap.predecessor
    );

    assert_eq!(ledger.register(&fixture, (10, 0), &first), Ok(true));
    let held = ledger.clone();
    assert_eq!(
        ledger.register(&fixture, (10, 1), &second),
        Err(PrivateSwapLedgerErrorV1::PoolLocked)
    );
    // The loser cannot record a certificate either.
    assert_eq!(
        ledger.record(&fixture, (10, 2), &fixture.commit(&second, 0, [0, 1, 2])),
        Err(PrivateSwapLedgerErrorV1::Unknown)
    );
    assert!(ledger == held);

    // After the winner completes, the loser's predecessor has a successor.
    assert_eq!(
        ledger.record(&fixture, (11, 0), &fixture.commit(&first, 0, [0, 1, 2])),
        Ok(false)
    );
    assert_eq!(
        ledger.record(&fixture, (11, 1), &fixture.commit(&first, 1, [0, 1, 2])),
        Ok(true)
    );
    assert_eq!(
        ledger.register(&fixture, (12, 0), &second),
        Err(PrivateSwapLedgerErrorV1::Head)
    );
    // A bundle certified against the new heads registers.
    let next = fixture.barrier(&ledger, market, &BarrierSpecV1::new(2));
    assert_eq!(ledger.register(&fixture, (12, 1), &next), Ok(true));
    ledger
        .validate(&fixture.network_id)
        .expect("second registered");

    // Two swap pools over the same note pools: no row locks a note-pool head,
    // so bundles on both register at the same anchors and complete in either
    // order, each appending to the note heads the other left.
    let mut ledger = fixture.ledger.clone();
    let mut twin = market.clone();
    twin.creation_nonce = [0x36; 32];
    twin.config.pool_id =
        private_swap_pool_id_v1(&fixture.network_id, &twin.owner, &twin.creation_nonce)
            .expect("pool id");
    let plan = plan_private_swap_pool_registration_v1(
        &ledger,
        &fixture.context((7, 0)),
        &twin.owner,
        &twin.registration(),
    )
    .expect("twin pool registers");
    ledger.apply_pool_registration(plan);
    let on_twin = fixture.barrier(&ledger, &twin, &BarrierSpecV1::new(3));
    assert_eq!(ledger.register(&fixture, (10, 0), &first), Ok(true));
    assert_eq!(ledger.register(&fixture, (10, 1), &on_twin), Ok(true));
    ledger
        .validate(&fixture.network_id)
        .expect("both registered on shared note pools");
    let registered = ledger.clone();
    let mut heads = Vec::new();
    for order in [[&on_twin, &first], [&first, &on_twin]] {
        let mut ledger = registered.clone();
        for (offset, barrier) in order.into_iter().enumerate() {
            let index = u32::try_from(2 * offset).expect("index");
            assert_eq!(
                ledger.record(
                    &fixture,
                    (11, index),
                    &fixture.commit(barrier, 0, [0, 1, 2])
                ),
                Ok(false)
            );
            assert_eq!(
                ledger.record(
                    &fixture,
                    (11, index + 1),
                    &fixture.commit(barrier, 1, [0, 1, 2])
                ),
                Ok(true)
            );
        }
        assert!(ledger.notes.staged_locks.is_empty());
        ledger
            .validate(&fixture.network_id)
            .expect("both completed on shared note pools");
        let side = &market.sides[0];
        assert_eq!(ledger.note_head(side).0, registered.note_head(side).0 + 2);
        heads.push(ledger.note_head(side));
    }
    assert_ne!(
        heads[0], heads[1],
        "completion order decides the appended root"
    );
}

#[test]
fn note_pool_governance_rotates_only_after_the_registration_ends() {
    let fixture = priced_fixture();
    let market = &fixture.market;
    let mut ledger = fixture.ledger.clone();
    let barrier = fixture.barrier(&ledger, market, &BarrierSpecV1::new(1));
    let bundle_id = barrier.manifest.intent.bundle_id;
    assert_eq!(ledger.register(&fixture, (10, 0), &barrier), Ok(true));
    let key = market.sides[0].key();
    let current = ledger.notes.governance[&key].clone();
    let replacement_at = |height: u64| {
        let mut replacement = current.clone();
        replacement.audit_policy_digest = Hash::new(b"rotated audit policy");
        replacement.audit_key_epoch += 1;
        replacement.lifecycle.governance_revision += 1;
        replacement.lifecycle.activation_height = height;
        replacement.governance_digest = Hash::new(b"rotated restricted governance");
        replacement
    };

    // The registration's reserved note outputs exclude a policy rotation, so
    // a rotation can never precede the completion of a live registration.
    let held = ledger.clone();
    assert_eq!(
        ledger.rotate_note_pool_policy(current.governance_digest, replacement_at(11), 11),
        Err(PrivateSettlementGlobalStateErrorV1::Conflict)
    );
    assert!(ledger == held);

    // Completion releases the output rows, but a rotation of the pool later in the
    // completing block is refused, as after an ordinary receipt at that height.
    assert_eq!(
        ledger.record(&fixture, (12, 0), &fixture.commit(&barrier, 0, [0, 1, 2])),
        Ok(false)
    );
    assert_eq!(
        ledger.record(&fixture, (12, 1), &fixture.commit(&barrier, 1, [0, 1, 2])),
        Ok(true)
    );
    let completed = ledger.clone();
    assert_eq!(
        ledger.rotate_note_pool_policy(current.governance_digest, replacement_at(12), 12),
        Err(PrivateSettlementGlobalStateErrorV1::Governance)
    );
    assert!(ledger == completed);
    // The other note pool of the bundle is refused alike; a pool no priced
    // leg touched at this height is not (the ordinary planner decides it).
    let other_key = market.sides[1].key();
    assert!(priced_completion_on_note_pool_at_v1(
        ledger.bundles.values(),
        other_key,
        12
    ));
    assert!(!priced_completion_on_note_pool_at_v1(
        ledger.bundles.values(),
        key,
        13
    ));
    assert!(!priced_completion_on_note_pool_at_v1(
        ledger.bundles.values(),
        key,
        11
    ));

    // A state in which such a rotation did activate at the finalization
    // height is refused at restore: the pinned revision must be the one in
    // force when the legs applied.
    let mut same_height = ledger.clone();
    assert_eq!(
        same_height
            .notes
            .rotate_pool_policy(current.governance_digest, replacement_at(12), 12),
        Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
    );
    assert_eq!(
        same_height.validate(&fixture.network_id),
        Err(PrivateSwapRecoveryErrorV1::Receipt)
    );

    // One height later the rotation applies, and restore accepts it.
    let replacement = replacement_at(13);
    assert_eq!(
        ledger.rotate_note_pool_policy(current.governance_digest, replacement.clone(), 13),
        Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
    );
    ledger
        .validate(&fixture.network_id)
        .expect("completion, then rotation one height later");
    // A retry of the applied rotation changes nothing.
    let rotated = ledger.clone();
    assert_eq!(
        ledger.rotate_note_pool_policy(current.governance_digest, replacement.clone(), 13),
        Ok(PrivateSettlementGlobalStateOutcomeV1::Idempotent)
    );
    assert!(ledger == rotated);
    match &ledger.bundles[&bundle_id] {
        PricedBundleStateV1::Completed(receipt) => {
            assert_eq!(receipt.note_policy_revisions[0], current.governance_digest);
        }
        other => panic!("unexpected bundle state: {other:?}"),
    }

    // A receipt that claims the superseded revision at a later height, or a
    // revision the pool never had, is refused at restore.
    let mut later = ledger.clone();
    match later.bundles.get_mut(&bundle_id) {
        Some(PricedBundleStateV1::Completed(receipt)) => {
            receipt.note_policy_revisions[0] = Hash::new(b"a revision the pool never had");
        }
        other => panic!("unexpected bundle state: {other:?}"),
    }
    assert_eq!(
        later.validate(&fixture.network_id),
        Err(PrivateSwapRecoveryErrorV1::Receipt)
    );

    // A bundle certified under the superseded policy no longer applies; one
    // certified under the rotated policy registers and pins the new revision.
    let spec = BarrierSpecV1 {
        authority_context_height: 13,
        ..BarrierSpecV1::new(2)
    };
    let stale = fixture.barrier(&ledger, market, &spec);
    assert_eq!(
        ledger.register(&fixture, (13, 3), &stale),
        Err(PrivateSwapLedgerErrorV1::NotePool)
    );
    let mut rotated_market = market.clone();
    rotated_market.sides[0].audit_policy_digest = replacement.audit_policy_digest;
    rotated_market.sides[0].audit_key_epoch = replacement.audit_key_epoch;
    let fresh = fixture.barrier(&ledger, &rotated_market, &spec);
    assert_eq!(ledger.register(&fixture, (13, 4), &fresh), Ok(true));
    assert_eq!(
        ledger.registration(&fresh).note_policy_revisions[0],
        replacement.governance_digest
    );
    ledger
        .validate(&fixture.network_id)
        .expect("registered under the rotated policy");
}

// ---------------------------------------------------------------------------
// Expiry and release
// ---------------------------------------------------------------------------

#[test]
fn expiry_is_inclusive_for_registration_and_records_and_release_needs_a_later_height() {
    let fixture = priced_fixture();
    let market = &fixture.market;
    let expiry = 40;
    let spec = BarrierSpecV1 {
        expiry_height: expiry,
        ..BarrierSpecV1::new(1)
    };

    // Registration at the expiry height itself, one record in the same block.
    let mut ledger = fixture.ledger.clone();
    let before = ledger.clone();
    let barrier = fixture.barrier(&ledger, market, &spec);
    assert_eq!(
        ledger.register(&fixture, (expiry + 1, 0), &barrier),
        Err(PrivateSwapLedgerErrorV1::Height)
    );
    assert_eq!(ledger.register(&fixture, (expiry, 0), &barrier), Ok(true));
    let first = fixture.commit(&barrier, 0, [0, 1, 2]);
    let second = fixture.commit(&barrier, 1, [0, 1, 2]);
    assert_eq!(
        ledger.release(&fixture, (expiry, 1), &barrier),
        Err(PrivateSwapLedgerErrorV1::Height)
    );
    assert_eq!(ledger.record(&fixture, (expiry, 1), &first), Ok(false));
    assert_eq!(
        ledger.release(&fixture, (expiry, 2), &barrier),
        Err(PrivateSwapLedgerErrorV1::Height)
    );
    // One block later the second record is too late, even though it is valid.
    assert_eq!(
        ledger.record(&fixture, (expiry + 1, 0), &second),
        Err(PrivateSwapLedgerErrorV1::Height)
    );

    // Release must name the registered digest.
    let live = ledger.clone();
    assert_eq!(
        plan_priced_release_v1(
            &ledger,
            &fixture.context((expiry + 1, 0)),
            &barrier.manifest.intent.bundle_id,
            &Hash::new(b"another prepared digest"),
        )
        .map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::Substitution)
    );
    assert_eq!(
        plan_priced_release_v1(
            &ledger,
            &fixture.context((expiry + 1, 0)),
            &PricedBundleIdV1(Hash::new(b"unknown bundle")),
            &barrier.prepared_bundle_digest,
        )
        .map(|_| ()),
        Err(PrivateSwapLedgerErrorV1::Unknown)
    );
    assert!(ledger == live);

    assert_eq!(ledger.release(&fixture, (expiry + 1, 1), &barrier), Ok(()));
    let release = match &ledger.bundles[&barrier.manifest.intent.bundle_id] {
        PricedBundleStateV1::Released(release) => release.clone(),
        other => panic!("unexpected bundle state: {other:?}"),
    };
    assert_eq!(release.barrier, barrier);
    assert_eq!(
        release.released_at,
        LedgerPositionV1 {
            height: expiry + 1,
            transaction_index: 1
        }
    );
    // The certificate recorded before expiry is retained as evidence.
    assert_eq!(
        release.recorded[0]
            .as_ref()
            .map(|record| &record.certificate),
        Some(&first)
    );
    assert_eq!(release.recorded[1], None);
    // No value moved and every lock is gone.
    assert_eq!(ledger.notes, before.notes);
    assert_eq!(ledger.swap_pools, before.swap_pools);
    assert!(ledger.transitions.is_empty() && ledger.head_locks.is_empty());
    assert_eq!(
        ledger.events.last(),
        Some(&PrivateSwapEventV1::Released {
            bundle_id: barrier.manifest.intent.bundle_id,
            prepared_bundle_digest: barrier.prepared_bundle_digest,
        })
    );
    ledger.validate(&fixture.network_id).expect("released");

    // Terminal: no record, no second release, no new registration of it.
    assert_eq!(
        ledger.record(&fixture, (expiry + 1, 2), &second),
        Err(PrivateSwapLedgerErrorV1::Terminal)
    );
    assert_eq!(
        ledger.release(&fixture, (expiry + 2, 0), &barrier),
        Err(PrivateSwapLedgerErrorV1::Terminal)
    );
    // Past its expiry the barrier is outside the admission window as well.
    assert_eq!(
        ledger.register(&fixture, (expiry + 2, 1), &barrier),
        Err(PrivateSwapLedgerErrorV1::Height)
    );
    // The same heads serve the LP and a later bundle again.
    let mut updated = ledger.clone();
    assert_eq!(
        updated.update_pool(&fixture, (expiry + 2, 2), market, 12, 0x31),
        Ok(())
    );
    updated
        .validate(&fixture.network_id)
        .expect("updated after release");
    let later = fixture.barrier(
        &ledger,
        market,
        &BarrierSpecV1 {
            authority_context_height: expiry + 2,
            ..BarrierSpecV1::new(2)
        },
    );
    assert_eq!(ledger.register(&fixture, (expiry + 2, 2), &later), Ok(true));
    assert_eq!(
        ledger.update_pool(&fixture, (expiry + 2, 3), market, 12, 0x31),
        Err(PrivateSwapLedgerErrorV1::PoolLocked)
    );

    // Both records at the expiry height complete the settlement.
    let mut ledger = fixture.ledger.clone();
    assert_eq!(
        ledger.register(&fixture, (expiry - 1, 0), &barrier),
        Ok(true)
    );
    assert_eq!(ledger.record(&fixture, (expiry, 0), &second), Ok(false));
    assert_eq!(ledger.record(&fixture, (expiry, 1), &first), Ok(true));
    ledger
        .validate(&fixture.network_id)
        .expect("completed at expiry");
}

#[test]
fn release_removes_exactly_one_owners_locks() {
    let fixture = priced_fixture();
    let mut ledger = fixture.ledger.clone();
    let expiring = fixture.barrier(
        &ledger,
        &fixture.market,
        &BarrierSpecV1 {
            expiry_height: 40,
            ..BarrierSpecV1::new(1)
        },
    );
    let living = fixture.barrier(&ledger, &fixture.other_market, &BarrierSpecV1::new(2));
    assert_eq!(ledger.register(&fixture, (10, 0), &expiring), Ok(true));
    assert_eq!(ledger.register(&fixture, (10, 1), &living), Ok(true));
    assert_eq!(ledger.notes.staged_locks.len(), 32);
    assert_eq!(ledger.head_locks.len(), 2);
    ledger
        .validate(&fixture.network_id)
        .expect("two registered");

    // A release cannot be aimed at the live bundle.
    assert_eq!(
        ledger.release(&fixture, (41, 0), &living),
        Err(PrivateSwapLedgerErrorV1::Height)
    );
    assert_eq!(ledger.release(&fixture, (41, 1), &expiring), Ok(()));

    let living_rows = priced_staged_lock_records_v1(&living).expect("lock rows");
    assert_eq!(ledger.notes.staged_locks, living_rows);
    assert_eq!(priced_lock_rows(&ledger, &expiring), 0);
    assert_eq!(priced_lock_rows(&ledger, &living), 16);
    assert_eq!(
        ledger.head_locks.keys().copied().collect::<Vec<_>>(),
        vec![fixture.other_market.config.pool_id]
    );
    ledger.validate(&fixture.network_id).expect("one released");

    // The live bundle still completes.
    assert_eq!(
        ledger.record(&fixture, (41, 2), &fixture.commit(&living, 1, [0, 1, 2])),
        Ok(false)
    );
    assert_eq!(
        ledger.record(&fixture, (41, 3), &fixture.commit(&living, 0, [0, 1, 2])),
        Ok(true)
    );
    assert!(ledger.notes.staged_locks.is_empty());
    ledger
        .validate(&fixture.network_id)
        .expect("one released, one completed");
}

// ---------------------------------------------------------------------------
// Ordinary and priced settlements on shared note pools
// ---------------------------------------------------------------------------

fn ordinary_abort(
    fixture: &PricedCoreFixtureV1,
    bundle_id: Hash,
    height: u64,
) -> PrivateSettlementAbortReceiptV1 {
    PrivateSettlementAbortReceiptV1 {
        version: ATOMIC_PRIVATE_SETTLEMENT_VERSION_V1,
        network_id: fixture.network_id,
        bundle_id,
        manifest_digest: Hash::new(b"ordinary manifest digest"),
        finalized_height: height,
        reason: PrivateSettlementAbortReasonV1::ParticipantRejected,
    }
}

#[test]
fn ordinary_and_priced_bundles_on_one_note_pool_register_together_and_append_in_order() {
    let fixture = priced_fixture();
    let market = &fixture.market;
    let ordinary = &fixture.ordinary_receipt;
    let ordinary_barrier = prepare_barrier_from_receipt_v1(ordinary).expect("ordinary barrier");
    let priced = fixture.barrier(&fixture.ledger, market, &BarrierSpecV1::new(1));
    let priced_id = priced.manifest.intent.bundle_id;
    assert_ne!(priced_id.0, ordinary.manifest.bundle_id);

    // Neither family locks a note-pool head: both register at the same anchors.
    let mut registered = fixture.ledger.clone();
    assert_eq!(
        registered
            .notes
            .register_prepare(&ordinary_barrier, CONTEXT_HEIGHT),
        Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
    );
    assert_eq!(registered.register(&fixture, (10, 0), &priced), Ok(true));
    registered
        .validate(&fixture.network_id)
        .expect("both registered");

    // Ordinary first: the priced legs append to the heads it left.
    let mut ordinary_first = registered.clone();
    assert_eq!(
        ordinary_first.notes.apply_receipt(ordinary.clone(), 20),
        Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
    );
    ordinary_first
        .validate(&fixture.network_id)
        .expect("ordinary finalized, priced live");
    assert_eq!(
        ordinary_first.record(&fixture, (20, 3), &fixture.commit(&priced, 0, [0, 1, 2])),
        Ok(false)
    );
    assert_eq!(
        ordinary_first.record(&fixture, (20, 4), &fixture.commit(&priced, 1, [0, 1, 2])),
        Ok(true)
    );

    // Priced first: the ordinary legs append to the heads it left.
    let mut priced_first = registered.clone();
    assert_eq!(
        priced_first.record(&fixture, (11, 0), &fixture.commit(&priced, 0, [0, 1, 2])),
        Ok(false)
    );
    assert_eq!(
        priced_first.record(&fixture, (11, 1), &fixture.commit(&priced, 1, [0, 1, 2])),
        Ok(true)
    );
    priced_first
        .validate(&fixture.network_id)
        .expect("priced completed, ordinary live");
    assert_eq!(
        priced_first.notes.apply_receipt(ordinary.clone(), 20),
        Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
    );

    for (ledger, ordinary_leads) in [(&ordinary_first, true), (&priced_first, false)] {
        ledger
            .validate(&fixture.network_id)
            .expect("both finalized");
        assert!(ledger.notes.staged_locks.is_empty());
        for (index, side) in market.sides.iter().enumerate() {
            let (ordinary_outputs, priced_outputs) = (
                &ordinary.legs[index].delta.output_commitments,
                &priced.deltas[index].output_commitments,
            );
            let outputs: Vec<_> = if ordinary_leads {
                ordinary_outputs
                    .iter()
                    .chain(priced_outputs)
                    .copied()
                    .collect()
            } else {
                priced_outputs
                    .iter()
                    .chain(ordinary_outputs)
                    .copied()
                    .collect()
            };
            let origin = &fixture.ledger.notes.pools[&side.key()];
            let appended = origin.successor(&outputs).expect("appended frontier");
            assert_eq!(
                ledger.note_head(side),
                (origin.epoch() + 2, appended.epoch_and_root_for_tests_v1().1),
                "leg {index}, ordinary first: {ordinary_leads}"
            );
        }
    }
    assert_ne!(
        ordinary_first.note_head(&market.sides[0]),
        priced_first.note_head(&market.sides[0]),
        "block order decides the appended root"
    );

    // No ordinary carrier finalizes or aborts against the priced identifier.
    let mut ledger = fixture.ledger.clone();
    assert_eq!(ledger.register(&fixture, (10, 0), &priced), Ok(true));
    let held = ledger.clone();
    assert_eq!(
        ledger.notes.apply_receipt(ordinary.clone(), 20),
        Err(PrivateSettlementGlobalStateErrorV1::MissingPrepareLock)
    );
    assert_eq!(
        ledger
            .notes
            .apply_abort(ordinary_abort(&fixture, priced_id.0, 20), 20),
        Err(PrivateSettlementGlobalStateErrorV1::Substitution)
    );
    assert!(ledger == held);
}

#[test]
fn both_families_finalize_side_by_side_and_every_reference_resolves_to_one_family() {
    let fixture = priced_fixture();
    let ordinary = &fixture.ordinary_receipt;
    let ordinary_barrier = prepare_barrier_from_receipt_v1(ordinary).expect("ordinary barrier");
    let mut ledger = fixture.ledger.clone();
    // The priced bundle settles in the second market's note pools.
    let priced = fixture.barrier(&ledger, &fixture.other_market, &BarrierSpecV1::new(1));
    let priced_id = priced.manifest.intent.bundle_id;

    assert_eq!(
        ledger
            .notes
            .register_prepare(&ordinary_barrier, CONTEXT_HEIGHT),
        Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
    );
    assert_eq!(ledger.register(&fixture, (10, 0), &priced), Ok(true));
    assert_eq!(ledger.notes.staged_locks.len(), 16 + 16 + 1);
    ledger
        .validate(&fixture.network_id)
        .expect("both registered");

    assert_eq!(
        ledger.record(&fixture, (19, 0), &fixture.commit(&priced, 0, [0, 1, 2])),
        Ok(false)
    );
    assert_eq!(
        ledger.notes.apply_receipt(ordinary.clone(), 20),
        Ok(PrivateSettlementGlobalStateOutcomeV1::Applied)
    );
    // The ordinary finalization released only its own rows.
    assert_eq!(priced_lock_rows(&ledger, &priced), 16);
    ledger
        .validate(&fixture.network_id)
        .expect("ordinary finalized, priced live");
    assert_eq!(
        ledger.record(&fixture, (20, 3), &fixture.commit(&priced, 1, [0, 1, 2])),
        Ok(true)
    );
    assert!(ledger.notes.staged_locks.is_empty());
    assert_eq!(ledger.notes.nullifiers.len(), 8);
    assert_eq!(ledger.notes.outputs.len(), 12);
    ledger
        .validate(&fixture.network_id)
        .expect("both finalized");

    // Every financial row resolves through exactly one family.
    let receipts = Storage::from_iter(ledger.notes.receipts.clone());
    let bundles = Storage::from_iter(ledger.bundles.clone());
    let (receipts, bundles) = (receipts.view(), bundles.view());
    let mut families = [0_usize; 2];
    for reference in ledger.notes.nullifiers.values() {
        match resolve_finalization_reference_v1(&receipts, &bundles, reference)
            .expect("reference resolves")
        {
            ResolvedFinalizationV1::Ordinary { receipt, delta } => {
                families[0] += 1;
                assert_eq!(receipt.manifest.bundle_id, ordinary.manifest.bundle_id);
                assert_eq!(
                    delta,
                    &ordinary.legs[usize::from(reference.leg_ordinal)].delta
                );
            }
            ResolvedFinalizationV1::Priced { receipt, delta } => {
                families[1] += 1;
                assert_eq!(receipt.barrier.manifest.intent.bundle_id, priced_id);
                assert_eq!(delta, &priced.deltas[usize::from(reference.leg_ordinal)]);
            }
        }
    }
    assert_eq!(families, [4, 4]);

    let priced_reference = *ledger
        .notes
        .nullifiers
        .values()
        .find(|reference| reference.bundle_id == priced_id.0)
        .expect("priced reference");
    let unresolved = |reference: PrivateSettlementFinalizationReferenceV1| {
        resolve_finalization_reference_v1(&receipts, &bundles, &reference).map(|_| ())
    };
    assert_eq!(unresolved(priced_reference), Ok(()));
    for changed in [
        PrivateSettlementFinalizationReferenceV1 {
            bundle_id: Hash::new(b"no such bundle"),
            ..priced_reference
        },
        PrivateSettlementFinalizationReferenceV1 {
            receipt_digest: Hash::new(b"another receipt"),
            ..priced_reference
        },
        PrivateSettlementFinalizationReferenceV1 {
            leg_ordinal: 2,
            ..priced_reference
        },
        PrivateSettlementFinalizationReferenceV1 {
            finalized_height: priced_reference.finalized_height + 1,
            ..priced_reference
        },
    ] {
        assert_eq!(
            unresolved(changed),
            Err(PrivateSwapRecoveryErrorV1::Reference)
        );
    }

    // An identifier present in both families resolves to neither.
    let mut both = ledger.notes.receipts.clone();
    let mut relabelled = ordinary.clone();
    relabelled.manifest.bundle_id = priced_id.0;
    both.insert(priced_id.0, relabelled);
    let both = Storage::from_iter(both);
    assert!(matches!(
        resolve_finalization_reference_v1(&both.view(), &bundles, &priced_reference),
        Err(PrivateSwapRecoveryErrorV1::Reference)
    ));
    // A live or released priced bundle owns no financial row.
    let mut live = ledger.bundles.clone();
    live.insert(
        priced_id,
        PricedBundleStateV1::Registered(iroha_data_model::nexus::PricedRegistrationV1 {
            barrier: priced.clone(),
            registered_at: LedgerPositionV1 {
                height: 10,
                transaction_index: 0,
            },
            recorded: [None, None],
            completion_capture:
                iroha_data_model::nexus::PricedCompletionCaptureV1::protocol_default(),
            note_policy_revisions: [Hash::new([1]), Hash::new([2])],
        }),
    );
    let live = Storage::from_iter(live);
    assert!(matches!(
        resolve_finalization_reference_v1(&receipts, &live.view(), &priced_reference),
        Err(PrivateSwapRecoveryErrorV1::Reference)
    ));
}

// ---------------------------------------------------------------------------
// Restore validation
// ---------------------------------------------------------------------------

#[test]
fn with_empty_swap_tables_the_union_validator_agrees_with_the_ordinary_one() {
    let (mut notes, receipt, _) = ordinary_fixture();
    let network_id = receipt.manifest.network_id;
    let barrier = prepare_barrier_from_receipt_v1(&receipt).expect("ordinary barrier");
    let check = |notes: &PrivateSettlementGlobalStateV1| {
        let ledger = TestLedgerV1 {
            notes: notes.clone(),
            ..TestLedgerV1::default()
        };
        let governance = Storage::from_iter(notes.governance.clone());
        let pools = Storage::from_iter(notes.pools.clone());
        let roots = Storage::from_iter(notes.roots.clone());
        let nullifiers = Storage::from_iter(notes.nullifiers.clone());
        let outputs = Storage::from_iter(notes.outputs.clone());
        let recipient_index = Storage::from_iter(notes.recipient_index.clone());
        let staged_locks = Storage::from_iter(notes.staged_locks.clone());
        let receipts = Storage::from_iter(notes.receipts.clone());
        let aborts = Storage::from_iter(notes.aborts.clone());
        let ordinary = validate_private_settlement_persisted_state_v1(
            &governance.view(),
            &pools.view(),
            &roots.view(),
            &nullifiers.view(),
            &outputs.view(),
            &recipient_index.view(),
            &staged_locks.view(),
            &receipts.view(),
            &aborts.view(),
        );
        (ordinary.is_ok(), ledger.validate(&network_id).is_ok())
    };
    assert_eq!(check(&notes), (true, true));
    notes
        .register_prepare(&barrier, CONTEXT_HEIGHT)
        .expect("registered");
    assert_eq!(check(&notes), (true, true));
    let registered = notes.clone();
    notes.apply_receipt(receipt.clone(), 20).expect("finalized");
    assert_eq!(check(&notes), (true, true));

    // The same damage is refused by both.
    let mut missing_lock = registered.clone();
    let key = missing_lock
        .staged_locks
        .keys()
        .find(|key| !matches!(key, PrivateSettlementStagedLockKeyV1::Bundle(_)))
        .cloned()
        .expect("resource row");
    missing_lock.staged_locks.remove(&key);
    assert_eq!(check(&missing_lock), (false, false));
    let mut missing_nullifier = notes.clone();
    let key = *missing_nullifier
        .nullifiers
        .keys()
        .next()
        .expect("nullifier");
    missing_nullifier.nullifiers.remove(&key);
    assert_eq!(check(&missing_nullifier), (false, false));
    let mut missing_receipt = notes.clone();
    missing_receipt.receipts.clear();
    assert_eq!(check(&missing_receipt), (false, false));
}

/// A ledger in which one priced bundle completed and another is registered
/// with one recorded certificate.
fn mixed_priced_ledger(
    fixture: &PricedCoreFixtureV1,
) -> (TestLedgerV1, PricedPrepareBarrierV1, PricedPrepareBarrierV1) {
    let mut ledger = fixture.ledger.clone();
    let completed = fixture.barrier(&ledger, &fixture.market, &BarrierSpecV1::new(1));
    assert_eq!(ledger.register(fixture, (10, 0), &completed), Ok(true));
    assert_eq!(
        ledger.record(fixture, (11, 0), &fixture.commit(&completed, 0, [0, 1, 2])),
        Ok(false)
    );
    assert_eq!(
        ledger.record(fixture, (11, 1), &fixture.commit(&completed, 1, [0, 1, 2])),
        Ok(true)
    );
    assert_eq!(
        ledger.update_pool(fixture, (12, 0), &fixture.other_market, 11, 0x31),
        Ok(())
    );
    let live = fixture.barrier(&ledger, &fixture.other_market, &BarrierSpecV1::new(2));
    assert_eq!(ledger.register(fixture, (13, 0), &live), Ok(true));
    assert_eq!(
        ledger.record(fixture, (14, 0), &fixture.commit(&live, 1, [1, 2, 3])),
        Ok(false)
    );
    ledger
        .validate(&fixture.network_id)
        .expect("mixed priced ledger validates");
    (ledger, completed, live)
}

#[test]
fn restore_without_a_network_defers_only_the_network_bound_checks() {
    let fixture = priced_fixture();
    let (ledger, completed, live) = mixed_priced_ledger(&fixture);
    let foreign = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::new(b"another network"),
    ));
    assert_ne!(foreign, fixture.network_id);

    // A World decoded before the node knows its network is validated in full
    // except for the two network-bound facts; the binding check adds them.
    ledger
        .validate_with(None)
        .expect("structure without a network");
    ledger
        .validate_network_binding(&fixture.network_id)
        .expect("this network's pools and bundles");
    assert_eq!(
        ledger.validate(&foreign),
        Err(PrivateSwapRecoveryErrorV1::Bundle),
        "bundle rows are read before pool rows"
    );
    assert_eq!(
        ledger.validate_network_binding(&foreign),
        Err(PrivateSwapRecoveryErrorV1::SwapPool),
        "pool rows are read before bundle rows"
    );

    // A pool whose owner does not derive its identifier passes the
    // structural cut and is refused once the network is known.
    let mut usurped = ledger.clone();
    usurped
        .swap_pools
        .get_mut(&fixture.other_market.config.pool_id)
        .expect("pool")
        .owner = account(0x7E);
    usurped
        .validate_with(None)
        .expect("the owner binding needs the network");
    assert_eq!(
        usurped.validate_network_binding(&fixture.network_id),
        Err(PrivateSwapRecoveryErrorV1::SwapPool)
    );
    assert_eq!(
        usurped.validate(&fixture.network_id),
        Err(PrivateSwapRecoveryErrorV1::SwapPool)
    );

    // Structural damage is refused with or without a network.
    let mut damaged = ledger.clone();
    damaged
        .head_locks
        .remove(&live.manifest.intent.swap.pool_id)
        .expect("live head lock");
    assert_eq!(
        damaged.validate_with(None),
        Err(PrivateSwapRecoveryErrorV1::HeadLock)
    );
    let mut unreceipted = ledger.clone();
    unreceipted
        .bundles
        .remove(&completed.manifest.intent.bundle_id)
        .expect("completed bundle");
    assert!(unreceipted.validate_with(None).is_err());

    // With no bundle and no pool nothing is bound to a network.
    TestLedgerV1::default()
        .validate_network_binding(&foreign)
        .expect("empty swap tables");
}

#[test]
fn restore_applies_the_reference_arithmetic_to_every_pool_configuration() {
    let fixture = priced_fixture();
    // A configuration the data model's shape check admits, with a 10% step:
    // the reference arithmetic admits |bin id| <= 103 at both array endpoints.
    let with_first_bin = |first_bin_id: i32| {
        let mut ledger = fixture.ledger.clone();
        let record = ledger
            .swap_pools
            .get_mut(&fixture.market.config.pool_id)
            .expect("pool");
        record.config.bin_step = 100_000;
        record.config.first_bin_id = first_bin_id;
        record.config_digest = record.config.digest();
        record
            .validate(&fixture.network_id)
            .expect("the data model admits the configuration");
        ledger
    };
    for first_bin_id in [40, -103] {
        let ledger = with_first_bin(first_bin_id);
        ledger.validate_with(None).expect("structural restore");
        ledger
            .validate(&fixture.network_id)
            .expect("restore at the network");
        ledger
            .validate_network_binding(&fixture.network_id)
            .expect("network binding");
    }
    for first_bin_id in [41, -104] {
        let ledger = with_first_bin(first_bin_id);
        assert_eq!(
            ledger.validate_with(None),
            Err(PrivateSwapRecoveryErrorV1::SwapPool)
        );
        assert_eq!(
            ledger.validate(&fixture.network_id),
            Err(PrivateSwapRecoveryErrorV1::SwapPool)
        );
        assert_eq!(
            ledger.validate_network_binding(&fixture.network_id),
            Err(PrivateSwapRecoveryErrorV1::SwapPool)
        );
    }
}

#[test]
fn restore_refuses_every_damaged_swap_table() {
    let fixture = priced_fixture();
    let (ledger, completed, live) = mixed_priced_ledger(&fixture);
    let market = &fixture.market;
    let other = &fixture.other_market;
    let completed_id = completed.manifest.intent.bundle_id;
    let live_id = live.manifest.intent.bundle_id;
    let refused = |name: &str, change: &dyn Fn(&mut TestLedgerV1)| {
        let mut damaged = ledger.clone();
        change(&mut damaged);
        assert!(
            damaged != ledger,
            "{name}: the change must change something"
        );
        let outcome = damaged.validate(&fixture.network_id);
        assert!(outcome.is_err(), "{name}: damaged state was accepted");
        outcome.expect_err("refused")
    };
    let settlement_key = SwapTransitionKeyV1 {
        pool_id: market.config.pool_id,
        old_epoch: 0,
    };

    // Swap pool history.
    assert_eq!(
        refused("missing settlement transition", &|ledger| {
            ledger.transitions.remove(&settlement_key);
        }),
        PrivateSwapRecoveryErrorV1::SwapHistory
    );
    assert_eq!(
        refused("pool head moved without a transition", &|ledger| {
            let record = ledger
                .swap_pools
                .get_mut(&market.config.pool_id)
                .expect("pool");
            record.head.active_rank = 3;
        }),
        PrivateSwapRecoveryErrorV1::SwapHistory
    );
    assert_eq!(
        refused("transition past the head", &|ledger| {
            let head = ledger.swap_pools[&market.config.pool_id].head;
            ledger.transitions.insert(
                SwapTransitionKeyV1 {
                    pool_id: market.config.pool_id,
                    old_epoch: head.epoch,
                },
                SwapTransitionRecordV1 {
                    old: head,
                    new: head
                        .successor(2, SwapBookRootV1::new([7; 32]))
                        .expect("head"),
                    position: LedgerPositionV1 {
                        height: 15,
                        transaction_index: 0,
                    },
                    cause: SwapTransitionCauseV1::LpUpdate {
                        transaction: Hash::new(b"stray"),
                    },
                },
            );
        }),
        PrivateSwapRecoveryErrorV1::SwapHistory
    );
    assert_eq!(
        refused(
            "settlement transition relabelled as an LP update",
            &|ledger| {
                ledger
                    .transitions
                    .get_mut(&settlement_key)
                    .expect("transition")
                    .cause = SwapTransitionCauseV1::LpUpdate {
                    transaction: Hash::new(b"relabelled"),
                };
            }
        ),
        PrivateSwapRecoveryErrorV1::SwapHistory
    );
    assert_eq!(
        refused("transition of an unknown pool", &|ledger| {
            let transition = ledger.transitions[&settlement_key];
            ledger.transitions.insert(
                SwapTransitionKeyV1 {
                    pool_id: SwapPoolIdV1::new([0x77; 32]),
                    old_epoch: 0,
                },
                transition,
            );
        }),
        PrivateSwapRecoveryErrorV1::SwapHistory
    );
    assert_eq!(
        refused("pool row with another configuration digest", &|ledger| {
            ledger
                .swap_pools
                .get_mut(&market.config.pool_id)
                .expect("pool")
                .config_digest = other.config.digest();
        }),
        PrivateSwapRecoveryErrorV1::SwapPool
    );
    assert_eq!(
        refused("pool row under another key", &|ledger| {
            let record = ledger
                .swap_pools
                .remove(&other.config.pool_id)
                .expect("pool");
            ledger
                .swap_pools
                .insert(SwapPoolIdV1::new([0x77; 32]), record);
        }),
        PrivateSwapRecoveryErrorV1::Bundle
    );

    // The completed bundle and its financial rows.
    assert_eq!(
        refused("missing nullifier of a priced receipt", &|ledger| {
            let key = *ledger
                .notes
                .nullifiers
                .iter()
                .find(|(_, reference)| reference.bundle_id == completed_id.0)
                .expect("priced nullifier")
                .0;
            ledger.notes.nullifiers.remove(&key);
        }),
        PrivateSwapRecoveryErrorV1::Financial
    );
    assert_eq!(
        refused("nullifier that names no receipt", &|ledger| {
            let pool = market.sides[0].key();
            ledger.notes.nullifiers.insert(
                PrivateSettlementNullifierKeyV1 {
                    pool,
                    nullifier: PrivacyNullifierV1::new([0x5E; 32]),
                },
                PrivateSettlementFinalizationReferenceV1 {
                    bundle_id: Hash::new(b"no such bundle"),
                    receipt_digest: Hash::new(b"no such receipt"),
                    leg_ordinal: 0,
                    finalized_height: 11,
                },
            );
        }),
        PrivateSwapRecoveryErrorV1::Reference
    );
    assert_eq!(
        refused(
            "completed receipt with a moved finalization position",
            &|ledger| {
                match ledger.bundles.get_mut(&completed_id) {
                    Some(PricedBundleStateV1::Completed(receipt)) => {
                        receipt.finalized_at.transaction_index += 1;
                        receipt.commits[1].recorded_at.transaction_index += 1;
                    }
                    other => panic!("unexpected bundle state: {other:?}"),
                }
            }
        ),
        PrivateSwapRecoveryErrorV1::SwapHistory
    );
    assert_eq!(
        refused(
            "completed receipt with a forged Commit certificate",
            &|ledger| {
                match ledger.bundles.get_mut(&completed_id) {
                    Some(PricedBundleStateV1::Completed(receipt)) => {
                        crate::private_settlement::protocol::corrupt_quorum_signature_for_tests_v1(
                            &mut receipt.commits[0].certificate.quorum_signature,
                            1,
                        );
                    }
                    other => panic!("unexpected bundle state: {other:?}"),
                }
            }
        ),
        PrivateSwapRecoveryErrorV1::Receipt
    );
    assert_eq!(
        refused("bundle row under another key", &|ledger| {
            let state = ledger.bundles.remove(&completed_id).expect("bundle");
            ledger
                .bundles
                .insert(PricedBundleIdV1(Hash::new(b"another key")), state);
        }),
        PrivateSwapRecoveryErrorV1::Bundle
    );
    assert_eq!(
        refused("completed bundle that kept its head lock", &|ledger| {
            ledger.head_locks.insert(
                market.config.pool_id,
                SwapHeadLockV1 {
                    predecessor: market.initial_head,
                    bundle_id: completed_id,
                    prepared_digest: completed.prepared_bundle_digest,
                },
            );
        }),
        PrivateSwapRecoveryErrorV1::HeadLock
    );
    assert_eq!(
        refused("completed bundle that kept a resource lock", &|ledger| {
            let (key, record) = priced_staged_lock_records_v1(&completed)
                .expect("lock rows")
                .into_iter()
                .next()
                .expect("a row");
            ledger.notes.staged_locks.insert(key, record);
        }),
        PrivateSwapRecoveryErrorV1::Locks
    );
    assert_eq!(
        refused(
            "ordinary abort marker under a priced identifier",
            &|ledger| {
                ledger
                    .notes
                    .aborts
                    .insert(completed_id.0, ordinary_abort(&fixture, completed_id.0, 12));
            }
        ),
        PrivateSwapRecoveryErrorV1::Bundle
    );

    // The live registration, its locks and its recorded certificate.
    assert_eq!(
        refused(
            "live registration with a missing resource lock",
            &|ledger| {
                let key = ledger
                    .notes
                    .staged_locks
                    .keys()
                    .next()
                    .cloned()
                    .expect("lock row");
                ledger.notes.staged_locks.remove(&key);
            }
        ),
        PrivateSwapRecoveryErrorV1::Locks
    );
    assert_eq!(
        refused(
            "live registration with a lock of another digest",
            &|ledger| {
                let record = ledger
                    .notes
                    .staged_locks
                    .values_mut()
                    .next()
                    .expect("lock row");
                *record = PrivateSettlementStagedLockRecordV1::Resource {
                    bundle_id: live_id.0,
                    prepared_bundle_digest: Hash::new(b"another digest"),
                    leg_ordinal: 0,
                };
            }
        ),
        PrivateSwapRecoveryErrorV1::Locks
    );
    assert_eq!(
        refused("live registration without its head lock", &|ledger| {
            ledger.head_locks.clear();
        }),
        PrivateSwapRecoveryErrorV1::HeadLock
    );
    assert_eq!(
        refused("live registration whose pool head moved", &|ledger| {
            let record = ledger
                .swap_pools
                .get_mut(&other.config.pool_id)
                .expect("pool");
            record.head.root = SwapBookRootV1::new([0x66; 32]);
        }),
        PrivateSwapRecoveryErrorV1::HeadLock
    );
    assert_eq!(
        refused(
            "live registration with a forged recorded certificate",
            &|ledger| {
                match ledger.bundles.get_mut(&live_id) {
                    Some(PricedBundleStateV1::Registered(registration)) => {
                        crate::private_settlement::protocol::corrupt_quorum_signature_for_tests_v1(
                            &mut registration.recorded[1]
                                .as_mut()
                                .expect("recorded certificate")
                                .certificate
                                .quorum_signature,
                            1,
                        );
                    }
                    other => panic!("unexpected bundle state: {other:?}"),
                }
            }
        ),
        PrivateSwapRecoveryErrorV1::Registration
    );
    assert_eq!(
        refused(
            "live registration with a forged Prepare certificate",
            &|ledger| {
                match ledger.bundles.get_mut(&live_id) {
                    Some(PricedBundleStateV1::Registered(registration)) => {
                        crate::private_settlement::protocol::corrupt_quorum_signature_for_tests_v1(
                            &mut registration.barrier.prepares[0].quorum_signature,
                            1,
                        );
                    }
                    other => panic!("unexpected bundle state: {other:?}"),
                }
            }
        ),
        PrivateSwapRecoveryErrorV1::Bundle
    );
    assert_eq!(
        refused(
            "live registration with another pinned revision",
            &|ledger| {
                match ledger.bundles.get_mut(&live_id) {
                    Some(PricedBundleStateV1::Registered(registration)) => {
                        registration.note_policy_revisions[0] = Hash::new(b"another revision");
                    }
                    other => panic!("unexpected bundle state: {other:?}"),
                }
            }
        ),
        PrivateSwapRecoveryErrorV1::Registration
    );
    assert_eq!(
        refused(
            "live registration relabelled as released with locks left",
            &|ledger| {
                let registration = ledger.registration(&live).clone();
                ledger.bundles.insert(
                    live_id,
                    PricedBundleStateV1::Released(
                        iroha_data_model::nexus::PricedSettlementReleaseV1 {
                            version: PRICED_PRIVATE_SETTLEMENT_VERSION_V1,
                            barrier: registration.barrier,
                            registered_at: registration.registered_at,
                            recorded: registration.recorded,
                            released_at: LedgerPositionV1 {
                                height: EXPIRY_HEIGHT + 1,
                                transaction_index: 0,
                            },
                            note_policy_revisions: registration.note_policy_revisions,
                        },
                    ),
                );
            }
        ),
        PrivateSwapRecoveryErrorV1::Locks
    );
    // Another network's snapshot.
    let other_network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        Hash::new(b"another network"),
    ));
    assert!(ledger.validate(&other_network).is_err());
}

#[test]
fn a_cut_is_swap_free_only_when_all_four_swap_tables_are_empty() {
    let fixture = priced_fixture();
    let (registered, _) = registered_ledger(&fixture, false);
    let empty = |ledger: &TestLedgerV1| {
        private_swap_tables_are_empty_v1(
            &Storage::from_iter(ledger.swap_pools.clone()).view(),
            &Storage::from_iter(ledger.bundles.clone()).view(),
            &Storage::from_iter(ledger.head_locks.clone()).view(),
            &Storage::from_iter(ledger.transitions.clone()).view(),
        )
    };
    let mut completed = registered.clone();
    let barrier = match completed.bundles.values().next() {
        Some(PricedBundleStateV1::Registered(registration)) => registration.barrier.clone(),
        other => panic!("bundle is not registered: {other:?}"),
    };
    for leg in [0_u8, 1] {
        completed
            .record(
                &fixture,
                (11, u32::from(leg)),
                &fixture.commit(&barrier, usize::from(leg), [0, 1, 2]),
            )
            .expect("commit record");
    }
    assert!(!completed.transitions.is_empty());

    // Ordinary note rows alone do not make a cut a swap cut.
    let notes_only = TestLedgerV1 {
        notes: registered.notes.clone(),
        ..TestLedgerV1::default()
    };
    assert!(!notes_only.notes.pools.is_empty());
    assert!(empty(&TestLedgerV1::default()));
    assert!(empty(&notes_only));

    // A row in any one of the four tables does.
    let single = |fill: &dyn Fn(&mut TestLedgerV1)| {
        let mut ledger = notes_only.clone();
        fill(&mut ledger);
        ledger
    };
    assert!(!empty(&single(&|ledger| {
        ledger.swap_pools = registered.swap_pools.clone();
    })));
    assert!(!empty(&single(&|ledger| {
        ledger.bundles = registered.bundles.clone();
    })));
    assert!(!empty(&single(&|ledger| {
        ledger.head_locks = registered.head_locks.clone();
    })));
    assert!(!empty(&single(&|ledger| {
        ledger.transitions = completed.transitions.clone();
    })));
    assert!(!empty(&registered));
}
