//! Execution of the five private-swap instructions against the World.
//!
//! Each operation consumes the one-use carrier binding of its signed
//! transaction, reads committed state through
//! [`PrivateSwapLedgerReadV1`], obtains an infallible write set from the pure
//! planners of [`crate::private_swap::planner`] and stages every write in the
//! transaction overlay. Nothing is written before the plan exists, so a
//! refused operation changes no table. The transaction that records the last
//! Commit certificate stages both note frontiers, every root, nullifier,
//! output and recipient reference, the swap-pool successor with its
//! transition, the terminal receipt and the release of exactly the registered
//! locks in this one overlay.
//!
//! New obligations (a pool or a priced registration) need the committed
//! private-settlement admission. The continuations of a registration (a
//! Commit record, a release after expiry) and the liquidity provider's update
//! of its own book need only a structurally valid committed policy, so a later
//! admission closure cannot strand a registered bundle.

use iroha_crypto::Hash;
use iroha_data_model::{
    NetworkId,
    account::AccountId,
    isi::private_swap::{RegisterPrivateSwapPoolV1, UpdatePrivateSwapPoolV1},
    nexus::{
        LedgerPositionV1, PRICED_SETTLEMENT_MAX_CONTINUATION_TRANSACTION_BYTES_V1,
        PRICED_SETTLEMENT_RESOURCE_LOCKS_V1, PricedBundleIdV1, PricedBundleStateV1,
        PricedPhaseCertificateV1, PricedPrepareBarrierV1, PrivateSettlementCommitteeAuthorityV1,
        PrivateSettlementNullifierKeyV1, PrivateSettlementOutputKeyV1,
        PrivateSettlementPoolGovernanceProjectionV1, PrivateSettlementPoolKeyV1,
        PrivateSettlementPoolStateV1, PrivateSettlementRouteV1, PrivateSwapEventV1, SwapHeadLockV1,
        SwapPoolIdV1, SwapPoolRecordV1, SwapTransitionKeyV1,
    },
    privacy::PrivacyRecipientIdV1,
};
use thiserror::Error;

use super::{StateTransaction, StateView, StorageReadOnly as _, World, WorldReadOnly as _};
use crate::{
    private_settlement::{
        global_state::{
            PrivateSettlementRootKeyV1, PrivateSettlementRootProvenanceV1,
            PrivateSettlementStagedLockKeyV1, PrivateSettlementStagedLockRecordV1,
        },
        protocol::{
            native_private_settlement_route_v1, validate_private_settlement_committee_authority_v1,
        },
    },
    private_swap::{
        carrier::{
            PrivateSwapCarrierBindingErrorV1, PrivateSwapCarrierBindingV1,
            PrivateSwapCarrierIdentityV1, PrivateSwapCarrierKindV1,
        },
        planner::{
            PricedAdmissionV1, PricedCommitRecordPlanV1, PricedExecutionContextV1,
            PricedRegistrationPlanV1, PrivateSwapLedgerErrorV1, PrivateSwapLedgerReadV1,
            plan_priced_commit_record_v1, plan_priced_prepare_registration_v1,
            plan_priced_release_v1, plan_private_swap_pool_registration_v1,
            plan_private_swap_pool_update_v1,
        },
        recovery::{
            PrivateSwapRecoveryErrorV1, private_swap_tables_are_empty_v1,
            validate_private_settlement_and_swap_persisted_state_v1,
        },
    },
};

/// One private-swap event with the position of the transaction that produced it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrivateSwapJournalEntryV1 {
    /// Block height and entrypoint index of the producing transaction.
    pub position: LedgerPositionV1,
    /// The event.
    pub event: PrivateSwapEventV1,
}

/// What a successfully executed private-swap carrier did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrivateSwapExecutionOutcomeV1 {
    /// A swap pool was registered at epoch zero.
    PoolRegistered,
    /// The liquidity provider replaced the book.
    PoolUpdated,
    /// A priced registration and its locks were written.
    PrepareRegistered,
    /// A fully reverified retry of the live registration: nothing was written.
    PrepareAlreadyRegistered,
    /// The first Commit certificate was recorded; nothing else changed.
    CommitRecorded,
    /// The last Commit certificate completed the settlement.
    Completed,
    /// The registered locks were released after expiry.
    Released,
}

