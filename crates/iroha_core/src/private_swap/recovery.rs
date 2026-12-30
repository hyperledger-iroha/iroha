//! Restore-time validation of private-swap state together with the note state it shares.
//!
//! Priced and ordinary settlements write the same note pools, roots,
//! nullifiers, outputs, recipients and resource locks. The ordinary restore
//! validator resolves every financial reference to an ordinary receipt and
//! rebuilds every lock from an ordinary barrier, so it cannot accept a state
//! that holds a priced row. The validator here resolves each reference through
//! the union of ordinary receipts and priced `Completed` rows (exactly one
//! family may match), builds one note-transition graph and one expected lock
//! map from both families, and rebuilds every swap pool's head from its
//! initial head through contiguous transitions.
//!
//! With all four swap tables empty the union is the ordinary state, and
//! callers use the ordinary validator unchanged.

use std::collections::{BTreeMap, BTreeSet};

use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    nexus::{
        PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1, PricedBundleIdV1, PricedBundleStateV1,
        PricedPrepareBarrierV1, PricedRegistrationV1, PricedSettlementReceiptV1,
        PrivateSettlementAbortReceiptV1, PrivateSettlementDeltaV1, PrivateSettlementNullifierKeyV1,
        PrivateSettlementOutputKeyV1, PrivateSettlementPoolGovernanceProjectionV1,
        PrivateSettlementPoolKeyV1, PrivateSettlementPoolStateV1, PrivateSettlementReceiptV1,
        SwapHeadLockV1, SwapPoolIdV1, SwapPoolRecordV1, SwapTransitionCauseV1, SwapTransitionKeyV1,
        SwapTransitionRecordV1,
    },
    privacy::{PrivacyRecipientIdV1, PrivacyRootV1},
};
use mv::storage::StorageReadOnly;
use thiserror::Error;

use super::{
    planner::{ladder_config_is_admitted_v1, priced_staged_lock_records_v1},
    protocol::{verify_priced_commit_certificate_v1, verify_priced_prepare_barrier_v1},
};
use crate::private_settlement::{
    global_state::{
        PrivateSettlementFinalizationReferenceV1, PrivateSettlementGlobalStateErrorV1,
        PrivateSettlementOutputRecordV1, PrivateSettlementPoolKeyExtV1 as _,
        PrivateSettlementRootKeyV1, PrivateSettlementRootProvenanceV1,
        PrivateSettlementStagedLockKeyV1, PrivateSettlementStagedLockRecordV1,
        canonical_receipt_digest_v1, governance_origin_matches_current_v1,
        pool_registration_has_capacity_v1, private_settlement_staged_lock_records_v1,
        rebuild_private_settlement_recipient_index_v1, receipt_leg_matches_governance_lineage_v1,
    },
    protocol::verify_private_settlement_receipt_v1,
    state::{PrivateSettlementPoolGovernanceExtV1 as _, PrivateSettlementPoolStateExtV1 as _},
};

/// Redacted restore failure of the shared note state or the swap tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PrivateSwapRecoveryErrorV1 {
    /// The ordinary private-settlement rows are inconsistent on their own.
    #[error("private-settlement persisted state is invalid: {0}")]
    Ordinary(PrivateSettlementGlobalStateErrorV1),
    /// A financial row names no receipt, two families, or the wrong leg.
    #[error("a private-settlement finalization reference does not resolve")]
    Reference,
    /// A note root, nullifier, output or recipient disagrees with its receipt.
    #[error("private-settlement financial rows are inconsistent")]
    Financial,
    /// A note pool, its governance or its root chain is inconsistent.
    #[error("private-settlement note pools are inconsistent")]
    NotePool,
    /// A priced bundle row is malformed or stored under the wrong key.
    #[error("a priced-settlement bundle row is invalid")]
    Bundle,
    /// A live priced registration disagrees with pools, locks or certificates.
    #[error("a priced-settlement registration is inconsistent")]
    Registration,
    /// A completed priced receipt disagrees with its certificates or history.
    #[error("a priced-settlement receipt is inconsistent")]
    Receipt,
    /// A released priced bundle left a certificate or reference it must not have.
    #[error("a priced-settlement release record is inconsistent")]
    Release,
    /// The staged locks are not exactly those of the live registrations.
    #[error("private-settlement staged locks are inconsistent")]
    Locks,
    /// A swap pool row is malformed.
    #[error("a private-swap pool row is invalid")]
    SwapPool,
    /// A swap pool's transitions do not rebuild its head.
    #[error("private-swap pool history is inconsistent")]
    SwapHistory,
    /// A swap head lock has no matching live registration.
    #[error("a private-swap head lock is inconsistent")]
    HeadLock,
}

impl From<PrivateSettlementGlobalStateErrorV1> for PrivateSwapRecoveryErrorV1 {
    fn from(error: PrivateSettlementGlobalStateErrorV1) -> Self {
        Self::Ordinary(error)
    }
}

