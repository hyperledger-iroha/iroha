//! Audit of one completed payment before it may stand for its later repeats.
//!
//! A repeat skips policy, permission and account reads. That is sound only when
//! the original changed nothing such a read can observe. The audit visits every
//! World overlay and checks the other effects a State child can publish. The
//! exhaustive World pattern forces review of new fields outside the inventory.

use super::*;

/// Whether a private journal holds no edit, including a no-op one.
trait UntouchedField {
    fn untouched(&self) -> bool;
}

impl<V: mv::CellValue, C: Send + Sync + 'static> UntouchedField for CellTransaction<'_, '_, V, C> {
    fn untouched(&self) -> bool {
        self.touched_value().is_none()
    }
}

/// Both admitted and deferred journals expose the exact number of touches.
/// An empty journal needs no cursor step or generic preimage projection. A
/// nonempty journal retains the original first read, including its checks.
#[expect(
    clippy::inline_always,
    reason = "keep the empty test next to construction of the touch iterator"
)]
#[inline(always)]
fn no_touches(entries: impl ExactSizeIterator) -> bool {
    entries.len() == 0 || first_touch_absent(entries)
}

/// Keep the key and value lookup machinery off the empty-journal path.
#[cold]
#[inline(never)]
fn first_touch_absent(mut entries: impl Iterator) -> bool {
    entries.next().is_none()
}

impl<K: MvKey, V: MvValue> UntouchedField for WorldMap<'_, '_, K, V> {
    #[expect(
        clippy::inline_always,
        reason = "avoid calling a separate function per map type in the World inventory walk"
    )]
    #[inline(always)]
    fn untouched(&self) -> bool {
        no_touches(self.touched_entries())
    }
}

impl UntouchedField for TriggerSetTransaction<'_, '_> {
    fn untouched(&self) -> bool {
        self.persistent_touches() == 0
    }
}

impl UntouchedField for crate::runtime::execution::SelectionTransaction<'_, '_> {
    fn untouched(&self) -> bool {
        self.touched_value().is_none()
    }
}

macro_rules! admitted_map_untouched {
    ($world:ident, $field:ident) => {
        no_touches($world.$field.touched_entries())
    };
}

macro_rules! untouched_field {
    // The caller checks these two quantity owners against its exact payment.
    ($world:ident, assets) => {
        true
    };
    ($world:ident, asset_definitions) => {
        true
    };
    // Execution-pool maps carry their own admission modes.
    ($world:ident, runtime_generic_values) => {
        admitted_map_untouched!($world, runtime_generic_values)
    };
    ($world:ident, runtime_generic_artifacts) => {
        admitted_map_untouched!($world, runtime_generic_artifacts)
    };
    ($world:ident, consensus_evidence) => {
        admitted_map_untouched!($world, consensus_evidence)
    };
    ($world:ident, sccp_committee_generations) => {
        admitted_map_untouched!($world, sccp_committee_generations)
    };
    ($world:ident, sccp_anchor_chunks) => {
        admitted_map_untouched!($world, sccp_anchor_chunks)
    };
    ($world:ident, sccp_forgery_offences) => {
        admitted_map_untouched!($world, sccp_forgery_offences)
    };
    ($world:ident, sccp_reconciliations) => {
        admitted_map_untouched!($world, sccp_reconciliations)
    };
    ($world:ident, sccp_reconciliation_proven) => {
        admitted_map_untouched!($world, sccp_reconciliation_proven)
    };
    ($world:ident, sccp_pending_refund_amount) => {
        admitted_map_untouched!($world, sccp_pending_refund_amount)
    };
    ($world:ident, sccp_reconciliation_due) => {
        admitted_map_untouched!($world, sccp_reconciliation_due)
    };
    ($world:ident, sccp_light_client_sets) => {
        admitted_map_untouched!($world, sccp_light_client_sets)
    };
    ($world:ident, $field:ident) => {
        UntouchedField::untouched(&$world.$field)
    };
}