/// Why a private-swap carrier was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum PrivateSwapExecutionErrorV1 {
    /// The signed carrier binding is missing, substituted, oversized or used.
    #[error("private-swap carrier binding refused: {0}")]
    Carrier(#[from] PrivateSwapCarrierBindingErrorV1),
    /// Committed private-settlement policy does not admit the operation.
    #[error("private-swap operation is not admitted by committed policy")]
    Capability,
    /// The ledger planner refused the operation.
    #[error("private-swap operation refused: {0}")]
    Ledger(#[from] PrivateSwapLedgerErrorV1),
}

/// Point reads of the planners over one World cut.
///
/// `$this => $world` names the reader and the expression that reaches its
/// World, so the transaction overlay and a committed view read the same
/// tables in the same way.
macro_rules! impl_private_swap_ledger_read_v1 {
    ($reader:ty, $this:ident => $world:expr) => {
        impl PrivateSwapLedgerReadV1 for $reader {
            fn note_governance(
                &self,
                key: &PrivateSettlementPoolKeyV1,
            ) -> Option<&PrivateSettlementPoolGovernanceProjectionV1> {
                let $this = self;
                $world.private_settlement_governance.get(key)
            }

            fn note_pool(
                &self,
                key: &PrivateSettlementPoolKeyV1,
            ) -> Option<&PrivateSettlementPoolStateV1> {
                let $this = self;
                $world.private_settlement_pools.get(key)
            }

            fn note_root_exists(&self, key: &PrivateSettlementRootKeyV1) -> bool {
                let $this = self;
                $world.private_settlement_roots.get(key).is_some()
            }

            fn note_pool_output_rows(
                &self,
                key: &PrivateSettlementPoolKeyV1,
                limit: usize,
            ) -> usize {
                let $this = self;
                $world
                    .private_settlement_staged_locks
                    .range(crate::private_settlement::global_state::pool_output_lock_range_v1(*key))
                    .take(limit)
                    .count()
            }

            fn nullifier_exists(&self, key: &PrivateSettlementNullifierKeyV1) -> bool {
                let $this = self;
                $world.private_settlement_nullifiers.get(key).is_some()
            }

            fn output_exists(&self, key: &PrivateSettlementOutputKeyV1) -> bool {
                let $this = self;
                $world.private_settlement_outputs.get(key).is_some()
            }

            fn recipient_exists(&self, recipient: &PrivacyRecipientIdV1) -> bool {
                let $this = self;
                $world
                    .private_settlement_recipient_index
                    .get(recipient)
                    .is_some()
            }

            fn staged_lock(
                &self,
                key: &PrivateSettlementStagedLockKeyV1,
            ) -> Option<&PrivateSettlementStagedLockRecordV1> {
                let $this = self;
                $world.private_settlement_staged_locks.get(key)
            }

            fn lock_count(&self, owner: &Hash) -> Option<usize> {
                let $this = self;
                $world.private_settlement_lock_counts.get(owner).copied()
            }

            fn ordinary_terminal_exists(&self, bundle_id: &Hash) -> bool {
                let $this = self;
                $world.private_settlement_receipts.get(bundle_id).is_some()
                    || $world.private_settlement_aborts.get(bundle_id).is_some()
            }

            fn swap_pool(&self, pool_id: &SwapPoolIdV1) -> Option<&SwapPoolRecordV1> {
                let $this = self;
                $world.private_swap_pools.get(pool_id)
            }

            fn priced_bundle(&self, bundle_id: &PricedBundleIdV1) -> Option<&PricedBundleStateV1> {
                let $this = self;
                $world.priced_settlement_bundles.get(bundle_id)
            }

            fn swap_head_lock(&self, pool_id: &SwapPoolIdV1) -> Option<&SwapHeadLockV1> {
                let $this = self;
                $world.private_swap_head_locks.get(pool_id)
            }

            fn swap_transition_exists(&self, key: &SwapTransitionKeyV1) -> bool {
                let $this = self;
                $world.private_swap_transitions.get(key).is_some()
            }

            fn route_is_native(&self, route: PrivateSettlementRouteV1, height: u64) -> bool {
                let $this = self;
                // Match native transaction routing: block h consumes the committed
                // global anchor h - 1, including activation and closing boundaries.
                native_private_settlement_route_v1(
                    $world.sumeragi_lanes(),
                    route,
                    height.saturating_sub(1),
                )
                .is_ok()
            }

            fn committee_is_authoritative(
                &self,
                authority: &PrivateSettlementCommitteeAuthorityV1,
                authority_context_height: u64,
            ) -> bool {
                let $this = self;
                validate_private_settlement_committee_authority_v1(
                    $this.0,
                    authority_context_height,
                    authority,
                )
                .is_ok()
            }
        }
    };
}

/// Point reads of the planners over one transaction overlay.
struct WorldPrivateSwapLedgerV1<'a, 'block, 'state>(&'a StateTransaction<'block, 'state>);