/// The receipt family a shared financial row resolves to.
#[derive(Clone, Copy, Debug)]
pub enum ResolvedFinalizationV1<'a> {
    /// An ordinary `AtomicPrivateSettlementV1` receipt leg.
    Ordinary {
        /// The finalized ordinary receipt.
        receipt: &'a PrivateSettlementReceiptV1,
        /// The originating delta of the referenced leg.
        delta: &'a PrivateSettlementDeltaV1,
    },
    /// A priced settlement receipt leg.
    Priced {
        /// The completed priced receipt.
        receipt: &'a PricedSettlementReceiptV1,
        /// The originating delta of the referenced leg.
        delta: &'a PrivateSettlementDeltaV1,
    },
}

impl<'a> ResolvedFinalizationV1<'a> {
    /// The originating delta of the referenced leg.
    #[must_use]
    pub const fn delta(&self) -> &'a PrivateSettlementDeltaV1 {
        match self {
            Self::Ordinary { delta, .. } | Self::Priced { delta, .. } => delta,
        }
    }
}

/// Resolve one shared financial reference to its receipt and originating delta.
///
/// Exactly one family must hold the bundle identifier. The receipt digest is
/// recomputed, and the ordinal and the finalization height must match.
///
/// # Errors
///
/// Returns [`PrivateSwapRecoveryErrorV1::Reference`] when the reference does
/// not resolve to exactly one receipt leg.
pub fn resolve_finalization_reference_v1<'a>(
    ordinary_receipts: &'a impl StorageReadOnly<Hash, PrivateSettlementReceiptV1>,
    priced_bundles: &'a impl StorageReadOnly<PricedBundleIdV1, PricedBundleStateV1>,
    reference: &PrivateSettlementFinalizationReferenceV1,
) -> Result<ResolvedFinalizationV1<'a>, PrivateSwapRecoveryErrorV1> {
    let unresolved = PrivateSwapRecoveryErrorV1::Reference;
    let ordinary = ordinary_receipts.get(&reference.bundle_id);
    let priced = match priced_bundles.get(&PricedBundleIdV1(reference.bundle_id)) {
        Some(PricedBundleStateV1::Completed(receipt)) => Some(receipt),
        // A live or released priced bundle owns no financial row.
        Some(_) => return Err(unresolved),
        None => None,
    };
    match (ordinary, priced) {
        (Some(receipt), None) => {
            let delta = receipt
                .legs
                .get(usize::from(reference.leg_ordinal))
                .map(|leg| &leg.delta)
                .ok_or(unresolved)?;
            if receipt.finalized_height != reference.finalized_height
                || canonical_receipt_digest_v1(receipt).ok() != Some(reference.receipt_digest)
            {
                return Err(unresolved);
            }
            Ok(ResolvedFinalizationV1::Ordinary { receipt, delta })
        }
        (None, Some(receipt)) => {
            let delta = receipt
                .barrier
                .deltas
                .get(usize::from(reference.leg_ordinal))
                .ok_or(unresolved)?;
            if receipt.finalized_at.height != reference.finalized_height
                || receipt.digest().ok() != Some(reference.receipt_digest)
            {
                return Err(unresolved);
            }
            Ok(ResolvedFinalizationV1::Priced { receipt, delta })
        }
        _ => Err(unresolved),
    }
}

/// One finalized leg of either family, with its precomputed reference.
struct FinalizedLegV1<'a> {
    reference: PrivateSettlementFinalizationReferenceV1,
    delta: &'a PrivateSettlementDeltaV1,
}

/// Whether a completed priced leg applied under its pool's governance lineage.
///
/// The revision pinned at registration must be the lineage revision both at
/// the authority context and at the finalization height. No rotation of the
/// pool activates in between: while the registration is live, rotation finds
/// its reserved note outputs. Once completion releases these rows, the
/// State refuses a rotation of the pool at the finalization height
/// ([`super::planner::priced_completion_on_note_pool_at_v1`]), as it does
/// after an ordinary receipt at that height.
fn priced_leg_matches_governance_lineage_v1(
    governance: &PrivateSettlementPoolGovernanceProjectionV1,
    receipt: &PricedSettlementReceiptV1,
    leg_index: usize,
    delta: &PrivateSettlementDeltaV1,
) -> bool {
    let material = &receipt.barrier.manifest.intent.material;
    let Some(pinned) = receipt.note_policy_revisions.get(leg_index).copied() else {
        return false;
    };
    let Some(applied) = governance.revision_at(receipt.finalized_at.height) else {
        return false;
    };
    applied.governance_digest == pinned
        && governance.revision_at(material.authority_context_height) == Some(applied)
        && delta.asset_binding_commitment == governance.asset_binding_commitment
        && delta.audit_policy_digest == applied.audit_policy_digest
        && delta.audit_key_epoch == applied.audit_key_epoch
        && applied
            .lifecycle
            .retirement_height
            .is_none_or(|retirement| material.expiry_height < retirement)
}

fn note_pool_key_v1(
    delta: &PrivateSettlementDeltaV1,
) -> Result<PrivateSettlementPoolKeyV1, PrivateSwapRecoveryErrorV1> {
    PrivateSettlementPoolKeyV1::new(delta.route, delta.pool_id)
        .map_err(|_| PrivateSwapRecoveryErrorV1::NotePool)
}