macro_rules! untouched_fields {
    ($world:ident; [$($prefix:ident),* $(,)?] [$($privacy:ident),* $(,)?] [$($suffix:ident),* $(,)?]) => {{
        // Borrow without moving any owner. A new transaction field must either
        // join the inventory walk or receive an explicit disposition here.
        let WorldTransaction {
            $($prefix: _,)*
            $($privacy: _,)*
            $($suffix: _,)*
            // changed_only_quantities checks these journals, staged values,
            // pending effects and sticky refusals after the inventory walk.
            uid_binding_execution: _,
            quantity_mutation_observation: _,
            retail_fee_assessment: _,
            retail_fee_assessment_marker_pending: _,
            retail_fee_observed_payments: _,
            retail_fee_exempt_payments: _,
            retail_fee_pending_transcripts: _,
            retail_fee_pending_credits: _,
            dataspace_catalog: _,
            axt_authorization_transitioned: _,
            internal_event_buf: _,
            execution_deferral: _,
            // PaymentObservation checks every emitted external event before
            // apply appends this buffer to the borrowed parent destination.
            external_event_buf: _,
            external_event_sink: _,
            // Loaned packing and event storage returns no child facts.
            transfer_digest_scratch: _,
            event_scratch: _,
            // Decoder controls and immutable preimages are execution inputs.
            policy_decode_controls: _,
            payment_keys: _,
            // Clock and receipt identity are inputs to the fee journals above.
            retail_fee_now_ms: _,
            retail_fee_height: _,
            retail_fee_source_transaction_hash: _,
            // Routing inputs and the per-child comparison baseline are local.
            // Only the checked transition set propagates to the parent.
            axt_current_slot: _,
            axt_lane_map: _,
            current_dataspace_id: _,
            axt_last_authorization_identities: _,
            // Borrowed metrics handle, with no World edits to apply.
            #[cfg(feature = "telemetry")]
            telemetry: _,
        } = $world;

        // Evaluate every field in inventory order, even after the first edit.
        let mut clean = true;
        $(clean &= untouched_field!($world, $prefix);)*
        $(clean &= untouched_field!($world, $privacy);)*
        $(clean &= untouched_field!($world, $suffix);)*
        clean
    }};
}

/// Whether two versions of a definition agree on everything but their total.
///
/// The model compares definitions by identity alone, so `==` cannot answer this.
/// A new field fails to compile here until it is compared or excused.
fn differs_only_in_total(before: &AssetDefinition, after: &AssetDefinition) -> bool {
    let AssetDefinition {
        id,
        name,
        description,
        alias,
        spec,
        mintable,
        logo,
        metadata,
        balance_scope_policy,
        owning_domain,
        owned_by,
        total_quantity: _,
        confidential_policy,
    } = before;
    id == &after.id
        && name == &after.name
        && description == &after.description
        && alias == &after.alias
        && spec == &after.spec
        && mintable == &after.mintable
        && logo == &after.logo
        && metadata == &after.metadata
        && balance_scope_policy == &after.balance_scope_policy
        && owning_domain == &after.owning_domain
        && owned_by == &after.owned_by
        && confidential_policy == &after.confidential_policy
}