impl_private_swap_ledger_read_v1!(WorldPrivateSwapLedgerV1<'_, '_, '_>, this => this.0.world);

/// Point reads of the planners over one committed State view: the
/// authenticated global view a committee checks before its Prepare vote.
pub(crate) struct ViewPrivateSwapLedgerV1<'a, 'state>(pub(crate) &'a StateView<'state>);

impl_private_swap_ledger_read_v1!(ViewPrivateSwapLedgerV1<'_, '_>, this => this.0.world());

/// What a priced committee member reads from one committed State view: the
/// planners' reader, the evaluation context at the view's height, and the
/// committed admission limits a registration would apply.
///
/// The admitted-protocol resolution of `ensure_private_settlement_admitted_v1`
/// is not repeated here; registration applies it in its own overlay.
pub(crate) struct PricedCommitteeViewV1<'a, 'state> {
    /// Point reads of the view.
    pub(crate) ledger: ViewPrivateSwapLedgerV1<'a, 'state>,
    /// Network and height of the view; the transaction index is zero.
    pub(crate) context: PricedExecutionContextV1,
    policy: iroha_data_model::privacy::PrivateSettlementPolicyV1,
    exclusive_deadline: Option<u64>,
}

impl<'a, 'state> PricedCommitteeViewV1<'a, 'state> {
    /// Read the committed private-settlement policy of `state` at `height`.
    ///
    /// Returns `None` when the policy cannot be read.
    pub(crate) fn read(state: &'a StateView<'state>, height: u64) -> Option<Self> {
        let key = iroha_data_model::privacy::PrivacyProtocolPolicyKeyV1::new(
            iroha_data_model::privacy::PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
        );
        let protocol = state.world().privacy_protocol_policies.get(&key);
        let policy =
            crate::private_settlement::policy::read(state.world().parameters(), protocol, height)
                .ok()?;
        let exclusive_deadline =
            iroha_data_model::privacy::private_settlement_admission_deadline_v1(&policy, protocol);
        Some(Self {
            ledger: ViewPrivateSwapLedgerV1(state),
            context: PricedExecutionContextV1 {
                network_id: state.network_id,
                position: LedgerPositionV1 {
                    height,
                    transaction_index: 0,
                },
            },
            policy,
            exclusive_deadline,
        })
    }

    /// The committed admission limits of the view.
    pub(crate) fn admission(&self) -> PricedAdmissionV1<'_> {
        PricedAdmissionV1 {
            limits: &self.policy.current_limits,
            exclusive_deadline: self.exclusive_deadline,
        }
    }
}

impl StateTransaction<'_, '_> {
    /// Install the exact direct private-swap carrier derived from a signed payload.
    ///
    /// Passing `None` clears the prior transaction's binding. Nested execution
    /// paths must never install or reset this value.
    pub(crate) fn bind_private_swap_carrier_v1(
        &mut self,
        binding: Option<PrivateSwapCarrierBindingV1>,
    ) {
        self.private_swap_carrier_binding = binding;
    }