/// Check a priced barrier that any bundle row stores, whatever its state.
fn validate_stored_barrier_v1(
    bundle_id: &PricedBundleIdV1,
    barrier: &PricedPrepareBarrierV1,
    network_id: Option<&NetworkId>,
    swap_pools: &impl StorageReadOnly<SwapPoolIdV1, SwapPoolRecordV1>,
    ordinary_receipts: &impl StorageReadOnly<Hash, PrivateSettlementReceiptV1>,
    ordinary_aborts: &impl StorageReadOnly<Hash, PrivateSettlementAbortReceiptV1>,
    staged_locks: &impl StorageReadOnly<
        PrivateSettlementStagedLockKeyV1,
        PrivateSettlementStagedLockRecordV1,
    >,
) -> Result<(), PrivateSwapRecoveryErrorV1> {
    let invalid = PrivateSwapRecoveryErrorV1::Bundle;
    let intent = &barrier.manifest.intent;
    if intent.bundle_id != *bundle_id
        || network_id.is_some_and(|network_id| intent.material.network_id != *network_id)
        || verify_priced_prepare_barrier_v1(barrier).is_err()
        || ordinary_receipts.get(&bundle_id.0).is_some()
        || ordinary_aborts.get(&bundle_id.0).is_some()
        || staged_locks
            .get(&PrivateSettlementStagedLockKeyV1::Bundle(bundle_id.0))
            .is_some()
    {
        return Err(invalid);
    }
    let pool = swap_pools.get(&intent.swap.pool_id).ok_or(invalid)?;
    barrier
        .manifest
        .validate_against_config(&pool.config)
        .map_err(|_| invalid)
}

fn validate_recorded_certificates_v1(
    registration_barrier: &PricedPrepareBarrierV1,
    recorded: &[Option<iroha_data_model::nexus::PricedCommitRecordV1>; 2],
) -> bool {
    recorded.iter().enumerate().all(|(ordinal, record)| {
        record.as_ref().is_none_or(|record| {
            verify_priced_commit_certificate_v1(registration_barrier, &record.certificate)
                .is_ok_and(|certified| usize::from(certified) == ordinal)
        })
    })
}

/// Validate the network-bound facts of the swap tables: every pool
/// identifier is derived from this network, its owner and its nonce, and
/// every priced bundle names this network.
///
/// A snapshot's World is decoded before the node knows its network, so the
/// structural validator runs without it and the State runs this check once
/// the network is known.
///
/// # Errors
///
/// Returns [`PrivateSwapRecoveryErrorV1::SwapPool`] or
/// [`PrivateSwapRecoveryErrorV1::Bundle`] for the first foreign row.
pub fn validate_private_swap_network_binding_v1(
    network_id: &NetworkId,
    swap_pools: &impl StorageReadOnly<SwapPoolIdV1, SwapPoolRecordV1>,
    priced_bundles: &impl StorageReadOnly<PricedBundleIdV1, PricedBundleStateV1>,
) -> Result<(), PrivateSwapRecoveryErrorV1> {
    for (pool_id, record) in swap_pools.iter() {
        if pool_id != &record.config.pool_id
            || record.validate(network_id).is_err()
            || !ladder_config_is_admitted_v1(&record.config)
        {
            return Err(PrivateSwapRecoveryErrorV1::SwapPool);
        }
    }
    for (_, state) in priced_bundles.iter() {
        if state.barrier().manifest.intent.material.network_id != *network_id {
            return Err(PrivateSwapRecoveryErrorV1::Bundle);
        }
    }
    Ok(())
}

/// Whether a cut holds no private-swap row at all.
///
/// Such a cut is exactly an ordinary private-settlement state and is validated
/// by the ordinary validator alone.
pub fn private_swap_tables_are_empty_v1(
    swap_pools: &impl StorageReadOnly<SwapPoolIdV1, SwapPoolRecordV1>,
    priced_bundles: &impl StorageReadOnly<PricedBundleIdV1, PricedBundleStateV1>,
    swap_head_locks: &impl StorageReadOnly<SwapPoolIdV1, SwapHeadLockV1>,
    swap_transitions: &impl StorageReadOnly<SwapTransitionKeyV1, SwapTransitionRecordV1>,
) -> bool {
    swap_pools.iter().next().is_none()
        && priced_bundles.iter().next().is_none()
        && swap_head_locks.iter().next().is_none()
        && swap_transitions.iter().next().is_none()
}