impl WorldTransaction<'_, '_> {
    /// Whether every edit is one of the named present balances or the total of
    /// one present definition, and no other effect waits for application.
    fn changed_only_quantities(
        &self,
        balances: &[AssetId],
        definition: &AssetDefinitionId,
    ) -> bool {
        let world = self;
        if !with_world_overlay_fields!(untouched_fields, world) {
            return false;
        }
        let only_balances = self.assets.touched_entries().all(|entry| {
            entry.before.is_some() && entry.after.is_some() && balances.contains(entry.key)
        });
        let only_total = self.asset_definitions.touched_entries().all(|entry| {
            let (Some(before), Some(after)) = (entry.before, entry.after) else {
                return false;
            };
            entry.key == definition && differs_only_in_total(before, after)
        });
        only_balances
            && only_total
            && !self.assets.has_raw_write()
            && !self.asset_definitions.has_raw_write()
            && self.uid_binding_execution.as_ref().is_none_or(
                super::asset_uid::binding_custody::retry::BindingInvocation::met_no_binding,
            )
            && self.quantity_mutation_observation.is_unused()
            && self.retail_fee_assessment.is_none()
            && !self.retail_fee_assessment_marker_pending
            && self.retail_fee_observed_payments.is_empty()
            && self.retail_fee_exempt_payments.is_empty()
            && self.retail_fee_pending_transcripts.is_empty()
            && self.retail_fee_pending_credits.is_empty()
            && !self.dataspace_catalog.is_staged()
            && self.axt_authorization_transitioned.is_empty()
            && self.internal_event_buf.is_empty()
            && !self.execution_deferral.borrow().is_refused()
    }
}

impl StateTransaction<'_, '_> {
    /// Whether this completed child changed only one payment's quantities and
    /// staged only that payment's own evidence.
    ///
    /// Its execution must also have used no input that a later equal payment
    /// could see differently: the built-in executor, no fraud or lane policy
    /// engine, and no genesis or native-context capability.
    pub(in crate::state) fn applied_one_plain_payment(
        &self,
        call: &Hash,
        balances: &[AssetId],
        definition: &AssetDefinitionId,
    ) -> bool {
        let [transcript] = self.pending_transfer_transcripts.as_slice() else {
            return false;
        };
        let prepared_transfer_transcript::PendingSources::One(source) =
            &self.pending_fastpq_source_captures
        else {
            return false;
        };
        let plain_policy = matches!(self.world.executor.get(), Executor::Initial)
            && !self.fraud_monitoring.policy.enabled
            && self.lane_compliance.is_none()
            && !self._curr_block.is_genesis()
            && self.genesis_crypto_policy.is_none()
            && self.genesis_staking_policy.is_none()
            && self.genesis_runtime_foundation.is_none()
            && self.genesis_execution_scope.is_none()
            && self.native_execution.is_none()
            && self.world.triggers.data_triggers().is_empty()
            && !self
                .world
                .c10_trigger_candidates
                .iter()
                .any(|(_, kind)| *kind == iroha_data_model::events::TriggeringEventType::Data);
        let own_evidence = &transcript.batch_hash == call
            && self.tx_call_hash.as_ref() == Some(call)
            && source.entry_hash() == *call
            && !source.is_protocol_purpose()
            && !self.fastpq_transcripts.contains_key(call)
            && self.execution_effects_admit_any_amount();
        let no_other_effect = self.c10_execution.is_none()
            && self.local_storage_refusal.is_none()
            && self.private_sponsor_registration.is_none()
            && self.canonical_runtime.touched_value().is_none()
            && self.commit_topology.touched_value().is_none()
            && self.prev_commit_topology.touched_value().is_none()
            && self.pending_lane_lifecycle.is_none()
            && !self.zk.is_staged()
            && self.pending_public_lane_slash_observability.is_empty()
            && self.public_lane_staking_status_overlay.is_empty()
            && self.zk_confidential_ops_in_tx == 0
            && self.zk_verify_calls_in_tx == 0
            && self.zk_proof_bytes_in_tx == 0
            && self.zk_nullifiers_in_tx == 0
            && self.zk_commitments_in_tx == 0
            && self.confidential_gas_used_in_tx == 0
            && self.privacy_actions_in_tx == 0
            && self.privacy_bytes_in_tx == 0
            && self.sccp_verifier_work_in_tx
                == iroha_sccp::light_client::SccpVerifierWorkV1::default()
            && self.data_trigger_firings_in_tx == 0
            && self.implicit_account_creations_in_tx == 0
            && self.deferred_governance_ballot_penalties.is_empty()
            && self.private_swap_events.is_empty()
            && self.pending_axt_envelopes.is_empty()
            && self.pending_batch_transfer_outcomes.is_empty();
        #[cfg(feature = "zk-preverify")]
        let no_other_effect = no_other_effect && !self.zk_dedup.may_have_edits();
        plain_policy
            && own_evidence
            && no_other_effect
            && self.world.changed_only_quantities(balances, definition)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        fastpq_quantity_write_plan::{ExpectedQuantityWrite, QuantityWriteKey, QuantityWritePlan},
        *,
    };
    use crate::{kura::Kura, query::store::LiveQueryStore};
    use iroha_data_model::{
        account::Account,
        asset::{Asset, AssetBalancePolicy, AssetDefinition},
        block::BlockHeader,
        domain::Domain,
    };
    use iroha_test_samples::{ALICE_ID, BOB_ID};