    /// Consume the exact signed private-swap carrier once.
    ///
    /// A priced registration is bounded by the committed carrier limit of the
    /// private-settlement policy; the four other carriers by the continuation
    /// frame bound every registration pins.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapCarrierBindingErrorV1`] in genesis, without a
    /// binding, for another instruction or kind, over the frame bound, or on
    /// a second use.
    pub(crate) fn consume_private_swap_carrier_binding_v1(
        &mut self,
        executing: PrivateSwapCarrierIdentityV1,
    ) -> Result<(), PrivateSwapCarrierBindingErrorV1> {
        if self.block_height() <= 1 {
            return Err(PrivateSwapCarrierBindingErrorV1::GenesisCarrier);
        }
        let kind = self
            .private_swap_carrier_binding
            .as_ref()
            .ok_or(PrivateSwapCarrierBindingErrorV1::MissingBinding)?
            .kind();
        let max_signed_transaction_bytes = if kind == PrivateSwapCarrierKindV1::RegisterPrepare {
            self.private_settlement_policy_v1()
                .map_err(|_| PrivateSwapCarrierBindingErrorV1::Policy)?
                .current_limits
                .max_carrier_bytes
        } else {
            PRICED_SETTLEMENT_MAX_CONTINUATION_TRANSACTION_BYTES_V1
        };
        self.private_swap_carrier_binding
            .as_mut()
            .ok_or(PrivateSwapCarrierBindingErrorV1::MissingBinding)?
            .consume(executing, max_signed_transaction_bytes)
    }

    /// The private-swap events this transaction produced, in execution order.
    // TODO: publish these through a selected event definition of the
    // `iroha.private_swap.v1` addition (the precedent is `iroha.events.ivm_c10.v1`
    // with its output projection). Until then they are observable only inside
    // the producing transaction.
    #[must_use]
    pub fn private_swap_events_v1(&self) -> &[PrivateSwapJournalEntryV1] {
        &self.private_swap_events
    }

    /// The authenticated network and position of the executing transaction.
    fn priced_execution_context_v1(
        &self,
    ) -> Result<PricedExecutionContextV1, PrivateSwapCarrierBindingErrorV1> {
        let transaction_index = self
            .current_entrypoint_index
            .and_then(|index| u32::try_from(index).ok())
            .ok_or(PrivateSwapCarrierBindingErrorV1::Position)?;
        Ok(PricedExecutionContextV1 {
            network_id: self.network_id,
            position: LedgerPositionV1 {
                height: self.block_height(),
                transaction_index,
            },
        })
    }

    fn journal_private_swap_event_v1(
        &mut self,
        position: LedgerPositionV1,
        event: PrivateSwapEventV1,
    ) {
        self.private_swap_events
            .push(PrivateSwapJournalEntryV1 { position, event });
    }

    /// Register one swap pool at epoch zero for its authenticated owner.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapExecutionErrorV1`] for the first refusal; nothing
    /// is written then.
    pub(crate) fn apply_private_swap_pool_registration_v1(
        &mut self,
        owner: &AccountId,
        instruction: &RegisterPrivateSwapPoolV1,
    ) -> Result<PrivateSwapExecutionOutcomeV1, PrivateSwapExecutionErrorV1> {
        let context = self.priced_execution_context_v1()?;
        self.ensure_private_settlement_admitted_v1()
            .map_err(|_| PrivateSwapExecutionErrorV1::Capability)?;
        let plan = plan_private_swap_pool_registration_v1(
            &WorldPrivateSwapLedgerV1(self),
            &context,
            owner,
            instruction,
        )?;
        self.world
            .private_swap_pools
            .insert(plan.pool_id, plan.record);
        self.journal_private_swap_event_v1(context.position, plan.event);
        Ok(PrivateSwapExecutionOutcomeV1::PoolRegistered)
    }