/// Validate every private-settlement and private-swap map after snapshot recovery.
///
/// With `network_id` absent (a World decoded before the node knows its
/// network) the derived pool identifiers and the bundles' network are not
/// compared with a network, but all bundles must still name one network;
/// [`validate_private_swap_network_binding_v1`] completes the check.
///
/// # Errors
///
/// Returns [`PrivateSwapRecoveryErrorV1`] for the first inconsistency.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub fn validate_private_settlement_and_swap_persisted_state_v1(
    network_id: Option<&NetworkId>,
    governance: &impl StorageReadOnly<
        PrivateSettlementPoolKeyV1,
        PrivateSettlementPoolGovernanceProjectionV1,
    >,
    pools: &impl StorageReadOnly<PrivateSettlementPoolKeyV1, PrivateSettlementPoolStateV1>,
    roots: &impl StorageReadOnly<PrivateSettlementRootKeyV1, PrivateSettlementRootProvenanceV1>,
    nullifiers: &impl StorageReadOnly<
        PrivateSettlementNullifierKeyV1,
        PrivateSettlementFinalizationReferenceV1,
    >,
    outputs: &impl StorageReadOnly<PrivateSettlementOutputKeyV1, PrivateSettlementOutputRecordV1>,
    recipient_index: &impl StorageReadOnly<
        PrivacyRecipientIdV1,
        PrivateSettlementFinalizationReferenceV1,
    >,
    staged_locks: &impl StorageReadOnly<
        PrivateSettlementStagedLockKeyV1,
        PrivateSettlementStagedLockRecordV1,
    >,
    receipts: &impl StorageReadOnly<Hash, PrivateSettlementReceiptV1>,
    aborts: &impl StorageReadOnly<Hash, PrivateSettlementAbortReceiptV1>,
    swap_pools: &impl StorageReadOnly<SwapPoolIdV1, SwapPoolRecordV1>,
    priced_bundles: &impl StorageReadOnly<PricedBundleIdV1, PricedBundleStateV1>,
    swap_head_locks: &impl StorageReadOnly<SwapPoolIdV1, SwapHeadLockV1>,
    swap_transitions: &impl StorageReadOnly<SwapTransitionKeyV1, SwapTransitionRecordV1>,
) -> Result<(), PrivateSwapRecoveryErrorV1> {
    use PrivateSettlementGlobalStateErrorV1 as Ordinary;

    // Derived one-time recipient index.
    let rebuilt_recipient_index = rebuild_private_settlement_recipient_index_v1(outputs)?;
    if rebuilt_recipient_index.len() != recipient_index.iter().count()
        || rebuilt_recipient_index
            .iter()
            .any(|(recipient, reference)| recipient_index.get(recipient) != Some(reference))
    {
        return Err(Ordinary::Conflict.into());
    }

    // Note pools, their governance and one root per (pool, epoch).
    let mut roots_by_pool =
        BTreeMap::<PrivateSettlementPoolKeyV1, BTreeMap<u64, PrivacyRootV1>>::new();
    for (key, _) in roots.iter() {
        if key.epoch == 0
            || key.root.is_zero()
            || roots_by_pool
                .entry(key.pool)
                .or_default()
                .insert(key.epoch, key.root)
                .is_some()
        {
            return Err(Ordinary::Conflict.into());
        }
    }
    for (key, governed_pool) in governance.iter() {
        governed_pool.validate().map_err(|_| Ordinary::Pool)?;
        if key.route != governed_pool.route || key.pool_id != governed_pool.pool_id {
            return Err(Ordinary::Governance.into());
        }
        let pool = pools.get(key).ok_or(Ordinary::Pool)?;
        pool.validate().map_err(|_| Ordinary::Pool)?;
        if pool.route() != key.route
            || pool.pool_id() != key.pool_id
            || pool.restricted_pool_policy_digest() != governed_pool.governance_digest
            || roots
                .get(&PrivateSettlementRootKeyV1 {
                    pool: *key,
                    epoch: pool.epoch(),
                    root: pool.root(),
                })
                .is_none()
            || roots_by_pool
                .get(key)
                .and_then(|pool_roots| pool_roots.get(&1))
                .is_none_or(|origin_root| {
                    !matches!(
                        roots.get(&PrivateSettlementRootKeyV1 {
                            pool: *key,
                            epoch: 1,
                            root: *origin_root,
                        }),
                        Some(PrivateSettlementRootProvenanceV1::Governance {
                            governance_digest,
                            admitted_at_height,
                        }) if governance_origin_matches_current_v1(
                            governed_pool,
                            *governance_digest,
                            *admitted_at_height,
                        )
                    )
                })
        {
            return Err(Ordinary::Pool.into());
        }
    }
    if pools.iter().count() != governance.iter().count() {
        return Err(Ordinary::Pool.into());
    }

    // Finalized legs of both families, each with its recomputed receipt digest.
    let mut finalized = BTreeMap::<Hash, Vec<FinalizedLegV1<'_>>>::new();
    for (bundle_id, receipt) in receipts.iter() {
        verify_private_settlement_receipt_v1(receipt).map_err(|_| Ordinary::Receipt)?;
        if bundle_id != &receipt.manifest.bundle_id || aborts.get(bundle_id).is_some() {
            return Err(Ordinary::Receipt.into());
        }
        let receipt_digest = canonical_receipt_digest_v1(receipt)?;
        let mut legs = Vec::with_capacity(receipt.legs.len());
        for (index, leg) in receipt.legs.iter().enumerate() {
            let leg_ordinal = u8::try_from(index).map_err(|_| Ordinary::Receipt)?;
            let governed_pool = governance
                .get(&note_pool_key_v1(&leg.delta)?)
                .ok_or(Ordinary::Governance)?;
            if !receipt_leg_matches_governance_lineage_v1(governed_pool, receipt, &leg.delta) {
                return Err(Ordinary::Governance.into());
            }
            legs.push(FinalizedLegV1 {
                reference: PrivateSettlementFinalizationReferenceV1 {
                    bundle_id: *bundle_id,
                    receipt_digest,
                    leg_ordinal,
                    finalized_height: receipt.finalized_height,
                },
                delta: &leg.delta,
            });
        }
        finalized.insert(*bundle_id, legs);
    }

    // Priced bundle rows.
    let mut expected_staged_locks = BTreeMap::new();
    let mut registered_pools = BTreeSet::new();
    let mut completed_transitions = BTreeMap::<SwapTransitionKeyV1, SwapTransitionRecordV1>::new();
    let mut bundle_network = None;
    for (bundle_id, state) in priced_bundles.iter() {
        let named = state.barrier().manifest.intent.material.network_id;
        if *bundle_network.get_or_insert(named) != named {
            return Err(PrivateSwapRecoveryErrorV1::Bundle);
        }
        validate_stored_barrier_v1(
            bundle_id,
            state.barrier(),
            network_id,
            swap_pools,
            receipts,
            aborts,
            staged_locks,
        )?;
        let barrier = state.barrier();
        let swap = &barrier.manifest.intent.swap;
        match state {
            PricedBundleStateV1::Registered(registration) => {
                validate_live_registration_v1(
                    registration,
                    governance,
                    pools,
                    roots,
                    nullifiers,
                    outputs,
                    recipient_index,
                    swap_pools,
                    swap_head_locks,
                )?;
                if !registered_pools.insert(swap.pool_id) {
                    return Err(PrivateSwapRecoveryErrorV1::Registration);
                }
                for (key, record) in priced_staged_lock_records_v1(barrier)
                    .map_err(|_| PrivateSwapRecoveryErrorV1::Registration)?
                {
                    if expected_staged_locks.insert(key, record).is_some() {
                        return Err(PrivateSwapRecoveryErrorV1::Locks);
                    }
                }
            }
            PricedBundleStateV1::Completed(receipt) => {
                let invalid = PrivateSwapRecoveryErrorV1::Receipt;
                receipt.validate_shape().map_err(|_| invalid)?;
                if !receipt.commits.iter().enumerate().all(|(ordinal, record)| {
                    verify_priced_commit_certificate_v1(barrier, &record.certificate)
                        .is_ok_and(|certified| usize::from(certified) == ordinal)
                }) {
                    return Err(invalid);
                }
                let receipt_digest = receipt.digest().map_err(|_| invalid)?;
                let mut legs = Vec::with_capacity(barrier.deltas.len());
                for (index, delta) in barrier.deltas.iter().enumerate() {
                    let leg_ordinal = u8::try_from(index).map_err(|_| invalid)?;
                    let governed_pool = governance
                        .get(&note_pool_key_v1(delta)?)
                        .ok_or(PrivateSwapRecoveryErrorV1::NotePool)?;
                    if !priced_leg_matches_governance_lineage_v1(
                        governed_pool,
                        receipt,
                        index,
                        delta,
                    ) {
                        return Err(invalid);
                    }
                    legs.push(FinalizedLegV1 {
                        reference: PrivateSettlementFinalizationReferenceV1 {
                            bundle_id: bundle_id.0,
                            receipt_digest,
                            leg_ordinal,
                            finalized_height: receipt.finalized_at.height,
                        },
                        delta,
                    });
                }
                if finalized.insert(bundle_id.0, legs).is_some() {
                    return Err(PrivateSwapRecoveryErrorV1::Reference);
                }
                let transition_key = SwapTransitionKeyV1 {
                    pool_id: swap.pool_id,
                    old_epoch: swap.predecessor.epoch,
                };
                let transition = SwapTransitionRecordV1 {
                    old: swap.predecessor,
                    new: receipt.successor,
                    position: receipt.finalized_at,
                    cause: SwapTransitionCauseV1::Settlement {
                        bundle_id: *bundle_id,
                        receipt_digest,
                    },
                };
                if swap_transitions.get(&transition_key) != Some(&transition)
                    || completed_transitions
                        .insert(transition_key, transition)
                        .is_some()
                {
                    return Err(PrivateSwapRecoveryErrorV1::SwapHistory);
                }
            }
            PricedBundleStateV1::Released(release) => {
                if release.validate_shape().is_err()
                    || !validate_recorded_certificates_v1(barrier, &release.recorded)
                {
                    return Err(PrivateSwapRecoveryErrorV1::Release);
                }
            }
        }
    }

    // The root each finalized leg created, keyed by its bundle and leg ordinal.
    let mut created_roots = BTreeMap::<
        (Hash, u8),
        (
            PrivateSettlementFinalizationReferenceV1,
            PrivateSettlementRootKeyV1,
        ),
    >::new();
    for (key, provenance) in roots.iter() {
        if let PrivateSettlementRootProvenanceV1::Settlement(reference) = provenance
            && created_roots
                .insert(
                    (reference.bundle_id, reference.leg_ordinal),
                    (*reference, *key),
                )
                .is_some()
        {
            return Err(PrivateSwapRecoveryErrorV1::Financial);
        }
    }

    // Forward: every finalized leg owns exactly its financial rows, and created
    // exactly one root of its pool at an epoch after its retained anchor.
    let mut settled_legs = 0_usize;
    for leg in finalized.values().flatten() {
        let delta = leg.delta;
        let pool = note_pool_key_v1(delta)?;
        let created = created_roots
            .get(&(leg.reference.bundle_id, leg.reference.leg_ordinal))
            .filter(|(reference, key)| *reference == leg.reference && key.pool == pool)
            .map(|(_, key)| *key)
            .ok_or(PrivateSwapRecoveryErrorV1::Financial)?;
        if delta.anchor_epoch == 0
            || delta.anchor_epoch >= created.epoch
            || roots
                .get(&PrivateSettlementRootKeyV1 {
                    pool,
                    epoch: delta.anchor_epoch,
                    root: delta.anchor_root,
                })
                .is_none()
        {
            return Err(PrivateSwapRecoveryErrorV1::Financial);
        }
        settled_legs += 1;
        if delta.nullifiers.iter().any(|nullifier| {
            nullifiers.get(&PrivateSettlementNullifierKeyV1 {
                pool,
                nullifier: *nullifier,
            }) != Some(&leg.reference)
        }) {
            return Err(PrivateSwapRecoveryErrorV1::Financial);
        }
        for (commitment, encrypted_output) in delta
            .output_commitments
            .iter()
            .zip(&delta.encrypted_outputs)
        {
            let record = outputs
                .get(&PrivateSettlementOutputKeyV1 {
                    pool,
                    commitment: *commitment,
                })
                .ok_or(PrivateSwapRecoveryErrorV1::Financial)?;
            if record.reference != leg.reference || &record.encrypted_output != encrypted_output {
                return Err(PrivateSwapRecoveryErrorV1::Financial);
            }
        }
    }

    // Reverse: every financial row resolves to exactly one finalized leg.
    let resolve = |reference: &PrivateSettlementFinalizationReferenceV1| {
        finalized
            .get(&reference.bundle_id)
            .and_then(|legs| legs.get(usize::from(reference.leg_ordinal)))
            .filter(|leg| leg.reference == *reference)
            .map(|leg| leg.delta)
            .ok_or(PrivateSwapRecoveryErrorV1::Reference)
    };
    for (key, reference) in nullifiers.iter() {
        let delta = resolve(reference)?;
        if key.pool.route != delta.route
            || key.pool.pool_id != delta.pool_id
            || !delta.nullifiers.contains(&key.nullifier)
        {
            return Err(PrivateSwapRecoveryErrorV1::Financial);
        }
    }
    for (key, record) in outputs.iter() {
        let delta = resolve(&record.reference)?;
        if record.encrypted_output.commitment != key.commitment
            || key.pool.route != delta.route
            || key.pool.pool_id != delta.pool_id
            || !delta.encrypted_outputs.contains(&record.encrypted_output)
        {
            return Err(PrivateSwapRecoveryErrorV1::Financial);
        }
    }
    for (key, provenance) in roots.iter() {
        match provenance {
            PrivateSettlementRootProvenanceV1::Governance {
                governance_digest,
                admitted_at_height,
            } => {
                if key.epoch != 1
                    || *admitted_at_height == 0
                    || governance.get(&key.pool).is_none_or(|record| {
                        !governance_origin_matches_current_v1(
                            record,
                            *governance_digest,
                            *admitted_at_height,
                        )
                    })
                {
                    return Err(Ordinary::Governance.into());
                }
            }
            PrivateSettlementRootProvenanceV1::Settlement(reference) => {
                let delta = resolve(reference)?;
                if key.epoch <= 1
                    || key.pool.route != delta.route
                    || key.pool.pool_id != delta.pool_id
                {
                    return Err(PrivateSwapRecoveryErrorV1::Financial);
                }
            }
        }
    }

    // Every Settlement root is some finalized leg's, and every finalized leg made one.
    if created_roots.len() != settled_legs {
        return Err(PrivateSwapRecoveryErrorV1::Financial);
    }
    // One root per epoch per note pool, from its governed origin to its current
    // head, appended in finalization order.
    for (key, pool) in pools.iter() {
        let pool_roots = roots_by_pool
            .get(key)
            .ok_or(PrivateSwapRecoveryErrorV1::NotePool)?;
        if !pool_roots.keys().copied().eq(1..=pool.epoch())
            || pool_roots.get(&pool.epoch()) != Some(&pool.root())
        {
            return Err(PrivateSwapRecoveryErrorV1::NotePool);
        }
        let mut previous_height = 0_u64;
        for (&epoch, &root) in pool_roots.range(2..) {
            let Some(PrivateSettlementRootProvenanceV1::Settlement(reference)) =
                roots.get(&PrivateSettlementRootKeyV1 {
                    pool: *key,
                    epoch,
                    root,
                })
            else {
                return Err(PrivateSwapRecoveryErrorV1::NotePool);
            };
            if reference.finalized_height < previous_height {
                return Err(PrivateSwapRecoveryErrorV1::NotePool);
            }
            previous_height = reference.finalized_height;
        }
    }
    if roots_by_pool.keys().any(|key| pools.get(key).is_none()) {
        return Err(PrivateSwapRecoveryErrorV1::NotePool);
    }

    for (bundle_id, abort) in aborts.iter() {
        abort.validate().map_err(|_| Ordinary::Receipt)?;
        if bundle_id != &abort.bundle_id || receipts.get(bundle_id).is_some() {
            return Err(Ordinary::Receipt.into());
        }
    }

    // Staged locks: the ordinary registrations' rows and the priced ones', nothing else.
    for (key, record) in staged_locks.iter() {
        let (
            PrivateSettlementStagedLockKeyV1::Bundle(bundle_id),
            PrivateSettlementStagedLockRecordV1::Bundle {
                barrier,
                registered_at_height,
                pinned_locks,
            },
        ) = (key, record)
        else {
            continue;
        };
        if bundle_id != &barrier.manifest.bundle_id
            || receipts.get(bundle_id).is_some()
            || aborts.get(bundle_id).is_some()
        {
            return Err(Ordinary::Terminal.into());
        }
        for delta in &barrier.deltas {
            let pool_key = note_pool_key_v1(delta)?;
            let governed_pool = governance.get(&pool_key).ok_or(Ordinary::Governance)?;
            let pool = pools.get(&pool_key).ok_or(Ordinary::Pool)?;
            if !anchor_is_retained_at_or_before_head_v1(delta, pool_key, pool, roots)
                || delta.asset_binding_commitment != governed_pool.asset_binding_commitment
                || delta.audit_policy_digest
                    != governed_pool
                        .revision_at(barrier.manifest.authority_context_height)
                        .ok_or(Ordinary::Governance)?
                        .audit_policy_digest
                || delta_touches_financial_rows_v1(
                    delta,
                    pool_key,
                    nullifiers,
                    outputs,
                    recipient_index,
                )
            {
                return Err(Ordinary::Conflict.into());
            }
        }
        for (record_key, record) in
            private_settlement_staged_lock_records_v1(barrier, *registered_at_height, pinned_locks)?
        {
            if expected_staged_locks.insert(record_key, record).is_some() {
                return Err(PrivateSwapRecoveryErrorV1::Locks);
            }
        }
    }
    if expected_staged_locks.len() != staged_locks.iter().count()
        || expected_staged_locks
            .iter()
            .any(|(key, record)| staged_locks.get(key) != Some(record))
    {
        return Err(PrivateSwapRecoveryErrorV1::Locks);
    }
    // Registration of both families admitted no more legs than each pool's
    // cap and tree can take: the registered output rows are as if the last
    // leg were being admitted now.
    let mut output_rows_by_pool = BTreeMap::<PrivateSettlementPoolKeyV1, usize>::new();
    for (key, _) in staged_locks.iter() {
        if let PrivateSettlementStagedLockKeyV1::Output(output) = key {
            *output_rows_by_pool.entry(output.pool).or_insert(0) += 1;
        }
    }
    for (pool_key, rows) in output_rows_by_pool {
        let pool = pools.get(&pool_key).ok_or(Ordinary::Pool)?;
        if !rows.is_multiple_of(PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1)
            || !pool_registration_has_capacity_v1(
                rows - PRIVATE_SETTLEMENT_OUTPUT_SLOTS_V1,
                pool,
                1,
            )
        {
            return Err(Ordinary::Capacity.into());
        }
    }

    // Swap head locks: exactly one per live registration.
    if swap_head_locks.iter().count() != registered_pools.len()
        || swap_head_locks
            .iter()
            .any(|(pool_id, _)| !registered_pools.contains(pool_id))
    {
        return Err(PrivateSwapRecoveryErrorV1::HeadLock);
    }

    // Swap pools: rebuild each head from the initial head through contiguous epochs.
    let mut rebuilt_transitions = 0_usize;
    for (pool_id, record) in swap_pools.iter() {
        if pool_id != &record.config.pool_id
            || match network_id {
                Some(network_id) => record.validate(network_id).is_err(),
                None => record.validate_structure().is_err(),
            }
            || !ladder_config_is_admitted_v1(&record.config)
        {
            return Err(PrivateSwapRecoveryErrorV1::SwapPool);
        }
        let mut cursor = record.initial_head;
        while cursor.epoch < record.head.epoch {
            let key = SwapTransitionKeyV1 {
                pool_id: *pool_id,
                old_epoch: cursor.epoch,
            };
            let transition = swap_transitions
                .get(&key)
                .ok_or(PrivateSwapRecoveryErrorV1::SwapHistory)?;
            if transition.old != cursor
                || cursor.epoch.checked_add(1) != Some(transition.new.epoch)
                || transition.new.validate_for(&record.config).is_err()
                || transition.position.height == 0
                || match transition.cause {
                    SwapTransitionCauseV1::LpUpdate { transaction } => {
                        transaction == Hash::prehashed([0; Hash::LENGTH])
                    }
                    SwapTransitionCauseV1::Settlement { .. } => {
                        completed_transitions.get(&key) != Some(transition)
                    }
                }
            {
                return Err(PrivateSwapRecoveryErrorV1::SwapHistory);
            }
            cursor = transition.new;
            rebuilt_transitions += 1;
        }
        if cursor != record.head
            || swap_transitions
                .get(&SwapTransitionKeyV1 {
                    pool_id: *pool_id,
                    old_epoch: cursor.epoch,
                })
                .is_some()
        {
            return Err(PrivateSwapRecoveryErrorV1::SwapHistory);
        }
    }
    if rebuilt_transitions != swap_transitions.iter().count() {
        return Err(PrivateSwapRecoveryErrorV1::SwapHistory);
    }
    Ok(())
}