    /// Count cursor calls, including attempts to advance an empty journal.
    struct Probe<'a> {
        /// Keys in canonical order.
        keys: std::ops::Range<usize>,
        /// Set even when the cursor has no next item.
        calls: &'a std::cell::Cell<usize>,
    }

    impl Iterator for Probe<'_> {
        type Item = usize;

        fn next(&mut self) -> Option<usize> {
            self.calls.set(self.calls.get() + 1);
            self.keys.next()
        }

        fn size_hint(&self) -> (usize, Option<usize>) {
            self.keys.size_hint()
        }
    }

    impl ExactSizeIterator for Probe<'_> {}

    /// An edited journal must still project its first row. Only an empty
    /// one can skip the call entirely.
    #[test]
    fn empty_audit_skips_only_the_exhausted_cursor() {
        for count in [0, 1, 2, 12] {
            let calls = std::cell::Cell::new(0);
            let keys = 0..count;
            let expected = keys.clone().next().is_none();
            assert_eq!(
                no_touches(Probe {
                    keys,
                    calls: &calls
                }),
                expected
            );
            assert_eq!(calls.get(), usize::from(count != 0));
        }
    }

    fn permit(
        key: QuantityWriteKey,
        before: &Quantity,
        after: &Quantity,
    ) -> QuantityWritePlan<QuantityWriteKey, Quantity> {
        let row = ExpectedQuantityWrite {
            key,
            before: before.clone(),
            after: after.clone(),
        };
        QuantityWritePlan::from_net_writes(
            core::iter::once(row),
            &iroha_allocation::AllocationBudget::new(1 << 16),
        )
        .unwrap()
    }

    /// Change one present balance as a transfer does, or remove it.
    fn balance(world: &mut WorldTransaction<'_, '_>, id: &AssetId, after: Option<u32>) {
        let before = world.assets.get(id).unwrap().as_ref().clone();
        let next = Quantity::from(after.unwrap_or(0));
        let mut plan = permit(QuantityWriteKey::Balance(id.clone()), &before, &next);
        world
            .assets
            .write_balance(id.clone(), after.map(|_| AssetValue::new(next)), &mut plan);
        assert!(plan.finish().is_ok());
    }

    /// Each edit starts from a fresh child. Only quantity changes of the named
    /// balances and definition may pass, and even an edit without effect fails.
    #[test]
    fn only_named_quantity_edits_pass_the_world_audit() {
        let domain = DomainId::try_new("audit", "universal").unwrap();
        let coin =
            AssetDefinitionId::derive_from_components(domain.clone(), "coin".parse().unwrap());
        let [alice, bob] = [&*ALICE_ID, &*BOB_ID].map(|id| AssetId::of(coin.clone(), id.clone()));
        let world = World::with_assets(
            [Domain::new(domain.clone()).build(&ALICE_ID)],
            [&*ALICE_ID, &*BOB_ID].map(|id| Account::new(id.clone()).build(id)),
            [AssetDefinition::numeric(
                coin.clone(),
                "Audit coin".to_owned(),
                AssetBalancePolicy::Global,
                None,
            )
            .build(&ALICE_ID)],
            [&alice, &bob].map(|id| Asset::new(id.clone(), Quantity::from(20_u32))),
            [],
        );
        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let header = BlockHeader::new(iroha_primitives::nonzero!(1_u64), None, None, 0, 0);
        let mut block = state.block(header);
        let named = [alice.clone(), bob.clone()];
        let mut audit = |edit: &dyn Fn(&mut WorldTransaction<'_, '_>), balances: &[AssetId]| {
            let mut child = block.transaction();
            edit(&mut child.world);
            let world = &child.world;
            assert_eq!(
                world.domains.untouched(),
                world.domains.touched_entries().next().is_none()
            );
            assert_eq!(
                world.accounts.untouched(),
                world.accounts.touched_entries().next().is_none()
            );
            assert_eq!(
                admitted_map_untouched!(world, runtime_generic_values),
                world
                    .runtime_generic_values
                    .touched_entries()
                    .next()
                    .is_none()
            );
            child.world.changed_only_quantities(balances, &coin)
        };
        assert!(audit(&|_| {}, &[]));
        // An open, read-only journal has no touches. Removing even absent
        // entries creates real touches, including after promotion to a tree.
        assert!(audit(
            &|world| {
                let _ = world.domains.journal_mut();
            },
            &named
        ));
        assert!(!audit(
            &|world| {
                for name in ["missing", "absent", "unknown", "other", "empty"] {
                    let key = DomainId::try_new(name, "universal").unwrap();
                    assert!(world.domains.remove(key).is_none());
                }
            },
            &named
        ));
        assert!(audit(&|world| balance(world, &alice, Some(7)), &named));
        assert!(!audit(
            &|world| balance(world, &alice, Some(7)),
            &named[1..]
        ));
        // A removed balance also removes its holder entry.
        assert!(!audit(&|world| balance(world, &alice, None), &named));
        assert!(audit(
            &|world| {
                let before = world
                    .asset_definitions
                    .get(&coin)
                    .unwrap()
                    .total_quantity()
                    .clone();
                let after = Quantity::from(39_u32);
                let mut plan = permit(QuantityWriteKey::Supply(coin.clone()), &before, &after);
                assert!(
                    world
                        .asset_definitions
                        .write_supply(&coin, after, &mut plan)
                );
                assert!(plan.finish().is_ok());
            },
            &named
        ));
        // Another field of the same definition may decide a later payment.
        assert!(!audit(
            &|world| {
                world
                    .asset_definitions
                    .metadata_mut(&coin)
                    .unwrap()
                    .set_owned_by(BOB_ID.clone());
            },
            &named
        ));
        // A raw lease carries no permit, whatever it writes.
        assert!(!audit(
            &|world| {
                let _ = world.assets.get_mut(&alice).unwrap();
            },
            &named
        ));
        assert!(!audit(
            &|world| {
                let _ = world.asset_definitions.get_mut(&coin).unwrap();
            },
            &named
        ));
        assert!(!audit(
            &|world| {
                let _ = world.domains.get_mut(&domain).unwrap();
            },
            &named
        ));
        assert!(!audit(
            &|world| {
                let _ = world.accounts.get_mut(&*BOB_ID).unwrap();
            },
            &named
        ));
        assert!(!audit(
            &|world| {
                let _ = world.parameters.get_mut();
            },
            &named
        ));
        assert!(!audit(
            &|world| world.retail_fee_assessment_marker_pending = true,
            &named
        ));
        assert!(!audit(
            &|world| {
                world
                    .axt_authorization_transitioned
                    .insert(iroha_model_base::topology::DataSpaceId::UNIVERSAL);
            },
            &named
        ));
    }
}