    /// Replace a swap pool's book by its owner: a compare-and-set on the head.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapExecutionErrorV1`] for the first refusal; nothing
    /// is written then.
    pub(crate) fn apply_private_swap_pool_update_v1(
        &mut self,
        owner: &AccountId,
        instruction: &UpdatePrivateSwapPoolV1,
    ) -> Result<PrivateSwapExecutionOutcomeV1, PrivateSwapExecutionErrorV1> {
        let context = self.priced_execution_context_v1()?;
        // The transition names the entrypoint hash of the owner's transaction.
        let transaction = self
            .tx_call_hash
            .ok_or(PrivateSwapCarrierBindingErrorV1::Position)?;
        self.ensure_private_settlement_continuation_v1()
            .map_err(|_| PrivateSwapExecutionErrorV1::Capability)?;
        let plan = plan_private_swap_pool_update_v1(
            &WorldPrivateSwapLedgerV1(self),
            &context,
            owner,
            transaction,
            instruction,
        )?;
        self.world
            .private_swap_pools
            .insert(plan.pool_id, plan.record);
        self.world
            .private_swap_transitions
            .insert(plan.transition_key, plan.transition);
        self.journal_private_swap_event_v1(context.position, plan.event);
        Ok(PrivateSwapExecutionOutcomeV1::PoolUpdated)
    }

    /// Plan a priced registration with the proof system this build links.
    fn plan_priced_registration_with_linked_proof_system_v1(
        &self,
        context: &PricedExecutionContextV1,
        admission: &PricedAdmissionV1<'_>,
        sponsor: &AccountId,
        barrier: &PricedPrepareBarrierV1,
    ) -> Result<Option<PricedRegistrationPlanV1>, PrivateSwapLedgerErrorV1> {
        let ledger = WorldPrivateSwapLedgerV1(self);
        // Tests may route this thread through the PROBE statement digest. It is
        // not the swap relation; production always takes the linked system.
        #[cfg(test)]
        if crate::private_swap::protocol::probe::execution_probe_installed_v1() {
            return crate::private_swap::planner::plan_priced_prepare_registration_with_proof_system_v1(
                &ledger,
                context,
                admission,
                &crate::private_swap::protocol::probe::PrivateSwapProofProbeForTestV1::default(),
                sponsor,
                barrier,
            );
        }
        plan_priced_prepare_registration_v1(&ledger, context, admission, sponsor, barrier)
    }

    /// Register one certified priced Prepare barrier with its locks.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapExecutionErrorV1`] for the first refusal; nothing
    /// is written then.
    // A live registration is an obligation of the runtime kernel
    // (`runtime::obligations`, priced settlement class): both Commit records
    // and the release complete it, so they run while the addition's admission
    // is closed or completion-only, and a change set that would leave either
    // unexecutable, or an executor replacement, is refused while it is live.
    // TODO: capture each registration's completion closure by definition id
    // (precedent: `runtime::native_amx_capture`) with its pinned verifier,
    // authority, storage and budget definitions and its closure-gap and
    // persistence checks, so that a change set may rebind the continuations
    // beside retained code. Until then the predecessor bindings of both
    // continuations stay pinned while a bundle is registered.
    pub(crate) fn apply_priced_prepare_registration_v1(
        &mut self,
        sponsor: &AccountId,
        barrier: &PricedPrepareBarrierV1,
    ) -> Result<PrivateSwapExecutionOutcomeV1, PrivateSwapExecutionErrorV1> {
        let context = self.priced_execution_context_v1()?;
        self.ensure_private_settlement_admitted_v1()
            .map_err(|_| PrivateSwapExecutionErrorV1::Capability)?;
        let policy = self
            .private_settlement_policy_v1()
            .map_err(|_| PrivateSwapExecutionErrorV1::Capability)?;
        let protocol =
            self.world
                .privacy_protocol_policies
                .get(&iroha_data_model::privacy::PrivacyProtocolPolicyKeyV1::new(
                iroha_data_model::privacy::PrivacyRuntimeProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
            ));
        let admission = PricedAdmissionV1 {
            limits: &policy.current_limits,
            exclusive_deadline: iroha_data_model::privacy::private_settlement_admission_deadline_v1(
                &policy, protocol,
            ),
        };
        let Some(plan) = self.plan_priced_registration_with_linked_proof_system_v1(
            &context, &admission, sponsor, barrier,
        )?
        else {
            return Ok(PrivateSwapExecutionOutcomeV1::PrepareAlreadyRegistered);
        };
        debug_assert_eq!(
            plan.resource_locks.len(),
            PRICED_SETTLEMENT_RESOURCE_LOCKS_V1
        );
        // Every fallible check completed above. The remaining writes are an
        // infallible overlay update committed only by `StateTransaction::apply`.
        // The derived owner count has no expiry-index entry: the block-start
        // sweep of ordinary bundles never releases priced locks.
        self.world
            .private_settlement_lock_counts
            .insert(plan.bundle_id.0, plan.resource_locks.len());
        for (key, record) in plan.resource_locks {
            self.world
                .private_settlement_staged_locks
                .insert(key, record);
        }
        self.world
            .private_swap_head_locks
            .insert(plan.pool_id, plan.head_lock);
        self.world.priced_settlement_bundles.insert(
            plan.bundle_id,
            PricedBundleStateV1::Registered(plan.registration),
        );
        self.journal_private_swap_event_v1(context.position, plan.event);
        Ok(PrivateSwapExecutionOutcomeV1::PrepareRegistered)
    }