/// Whether a registered leg's anchor is a retained root of its pool no later than the head.
///
/// Registration checked the anchor window; after it the head may move any
/// distance, so restore checks retention only.
fn anchor_is_retained_at_or_before_head_v1(
    delta: &PrivateSettlementDeltaV1,
    pool_key: PrivateSettlementPoolKeyV1,
    pool: &PrivateSettlementPoolStateV1,
    roots: &impl StorageReadOnly<PrivateSettlementRootKeyV1, PrivateSettlementRootProvenanceV1>,
) -> bool {
    delta.anchor_epoch != 0
        && delta.anchor_epoch <= pool.epoch()
        && roots
            .get(&PrivateSettlementRootKeyV1 {
                pool: pool_key,
                epoch: delta.anchor_epoch,
                root: delta.anchor_root,
            })
            .is_some()
}

fn delta_touches_financial_rows_v1(
    delta: &PrivateSettlementDeltaV1,
    pool_key: PrivateSettlementPoolKeyV1,
    nullifiers: &impl StorageReadOnly<
        PrivateSettlementNullifierKeyV1,
        PrivateSettlementFinalizationReferenceV1,
    >,
    outputs: &impl StorageReadOnly<PrivateSettlementOutputKeyV1, PrivateSettlementOutputRecordV1>,
    recipient_index: &impl StorageReadOnly<
        PrivacyRecipientIdV1,
        PrivateSettlementFinalizationReferenceV1,
    >,
) -> bool {
    delta.nullifiers.iter().any(|nullifier| {
        nullifiers
            .get(&PrivateSettlementNullifierKeyV1 {
                pool: pool_key,
                nullifier: *nullifier,
            })
            .is_some()
    }) || delta.output_commitments.iter().any(|commitment| {
        outputs
            .get(&PrivateSettlementOutputKeyV1 {
                pool: pool_key,
                commitment: *commitment,
            })
            .is_some()
    }) || delta
        .encrypted_outputs
        .iter()
        .any(|output| recipient_index.get(&output.recipient).is_some())
}