    /// Remove exactly the registered locks of one priced bundle.
    fn release_priced_locks_v1(
        &mut self,
        bundle_id: PricedBundleIdV1,
        pool_id: SwapPoolIdV1,
        released_locks: Vec<PrivateSettlementStagedLockKeyV1>,
    ) {
        for key in released_locks {
            self.world.private_settlement_staged_locks.remove(key);
        }
        self.world
            .private_settlement_lock_counts
            .remove(bundle_id.0);
        self.world.private_swap_head_locks.remove(pool_id);
    }

    /// Record one Commit certificate; the last one completes the settlement.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapExecutionErrorV1`] for the first refusal; nothing
    /// is written then, and an earlier record stays as it was.
    pub(crate) fn apply_priced_commit_record_v1(
        &mut self,
        certificate: &PricedPhaseCertificateV1,
    ) -> Result<PrivateSwapExecutionOutcomeV1, PrivateSwapExecutionErrorV1> {
        let context = self.priced_execution_context_v1()?;
        self.ensure_private_settlement_continuation_v1()
            .map_err(|_| PrivateSwapExecutionErrorV1::Capability)?;
        let plan =
            plan_priced_commit_record_v1(&WorldPrivateSwapLedgerV1(self), &context, certificate)?;
        match plan {
            PricedCommitRecordPlanV1::Recorded(plan) => {
                let plan = *plan;
                self.world.priced_settlement_bundles.insert(
                    plan.bundle_id,
                    PricedBundleStateV1::Registered(plan.registration),
                );
                self.journal_private_swap_event_v1(context.position, plan.event);
                Ok(PrivateSwapExecutionOutcomeV1::CommitRecorded)
            }
            PricedCommitRecordPlanV1::Completed(plan) => {
                let plan = *plan;
                // Every fallible check completed above. Both note deltas, the
                // book transition, the receipt and the release are staged in
                // this one overlay and published together or not at all.
                for leg in plan.legs {
                    self.world
                        .private_settlement_pools
                        .insert(leg.key, leg.next_pool);
                    self.world.private_settlement_roots.insert(
                        leg.root_key,
                        PrivateSettlementRootProvenanceV1::Settlement(leg.reference),
                    );
                    for key in leg.nullifiers {
                        self.world
                            .private_settlement_nullifiers
                            .insert(key, leg.reference);
                    }
                    for (key, output) in leg.outputs {
                        self.world.private_settlement_outputs.insert(key, output);
                    }
                    for recipient in leg.recipients {
                        self.world
                            .private_settlement_recipient_index
                            .insert(recipient, leg.reference);
                    }
                }
                self.world
                    .private_swap_pools
                    .insert(plan.pool_id, plan.pool);
                self.world
                    .private_swap_transitions
                    .insert(plan.transition_key, plan.transition);
                self.release_priced_locks_v1(plan.bundle_id, plan.pool_id, plan.released_locks);
                self.world
                    .priced_settlement_bundles
                    .insert(plan.bundle_id, PricedBundleStateV1::Completed(plan.receipt));
                for event in plan.events {
                    self.journal_private_swap_event_v1(context.position, event);
                }
                Ok(PrivateSwapExecutionOutcomeV1::Completed)
            }
        }
    }