/// Check one live priced registration against pools, locks and certificates.
#[allow(clippy::too_many_arguments)]
fn validate_live_registration_v1(
    registration: &PricedRegistrationV1,
    governance: &impl StorageReadOnly<
        PrivateSettlementPoolKeyV1,
        PrivateSettlementPoolGovernanceProjectionV1,
    >,
    pools: &impl StorageReadOnly<PrivateSettlementPoolKeyV1, PrivateSettlementPoolStateV1>,
    roots: &impl StorageReadOnly<PrivateSettlementRootKeyV1, PrivateSettlementRootProvenanceV1>,
    nullifiers: &impl StorageReadOnly<
        PrivateSettlementNullifierKeyV1,
        PrivateSettlementFinalizationReferenceV1,
    >,
    outputs: &impl StorageReadOnly<PrivateSettlementOutputKeyV1, PrivateSettlementOutputRecordV1>,
    recipient_index: &impl StorageReadOnly<
        PrivacyRecipientIdV1,
        PrivateSettlementFinalizationReferenceV1,
    >,
    swap_pools: &impl StorageReadOnly<SwapPoolIdV1, SwapPoolRecordV1>,
    swap_head_locks: &impl StorageReadOnly<SwapPoolIdV1, SwapHeadLockV1>,
) -> Result<(), PrivateSwapRecoveryErrorV1> {
    let invalid = PrivateSwapRecoveryErrorV1::Registration;
    let barrier = &registration.barrier;
    let swap = &barrier.manifest.intent.swap;
    if registration.validate_shape().is_err()
        || !validate_recorded_certificates_v1(barrier, &registration.recorded)
    {
        return Err(invalid);
    }
    // The pool's exclusion key is this registration, and the book has not moved.
    if swap_head_locks.get(&swap.pool_id)
        != Some(&SwapHeadLockV1 {
            predecessor: swap.predecessor,
            bundle_id: barrier.manifest.intent.bundle_id,
            prepared_digest: barrier.prepared_bundle_digest,
        })
        || swap_pools
            .get(&swap.pool_id)
            .is_none_or(|pool| pool.head != swap.predecessor)
    {
        return Err(PrivateSwapRecoveryErrorV1::HeadLock);
    }
    // Both note anchors are still retained under the pinned governance revisions.
    for (index, delta) in barrier.deltas.iter().enumerate() {
        let pool_key = note_pool_key_v1(delta)?;
        let governed_pool = governance.get(&pool_key).ok_or(invalid)?;
        let pool = pools.get(&pool_key).ok_or(invalid)?;
        if !anchor_is_retained_at_or_before_head_v1(delta, pool_key, pool, roots)
            || registration.note_policy_revisions.get(index)
                != Some(&governed_pool.governance_digest)
            || delta.asset_binding_commitment != governed_pool.asset_binding_commitment
            || delta.audit_policy_digest != governed_pool.audit_policy_digest
            || delta_touches_financial_rows_v1(
                delta,
                pool_key,
                nullifiers,
                outputs,
                recipient_index,
            )
        {
            return Err(invalid);
        }
    }
    Ok(())
}