    /// Release exactly the registered locks of a bundle after its expiry.
    ///
    /// # Errors
    ///
    /// Returns [`PrivateSwapExecutionErrorV1`] for the first refusal; nothing
    /// is written then.
    pub(crate) fn apply_priced_release_v1(
        &mut self,
        bundle_id: &PricedBundleIdV1,
        prepared_bundle_digest: &Hash,
    ) -> Result<PrivateSwapExecutionOutcomeV1, PrivateSwapExecutionErrorV1> {
        let context = self.priced_execution_context_v1()?;
        self.ensure_private_settlement_continuation_v1()
            .map_err(|_| PrivateSwapExecutionErrorV1::Capability)?;
        let plan = plan_priced_release_v1(
            &WorldPrivateSwapLedgerV1(self),
            &context,
            bundle_id,
            prepared_bundle_digest,
        )?;
        self.release_priced_locks_v1(plan.bundle_id, plan.pool_id, plan.released_locks);
        self.world
            .priced_settlement_bundles
            .insert(plan.bundle_id, PricedBundleStateV1::Released(plan.release));
        self.journal_private_swap_event_v1(context.position, plan.event);
        Ok(PrivateSwapExecutionOutcomeV1::Released)
    }
}

/// Validate one cut of the thirteen tables with the union validator when it holds a swap row.
macro_rules! validate_swap_cut {
    ($world:expr, $network_id:expr, $cut:ident) => {{
        let world: &World = $world;
        let swap_pools = world.private_swap_pools.$cut();
        let priced_bundles = world.priced_settlement_bundles.$cut();
        let swap_head_locks = world.private_swap_head_locks.$cut();
        let swap_transitions = world.private_swap_transitions.$cut();
        if private_swap_tables_are_empty_v1(
            &swap_pools,
            &priced_bundles,
            &swap_head_locks,
            &swap_transitions,
        ) {
            Ok(false)
        } else {
            validate_private_settlement_and_swap_persisted_state_v1(
                $network_id,
                &world.private_settlement_governance.$cut(),
                &world.private_settlement_pools.$cut(),
                &world.private_settlement_roots.$cut(),
                &world.private_settlement_nullifiers.$cut(),
                &world.private_settlement_outputs.$cut(),
                &world.private_settlement_recipient_index.$cut(),
                &world.private_settlement_staged_locks.$cut(),
                &world.private_settlement_receipts.$cut(),
                &world.private_settlement_aborts.$cut(),
                &swap_pools,
                &priced_bundles,
                &swap_head_locks,
                &swap_transitions,
            )
            .map(|()| true)
        }
    }};
}

/// Validate the current cut of `world` when it holds any private-swap row.
///
/// Returns `Ok(false)` without validating when all four swap tables are empty:
/// that cut is an ordinary private-settlement state and the caller applies the
/// ordinary validator. With `network_id` absent the network-bound checks are
/// left to [`crate::private_swap::recovery::validate_private_swap_network_binding_v1`].
///
/// # Errors
///
/// Returns [`PrivateSwapRecoveryErrorV1`] for the first inconsistency.
pub(crate) fn validate_private_settlement_and_swap_world_v1(
    world: &World,
    network_id: Option<&NetworkId>,
) -> Result<bool, PrivateSwapRecoveryErrorV1> {
    validate_swap_cut!(world, network_id, view)
}

/// Validate the predecessor of the last block of `world` when it holds any private-swap row.
///
/// Replacing the last block after a restart reverts to this cut, so it is held
/// to the same rules as the current one.
///
/// # Errors
///
/// Returns [`PrivateSwapRecoveryErrorV1`] for the first inconsistency.
pub(crate) fn validate_private_settlement_and_swap_predecessor_v1(
    world: &World,
) -> Result<(), PrivateSwapRecoveryErrorV1> {
    let validated: Result<bool, PrivateSwapRecoveryErrorV1> =
        validate_swap_cut!(world, None, block_and_revert);
    validated.map(|_| ())
}

#[cfg(test)]
mod tests;
